//! Native Real-Time Streaming Dictate via Gemini Live API (`gemini-transcribe-live-1`).
//!
//! Ported from Python `hark/agent/dictate_live.py`:
//! - Captures 16 kHz mono PCM16 via `AudioInputStream` (`winmm.dll`).
//! - Streams `realtimeInput.audio` frames over `BidiGenerateContent` WebSocket.
//! - Applies `dictionary.json` (`phonetic_map` + `aliases`) replacements to confirmed text.
//! - Injects confirmed text straight into the active Windows cursor via zero-spawn `SendInput`
//!   (`KEYEVENTF_UNICODE`) so Thai, English, and symbols type live as you speak.
//! - Appends the completed session transcript to `dictate_history.jsonl`.

use crate::audio_io::{AudioInputStream, GEMINI_INPUT_RATE};
use crate::live::protocol::build_audio_chunk_message;
use crate::live::ws::{connect_tls, WsMessage};
use crate::tools::dictate::{append_history_entry, apply_dictionary_replacements};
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

/// Events emitted to the Orb HUD during a Live Dictate session.
#[derive(Debug, Clone)]
pub enum DictateEvent {
    Connecting { model: String },
    Ready { model: String },
    Interim { text: String },
    Confirmed { raw: String, text: String, typed: bool },
    Error { message: String },
    Stopped { full_text: String, model: String },
}

impl DictateEvent {
    pub fn to_orb_json(&self) -> Value {
        match self {
            Self::Connecting { model } => json!({
                "kind": "dictate_status",
                "active": true,
                "status": "working",
                "model": model,
                "detail": format!("กำลังเปิด Dictate ({model})…"),
            }),
            Self::Ready { model } => json!({
                "kind": "dictate_status",
                "active": true,
                "status": "listening",
                "model": model,
                "detail": "Dictate พร้อมพิมพ์สด… พูดได้เลยครับ",
            }),
            Self::Interim { text } => json!({
                "kind": "dictate_interim",
                "active": true,
                "text": text,
                "detail": text,
            }),
            Self::Confirmed { raw, text, typed } => json!({
                "kind": "dictate_confirmed",
                "active": true,
                "raw": raw,
                "text": text,
                "typed": typed,
                "detail": text,
            }),
            Self::Error { message } => json!({
                "kind": "dictate_error",
                "active": false,
                "status": "error",
                "detail": format!("Dictate ผิดพลาด: {message}"),
            }),
            Self::Stopped { full_text, model } => json!({
                "kind": "dictate_stopped",
                "active": false,
                "status": "idle",
                "model": model,
                "text": full_text,
                "detail": "หยุด Dictate แล้ว",
            }),
        }
    }
}

/// Builds the `BidiGenerateContent` setup frame for streaming STT.
pub fn build_dictate_setup(model: &str) -> Value {
    let trimmed = model.trim().trim_start_matches("models/");
    let mid = if trimmed.is_empty() {
        DEFAULT_DICTATE_MODELS[0]
    } else {
        trimmed
    };
    json!({
        "setup": {
            "model": format!("models/{mid}"),
            "generationConfig": {
                "responseModalities": ["TEXT"]
            },
            "inputAudioTranscription": {}
        }
    })
}

/// Parses `(interim, confirmed, turn_done)` from one `BidiGenerateContent` JSON message.
pub fn parse_dictate_server_message(raw: &str) -> (String, String, bool) {
    let Ok(msg) = serde_json::from_str::<Value>(raw) else {
        return (String::new(), String::new(), false);
    };
    let Some(sc) = msg.get("serverContent").and_then(|v| v.as_object()) else {
        return (String::new(), String::new(), false);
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
    let done = sc.get("generationComplete").and_then(|v| v.as_bool()).unwrap_or(false)
        || sc.get("turnComplete").and_then(|v| v.as_bool()).unwrap_or(false);
    (interim, confirmed, done)
}

/// Types UTF-16 text directly into the currently focused Windows cursor via `SendInput`.
#[cfg(windows)]
pub fn type_unicode_text(text: &str) -> Result<(), String> {
    if text.is_empty() {
        return Ok(());
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct KeybdInput {
        w_vk: u16,
        w_scan: u16,
        dw_flags: u32,
        time: u32,
        dw_extra_info: usize,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    union InputUnion {
        ki: KeybdInput,
        _pad: [u8; 32],
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Input {
        r#type: u32,
        u: InputUnion,
    }
    const INPUT_KEYBOARD: u32 = 1;
    const KEYEVENTF_KEYUP: u32 = 0x0002;
    const KEYEVENTF_UNICODE: u32 = 0x0004;

    #[link(name = "user32")]
    extern "system" {
        fn SendInput(c_inputs: u32, p_inputs: *const Input, cb_size: i32) -> u32;
    }

    let utf16: Vec<u16> = text.encode_utf16().collect();
    let mut inputs: Vec<Input> = Vec::with_capacity(utf16.len() * 2);
    for code in utf16 {
        inputs.push(Input {
            r#type: INPUT_KEYBOARD,
            u: InputUnion {
                ki: KeybdInput {
                    w_vk: 0,
                    w_scan: code,
                    dw_flags: KEYEVENTF_UNICODE,
                    time: 0,
                    dw_extra_info: 0,
                },
            },
        });
        inputs.push(Input {
            r#type: INPUT_KEYBOARD,
            u: InputUnion {
                ki: KeybdInput {
                    w_vk: 0,
                    w_scan: code,
                    dw_flags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                    time: 0,
                    dw_extra_info: 0,
                },
            },
        });
    }
    let sent = unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<Input>() as i32,
        )
    };
    if sent == 0 {
        return Err("SendInput injected 0 events (foreground window may be elevated)".to_string());
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn type_unicode_text(_text: &str) -> Result<(), String> {
    Ok(())
}

struct RunningDictate {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    model: String,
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
                "auto_type": running.auto_type,
                "text": text,
            });
        }
        json!({ "active": false, "model": DEFAULT_DICTATE_MODELS[0], "auto_type": true, "text": "" })
    }

    pub fn start(
        &self,
        api_keys: Vec<String>,
        requested_model: Option<String>,
        auto_type: bool,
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

        // Stop any prior session first.
        let _ = self.stop();

        let mut models: Vec<String> = Vec::new();
        if let Some(m) = requested_model.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
            models.push(m);
        }
        for m in DEFAULT_DICTATE_MODELS {
            if !models.iter().any(|x| x == m) {
                models.push(m.to_string());
            }
        }
        let primary_model = models[0].clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_c = Arc::clone(&stop);
        let last_text = Arc::new(Mutex::new(String::new()));
        let last_text_c = Arc::clone(&last_text);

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
                        let setup = build_dictate_setup(model);
                        if let Err(e) = ws.send_text(&setup.to_string()) {
                            last_err = e;
                            continue;
                        }

                        // Wait briefly for SetupComplete or immediate close/error.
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
                        });

                        // Active streaming loop: forward mic PCM and parse transcripts.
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
                                Ok(Some(WsMessage::Text(txt))) => {
                                    let (interim, confirmed, _done) =
                                        parse_dictate_server_message(&txt);
                                    if !confirmed.trim().is_empty() {
                                        let replaced =
                                            apply_dictionary_replacements(confirmed.trim());
                                        let typed = if auto_type {
                                            type_unicode_text(&format!("{replaced} ")).is_ok()
                                        } else {
                                            false
                                        };
                                        raw_parts.push(confirmed.trim().to_string());
                                        final_parts.push(replaced.clone());
                                        if let Ok(mut lt) = last_text_c.lock() {
                                            *lt = final_parts.join(" ");
                                        }
                                        emit(DictateEvent::Confirmed {
                                            raw: confirmed.trim().to_string(),
                                            text: replaced,
                                            typed,
                                        });
                                    } else if !interim.trim().is_empty() {
                                        emit(DictateEvent::Interim {
                                            text: interim.trim().to_string(),
                                        });
                                    }
                                }
                                Ok(Some(WsMessage::Binary(bytes))) => {
                                    if let Ok(txt) = String::from_utf8(bytes) {
                                        let (interim, confirmed, _done) =
                                            parse_dictate_server_message(&txt);
                                        if !confirmed.trim().is_empty() {
                                            let replaced =
                                                apply_dictionary_replacements(confirmed.trim());
                                            let typed = if auto_type {
                                                type_unicode_text(&format!("{replaced} ")).is_ok()
                                            } else {
                                                false
                                            };
                                            raw_parts.push(confirmed.trim().to_string());
                                            final_parts.push(replaced.clone());
                                            if let Ok(mut lt) = last_text_c.lock() {
                                                *lt = final_parts.join(" ");
                                            }
                                            emit(DictateEvent::Confirmed {
                                                raw: confirmed.trim().to_string(),
                                                text: replaced,
                                                typed,
                                            });
                                        } else if !interim.trim().is_empty() {
                                            emit(DictateEvent::Interim {
                                                text: interim.trim().to_string(),
                                            });
                                        }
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

                        // Tell server audio stream ended cleanly.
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
                    append_history_entry(&full_raw, &full_final, &used_model);
                } else if !last_err.is_empty() {
                    emit(DictateEvent::Error { message: last_err });
                }
                emit(DictateEvent::Stopped {
                    full_text: full_final,
                    model: used_model,
                });
            })
            .map_err(|e| format!("spawn dictate thread: {e}"))?;

        if let Ok(mut guard) = self.inner.lock() {
            *guard = Some(RunningDictate {
                stop,
                handle: Some(handle),
                model: primary_model.clone(),
                auto_type,
                last_text,
            });
        }
        Ok(json!({ "active": true, "model": primary_model, "auto_type": auto_type }))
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
            return json!({ "active": false, "model": running.model, "text": text });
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
    }

    #[test]
    fn parse_dictate_server_message_extracts_interim_and_confirmed() {
        let raw = r#"{"serverContent":{"interimInputTranscription":{"text":"ฮาร์"},"inputTranscription":{"text":"ฮาร์ค"},"turnComplete":true}}"#;
        let (interim, confirmed, done) = parse_dictate_server_message(raw);
        assert_eq!(interim, "ฮาร์");
        assert_eq!(confirmed, "ฮาร์ค");
        assert!(done);
    }
}
