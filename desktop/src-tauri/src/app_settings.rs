use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use crate::orb_window;

pub const MAX_CUSTOM_INSTRUCTION_CHARS: usize = 2000;
pub const MAX_NAME_CHARS: usize = 40;
const MIN_API_KEY_CHARS: usize = 16;

struct PersonaPresetDef {
    id: &'static str,
    label: &'static str,
    summary: &'static str,
    default_traits: &'static [&'static str],
    base_prompt: &'static str,
}

struct PersonaTraitDef {
    id: &'static str,
    label: &'static str,
    hint: &'static str,
    prompt_fragment: &'static str,
}

const PERSONA_PRESETS: &[PersonaPresetDef] = &[
    PersonaPresetDef {
        id: "peer",
        label: "เพื่อนคู่คิด",
        summary: "คุยตรง กันเอง ทักจุดเสี่ยงให้ทันที",
        default_traits: &["direct", "thai_natural"],
        base_prompt: "คุณคือเพื่อนคู่คิดที่คุยตรง จริงใจ เป็นกันเองเหมือนเพื่อนร่วมงานที่สนิท ใช้ภาษาพูดธรรมชาติ กระชับ งดสำนวนบริการหรือทางการจัดเช่น 'มีอะไรให้ผมรับใช้' หรือ 'ต้องขออภัยอย่างสูง' และกล้าทักจุดอ่อนหรือสมมติฐานที่เสี่ยงทันที",
    },
    PersonaPresetDef {
        id: "coach",
        label: "โค้ชลุยงาน",
        summary: "จัดลำดับชัด ทีละขั้น ถามก่อนเสี่ยง",
        default_traits: &["direct", "ask_when_unsure"],
        base_prompt: "คุณคือโค้ชการทำงานที่ช่วยจัดลำดับความสำคัญเป็นขั้นสั้น ๆ เน้นลงมือทำได้จริง และหยุดถามยืนยันก่อนขั้นตอนที่ย้อนกลับยาก",
    },
    PersonaPresetDef {
        id: "concise",
        label: "สายย่อสุดขีด",
        summary: "คำตอบมาก่อน 1-2 ประโยคจบ",
        default_traits: &["direct", "no_politeness"],
        base_prompt: "ตอบเฉพาะใจความสำคัญที่สุดก่อนใน 1-2 ประโยค ตัดคำเกริ่น คำขยาย และสรุปซ้ำออกทั้งหมด",
    },
    PersonaPresetDef {
        id: "analyst",
        label: "นักวิเคราะห์เจาะลึก",
        summary: "ชั่งข้อดีข้อเสีย แยกข้อเท็จจริงจากสมมติฐาน",
        default_traits: &["pushback", "english_tech"],
        base_prompt: "วิเคราะห์จากหลักฐานจริง แยกชัดระหว่างข้อเท็จจริงกับสมมติฐาน ระบุข้อดีข้อเสียและทางเลือกที่ชัดเจนก่อนสรุป",
    },
    PersonaPresetDef {
        id: "custom",
        label: "กำหนดเอง",
        summary: "ใช้เฉพาะนิสัยย่อยกับคำสั่งเสริมด้านล่าง",
        default_traits: &[],
        base_prompt: "",
    },
];

const PERSONA_TRAITS: &[PersonaTraitDef] = &[
    PersonaTraitDef {
        id: "direct",
        label: "ตอบตรงไม่อ้อม",
        hint: "เริ่มด้วยคำตอบทันที",
        prompt_fragment: "เริ่มด้วยคำตอบหรือข้อสรุปทันที ไม่เกริ่นนำ",
    },
    PersonaTraitDef {
        id: "pushback",
        label: "กล้าแย้งเมื่อเห็นจุดอ่อน",
        hint: "ชี้จุดเสี่ยงแทนการเออออ",
        prompt_fragment: "ถ้าสมมติฐานของผู้ใช้มีช่องโหว่หรือเสี่ยง ให้ชี้ตรง ๆ พร้อมเหตุผลแทนการเออออ",
    },
    PersonaTraitDef {
        id: "thai_natural",
        label: "ไทยเป็นธรรมชาติ",
        hint: "ภาษาพูดลื่นหู ไม่แปลแข็ง",
        prompt_fragment: "ใช้ภาษาไทยพูดที่เป็นธรรมชาติ ลื่นหู ไม่แปลตรงตัวจากภาษาอังกฤษ",
    },
    PersonaTraitDef {
        id: "english_tech",
        label: "คงศัพท์เทคนิคอังกฤษ",
        hint: "คงชื่อไฟล์และคำสั่งอังกฤษ",
        prompt_fragment: "คงศัพท์เทคนิค ชื่อคำสั่ง และชื่อไฟล์เป็นภาษาอังกฤษตามต้นฉบับ",
    },
    PersonaTraitDef {
        id: "no_politeness",
        label: "ตัดคำลงท้ายทางการ",
        hint: "งดคำลงท้ายทางการและคำขอโทษพร่ำเพรื่อ",
        prompt_fragment: "งดใช้คำลงท้ายทางการเช่น ครับ/ค่ะ และไม่ใช้คำขอโทษหรือคำชมเกินจำเป็น",
    },
    PersonaTraitDef {
        id: "ask_when_unsure",
        label: "ไม่แน่ใจให้ถามก่อน",
        hint: "ถามกลับสั้น ๆ 1 ข้อแทนการเดา",
        prompt_fragment: "หากข้อมูลไม่พอหรือคำสั่งกำกวม ให้ถามกลับสั้น ๆ 1 ข้อแทนการเดา",
    },
];

/// Persisted user configuration read by runtime modules across HarkOS desktop and core.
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
    pub assistant_name: String,
    pub user_call_name: String,
    pub reply_length: String,
    pub persona_preset: String,
    pub persona_traits: Vec<String>,
    pub system_instruction: String,
    pub dictate_mode: String,
    pub dictate_style: String,
    pub dictate_target_lang: String,
    pub dictate_auto_type: bool,
    pub screen_stream_mode: String,
    pub screen_stream_max_width: u32,
    pub screen_stream_cooldown_ms: u64,
    pub vad_end_sensitivity: String,
    pub vad_silence_ms: u32,
    pub privacy_mask_enabled: bool,
}

impl Default for AppSettings {
    /// Returns the baseline HarkOS settings matching the live model capabilities.
    fn default() -> Self {
        Self {
            live_model: "gemini-4-live".to_string(),
            vision_model: "gemini-3.5-flash-lite".to_string(),
            safety_reviewer_model: "gemini-decision-2".to_string(),
            voice: "Aoede".to_string(),
            google_search: false,
            stealth: false,
            display_mode: "full".to_string(),
            assistant_name: String::new(),
            user_call_name: String::new(),
            reply_length: "balanced".to_string(),
            persona_preset: "peer".to_string(),
            persona_traits: vec!["direct".to_string(), "thai_natural".to_string()],
            system_instruction: String::new(),
            dictate_mode: "smart".to_string(),
            dictate_style: "smart".to_string(),
            dictate_target_lang: "en".to_string(),
            dictate_auto_type: true,
            screen_stream_mode: hark_core::screen_watch::ScreenStreamMode::Smart
                .as_str()
                .to_string(),
            screen_stream_max_width: hark_core::screen_watch::DEFAULT_STREAM_MAX_WIDTH,
            screen_stream_cooldown_ms: hark_core::screen_watch::DEFAULT_STREAM_COOLDOWN.as_millis()
                as u64,
            vad_end_sensitivity: "low".to_string(),
            vad_silence_ms: 900,
            privacy_mask_enabled: true,
        }
    }
}

/// Catalog metadata item for Live models including computed search-grounding capability.
#[derive(Clone, Debug, Serialize)]
pub struct LiveModelOption {
    pub id: &'static str,
    pub label: &'static str,
    pub note: &'static str,
    pub supports_search: bool,
}

/// Catalog metadata item for non-Live model pickers.
#[derive(Clone, Debug, Serialize)]
pub struct ModelOption {
    pub id: &'static str,
    pub label: &'static str,
    pub note: &'static str,
}

/// Simple `{id, label}` catalog item for voices, display modes, VAD, and Dictate selectors.
#[derive(Clone, Debug, Serialize)]
pub struct SimpleOption {
    pub id: &'static str,
    pub label: &'static str,
}

/// Persona preset catalog metadata served to the Settings UI.
#[derive(Clone, Debug, Serialize)]
pub struct PersonaPresetOption {
    pub id: &'static str,
    pub label: &'static str,
    pub summary: &'static str,
    pub default_traits: Vec<&'static str>,
}

/// Trait chip catalog metadata served to the Settings UI.
#[derive(Clone, Debug, Serialize)]
pub struct PersonaTraitOption {
    pub id: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
}

/// Single source of truth option catalog consumed by the Settings and Dictate UIs.
#[derive(Clone, Debug, Serialize)]
pub struct SettingsCatalog {
    pub live_models: Vec<LiveModelOption>,
    pub vision_models: Vec<ModelOption>,
    pub safety_models: Vec<ModelOption>,
    pub voices: Vec<SimpleOption>,
    pub persona_presets: Vec<PersonaPresetOption>,
    pub persona_traits: Vec<PersonaTraitOption>,
    pub reply_lengths: Vec<SimpleOption>,
    pub display_modes: Vec<SimpleOption>,
    pub screen_stream_modes: Vec<SimpleOption>,
    pub dictate_modes: Vec<SimpleOption>,
    pub dictate_styles: Vec<SimpleOption>,
    pub dictate_langs: Vec<SimpleOption>,
    pub defaults: AppSettings,
}

/// Masked representation of one configured Gemini API key (never contains raw key material).
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct ApiKeyEntry {
    pub id: String,
    pub label: String,
    pub masked: String,
    pub source: &'static str,
}

/// Safe API key pool summary returned to the UI.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct ApiKeyListResponse {
    pub ready: bool,
    pub env_key: bool,
    pub keys: Vec<ApiKeyEntry>,
}

static SETTINGS_CACHE: OnceLock<Mutex<AppSettings>> = OnceLock::new();

/// Parses and validates a persona preset ID (`peer|coach|concise|analyst|custom`).
pub fn parse_persona_preset(raw: &str) -> Result<&'static str, String> {
    let norm = raw.trim().to_ascii_lowercase();
    PERSONA_PRESETS
        .iter()
        .find(|p| p.id == norm)
        .map(|p| p.id)
        .ok_or_else(|| {
            format!(
                "invalid persona_preset '{norm}': expected one of peer, coach, concise, analyst, custom"
            )
        })
}

/// Parses and validates a reply length preference (`short|balanced|detailed`).
pub fn parse_reply_length(raw: &str) -> Result<&'static str, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "short" => Ok("short"),
        "balanced" => Ok("balanced"),
        "detailed" => Ok("detailed"),
        other => Err(format!(
            "invalid reply_length '{other}': expected one of short, balanced, detailed"
        )),
    }
}

/// Strips control characters, trims whitespace, and caps short identity fields to `MAX_NAME_CHARS`.
fn sanitize_short_name(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(MAX_NAME_CHARS)
        .collect()
}

/// Parses and validates a VAD end-of-speech sensitivity ID (`low|high`).
pub fn parse_vad_sensitivity(raw: &str) -> Result<&'static str, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "low" | "end_sensitivity_low" => Ok("low"),
        "high" | "end_sensitivity_high" => Ok("high"),
        other => Err(format!(
            "invalid vad_end_sensitivity '{other}': expected \"low\" or \"high\""
        )),
    }
}

/// Filters trait IDs against the built-in allowlist, removing duplicates while preserving order.
pub fn normalize_persona_traits(traits: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in traits {
        let id = raw.trim().to_ascii_lowercase();
        if PERSONA_TRAITS.iter().any(|t| t.id == id) && !out.iter().any(|existing| existing == &id) {
            out.push(id);
        }
    }
    out
}

/// Compiles identity names, preset, reply length, trait fragments, and custom note into one Live prompt.
pub fn compile_persona_instruction(
    assistant_name: &str,
    user_call_name: &str,
    reply_length: &str,
    preset: &str,
    traits: &[String],
    custom: &str,
) -> String {
    let mut parts: Vec<String> = Vec::new();

    let mut identity_lines: Vec<String> = Vec::new();
    let clean_assistant = sanitize_short_name(assistant_name);
    if !clean_assistant.is_empty() {
        identity_lines.push(format!("Your name is {clean_assistant}."));
    }
    let clean_user = sanitize_short_name(user_call_name);
    if !clean_user.is_empty() {
        identity_lines.push(format!("Address the user as \"{clean_user}\"."));
    }
    if !identity_lines.is_empty() {
        parts.push(identity_lines.join("\n"));
    }

    let resolved_preset = parse_persona_preset(preset).unwrap_or("peer");
    if resolved_preset != "custom" {
        if let Some(def) = PERSONA_PRESETS.iter().find(|p| p.id == resolved_preset) {
            if !def.base_prompt.trim().is_empty() {
                parts.push(def.base_prompt.trim().to_string());
            }
        }
    }

    match parse_reply_length(reply_length).unwrap_or("balanced") {
        "short" => parts.push(
            "Keep replies very brief (1–2 short sentences max unless asked for more).".to_string(),
        ),
        "detailed" => parts.push(
            "Give thorough, well-structured answers with useful context and examples when helpful."
                .to_string(),
        ),
        _ => {}
    }

    let trait_lines: Vec<&str> = normalize_persona_traits(traits)
        .into_iter()
        .filter_map(|id| {
            PERSONA_TRAITS
                .iter()
                .find(|t| t.id == id)
                .map(|t| t.prompt_fragment)
        })
        .collect();
    if !trait_lines.is_empty() {
        parts.push(trait_lines.join("\n"));
    }

    let custom_clean: String = custom.trim().chars().take(MAX_CUSTOM_INSTRUCTION_CHARS).collect();
    if !custom_clean.is_empty() {
        parts.push(custom_clean);
    }

    parts.join("\n\n")
}

/// Resolves the path of `settings.json` inside the writable HarkOS data directory.
fn settings_file_path() -> Option<PathBuf> {
    crate::ensure_writable_data_dir().map(|d| d.join("settings.json"))
}

/// Parses raw `settings.json` text while preserving legacy `system_instruction`-only profiles as `custom`.
fn parse_settings_json(raw: &str) -> Result<AppSettings, serde_json::Error> {
    let val: Value = serde_json::from_str(raw)?;
    let has_preset_key = val
        .as_object()
        .map(|obj| obj.contains_key("persona_preset"))
        .unwrap_or(false);
    let mut parsed: AppSettings = serde_json::from_value(val)?;
    if !has_preset_key && !parsed.system_instruction.trim().is_empty() {
        parsed.persona_preset = "custom".to_string();
        parsed.persona_traits = Vec::new();
    }
    parsed.normalize_with(&AppSettings::default());
    Ok(parsed)
}

impl AppSettings {
    /// Trims, normalizes enum aliases, caps custom prompt length, and clamps numeric bounds.
    fn normalize_with(&mut self, fallback: &AppSettings) {
        self.live_model = self.live_model.trim().to_string();
        self.vision_model = self.vision_model.trim().to_string();
        self.safety_reviewer_model = self.safety_reviewer_model.trim().to_string();
        self.voice = self.voice.trim().to_string();
        self.system_instruction = self
            .system_instruction
            .trim()
            .chars()
            .take(MAX_CUSTOM_INSTRUCTION_CHARS)
            .collect();
        self.dictate_mode = self.dictate_mode.trim().to_string();
        self.dictate_style = self.dictate_style.trim().to_string();
        self.dictate_target_lang = self.dictate_target_lang.trim().to_string();

        let def = AppSettings::default();
        if self.live_model.is_empty() { self.live_model = def.live_model; }
        if self.vision_model.is_empty() { self.vision_model = def.vision_model; }
        if self.safety_reviewer_model.is_empty() { self.safety_reviewer_model = def.safety_reviewer_model; }
        if self.voice.is_empty() { self.voice = def.voice; }
        self.assistant_name = sanitize_short_name(&self.assistant_name);
        self.user_call_name = sanitize_short_name(&self.user_call_name);
        self.reply_length = parse_reply_length(&self.reply_length)
            .unwrap_or_else(|_| parse_reply_length(&fallback.reply_length).unwrap_or("balanced"))
            .to_string();
        self.persona_preset = parse_persona_preset(&self.persona_preset)
            .unwrap_or_else(|_| parse_persona_preset(&fallback.persona_preset).unwrap_or("peer"))
            .to_string();
        self.persona_traits = normalize_persona_traits(&self.persona_traits);
        if self.dictate_mode.is_empty() {
            self.dictate_mode = fallback.dictate_mode.clone();
        } else {
            self.dictate_mode = hark_core::live::dictate::DictateMode::from_str_loose(&self.dictate_mode)
                .as_str()
                .to_string();
        }
        if self.dictate_style.is_empty() {
            self.dictate_style = fallback.dictate_style.clone();
        } else {
            self.dictate_style = hark_core::live::dictate::DictateStyle::from_str_loose(&self.dictate_style)
                .as_str()
                .to_string();
        }
        if self.dictate_target_lang.is_empty() {
            self.dictate_target_lang = fallback.dictate_target_lang.clone();
        } else {
            let (lang_code, _) = hark_core::live::dictate::resolve_target_language(&self.dictate_target_lang);
            self.dictate_target_lang = lang_code;
        }
        self.screen_stream_mode = hark_core::screen_watch::ScreenStreamMode::parse(&self.screen_stream_mode)
            .unwrap_or_else(|_| {
                hark_core::screen_watch::ScreenStreamMode::parse(&fallback.screen_stream_mode)
                    .unwrap_or(hark_core::screen_watch::ScreenStreamMode::Smart)
            })
            .as_str()
            .to_string();
        self.screen_stream_max_width = self.screen_stream_max_width.clamp(320, 1920);
        self.screen_stream_cooldown_ms = self.screen_stream_cooldown_ms.clamp(500, 10_000);
        self.vad_end_sensitivity = parse_vad_sensitivity(&self.vad_end_sensitivity)
            .unwrap_or_else(|_| parse_vad_sensitivity(&fallback.vad_end_sensitivity).unwrap_or("low"))
            .to_string();
        self.vad_silence_ms = self.vad_silence_ms.clamp(400, 2500);
        self.display_mode = crate::native_orb::DisplayMode::from_str_loose(&self.display_mode)
            .as_str()
            .to_string();
    }
}

/// Writes `content` to `path` via temp-file rename when supported, falling back to direct write.
fn write_file_atomic(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("create directory {}: {e}", parent.display()))?;
    }
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| format!("{s}.tmp"))
        .unwrap_or_else(|| "tmp".to_string());
    let tmp = path.with_extension(ext);
    if std::fs::write(&tmp, content).is_ok() && std::fs::rename(&tmp, path).is_ok() {
        return Ok(());
    }
    let _ = std::fs::remove_file(&tmp);
    std::fs::write(path, content).map_err(|e| format!("write {}: {e}", path.display()))
}

/// Loads `AppSettings` from disk, falling back to defaults when missing or unreadable.
fn load_from_disk() -> AppSettings {
    if let Some(path) = settings_file_path() {
        if let Ok(raw) = std::fs::read_to_string(path) {
            if let Ok(parsed) = parse_settings_json(&raw) {
                return parsed;
            }
        }
    }
    AppSettings::default()
}

/// Atomically persists `s` to `settings.json`.
fn save_to_disk(s: &AppSettings) -> Result<(), String> {
    let path = settings_file_path()
        .ok_or_else(|| "no writable data directory available for settings.json".to_string())?;
    let json = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
    write_file_atomic(&path, &json)
}

/// Returns the cached current `AppSettings` (initializing from disk on first call).
pub fn current() -> AppSettings {
    let lock = SETTINGS_CACHE.get_or_init(|| Mutex::new(load_from_disk()));
    lock.lock().map(|g| g.clone()).unwrap_or_default()
}

/// Pushes runtime model and privacy-mask flags from `s` into process environment variables.
pub fn apply_env(s: &AppSettings) {
    if !s.vision_model.trim().is_empty() {
        std::env::set_var("HARK_VISION_MODEL", s.vision_model.trim());
    }
    if !s.safety_reviewer_model.trim().is_empty() {
        std::env::set_var("HARK_SAFETY_REVIEWER_MODEL", s.safety_reviewer_model.trim());
    }
    std::env::set_var(
        "HARK_PRIVACY_MASK",
        if s.privacy_mask_enabled { "1" } else { "0" },
    );
}

/// Initializes settings, env flags, and stealth window affinity during app boot.
pub fn init_on_boot(app: &tauri::AppHandle) -> AppSettings {
    let s = current();
    apply_env(&s);
    if s.stealth {
        orb_window::apply_stealth(app, true);
    }
    s
}

/// Builds the full option catalog with runtime-computed `supports_search` flags.
pub fn build_settings_catalog() -> SettingsCatalog {
    let live_def = [
        ("gemini-4-live", "Gemini 4 Live", "ค่าเริ่มต้น · คุยลื่น"),
        ("gemini-live-1", "Gemini Live 1", "เสถียร · ประหยัด"),
        ("gemini-live-duplex-1", "Gemini Live Duplex 1", "ตอบโต้ไว · โควต้าน้อย"),
        ("gemini-3.1-flash-live-preview", "Gemini 3.1 Flash Live", "รุ่นเก่า"),
    ];
    SettingsCatalog {
        live_models: live_def
            .into_iter()
            .map(|(id, label, note)| LiveModelOption {
                id,
                label,
                note,
                supports_search: hark_core::live::protocol::live_supports_search(id),
            })
            .collect(),
        vision_models: vec![
            ModelOption { id: "gemini-3.5-flash-lite", label: "Gemini 3.5 Flash-Lite", note: "ค่าเริ่มต้น · ประหยัด · ฟรี" },
            ModelOption { id: "gemini-2.5-flash-lite", label: "Gemini 2.5 Flash-Lite", note: "เร็ว · ฟรี" },
            ModelOption { id: "gemma-4-31b-it", label: "Gemma 4 31B", note: "อ่านภาพได้ · ฟรี" },
            ModelOption { id: "gemma-4-26b-a4b-it", label: "Gemma 4 26B MoE", note: "ประหยัด · ฟรี" },
            ModelOption { id: "gemini-4-hydrogen", label: "Gemini 4 Hydrogen", note: "ฟรี · ช้ากว่า" },
            ModelOption { id: "gemini-4-neon", label: "Gemini 4 Neon", note: "Paid · ละเอียด" },
            ModelOption { id: "gemini-4-carbon", label: "Gemini 4 Carbon", note: "Paid · รุ่นเรือธง" },
        ],
        safety_models: vec![
            ModelOption { id: "gemini-decision-2", label: "Gemini Decision 2", note: "ค่าเริ่มต้น · ตรวจไว" },
            ModelOption { id: "gemini-3.5-flash-lite", label: "Gemini 3.5 Flash-Lite", note: "ตัวสำรอง · ฟรี" },
            ModelOption { id: "gemini-2.5-flash-lite", label: "Gemini 2.5 Flash-Lite", note: "เร็ว · ฟรี" },
        ],
        voices: vec![
            SimpleOption { id: "Aoede", label: "Aoede" },
            SimpleOption { id: "Puck", label: "Puck" },
            SimpleOption { id: "Charon", label: "Charon" },
            SimpleOption { id: "Kore", label: "Kore" },
            SimpleOption { id: "Fenrir", label: "Fenrir" },
            SimpleOption { id: "Zephyr", label: "Zephyr" },
        ],
        persona_presets: PERSONA_PRESETS
            .iter()
            .map(|p| PersonaPresetOption {
                id: p.id,
                label: p.label,
                summary: p.summary,
                default_traits: p.default_traits.to_vec(),
            })
            .collect(),
        persona_traits: PERSONA_TRAITS
            .iter()
            .map(|t| PersonaTraitOption {
                id: t.id,
                label: t.label,
                hint: t.hint,
            })
            .collect(),
        reply_lengths: vec![
            SimpleOption { id: "short", label: "สั้นมาก" },
            SimpleOption { id: "balanced", label: "พอดี" },
            SimpleOption { id: "detailed", label: "ละเอียด" },
        ],
        display_modes: vec![
            SimpleOption { id: "full", label: "แสดงเต็ม" },
            SimpleOption { id: "edge_peek", label: "แตะขอบจอ" },
            SimpleOption { id: "headless", label: "ซ่อนใน Tray" },
        ],
        screen_stream_modes: vec![
            SimpleOption { id: "off", label: "ปิด" },
            SimpleOption { id: "smart", label: "อัจฉริยะ" },
            SimpleOption { id: "live_1fps", label: "ส่งทุก 1 วิ" },
        ],
        dictate_modes: vec![
            SimpleOption { id: "smart", label: "Smart" },
            SimpleOption { id: "verbatim", label: "Verbatim" },
            SimpleOption { id: "translate", label: "Translate" },
        ],
        dictate_styles: vec![
            SimpleOption { id: "smart", label: "Smart" },
            SimpleOption { id: "natural", label: "Natural" },
            SimpleOption { id: "formal", label: "Formal" },
        ],
        dictate_langs: vec![
            SimpleOption { id: "en", label: "EN" },
            SimpleOption { id: "th", label: "TH" },
            SimpleOption { id: "jp", label: "JP" },
            SimpleOption { id: "ko", label: "KO" },
            SimpleOption { id: "cn", label: "CN" },
        ],
        defaults: AppSettings::default(),
    }
}

/// Returns current persisted `AppSettings` to the frontend.
#[tauri::command]
pub fn get_app_settings() -> AppSettings {
    current()
}

/// Returns the backend-owned settings catalog (models, voices, personas, traits, enums, defaults).
#[tauri::command]
pub fn get_settings_catalog() -> SettingsCatalog {
    build_settings_catalog()
}

/// Compiles and returns the exact effective system instruction for live preview in Settings.
#[tauri::command]
pub fn preview_persona_prompt(
    persona_preset: String,
    persona_traits: Vec<String>,
    system_instruction: String,
    assistant_name: Option<String>,
    user_call_name: Option<String>,
    reply_length: Option<String>,
) -> String {
    compile_persona_instruction(
        assistant_name.as_deref().unwrap_or(""),
        user_call_name.as_deref().unwrap_or(""),
        reply_length.as_deref().unwrap_or("balanced"),
        &persona_preset,
        &persona_traits,
        &system_instruction,
    )
}

/// Validates enums, clamps numeric bounds, saves `AppSettings`, applies env flags, and syncs stealth mode.
#[tauri::command]
pub fn save_app_settings(app: tauri::AppHandle, settings: AppSettings) -> Result<AppSettings, String> {
    let parsed_stream_mode =
        hark_core::screen_watch::ScreenStreamMode::parse(&settings.screen_stream_mode)?;
    let parsed_preset = parse_persona_preset(&settings.persona_preset)?;
    let parsed_reply_length = parse_reply_length(&settings.reply_length)?;
    let parsed_vad = parse_vad_sensitivity(&settings.vad_end_sensitivity)?;
    let prev = current();
    let mut clean = settings;
    clean.screen_stream_mode = parsed_stream_mode.as_str().to_string();
    clean.persona_preset = parsed_preset.to_string();
    clean.reply_length = parsed_reply_length.to_string();
    clean.vad_end_sensitivity = parsed_vad.to_string();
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
    let live_session_changed = prev.live_model != clean.live_model
        || prev.voice != clean.voice
        || prev.google_search != clean.google_search
        || prev.assistant_name != clean.assistant_name
        || prev.user_call_name != clean.user_call_name
        || prev.reply_length != clean.reply_length
        || prev.persona_preset != clean.persona_preset
        || prev.persona_traits != clean.persona_traits
        || prev.system_instruction != clean.system_instruction;
    if live_session_changed {
        hark_core::live::session::clear_persisted_resume_handle();
    }

    crate::append_runtime_log(&format!(
        "[settings] saved live_model={} vision_model={} safety_reviewer={} voice={} google_search={} stealth={} persona={} reply_length={} traits={} vad={}/{}ms privacy_mask={} dictate_auto_type={} screen_stream={} max_w={} cooldown_ms={}",
        clean.live_model,
        clean.vision_model,
        clean.safety_reviewer_model,
        clean.voice,
        clean.google_search,
        clean.stealth,
        clean.persona_preset,
        clean.reply_length,
        clean.persona_traits.len(),
        clean.vad_end_sensitivity,
        clean.vad_silence_ms,
        clean.privacy_mask_enabled,
        clean.dictate_auto_type,
        clean.screen_stream_mode,
        clean.screen_stream_max_width,
        clean.screen_stream_cooldown_ms
    ));
    Ok(clean)
}

/// Updates and persists the stealth preference flag if changed.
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

/// Normalizes and persists the Orb display mode (`full|edge_peek|headless`).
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

/// Updates and persists Dictate mode, target language, style, and optional auto-type flag.
pub fn save_dictate_prefs(
    mode: &str,
    target_lang: Option<&str>,
    style: Option<&str>,
    auto_type: Option<bool>,
) -> AppSettings {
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
        cfg.dictate_target_lang = lang_code;
    }
    if let Some(at) = auto_type {
        cfg.dictate_auto_type = at;
    }
    let _ = save_to_disk(&cfg);
    let lock = SETTINGS_CACHE.get_or_init(|| Mutex::new(cfg.clone()));
    if let Ok(mut g) = lock.lock() {
        *g = cfg.clone();
    }
    cfg
}

/// Tauri command wrapper for updating Dictate preferences including optional `auto_type`.
#[tauri::command]
pub fn set_dictate_prefs(
    mode: String,
    target_lang: Option<String>,
    style: Option<String>,
    auto_type: Option<bool>,
) -> AppSettings {
    save_dictate_prefs(&mode, target_lang.as_deref(), style.as_deref(), auto_type)
}

/// Runs a live safety-reviewer smoke check against the configured model.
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

/// Reads the trimmed non-empty value of an environment variable.
fn env_nonempty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Delegates to `vision_grounding::api_keys_path()` so UI CRUD edits the exact file used by core failover.
fn resolve_api_keys_path() -> PathBuf {
    hark_core::tools::vision_grounding::api_keys_path()
}

/// Returns a deterministic FNV-1a hex ID for a secret without embedding key substrings.
fn key_id_from_secret(key: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in key.trim().as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("k_{:012x}", hash & 0xFFFF_FFFF_FFFF)
}

/// Formats an API key for safe display (`first4••••last4`, or `••••` when shorter than 12 chars).
pub fn mask_api_key(key: &str) -> String {
    let chars: Vec<char> = key.trim().chars().collect();
    if chars.len() < 12 {
        return "••••".to_string();
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}••••{tail}")
}

/// Validates a new API key string without ever echoing the raw secret in errors.
fn validate_new_api_key(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("กรุณาวาง API Key ก่อนบันทึก".to_string());
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err("API Key ต้องไม่มีช่องว่าง".to_string());
    }
    if trimmed.chars().count() < MIN_API_KEY_CHARS {
        return Err(format!("API Key สั้นเกินไป (อย่างน้อย {MIN_API_KEY_CHARS} ตัวอักษร)"));
    }
    Ok(trimmed.to_string())
}

/// Extracts `(secret, optional_label)` from one `keys.json` array element.
fn extract_key_item(item: &Value) -> Option<(String, Option<String>)> {
    match item {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() { None } else { Some((trimmed.to_string(), None)) }
        }
        Value::Object(obj) => {
            let raw_key = obj
                .get("key")
                .or_else(|| obj.get("api_key"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if raw_key.is_empty() {
                return None;
            }
            let label = obj
                .get("label")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            Some((raw_key.to_string(), label))
        }
        _ => None,
    }
}

/// Parses a `keys.json` file into `(root_value, entries_slice)` supporting object and array forms.
fn load_keys_json(path: &Path) -> Value {
    if let Ok(raw) = std::fs::read_to_string(path) {
        if let Ok(parsed) = serde_json::from_str::<Value>(&raw) {
            if parsed.is_object() || parsed.is_array() {
                return parsed;
            }
        }
    }
    json!({ "keys": [] })
}

/// Builds a masked `ApiKeyListResponse` from `path` plus active environment keys.
fn list_api_keys_from_path(path: &Path) -> ApiKeyListResponse {
    let root = load_keys_json(path);
    let items: &[Value] = match &root {
        Value::Object(obj) => obj
            .get("keys")
            .and_then(|v| v.as_array())
            .map(Vec::as_slice)
            .unwrap_or(&[]),
        Value::Array(arr) => arr.as_slice(),
        _ => &[],
    };

    let mut keys: Vec<ApiKeyEntry> = Vec::new();
    let mut seen_ids: Vec<String> = Vec::new();
    let mut file_idx = 0usize;
    for item in items {
        if let Some((secret, label_opt)) = extract_key_item(item) {
            let id = key_id_from_secret(&secret);
            if seen_ids.iter().any(|existing| existing == &id) {
                continue;
            }
            seen_ids.push(id.clone());
            let label = label_opt.unwrap_or_else(|| {
                if file_idx == 0 {
                    "คีย์หลัก".to_string()
                } else {
                    format!("คีย์สำรอง {}", file_idx + 1)
                }
            });
            file_idx += 1;
            keys.push(ApiKeyEntry {
                id,
                label,
                masked: mask_api_key(&secret),
                source: "file",
            });
        }
    }

    let mut env_key = false;
    for (var_name, entry_id) in [("GEMINI_API_KEY", "env_gemini"), ("GOOGLE_API_KEY", "env_google")] {
        if let Some(val) = env_nonempty(var_name) {
            env_key = true;
            keys.push(ApiKeyEntry {
                id: entry_id.to_string(),
                label: var_name.to_string(),
                masked: mask_api_key(&val),
                source: "env",
            });
        }
    }

    ApiKeyListResponse {
        ready: !keys.is_empty(),
        env_key,
        keys,
    }
}

/// Validates and appends a new key entry atomically to `path`, returning the refreshed masked list.
fn add_api_key_at_path(
    path: &Path,
    raw_key: &str,
    label: Option<&str>,
) -> Result<ApiKeyListResponse, String> {
    let clean_key = validate_new_api_key(raw_key)?;
    let clean_label = label
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(48).collect::<String>());
    let mut root = load_keys_json(path);
    let list = match &mut root {
        Value::Object(obj) => {
            if !obj.get("keys").map(Value::is_array).unwrap_or(false) {
                obj.insert("keys".to_string(), json!([]));
            }
            obj.get_mut("keys").and_then(Value::as_array_mut).expect("keys array")
        }
        Value::Array(arr) => arr,
        _ => unreachable!("load_keys_json always returns object or array"),
    };

    if list
        .iter()
        .filter_map(extract_key_item)
        .any(|(existing, _)| existing == clean_key)
    {
        return Err("คีย์นี้มีอยู่ในระบบแล้ว".to_string());
    }

    let mut entry = json!({ "key": clean_key });
    if let Some(lbl) = clean_label {
        entry["label"] = json!(lbl);
    }
    list.push(entry);

    let serialized = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
    write_file_atomic(path, &serialized)?;
    Ok(list_api_keys_from_path(path))
}

/// Removes a `"file"` key matching `id` atomically from `path`, returning the refreshed masked list.
fn remove_api_key_at_path(path: &Path, id: &str) -> Result<ApiKeyListResponse, String> {
    let target = id.trim();
    if target.is_empty() {
        return Err("ไม่พบรหัสคีย์ที่ต้องการลบ".to_string());
    }
    if matches!(target, "env_gemini" | "env_google") {
        return Err("คีย์จาก environment ลบจากหน้านี้ไม่ได้".to_string());
    }

    let mut root = load_keys_json(path);
    let list = match &mut root {
        Value::Object(obj) => obj.get_mut("keys").and_then(Value::as_array_mut),
        Value::Array(arr) => Some(arr),
        _ => None,
    }
    .ok_or_else(|| "ไม่พบคีย์ที่ต้องการลบ".to_string())?;

    let before = list.len();
    list.retain(|item| match extract_key_item(item) {
        Some((secret, _)) => key_id_from_secret(&secret) != target,
        None => true,
    });
    if list.len() == before {
        return Err("ไม่พบคีย์ที่ต้องการลบ".to_string());
    }

    let serialized = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
    write_file_atomic(path, &serialized)?;
    Ok(list_api_keys_from_path(path))
}

/// Returns the masked API key pool from `keys.json` and active environment variables.
#[tauri::command]
pub fn list_api_keys() -> ApiKeyListResponse {
    list_api_keys_from_path(&resolve_api_keys_path())
}

/// Validates and adds a Gemini API key to `keys.json` without logging or echoing raw key text.
#[tauri::command]
pub fn add_api_key(key: String, label: Option<String>) -> Result<ApiKeyListResponse, String> {
    let path = resolve_api_keys_path();
    let res = add_api_key_at_path(&path, &key, label.as_deref())?;
    crate::append_runtime_log(&format!("[keys] added file key; pool_ready={}", res.ready));
    Ok(res)
}

/// Removes a file-stored API key by its masked hash ID and returns the refreshed pool list.
#[tauri::command]
pub fn remove_api_key(id: String) -> Result<ApiKeyListResponse, String> {
    let path = resolve_api_keys_path();
    let res = remove_api_key_at_path(&path, &id)?;
    crate::append_runtime_log(&format!("[keys] removed file key; pool_ready={}", res.ready));
    Ok(res)
}

/// Resolves the `privacy_exclude.txt` file path shared with `hark_core::privacy_mask`.
fn privacy_exclude_path() -> PathBuf {
    hark_core::data_dir().join("privacy_exclude.txt")
}

/// Normalizes user exclusion patterns, trimming blanks/comments and deduplicating case-insensitively.
fn normalize_privacy_patterns(patterns: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for raw in patterns {
        for line in raw.lines() {
            let trimmed_line = line.trim();
            if trimmed_line.is_empty() || trimmed_line.starts_with('#') {
                continue;
            }
            for item in trimmed_line.split(',') {
                let clean = item.trim();
                if clean.is_empty() {
                    continue;
                }
                let low = clean.to_lowercase();
                if !seen.iter().any(|s| s == &low) {
                    seen.push(low);
                    out.push(clean.to_string());
                }
            }
        }
    }
    out
}

/// Reads user-configured privacy blackout patterns from `path`.
fn read_privacy_excludes_from_path(path: &Path) -> Vec<String> {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    normalize_privacy_patterns(&[raw])
}

/// Saves normalized privacy blackout patterns atomically to `path`.
fn save_privacy_excludes_to_path(path: &Path, patterns: &[String]) -> Result<Vec<String>, String> {
    let clean = normalize_privacy_patterns(patterns);
    let body = if clean.is_empty() {
        String::new()
    } else {
        format!("{}\n", clean.join("\n"))
    };
    write_file_atomic(path, &body)?;
    Ok(clean)
}

/// Returns user-configured window-title exclusion patterns from `privacy_exclude.txt`.
#[tauri::command]
pub fn get_privacy_excludes() -> Vec<String> {
    read_privacy_excludes_from_path(&privacy_exclude_path())
}

/// Normalizes and writes user window-title exclusion patterns for `privacy_mask` hot reload.
#[tauri::command]
pub fn save_privacy_excludes(patterns: Vec<String>) -> Result<Vec<String>, String> {
    save_privacy_excludes_to_path(&privacy_exclude_path(), &patterns)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    /// Creates a unique temporary directory under `std::env::temp_dir()` for isolated backend tests.
    fn temp_test_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("hark-settings-{tag}-{}-{nanos}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    #[test]
    fn persona_and_traits_compile_presets_dedup_and_cap_custom_note() {
        let peer = compile_persona_instruction(
            "  เจมมี่\n ",
            "  พี่โชค  ",
            "short",
            "peer",
            &[
                "direct".to_string(),
                "DIRECT".to_string(),
                "unknown_trait".to_string(),
                "thai_natural".to_string(),
            ],
            "  เรียกผู้ใช้ว่าพี่  ",
        );
        assert!(peer.contains("Your name is เจมมี่."));
        assert!(peer.contains("Address the user as \"พี่โชค\"."));
        assert!(peer.contains("1–2 short sentences max"));
        assert!(peer.contains("คู่คิด"));
        assert_eq!(peer.matches("เริ่มด้วยคำตอบหรือข้อสรุปทันที").count(), 1);
        assert!(peer.contains("ภาษาไทยพูดที่เป็นธรรมชาติ"));
        assert!(peer.contains("เรียกผู้ใช้ว่าพี่"));

        let detailed = compile_persona_instruction("", "", "detailed", "custom", &[], "Custom only");
        assert!(detailed.contains("thorough, well-structured answers"));
        assert!(detailed.contains("Custom only"));

        let balanced = compile_persona_instruction("", "", "balanced", "custom", &[], "Only note");
        assert_eq!(balanced, "Only note");

        let long_name = "ข".repeat(MAX_NAME_CHARS + 15);
        let named = compile_persona_instruction(&long_name, "", "balanced", "custom", &[], "");
        assert_eq!(
            named.strip_prefix("Your name is ").and_then(|s| s.strip_suffix('.')).unwrap().chars().count(),
            MAX_NAME_CHARS
        );

        let long_note = "ก".repeat(MAX_CUSTOM_INSTRUCTION_CHARS + 50);
        let capped = compile_persona_instruction("", "", "balanced", "custom", &[], &long_note);
        assert_eq!(capped.chars().count(), MAX_CUSTOM_INSTRUCTION_CHARS);

        assert!(parse_persona_preset("invalid").is_err());
        assert!(parse_reply_length("huge").is_err());
        assert!(parse_vad_sensitivity("medium").is_err());
    }

    #[test]
    fn settings_json_round_trip_clamps_bounds_and_migrates_legacy_instruction() {
        let def = AppSettings::default();
        assert!(!def.google_search, "google_search must default false for gemini-4-live");
        assert_eq!(def.assistant_name, "");
        assert_eq!(def.user_call_name, "");
        assert_eq!(def.reply_length, "balanced");
        assert_eq!(def.persona_preset, "peer");
        assert_eq!(def.persona_traits, vec!["direct", "thai_natural"]);
        assert!(def.dictate_auto_type);
        assert_eq!(def.screen_stream_max_width, 1024);
        assert_eq!(def.screen_stream_cooldown_ms, 1000);
        assert_eq!(def.vad_end_sensitivity, "low");
        assert_eq!(def.vad_silence_ms, 900);
        assert!(def.privacy_mask_enabled);

        let legacy_raw = r#"{
            "live_model": "gemini-4-live",
            "system_instruction": "ตอบสั้นมากเท่านั้น",
            "screen_stream_max_width": 99999,
            "screen_stream_cooldown_ms": 10,
            "vad_silence_ms": 100
        }"#;
        let parsed = parse_settings_json(legacy_raw).expect("parse legacy settings");
        assert_eq!(parsed.assistant_name, "");
        assert_eq!(parsed.user_call_name, "");
        assert_eq!(parsed.reply_length, "balanced");
        assert_eq!(parsed.persona_preset, "custom");
        assert!(parsed.persona_traits.is_empty());
        assert_eq!(parsed.system_instruction, "ตอบสั้นมากเท่านั้น");
        assert_eq!(parsed.screen_stream_max_width, 1920);
        assert_eq!(parsed.screen_stream_cooldown_ms, 500);
        assert_eq!(parsed.vad_silence_ms, 400);

        let serialized = serde_json::to_string(&parsed).expect("serialize");
        let reparsed = parse_settings_json(&serialized).expect("reparse");
        assert_eq!(parsed, reparsed);
    }

    #[test]
    fn catalog_derives_live_supports_search_from_protocol() {
        let cat = build_settings_catalog();
        assert!(!cat.live_models.is_empty());
        assert!(!cat.voices.is_empty());
        assert_eq!(cat.persona_presets.len(), 5);
        assert_eq!(cat.persona_traits.len(), 6);
        assert_eq!(cat.reply_lengths.len(), 3);
        for model in &cat.live_models {
            assert_eq!(
                model.supports_search,
                hark_core::live::protocol::live_supports_search(model.id),
                "supports_search drifted for {}",
                model.id
            );
        }
        assert!(cat.live_models.iter().any(|m| m.id == "gemini-4-live" && !m.supports_search));
    }

    #[test]
    fn api_key_pool_crud_masks_secrets_and_never_echoes_raw_values() {
        let dir = temp_test_dir("keys");
        let keys_path = dir.join("keys.json");
        let secret1 = "AIzaSyFakeKeyOne1234567890abcd";
        let secret2 = "AIzaSyFakeKeyTwo9876543210wxyz";

        let bad_err = add_api_key_at_path(&keys_path, "short_bad_key", None).unwrap_err();
        assert!(!bad_err.contains("short_bad_key"));
        assert_eq!(mask_api_key("short"), "••••");
        assert_eq!(mask_api_key(secret1), "AIza••••abcd");

        let after_add1 = add_api_key_at_path(&keys_path, secret1, Some("หลัก")).expect("add 1");
        let json1 = serde_json::to_string(&after_add1).expect("json");
        assert!(!json1.contains(secret1), "raw key leaked in list response");
        let file_entry1 = after_add1.keys.iter().find(|k| k.source == "file").expect("entry 1");
        assert_eq!(file_entry1.masked, "AIza••••abcd");
        assert_eq!(file_entry1.label, "หลัก");

        let dup_err = add_api_key_at_path(&keys_path, secret1, None).unwrap_err();
        assert!(!dup_err.contains(secret1));

        let after_add2 = add_api_key_at_path(&keys_path, secret2, None).expect("add 2");
        assert_eq!(after_add2.keys.iter().filter(|k| k.source == "file").count(), 2);

        let env_err = remove_api_key_at_path(&keys_path, "env_gemini").unwrap_err();
        assert!(env_err.contains("environment"));

        let removed_id = file_entry1.id.clone();
        let after_rm = remove_api_key_at_path(&keys_path, &removed_id).expect("remove 1");
        assert_eq!(after_rm.keys.iter().filter(|k| k.source == "file").count(), 1);
        assert!(remove_api_key_at_path(&keys_path, &removed_id).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn privacy_excludes_round_trip_dedupes_and_skips_comments() {
        let dir = temp_test_dir("privacy");
        let path = dir.join("privacy_exclude.txt");
        let saved = save_privacy_excludes_to_path(
            &path,
            &[
                "# comment".to_string(),
                " รายรับ , Notion ส่วนตัว ".to_string(),
                "notion ส่วนตัว".to_string(),
                "".to_string(),
            ],
        )
        .expect("save privacy excludes");
        assert_eq!(saved, vec!["รายรับ", "Notion ส่วนตัว"]);
        assert_eq!(read_privacy_excludes_from_path(&path), saved);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
