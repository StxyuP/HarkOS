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
    pub display_mode: String,
    pub system_instruction: String,
    pub dictate_mode: String,
    pub dictate_style: String,
    pub dictate_target_lang: String,
    pub screen_stream_mode: String,
    pub screen_stream_max_width: u32,
    pub screen_stream_cooldown_ms: u64,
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
            display_mode: "full".to_string(),
            system_instruction: "ตอบเป็นภาษาไทยธรรมชาติ กระชับ ชัดเจน และตรงประเด็น".to_string(),
            dictate_mode: "smart".to_string(),
            dictate_style: "smart".to_string(),
            dictate_target_lang: "en".to_string(),
            screen_stream_mode: hark_core::screen_watch::ScreenStreamMode::Smart
                .as_str()
                .to_string(),
            screen_stream_max_width: hark_core::screen_watch::DEFAULT_STREAM_MAX_WIDTH,
            screen_stream_cooldown_ms: hark_core::screen_watch::DEFAULT_STREAM_COOLDOWN.as_millis()
                as u64,
        }
    }
}

static SETTINGS_CACHE: OnceLock<Mutex<AppSettings>> = OnceLock::new();

fn settings_file_path() -> Option<PathBuf> {
    crate::ensure_writable_data_dir().map(|d| d.join("settings.json"))
}

impl AppSettings {
    fn normalize_with(&mut self, fallback: &AppSettings) {
        self.live_model = self.live_model.trim().to_string();
        self.vision_model = self.vision_model.trim().to_string();
        self.safety_reviewer_model = self.safety_reviewer_model.trim().to_string();
        self.voice = self.voice.trim().to_string();
        self.system_instruction = self.system_instruction.trim().to_string();
        self.dictate_mode = self.dictate_mode.trim().to_string();
        self.dictate_style = self.dictate_style.trim().to_string();
        self.dictate_target_lang = self.dictate_target_lang.trim().to_string();

        let def = AppSettings::default();
        if self.live_model.is_empty() { self.live_model = def.live_model; }
        if self.vision_model.is_empty() { self.vision_model = def.vision_model; }
        if self.safety_reviewer_model.is_empty() { self.safety_reviewer_model = def.safety_reviewer_model; }
        if self.voice.is_empty() { self.voice = def.voice; }
        if self.dictate_mode.is_empty() { self.dictate_mode = fallback.dictate_mode.clone(); }
        if self.dictate_style.is_empty() { self.dictate_style = fallback.dictate_style.clone(); }
        if self.dictate_target_lang.is_empty() { self.dictate_target_lang = fallback.dictate_target_lang.clone(); }
        self.screen_stream_mode = hark_core::screen_watch::ScreenStreamMode::parse(&self.screen_stream_mode)
            .unwrap_or_else(|_| {
                hark_core::screen_watch::ScreenStreamMode::parse(&fallback.screen_stream_mode)
                    .unwrap_or(hark_core::screen_watch::ScreenStreamMode::Smart)
            })
            .as_str()
            .to_string();
        self.screen_stream_max_width = self.screen_stream_max_width.clamp(320, 1920);
        self.screen_stream_cooldown_ms = self.screen_stream_cooldown_ms.clamp(500, 10_000);
        self.display_mode = crate::native_orb::DisplayMode::from_str_loose(&self.display_mode)
            .as_str()
            .to_string();
    }
}

fn load_from_disk() -> AppSettings {
    if let Some(path) = settings_file_path() {
        if let Ok(raw) = std::fs::read_to_string(path) {
            if let Ok(mut parsed) = serde_json::from_str::<AppSettings>(&raw) {
                parsed.normalize_with(&AppSettings::default());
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
    let parsed_stream_mode =
        hark_core::screen_watch::ScreenStreamMode::parse(&settings.screen_stream_mode)?;
    let prev = current();
    let mut clean = settings;
    clean.screen_stream_mode = parsed_stream_mode.as_str().to_string();
    clean.normalize_with(&prev);

    save_to_disk(&clean)?;
    apply_env(&clean);

    // Update cache BEFORE apply_stealth so set_stealth_pref sees the new value and skips a stale overwrite.
    let lock = SETTINGS_CACHE.get_or_init(|| Mutex::new(clean.clone()));
    if let Ok(mut g) = lock.lock() {
        *g = clean.clone();
    }
    if orb_window::is_stealth() != clean.stealth {
        orb_window::apply_stealth(&app, clean.stealth);
    }

    crate::append_runtime_log(&format!(
        "[settings] saved live_model={} vision_model={} safety_reviewer={} voice={} google_search={} stealth={} screen_stream={} max_w={} cooldown_ms={}",
        clean.live_model, clean.vision_model, clean.safety_reviewer_model, clean.voice, clean.google_search, clean.stealth, clean.screen_stream_mode, clean.screen_stream_max_width, clean.screen_stream_cooldown_ms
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

pub fn save_display_mode(mode: &str) {
    let norm = crate::native_orb::DisplayMode::from_str_loose(mode)
        .as_str()
        .to_string();
    let lock = SETTINGS_CACHE.get_or_init(|| Mutex::new(load_from_disk()));
    let updated = if let Ok(mut g) = lock.lock() {
        if g.display_mode == norm {
            return;
        }
        g.display_mode = norm;
        g.clone()
    } else {
        return;
    };
    let _ = save_to_disk(&updated);
}

pub fn save_dictate_prefs(mode: &str, target_lang: Option<&str>, style: Option<&str>) -> AppSettings {
    let norm_mode = hark_core::live::dictate::DictateMode::from_str_loose(mode)
        .as_str()
        .to_string();
    let mut cfg = current();
    cfg.dictate_mode = norm_mode;
    if let Some(st) = style.filter(|s| !s.trim().is_empty()) {
        cfg.dictate_style = hark_core::live::dictate::DictateStyle::from_str_loose(st)
            .as_str()
            .to_string();
    }
    if let Some(lang) = target_lang.filter(|s| !s.trim().is_empty()) {
        let (lang_code, _) = hark_core::live::dictate::resolve_target_language(lang);
        cfg.dictate_target_lang = lang_code.to_string();
    }
    let _ = save_to_disk(&cfg);
    let lock = SETTINGS_CACHE.get_or_init(|| Mutex::new(cfg.clone()));
    if let Ok(mut g) = lock.lock() {
        *g = cfg.clone();
    }
    cfg
}

#[tauri::command]
pub fn set_dictate_prefs(
    mode: String,
    target_lang: Option<String>,
    style: Option<String>,
) -> AppSettings {
    save_dictate_prefs(&mode, target_lang.as_deref(), style.as_deref())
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
