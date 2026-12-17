//! Speech-text guards: notice stripping, promise detection, and Gemini close mapping.
//!
//! Ported from the JS engine (`src/engine/01_utils.js:97-139`) with patterns kept
//! verbatim via `fancy-regex` (the promise pattern uses a negative lookahead).
//! JS semantics preserved exactly: `String(text || '')`, string-argument
//! `replace` (single-ended instruction strip), and `String.trim()`.

use fancy_regex::Regex;
use std::sync::OnceLock;

/// Model tried after a pre-reply quota close (`GL_FALLBACK_MODEL`).
pub const FALLBACK_MODEL: &str = "gemini-2.5-flash-native-audio-latest";

/// One Gemini socket-close event: optional numeric code and free-text reason.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CloseEvent<'a> {
    /// WebSocket close code (`event.code`), if present.
    pub code: Option<i64>,
    /// Close reason text (`event.reason`), before trimming.
    pub reason: Option<&'a str>,
}

/// Classification of a close event: finality, user message, quota flag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloseInfo {
    /// True when the call must end instead of reconnecting.
    pub final_flag: bool,
    /// Message shown to the user (or used as the rejection error).
    pub message: String,
    /// True when the reason names a quota/billing exhaustion.
    pub quota: bool,
}

fn system_tag() -> &'static Regex {
    // JS /^\[System\]\s*/ — anchored, so leading whitespace keeps the tag (then trimmed).
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"^\[System\]\s*"#)
            .expect("system-tag pattern is a verbatim JS port and must compile")
    })
}

fn notice_tail() -> &'static Regex {
    // JS /\s+(?:Tell the user briefly\.|...)[^.]*\.)\s*$/g — single anchored strip.
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)[\s]+(?:Tell the user briefly\.|Tell the user in plain speech\.|Say it in one short sentence\.|Acknowledge it in a few words\.|Acknowledge it in a word or two[^.]*\.)[\s]*$"#)
            .expect("notice-tail pattern is a verbatim JS port and must compile")
    })
}

fn quota_reason() -> &'static Regex {
    // JS /quota|rate limit|resource.?exhausted|billing/i.
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)quota|rate limit|resource.?exhausted|billing")
            .expect("quota pattern is a verbatim JS port and must compile")
    })
}

fn auth_reason() -> &'static Regex {
    // JS /api key|permission|auth|token/i.
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)api key|permission|auth|token")
            .expect("auth pattern is a verbatim JS port and must compile")
    })
}

fn promise_en() -> &'static Regex {
    // JS GL_PROMISE, including the (?!know\b) lookahead so sign-offs pass.
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)\b(?:i'?ll|i will|let me|i'?m going to|i am going to|i'?m gonna)\s+(?!know\b)(?:\w+\s+){0,4}?(?:ask|check|look|find|get|have|send|pass|hand|start|run|search|fetch|pull|see)\b"#)
            .expect("promise-en pattern is a verbatim JS port and must compile")
    })
}

fn promise_th() -> &'static Regex {
    // JS GL_PROMISE_TH: marker + action verb + ให้/ดู/นะ, no word breaks in Thai.
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?:^|[^\u0E00-\u0E7F])(?:เดี๋ยว|กำลังจะ|จะไป|จะ)[^\s]{0,12}?(?:เช็ค|ดู|ถาม|หา|เปิด|ลอง|สั่ง|เรียก|อ่าน|สรุป|ทำ|ส่ง)[^\s]{0,8}?(?:ให้|ดู|นะ)")
            .expect("promise-th pattern is a verbatim JS port and must compile")
    })
}

fn is_match(re: &Regex, text: &str) -> bool {
    // Error inside a search is a no-match, mirroring JS RegExp.test never throwing.
    re.is_match(text).unwrap_or(false)
}

fn replace_first(re: &Regex, text: &str, replacement: &str) -> String {
    // JS String.replace with a string pattern replaces only the first match.
    match re.find(text) {
        Ok(Some(m)) => {
            let mut out = String::with_capacity(text.len());
            out.push_str(&text[..m.start()]);
            out.push_str(replacement);
            out.push_str(&text[m.end()..]);
            out
        }
        _ => text.to_string(),
    }
}

/// Returns what the user sees of a notice: tag and voice instruction removed.
pub fn notice_shown(text: &str) -> String {
    // JS harkNoticeShown: String(text||''), strip tag, strip trailing instruction, trim.
    let stripped_tag = replace_first(system_tag(), text, "");
    let stripped_tail = replace_first(notice_tail(), &stripped_tag, "");
    stripped_tail.trim().to_string()
}

/// Returns true when `text` is a spoken promise to act (EN or TH).
pub fn promised_action(text: &str) -> bool {
    // JS harkPromisedAction: GL_PROMISE or GL_PROMISE_TH on the stringified input.
    is_match(promise_en(), text) || is_match(promise_th(), text)
}

/// Classifies a Gemini close event for the caller (JS `harkCloseInfo`).
pub fn close_info(event: &CloseEvent<'_>) -> CloseInfo {
    // JS: trimmed reason; quota wins; 1008+auth names the key; final on quota/1008/1007.
    let reason = event.reason.unwrap_or("").trim();
    let quota = is_match(quota_reason(), reason);
    let mut message = if reason.is_empty() {
        "Gemini closed the call.".to_string()
    } else {
        format!("Gemini closed the call: {reason}")
    };
    if quota {
        message = "This Gemini key is out of quota for this model. \
                   Pick another Live model, or check billing at aistudio.google.com."
            .to_string();
    } else if event.code == Some(1008) && is_match(auth_reason(), reason) {
        message = format!("Gemini rejected the key or token: {reason}");
    }
    CloseInfo {
        final_flag: quota || event.code == Some(1008) || event.code == Some(1007),
        message,
        quota,
    }
}
