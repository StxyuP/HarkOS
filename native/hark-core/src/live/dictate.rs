//! Native Real-Time Streaming Dictate via Gemini Live API (`gemini-transcribe-live-1`).
//!
//! 3 distinct, zero-overlap modes tailored for windowless Orb-as-Commander UX:
//! - `smart` (default): live STT + deterministic <1ms Thai/English filler & self-correction
//!   cleanup + automatic vocabulary learning into `dictionary.json` + direct `SendInput`.
//! - `verbatim`: 1:1 exact transcription with zero editorial trimming (dictionary apply only).
//! - `translate`: single-hop live speech-to-target-language (`EN` / `JP` / `KO` / `CN`) via
//!   Gemini Live `systemInstruction` — zero double-hop LLM latency.

use crate::audio_io::{AudioInputStream, GEMINI_INPUT_RATE};
use crate::live::protocol::build_audio_chunk_message;
use crate::live::ws::{connect_tls, WsMessage};
use crate::tools::dictate::{
    append_history_entry_with_mode, apply_dictionary_replacements, learn_dictionary_pair,
    load_dictionary_pairs,
};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const LIVE_WS_HOST: &str = "generativelanguage.googleapis.com";
const LIVE_WS_PORT: u16 = 443;
const LIVE_WS_PATH: &str =
    "/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";

pub const DEFAULT_DICTATE_MODELS: [&str; 2] = [
    "gemini-transcribe-live-1",
    "gemini-3.5-transcribe-live",
];

/// Translation models that support live `systemInstruction` + TEXT output cleanly.
pub const TRANSLATE_DICTATE_MODELS: [&str; 2] = [
    "gemini-3.5-transcribe-live",
    "gemini-transcribe-live-1",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DictateMode {
    Smart,
    Verbatim,
    Translate,
}

/// Optional formatting style applied under `DictateMode::Smart`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DictateStyle {
    #[default]
    Natural,
    Formal,
    Code,
    Concise,
}

impl DictateStyle {
    pub fn from_str_loose(raw: &str) -> Self {
        match raw.trim().to_lowercase().as_str() {
            "formal" | "polite" | "email" => Self::Formal,
            "code" | "dev" | "tech" => Self::Code,
            "concise" | "short" | "brief" => Self::Concise,
            _ => Self::Natural,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Natural => "natural",
            Self::Formal => "formal",
            Self::Code => "code",
            Self::Concise => "concise",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Natural => "Natural",
            Self::Formal => "Formal",
            Self::Code => "Code",
            Self::Concise => "Concise",
        }
    }
}

impl DictateMode {
    pub fn from_str_loose(raw: &str) -> Self {
        match raw.trim().to_lowercase().as_str() {
            "verbatim" | "exact" | "raw" => Self::Verbatim,
            "translate" | "translate_en" | "en" => Self::Translate,
            _ => Self::Smart,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Smart => "smart",
            Self::Verbatim => "verbatim",
            Self::Translate => "translate",
        }
    }

    pub fn pill_tone(self) -> &'static str {
        match self {
            Self::Smart => "amber",
            Self::Verbatim => "default",
            Self::Translate => "cyan",
        }
    }

    pub fn badge_with_style(self, target_lang: &str, style: DictateStyle) -> String {
        match self {
            Self::Smart => match style {
                DictateStyle::Natural => "● Smart".to_string(),
                other => format!("● Smart · {}", other.label()),
            },
            Self::Verbatim => "● Verbatim".to_string(),
            Self::Translate => {
                let (code, _) = resolve_target_language(target_lang);
                format!("● Translate → {}", code.to_ascii_uppercase())
            }
        }
    }

    pub fn badge(self, target_lang: &str) -> String {
        self.badge_with_style(target_lang, DictateStyle::Natural)
    }
}

/// Normalizes target language aliases into `(short_code, English_name)`.
pub fn resolve_target_language(raw: &str) -> (&'static str, &'static str) {
    match raw.trim().to_lowercase().as_str() {
        "ja" | "jp" | "japanese" | "ญี่ปุ่น" => ("jp", "Japanese"),
        "ko" | "kr" | "korean" | "เกาหลี" => ("ko", "Korean"),
        "zh" | "cn" | "chinese" | "จีน" => ("cn", "Chinese"),
        "th" | "thai" | "ไทย" => ("th", "Thai"),
        _ => ("en", "English"),
    }
}

const CORRECTION_MARKERS: [&str; 7] = [
    "เอ้ย ไม่ใช่",
    "อ้าว ไม่ใช่",
    "ไม่ใช่สิ",
    "ไม่ๆ",
    "no wait",
    "actually no",
    "i mean",
];

const THAI_FILLERS: [&str; 6] = ["เอ่อ", "อ่า", "อืม", "แบบว่า", "คือแบบ", "นะเอ่อ"];
const EN_FILLERS: [&str; 4] = ["um", "uh", "er", "ah"];

fn trim_edge_punct(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || matches!(c, ',' | ':' | '-' | '.' | '!' | '?'))
}

fn strip_fillers(text: &str) -> String {
    let mut kept: Vec<&str> = Vec::new();
    for raw_tok in text.split_whitespace() {
        let clean = trim_edge_punct(raw_tok);
        let lower = clean.to_lowercase();
        let is_thai_filler = THAI_FILLERS.iter().any(|f| {
            clean == *f
                || (clean.starts_with(f)
                    && clean
                        .chars()
                        .skip(f.chars().count())
                        .all(|c| c == 'อ' || c == 'า' || c == 'ม' || c == 'ๆ'))
        });
        let is_en_filler = EN_FILLERS.iter().any(|f| {
            lower == *f
                || (lower.starts_with(f)
                    && lower.len() <= f.len() + 3
                    && lower
                        .chars()
                        .skip(f.len())
                        .all(|c| c == f.chars().last().unwrap_or(' ')))
        });
        if !is_thai_filler && !is_en_filler {
            kept.push(raw_tok);
        }
    }
    kept.join(" ")
}

/// Deterministic <1ms cleanup for `smart` mode:
/// - Applies self-correction markers (drops mistaken prefix, keeps corrected tail).
/// - Extracts a single-word `(spoken, canonical)` auto-learn pair when the user corrected one term.
/// - Strips Thai & English hesitation fillers.
pub fn clean_smart_text(text: &str) -> (String, Option<(String, String)>) {
    let original = text.trim();
    if original.is_empty() {
        return (String::new(), None);
    }
    let lower = original.to_lowercase();
    let mut best_match: Option<(usize, usize)> = None;
    for marker in CORRECTION_MARKERS {
        if let Some(idx) = lower.rfind(marker) {
            match best_match {
                None => best_match = Some((idx, marker.len())),
                Some((prev_idx, _)) if idx > prev_idx => best_match = Some((idx, marker.len())),
                _ => {}
            }
        }
    }

    let mut learned: Option<(String, String)> = None;
    let working = if let Some((idx, mlen)) = best_match {
        // Safely slice using byte indices only when UTF-8 char boundaries align (ASCII/Thai lowercase).
        if original.is_char_boundary(idx) && original.is_char_boundary(idx + mlen) {
            let prefix = trim_edge_punct(&original[..idx]);
            let tail = trim_edge_punct(&original[idx + mlen..]);
            if !tail.is_empty() {
                let p_tokens: Vec<&str> = prefix.split_whitespace().collect();
                let t_tokens: Vec<&str> = tail.split_whitespace().collect();
                if let (Some(&wrong_raw), Some(&right_raw)) = (p_tokens.last(), t_tokens.first()) {
                    if t_tokens.len() == 1 {
                        let wrong = trim_edge_punct(wrong_raw);
                        let right = trim_edge_punct(right_raw);
                        if wrong.chars().count() >= 2
                            && right.chars().count() >= 2
                            && !wrong.eq_ignore_ascii_case(right)
                        {
                            learned = Some((wrong.to_string(), right.to_string()));
                        }
                    }
                }
                tail.to_string()
            } else {
                original.to_string()
            }
        } else {
            original.to_string()
        }
    } else {
        original.to_string()
    };

    let cleaned = strip_fillers(&working);
    (cleaned.trim().to_string(), learned)
}

/// Configuration for one Live Streaming Dictate session.
#[derive(Debug, Clone)]
pub struct DictateConfig {
    pub model: Option<String>,
    pub mode: DictateMode,
    pub style: DictateStyle,
    pub target_lang: String,
    pub auto_type: bool,
}

impl Default for DictateConfig {
    fn default() -> Self {
        Self {
            model: None,
            mode: DictateMode::Smart,
            style: DictateStyle::Natural,
            target_lang: "en".to_string(),
            auto_type: true,
        }
    }
}

/// Events emitted to the Orb HUD during a Live Dictate session.
#[derive(Debug, Clone)]
pub enum DictateEvent {
    Connecting { model: String, mode: DictateMode, style: DictateStyle, target_lang: String },
    Ready { model: String, mode: DictateMode, style: DictateStyle, target_lang: String },
    Interim { text: String, mode: DictateMode, style: DictateStyle, target_lang: String },
    Confirmed { raw: String, text: String, typed: bool, mode: DictateMode, style: DictateStyle, target_lang: String },
    Learned { spoken: String, canonical: String },
    Error { message: String },
    Stopped { full_text: String, model: String, mode: DictateMode },
}

impl DictateEvent {
    pub fn to_orb_json(&self) -> Value {
        match self {
            Self::Connecting { model, mode, style, target_lang } => json!({
                "kind": "dictate_status",
                "active": true,
                "status": "working",
                "mode": mode.as_str(),
                "style": style.as_str(),
                "tone": mode.pill_tone(),
                "model": model,
                "detail": format!("{} · กำลังเชื่อมต่อ…", mode.badge_with_style(target_lang, *style)),
            }),
            Self::Ready { model, mode, style, target_lang } => json!({
                "kind": "dictate_status",
                "active": true,
                "status": "listening",
                "mode": mode.as_str(),
                "style": style.as_str(),
                "tone": mode.pill_tone(),
                "model": model,
                "detail": format!("{} · กำลังฟัง (Alt+Shift+D หยุด)", mode.badge_with_style(target_lang, *style)),
            }),
            Self::Interim { text, mode, style, target_lang } => json!({
                "kind": "dictate_interim",
                "active": true,
                "mode": mode.as_str(),
                "style": style.as_str(),
                "tone": mode.pill_tone(),
                "text": text,
                "detail": format!("{} · {text}", mode.badge_with_style(target_lang, *style)),
            }),
            Self::Confirmed { raw, text, typed, mode, style, target_lang } => {
                let badge = mode.badge_with_style(target_lang, *style);
                let detail = if *typed {
                    format!("{badge} · {text}")
                } else {
                    format!("{badge} · คัดลอกลงคลิปบอร์ดแล้ว: {text}")
                };
                json!({
                    "kind": "dictate_confirmed",
                    "active": true,
                    "mode": mode.as_str(),
                    "style": style.as_str(),
                    "tone": mode.pill_tone(),
                    "raw": raw,
                    "text": text,
                    "typed": typed,
                    "detail": detail,
                })
            }
            Self::Learned { spoken, canonical } => json!({
                "kind": "dictate_learned",
                "active": true,
                "tone": "amber",
                "spoken": spoken,
                "canonical": canonical,
                "detail": format!("จำคำใหม่แล้ว: {spoken} → {canonical}"),
            }),
            Self::Error { message } => json!({
                "kind": "dictate_error",
                "active": false,
                "status": "error",
                "tone": "error",
                "detail": format!("Dictate ผิดพลาด: {message}"),
            }),
            Self::Stopped { full_text, model, mode } => json!({
                "kind": "dictate_stopped",
                "active": false,
                "status": "idle",
                "mode": mode.as_str(),
                "model": model,
                "text": full_text,
                "detail": "หยุด Dictate แล้ว",
            }),
        }
    }
}

/// Formats top-30 user vocabulary pairs from `dictionary.json` as a compact prompt bias string.
fn format_vocab_bias_hint() -> String {
    let pairs = load_dictionary_pairs();
    if pairs.is_empty() {
        return String::new();
    }
    let sample: Vec<String> = pairs
        .into_iter()
        .take(30)
        .map(|(spoken, canon)| format!("{spoken}->{canon}"))
        .collect();
    format!(" Preferred vocabulary spellings: {}.", sample.join(", "))
}

/// Builds the `BidiGenerateContent` setup frame tailored to `mode`, `target_lang`, and `style`.
pub fn build_dictate_setup_for_config(
    model: &str,
    mode: DictateMode,
    target_lang: &str,
    style: DictateStyle,
) -> Value {
    let trimmed = model.trim().trim_start_matches("models/");
    let mid = if trimmed.is_empty() {
        DEFAULT_DICTATE_MODELS[0]
    } else {
        trimmed
    };
    let mut setup = json!({
        "model": format!("models/{mid}"),
        "generationConfig": {
            "responseModalities": ["TEXT"]
        },
        "inputAudioTranscription": {},
        "contextWindowCompression": {
            "triggerTokens": 25000,
            "slidingWindow": { "targetTokens": 8000 }
        }
    });
    let instruction = match mode {
        DictateMode::Translate => {
            let (_, lang_name) = resolve_target_language(target_lang);
            let vocab = format_vocab_bias_hint();
            Some(format!(
                "You are a live speech-to-text translator. Listen to the user's speech and output ONLY the natural, clean translation in {lang_name}. Never reply conversationally, never explain, never add quotes or markdown.{vocab}"
            ))
        }
        DictateMode::Smart if style != DictateStyle::Natural => {
            let vocab = format_vocab_bias_hint();
            let base = match style {
                DictateStyle::Formal => "You are a live speech-to-text formatter. Listen to the user's speech and output ONLY a polished, polite, professional version in the same language. Remove spoken fillers and self-corrections. Never reply conversationally, never explain, never add quotes or markdown.",
                DictateStyle::Code => "You are a live speech-to-text formatter for software developers. Listen to the user's speech and output ONLY the exact technical text, preserving identifiers (camelCase, snake_case, kebab-case), CLI flags, file paths, and symbols verbatim without translating technical terms. Remove spoken fillers. Never reply conversationally, never explain, never wrap in markdown code fences.",
                DictateStyle::Concise => "You are a live speech-to-text editor. Listen to the user's speech and output ONLY a short, crisp, ready-to-send version capturing the core point in the same language. Remove fillers, repetition, and fluff. Never reply conversationally, never explain, never add quotes.",
                DictateStyle::Natural => unreachable!(),
            };
            Some(format!("{base}{vocab}"))
        }
        _ => None,
    };
    if let Some(text) = instruction {
        setup["systemInstruction"] = json!({ "parts": [{ "text": text }] });
    }
    json!({ "setup": setup })
}

/// Backwards-compatible setup builder defaulting `style` to `DictateStyle::Natural`.
pub fn build_dictate_setup_for_mode(model: &str, mode: DictateMode, target_lang: &str) -> Value {
    build_dictate_setup_for_config(model, mode, target_lang, DictateStyle::Natural)
}

/// Backwards-compatible default setup builder.
pub fn build_dictate_setup(model: &str) -> Value {
    build_dictate_setup_for_mode(model, DictateMode::Smart, "en")
}

/// Parses `(interim, confirmed, model_text, turn_done)` from one `BidiGenerateContent` JSON message.
pub fn parse_dictate_server_message_ext(raw: &str) -> (String, String, String, bool) {
    let Ok(msg) = serde_json::from_str::<Value>(raw) else {
        return (String::new(), String::new(), String::new(), false);
    };
    let Some(sc) = msg.get("serverContent").and_then(|v| v.as_object()) else {
        return (String::new(), String::new(), String::new(), false);
    };
    let interim = sc
        .get("interimInputTranscription")
        .and_then(|v| v.get("text"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let confirmed = sc
        .get("inputTranscription")
        .and_then(|v| v.get("text"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let mut model_text = String::new();
    if let Some(parts) = sc
        .get("modelTurn")
        .and_then(|v| v.get("parts"))
        .and_then(|v| v.as_array())
    {
        for p in parts {
            if let Some(t) = p.get("text").and_then(|v| v.as_str()) {
                model_text.push_str(t);
            }
        }
    }
    let done = sc.get("generationComplete").and_then(|v| v.as_bool()).unwrap_or(false)
        || sc.get("turnComplete").and_then(|v| v.as_bool()).unwrap_or(false);
    (interim, confirmed, model_text, done)
}

/// Backwards-compatible parser returning `(interim, confirmed, turn_done)`.
pub fn parse_dictate_server_message(raw: &str) -> (String, String, bool) {
    let (interim, confirmed, _model_text, done) = parse_dictate_server_message_ext(raw);
    (interim, confirmed, done)
}

/// Types UTF-16 text directly into the currently focused Windows cursor via `SendInput`.
#[cfg(windows)]
pub fn type_unicode_text(text: &str) -> Result<(), String> {
    if text.is_empty() {
        return Ok(());
    }
    crate::tools::act::input::type_text_native_direct(text)
}

#[cfg(not(windows))]
pub fn type_unicode_text(_text: &str) -> Result<(), String> {
    Ok(())
}

/// Delivers dictated text via `SendInput`, falling back to clipboard copy if UIPI blocks typing.
fn deliver_dictated_text(text: &str, auto_type: bool) -> bool {
    if !auto_type {
        return false;
    }
    match type_unicode_text(&format!("{text} ")) {
        Ok(()) => true,
        Err(_) => {
            let _ = crate::tools::act::clipboard_set_raw(text);
            false
        }
    }
}

struct RunningDictate {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    model: String,
    mode: DictateMode,
    style: DictateStyle,
    target_lang: String,
    auto_type: bool,
    last_text: Arc<Mutex<String>>,
}

/// Process-wide singleton manager for Live Streaming Dictate.
pub struct DictateLiveManager {
    inner: Mutex<Option<RunningDictate>>,
}

impl Default for DictateLiveManager {
    fn default() -> Self {
        Self {
            inner: Mutex::new(None),
        }
    }
}

impl DictateLiveManager {
    pub fn status(&self) -> Value {
        let guard = self.inner.lock().ok();
        if let Some(Some(running)) = guard.as_deref() {
            let active = !running.stop.load(Ordering::Relaxed);
            let text = running
                .last_text
                .lock()
                .map(|s| s.clone())
                .unwrap_or_default();
            return json!({
                "active": active,
                "model": running.model,
                "mode": running.mode.as_str(),
                "style": running.style.as_str(),
                "target_lang": running.target_lang,
                "auto_type": running.auto_type,
                "text": text,
            });
        }
        json!({
            "active": false,
            "model": DEFAULT_DICTATE_MODELS[0],
            "mode": "smart",
            "style": "natural",
            "target_lang": "en",
            "auto_type": true,
            "text": ""
        })
    }

    pub fn start_with_config(
        &self,
        api_keys: Vec<String>,
        cfg: DictateConfig,
        event_tx: Option<mpsc::Sender<DictateEvent>>,
    ) -> Result<Value, String> {
        let keys: Vec<String> = api_keys
            .into_iter()
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty())
            .collect();
        if keys.is_empty() {
            return Err("No Gemini API key configured for Live Dictate.".to_string());
        }

        let _ = self.stop();

        let mode = cfg.mode;
        let style = cfg.style;
        let (lang_code, _) = resolve_target_language(&cfg.target_lang);
        let target_lang = lang_code.to_string();
        let auto_type = cfg.auto_type;
        let uses_model_output = mode == DictateMode::Translate
            || (mode == DictateMode::Smart && style != DictateStyle::Natural);

        let mut models: Vec<String> = Vec::new();
        if let Some(m) = cfg.model.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
            models.push(m);
        }
        let defaults = if uses_model_output {
            TRANSLATE_DICTATE_MODELS
        } else {
            DEFAULT_DICTATE_MODELS
        };
        for m in defaults {
            if !models.iter().any(|x| x == m) {
                models.push(m.to_string());
            }
        }
        let primary_model = models[0].clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_c = Arc::clone(&stop);
        let last_text = Arc::new(Mutex::new(String::new()));
        let last_text_c = Arc::clone(&last_text);
        let target_lang_t = target_lang.clone();

        let emit = move |ev: DictateEvent| {
            if let Some(tx) = &event_tx {
                let _ = tx.send(ev);
            }
        };

        let handle = thread::Builder::new()
            .name("hark-dictate-live".to_string())
            .spawn(move || {
                let mut raw_parts: Vec<String> = Vec::new();
                let mut final_parts: Vec<String> = Vec::new();
                let mut translate_buf = String::new();
                let mut used_model = models[0].clone();
                let mut last_err = String::new();

                let (mic_tx, mic_rx) = mpsc::channel::<Vec<u8>>();
                let mic = match AudioInputStream::start(GEMINI_INPUT_RATE, 80, mic_tx) {
                    Ok(m) => m,
                    Err(e) => {
                        emit(DictateEvent::Error {
                            message: format!("เปิดไมโครโฟนไม่สำเร็จ: {e}"),
                        });
                        stop_c.store(true, Ordering::Relaxed);
                        return;
                    }
                };

                let mut process_payload = |txt: &str| {
                    let (interim, confirmed, model_text, turn_done) =
                        parse_dictate_server_message_ext(txt);

                    if uses_model_output {
                        if !model_text.is_empty() {
                            translate_buf.push_str(&model_text);
                            emit(DictateEvent::Interim {
                                text: translate_buf.trim().to_string(),
                                mode,
                                style,
                                target_lang: target_lang_t.clone(),
                            });
                        } else if !interim.trim().is_empty() {
                            emit(DictateEvent::Interim {
                                text: interim.trim().to_string(),
                                mode,
                                style,
                                target_lang: target_lang_t.clone(),
                            });
                        }
                        if !confirmed.trim().is_empty() {
                            raw_parts.push(confirmed.trim().to_string());
                        }
                        if turn_done && !translate_buf.trim().is_empty() {
                            let final_seg = apply_dictionary_replacements(translate_buf.trim());
                            translate_buf.clear();
                            let typed = deliver_dictated_text(&final_seg, auto_type);
                            final_parts.push(final_seg.clone());
                            if let Ok(mut lt) = last_text_c.lock() {
                                *lt = final_parts.join(" ");
                            }
                            emit(DictateEvent::Confirmed {
                                raw: raw_parts.last().cloned().unwrap_or_default(),
                                text: final_seg,
                                typed,
                                mode,
                                style,
                                target_lang: target_lang_t.clone(),
                            });
                        }
                        return;
                    }

                    // Smart (Natural) & Verbatim modes: use confirmed `inputTranscription` directly.
                    if !confirmed.trim().is_empty() {
                        let raw_seg = confirmed.trim().to_string();
                        let (processed, learned) = if mode == DictateMode::Smart {
                            clean_smart_text(&raw_seg)
                        } else {
                            (raw_seg.clone(), None)
                        };
                        if let Some((spoken, canonical)) = learned {
                            if learn_dictionary_pair(&spoken, &canonical) {
                                emit(DictateEvent::Learned { spoken, canonical });
                            }
                        }
                        let final_seg = apply_dictionary_replacements(&processed);
                        if !final_seg.trim().is_empty() {
                            let typed = deliver_dictated_text(&final_seg, auto_type);
                            raw_parts.push(raw_seg.clone());
                            final_parts.push(final_seg.clone());
                            if let Ok(mut lt) = last_text_c.lock() {
                                *lt = final_parts.join(" ");
                            }
                            emit(DictateEvent::Confirmed {
                                raw: raw_seg,
                                text: final_seg,
                                typed,
                                mode,
                                style,
                                target_lang: target_lang_t.clone(),
                            });
                        }
                    } else if !interim.trim().is_empty() {
                        emit(DictateEvent::Interim {
                            text: interim.trim().to_string(),
                            mode,
                            style,
                            target_lang: target_lang_t.clone(),
                        });
                    }
                };

                'model_loop: for model in &models {
                    if stop_c.load(Ordering::Relaxed) {
                        break;
                    }
                    used_model = model.clone();
                    for key in &keys {
                        if stop_c.load(Ordering::Relaxed) {
                            break 'model_loop;
                        }
                        emit(DictateEvent::Connecting {
                            model: model.clone(),
                            mode,
                            style,
                            target_lang: target_lang_t.clone(),
                        });
                        let path = format!("{LIVE_WS_PATH}?key={key}");
                        let mut ws = match connect_tls(
                            LIVE_WS_HOST,
                            LIVE_WS_PORT,
                            &path,
                            &[],
                            Duration::from_secs(6),
                        ) {
                            Ok(w) => w,
                            Err(e) => {
                                last_err = e;
                                continue;
                            }
                        };
                        let setup = build_dictate_setup_for_config(model, mode, &target_lang_t, style);
                        if let Err(e) = ws.send_text(&setup.to_string()) {
                            last_err = e;
                            continue;
                        }

                        let mut ready = false;
                        for _ in 0..40 {
                            if stop_c.load(Ordering::Relaxed) {
                                break 'model_loop;
                            }
                            match ws.recv_message() {
                                Ok(Some(WsMessage::Text(_))) | Ok(Some(WsMessage::Binary(_))) => {
                                    ready = true;
                                    break;
                                }
                                Ok(Some(WsMessage::WouldBlock)) | Ok(None) => continue,
                                Ok(Some(WsMessage::Close)) => {
                                    last_err = "ws closed before setupComplete".to_string();
                                    break;
                                }
                                Err(e) => {
                                    last_err = e;
                                    break;
                                }
                            }
                        }
                        if !ready {
                            continue;
                        }
                        emit(DictateEvent::Ready {
                            model: model.clone(),
                            mode,
                            style,
                            target_lang: target_lang_t.clone(),
                        });

                        while !stop_c.load(Ordering::Relaxed) {
                            while let Ok(pcm) = mic_rx.try_recv() {
                                if !pcm.is_empty() {
                                    let msg = build_audio_chunk_message(&pcm, GEMINI_INPUT_RATE);
                                    if ws.send_text(&msg.to_string()).is_err() {
                                        break;
                                    }
                                }
                            }
                            match ws.recv_message() {
                                Ok(Some(WsMessage::Text(txt))) => process_payload(&txt),
                                Ok(Some(WsMessage::Binary(bytes))) => {
                                    if let Ok(txt) = String::from_utf8(bytes) {
                                        process_payload(&txt);
                                    }
                                }
                                Ok(Some(WsMessage::WouldBlock)) | Ok(None) => {}
                                Ok(Some(WsMessage::Close)) => break,
                                Err(e) => {
                                    last_err = e;
                                    break;
                                }
                            }
                        }

                        let _ = ws.send_text(
                            &json!({"realtimeInput": {"audioStreamEnd": true}}).to_string(),
                        );
                        break 'model_loop;
                    }
                }

                drop(mic);
                stop_c.store(true, Ordering::Relaxed);
                let full_raw = raw_parts.join(" ");
                let full_final = final_parts.join(" ");
                if !full_final.trim().is_empty() {
                    append_history_entry_with_mode(
                        &full_raw,
                        &full_final,
                        &used_model,
                        mode.as_str(),
                        &target_lang_t,
                    );
                } else if !last_err.is_empty() {
                    emit(DictateEvent::Error { message: last_err });
                }
                emit(DictateEvent::Stopped {
                    full_text: full_final,
                    model: used_model,
                    mode,
                });
            })
            .map_err(|e| format!("spawn dictate thread: {e}"))?;

        if let Ok(mut guard) = self.inner.lock() {
            *guard = Some(RunningDictate {
                stop,
                handle: Some(handle),
                model: primary_model.clone(),
                mode,
                style,
                target_lang: target_lang.clone(),
                auto_type,
                last_text,
            });
        }
        Ok(json!({
            "active": true,
            "model": primary_model,
            "mode": mode.as_str(),
            "style": style.as_str(),
            "target_lang": target_lang,
            "auto_type": auto_type
        }))
    }

    /// Backwards-compatible start helper (defaults to `Smart` mode).
    pub fn start(
        &self,
        api_keys: Vec<String>,
        requested_model: Option<String>,
        auto_type: bool,
        event_tx: Option<mpsc::Sender<DictateEvent>>,
    ) -> Result<Value, String> {
        self.start_with_config(
            api_keys,
            DictateConfig {
                model: requested_model,
                mode: DictateMode::Smart,
                style: DictateStyle::Natural,
                target_lang: "en".to_string(),
                auto_type,
            },
            event_tx,
        )
    }

    pub fn stop(&self) -> Value {
        let mut taken = None;
        if let Ok(mut guard) = self.inner.lock() {
            taken = guard.take();
        }
        if let Some(mut running) = taken {
            running.stop.store(true, Ordering::Relaxed);
            if let Some(h) = running.handle.take() {
                let _ = h.join();
            }
            let text = running
                .last_text
                .lock()
                .map(|s| s.clone())
                .unwrap_or_default();
            return json!({
                "active": false,
                "model": running.model,
                "mode": running.mode.as_str(),
                "text": text
            });
        }
        json!({ "active": false, "text": "" })
    }
}

pub fn global_dictate_manager() -> &'static DictateLiveManager {
    static MANAGER: OnceLock<DictateLiveManager> = OnceLock::new();
    MANAGER.get_or_init(DictateLiveManager::default)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_dictate_setup_strips_models_prefix_and_requests_text() {
        let s = build_dictate_setup("models/gemini-transcribe-live-1");
        assert_eq!(s["setup"]["model"], "models/gemini-transcribe-live-1");
        assert_eq!(s["setup"]["generationConfig"]["responseModalities"][0], "TEXT");
        assert!(s["setup"].get("systemInstruction").is_none());
    }

    #[test]
    fn build_dictate_setup_for_translate_adds_single_hop_instruction() {
        let s = build_dictate_setup_for_mode("gemini-3.5-transcribe-live", DictateMode::Translate, "jp");
        let text = s["setup"]["systemInstruction"]["parts"][0]["text"]
            .as_str()
            .expect("translate instruction");
        assert!(text.contains("Japanese"));
    }

    #[test]
    fn parse_dictate_server_message_extracts_interim_confirmed_and_model_text() {
        let raw = r#"{"serverContent":{"interimInputTranscription":{"text":"ฮาร์"},"inputTranscription":{"text":"ฮาร์ค"},"modelTurn":{"parts":[{"text":"Hello world"}]},"turnComplete":true}}"#;
        let (interim, confirmed, model_text, done) = parse_dictate_server_message_ext(raw);
        assert_eq!(interim, "ฮาร์");
        assert_eq!(confirmed, "ฮาร์ค");
        assert_eq!(model_text, "Hello world");
        assert!(done);
    }

    #[test]
    fn clean_smart_text_strips_thai_and_english_fillers() {
        let (cleaned, learned) = clean_smart_text("เอ่อ แบบว่า um ช่วยเช็ก uh โค้ดนี้หน่อย");
        assert_eq!(cleaned, "ช่วยเช็ก โค้ดนี้หน่อย");
        assert!(learned.is_none());
    }

    #[test]
    fn clean_smart_text_handles_self_correction_and_learns_single_word() {
        let (cleaned, learned) = clean_smart_text("เปิด ฮาร์ก เอ้ย ไม่ใช่ HarkOS");
        assert_eq!(cleaned, "HarkOS");
        assert_eq!(learned, Some(("ฮาร์ก".to_string(), "HarkOS".to_string())));

        let (cleaned_en, learned_en) = clean_smart_text("deploy to staging no wait production");
        assert_eq!(cleaned_en, "production");
        assert_eq!(
            learned_en,
            Some(("staging".to_string(), "production".to_string()))
        );
    }

    #[test]
    fn mode_and_language_normalization() {
        assert_eq!(DictateMode::from_str_loose("verbatim"), DictateMode::Verbatim);
        assert_eq!(DictateMode::from_str_loose("translate_en"), DictateMode::Translate);
        assert_eq!(DictateMode::from_str_loose("anything"), DictateMode::Smart);
        assert_eq!(resolve_target_language("ญี่ปุ่น"), ("jp", "Japanese"));
        assert_eq!(resolve_target_language("ko"), ("ko", "Korean"));
        assert_eq!(resolve_target_language("cn"), ("cn", "Chinese"));
        assert_eq!(resolve_target_language("en"), ("en", "English"));
    }

    #[test]
    fn smart_style_normalization_badges_and_setup_instructions() {
        assert_eq!(DictateStyle::from_str_loose("formal"), DictateStyle::Formal);
        assert_eq!(DictateStyle::from_str_loose("code"), DictateStyle::Code);
        assert_eq!(DictateStyle::from_str_loose("concise"), DictateStyle::Concise);
        assert_eq!(DictateStyle::from_str_loose("other"), DictateStyle::Natural);

        assert_eq!(DictateMode::Smart.badge_with_style("en", DictateStyle::Natural), "● Smart");
        assert_eq!(DictateMode::Smart.badge_with_style("en", DictateStyle::Code), "● Smart · Code");
        assert_eq!(DictateMode::Smart.badge_with_style("en", DictateStyle::Formal), "● Smart · Formal");

        let natural = build_dictate_setup_for_config("gemini-transcribe-live-1", DictateMode::Smart, "en", DictateStyle::Natural);
        assert!(natural["setup"].get("systemInstruction").is_none());

        let code = build_dictate_setup_for_config("gemini-3.5-transcribe-live", DictateMode::Smart, "en", DictateStyle::Code);
        let code_txt = code["setup"]["systemInstruction"]["parts"][0]["text"].as_str().unwrap();
        assert!(code_txt.contains("camelCase"));

        let formal = build_dictate_setup_for_config("gemini-3.5-transcribe-live", DictateMode::Smart, "en", DictateStyle::Formal);
        assert!(formal["setup"]["systemInstruction"]["parts"][0]["text"].as_str().unwrap().contains("professional"));

        let concise = build_dictate_setup_for_config("gemini-3.5-transcribe-live", DictateMode::Smart, "en", DictateStyle::Concise);
        assert!(concise["setup"]["systemInstruction"]["parts"][0]["text"].as_str().unwrap().contains("core point"));
    }
}
