//! WASM exports for the browser engine: thin wrappers over the native guards
//! (`secrets`, `speech`, `text`) so the JS glue keeps the original names and shapes.

use wasm_bindgen::prelude::*;

/// Appends `value` as a JSON string literal (compact, `serde_json`-compatible escapes).
fn push_json_string(out: &mut String, value: &str) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Returns true when `text` asks to reveal a credential (`harkSecretRequest`).
#[wasm_bindgen]
pub fn hark_secret_request(text: &str) -> bool {
    // Guard untrusted text at the seam: the native guard is the only truth.
    crate::secrets::is_secret_request(text)
}

/// Classifies a whole utterance: 1 approve, -1 deny, 0 neither (`GL_APPROVE`/`GL_DENY`).
#[wasm_bindgen]
pub fn hark_classify_approval(text: &str) -> i32 {
    // A bare yes/no stays 0: only a complete decision utterance counts.
    match crate::secrets::classify_approval(text) {
        crate::secrets::Approval::Approve => 1,
        crate::secrets::Approval::Deny => -1,
        crate::secrets::Approval::Neither => 0,
    }
}

/// Returns the refusal payload as JSON (`GL_SECRET_REFUSAL`).
#[wasm_bindgen]
pub fn hark_secret_refusal_json() -> String {
    // Manual compact JSON (key order matches the old serde_json output) so the
    // wasm build needs no serde_json dependency.
    let refusal = crate::secrets::secret_refusal();
    let mut out = String::from("{\"layer\":");
    push_json_string(&mut out, refusal.layer);
    out.push_str(",\"note\":");
    push_json_string(&mut out, refusal.note);
    out.push_str(",\"reason\":");
    push_json_string(&mut out, refusal.reason);
    out.push_str(",\"refused\":");
    out.push_str(if refusal.refused { "true" } else { "false" });
    out.push('}');
    out
}

/// Returns what the user sees of a notice (`harkNoticeShown`).
#[wasm_bindgen]
pub fn hark_notice_shown(text: &str) -> String {
    crate::speech::notice_shown(text)
}

/// Returns true when `text` is a spoken promise to act (`harkPromisedAction`).
#[wasm_bindgen]
pub fn hark_promised_action(text: &str) -> bool {
    crate::speech::promised_action(text)
}

/// Model tried after a pre-reply quota close (`GL_FALLBACK_MODEL`).
#[wasm_bindgen]
pub fn hark_fallback_model() -> String {
    crate::speech::FALLBACK_MODEL.to_string()
}

/// Classifies a Gemini close event as JSON (`harkCloseInfo`). `code` is -1 when absent.
#[wasm_bindgen]
pub fn hark_close_info_json(code: i32, reason: &str) -> String {
    let event = crate::speech::CloseEvent {
        code: if code < 0 { None } else { Some(i64::from(code)) },
        reason: Some(reason),
    };
    let info = crate::speech::close_info(&event);
    // Manual compact JSON — see `hark_secret_refusal_json` for why.
    let mut out = String::from("{\"final\":");
    out.push_str(if info.final_flag { "true" } else { "false" });
    out.push_str(",\"message\":");
    push_json_string(&mut out, &info.message);
    out.push_str(",\"quota\":");
    out.push_str(if info.quota { "true" } else { "false" });
    out.push('}');
    out
}

/// Returns the text cut to `limit` UTF-16 units, else cut + ` …` (`harkClip`), as
/// raw UTF-16 units so a lone surrogate at the cut survives the seam. Null input
/// stays null on the seam; the JS glue rebuilds the string from the units.
#[wasm_bindgen]
pub fn hark_clip(text: Option<String>, limit: i32) -> Vec<u16> {
    crate::text::clip_units(text.as_deref(), i64::from(limit))
}

/// Collapses every whitespace run to one space and trims (`harkSquash`). Null input stays null on the seam.
#[wasm_bindgen]
pub fn hark_squash(text: Option<String>) -> String {
    crate::text::squash(text.as_deref())
}

/// Strips markdown so a tool reply reads as plain facts (`harkPlain`).
#[wasm_bindgen]
pub fn hark_plain(text: &str) -> String {
    crate::text::plain(text)
}

/// Maps a write failure to a user message (`harkWriteError`).
/// `kind`: 0 = message only, 1 = detail only, 2 = both, 3 = `String(error)` text, 4 = null, 5 = undefined.
/// The JS glue resolves `error.message || error.detail` truthiness first and
/// passes the already-resolved string in `text` (kind 3); empty fields fall
/// through to `String(error)` there, never here.
#[wasm_bindgen]
pub fn hark_write_error(kind: i32, message: &str, detail: &str, text: &str) -> String {
    use crate::text::WriteErrorInput;
    let input = match kind {
        0 => WriteErrorInput::Message(message),
        1 => WriteErrorInput::Detail(detail),
        2 => WriteErrorInput::Both { message, detail },
        4 => WriteErrorInput::Null,
        5 => WriteErrorInput::Undefined,
        _ => WriteErrorInput::Text(text),
    };
    crate::text::write_error(&input)
}

/// One-word status for a call snapshot (`harkPhaseLabel`). Flags arrive already
/// JS-truthiness-resolved; `agent_name` is null when the JS value was falsy.
#[wasm_bindgen]
pub fn hark_phase_label_json(
    phase: &str,
    muted: bool,
    paused: bool,
    model_speaking: bool,
    edit_approval: bool,
    user_speaking: bool,
    agent_name: Option<String>,
    has_call: bool,
) -> String {
    let call = has_call.then(|| crate::text::CallSnapshot {
        phase,
        muted,
        paused,
        model_speaking,
        edit_approval,
        user_speaking,
        agent_name: agent_name.as_deref(),
    });
    crate::text::phase_label(call.as_ref())
}
