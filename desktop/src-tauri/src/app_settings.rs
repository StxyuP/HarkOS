use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use crate::orb_window;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AppSettings {
    pub live_model: String,
    pub vision_model: String,
    pub safety_reviewer_model: String,
    pub voice: String,
    pub google_search: bool,
    pub stealth: bool,
    pub system_instruction: String,
    pub dictate_mode: String,
    pub dictate_style: String,
    pub dictate_target_lang: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            live_model: "gemini-4-live".to_string(),
            vision_model: "gemini-3.5-flash-lite".to_string(),
            safety_reviewer_model: "gemini-decision-2".to_string(),
            voice: "Aoede".to_string(),
            google_search: true,
            stealth: false,
            system_instruction: "ตอบเป็นภาษาไทยธรรมชาติ กระชับ ชัดเจน และตรงประเด็น".to_string(),
            dictate_mode: "smart".to_string(),
            dictate_style: "smart".to_string(),
            dictate_target_lang: "en".to_string(),
        }
    }
}

static SETTINGS_CACHE: OnceLock<Mutex<AppSettings>> = OnceLock::new();

fn settings_file_path() -> Option<PathBuf> {
    crate::ensure_writable_data_dir().map(|d| d.join("settings.json"))
}

fn load_from_disk() -> AppSettings {
    if let Some(path) = settings_file_path() {
        if let Ok(raw) = std::fs::read_to_string(path) {
            if let Ok(mut parsed) = serde_json::from_str::<AppSettings>(&raw) {
                let def = AppSettings::default();
                if parsed.live_model.trim().is_empty() {
                    parsed.live_model = def.live_model;
                }
                if parsed.vision_model.trim().is_empty() {
                    parsed.vision_model = def.vision_model;
                }
                if parsed.safety_reviewer_model.trim().is_empty() {
                    parsed.safety_reviewer_model = def.safety_reviewer_model;
                }
                if parsed.voice.trim().is_empty() {
                    parsed.voice = def.voice;
                }
                if parsed.dictate_mode.trim().is_empty() {
                    parsed.dictate_mode = def.dictate_mode;
                }
                if parsed.dictate_style.trim().is_empty() {
                    parsed.dictate_style = def.dictate_style;
                }
                if parsed.dictate_target_lang.trim().is_empty() {
                    parsed.dictate_target_lang = def.dictate_target_lang;
                }
                return parsed;
            }
        }
    }
    AppSettings::default()
}

fn save_to_disk(s: &AppSettings) -> Result<(), String> {
    let path = settings_file_path()
        .ok_or_else(|| "no writable data directory available for settings.json".to_string())?;
    let json = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, &json).is_ok() && std::fs::rename(&tmp, &path).is_ok() {
        return Ok(());
    }
    let _ = std::fs::remove_file(&tmp);
    std::fs::write(path, json).map_err(|e| format!("write settings.json: {e}"))
}

pub fn current() -> AppSettings {
    let lock = SETTINGS_CACHE.get_or_init(|| Mutex::new(load_from_disk()));
    lock.lock().map(|g| g.clone()).unwrap_or_default()
}

pub fn apply_env(s: &AppSettings) {
    if !s.vision_model.trim().is_empty() {
        std::env::set_var("HARK_VISION_MODEL", s.vision_model.trim());
    }
    if !s.safety_reviewer_model.trim().is_empty() {
        std::env::set_var("HARK_SAFETY_REVIEWER_MODEL", s.safety_reviewer_model.trim());
    }
}

pub fn init_on_boot(app: &tauri::AppHandle) -> AppSettings {
    let s = current();
    apply_env(&s);
    if s.stealth {
        orb_window::apply_stealth(app, true);
    }
    s
}

#[tauri::command]
pub fn get_app_settings() -> AppSettings {
    current()
}

#[tauri::command]
pub fn save_app_settings(app: tauri::AppHandle, settings: AppSettings) -> Result<AppSettings, String> {
    let prev = current();
    let mut clean = settings;
    let def = AppSettings::default();
    clean.live_model = clean.live_model.trim().to_string();
    clean.vision_model = clean.vision_model.trim().to_string();
    clean.safety_reviewer_model = clean.safety_reviewer_model.trim().to_string();
    clean.voice = clean.voice.trim().to_string();
    clean.system_instruction = clean.system_instruction.trim().to_string();
    if clean.live_model.is_empty() {
        clean.live_model = def.live_model;
    }
    if clean.vision_model.is_empty() {
        clean.vision_model = def.vision_model;
    }
    if clean.safety_reviewer_model.is_empty() {
        clean.safety_reviewer_model = def.safety_reviewer_model;
    }
    if clean.voice.is_empty() {
        clean.voice = def.voice;
    }
    if clean.dictate_mode.trim().is_empty() {
        clean.dictate_mode = prev.dictate_mode;
    }
    if clean.dictate_style.trim().is_empty() {
        clean.dictate_style = prev.dictate_style;
    }
    if clean.dictate_target_lang.trim().is_empty() {
        clean.dictate_target_lang = prev.dictate_target_lang;
    }

    save_to_disk(&clean)?;
    apply_env(&clean);
    if orb_window::is_stealth() != clean.stealth {
        orb_window::apply_stealth(&app, clean.stealth);
    }

    let lock = SETTINGS_CACHE.get_or_init(|| Mutex::new(clean.clone()));
    if let Ok(mut g) = lock.lock() {
        *g = clean.clone();
    }
    crate::append_runtime_log(&format!(
        "[settings] saved live_model={} vision_model={} safety_reviewer={} voice={} google_search={} stealth={}",
        clean.live_model, clean.vision_model, clean.safety_reviewer_model, clean.voice, clean.google_search, clean.stealth
    ));
    Ok(clean)
}

pub fn set_stealth_pref(enabled: bool) {
    let lock = SETTINGS_CACHE.get_or_init(|| Mutex::new(load_from_disk()));
    let updated = if let Ok(mut g) = lock.lock() {
        if g.stealth == enabled {
            return;
        }
        g.stealth = enabled;
        g.clone()
    } else {
        return;
    };
    let _ = save_to_disk(&updated);
}

pub fn save_dictate_prefs(mode: &str, target_lang: &str, style: Option<&str>) -> AppSettings {
    let norm_mode = hark_core::live::dictate::DictateMode::from_str_loose(mode)
        .as_str()
        .to_string();
    let (lang_code, _) = hark_core::live::dictate::resolve_target_language(target_lang);
    let mut cfg = current();
    cfg.dictate_mode = norm_mode;
    if let Some(st) = style {
        cfg.dictate_style = hark_core::live::dictate::DictateStyle::from_str_loose(st)
            .as_str()
            .to_string();
    }
    cfg.dictate_target_lang = lang_code.to_string();
    let _ = save_to_disk(&cfg);
    let lock = SETTINGS_CACHE.get_or_init(|| Mutex::new(cfg.clone()));
    if let Ok(mut g) = lock.lock() {
        *g = cfg.clone();
    }
    cfg
}

#[tauri::command]
pub fn set_dictate_prefs(mode: String, target_lang: String, style: Option<String>) -> AppSettings {
    save_dictate_prefs(&mode, &target_lang, style.as_deref())
}

#[tauri::command]
pub async fn test_safety_reviewer(command: Option<String>) -> serde_json::Value {
    let cmd = command
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "git status".to_string());
    let s = current();
    apply_env(&s);
    tauri::async_runtime::spawn_blocking(move || hark_core::decisions::review_shell_command(&cmd))
        .await
        .unwrap_or_else(|e| serde_json::json!({ "ok": false, "error": format!("reviewer task failed: {e}") }))
}
