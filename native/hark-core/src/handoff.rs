//! Single-slot pause/resume checkpoint (`pending_handoff.json`).
//!
//! Keeps multi-step user tasks resumable across voice turns, reconnects, and app restarts
//! WITHOUT a second background LLM loop. When HarkOS hits a blocker only the user can clear
//! (login, 2FA, UAC, captcha, or an ambiguous choice), it saves a tiny redacted checkpoint
//! and resumes right from `next_step` once the user says they finished it.

use crate::cap_chars;
use crate::policy::redact_secrets;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Default checkpoint lifetime (24 hours) before expiring automatically.
pub const DEFAULT_TTL_SECS: u64 = 86_400;
/// Maximum formatted context length injected into Gemini Live setup.
pub const MAX_CONTEXT_CHARS: usize = 600;
const MAX_DONE_STEPS: usize = 6;

const VALID_BLOCKERS: &[&str] = &["login", "2fa", "uac", "captcha", "choice", "error"];

/// Compact redacted checkpoint persisted to `<data_dir>/pending_handoff.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PendingHandoff {
    pub goal: String,
    #[serde(default)]
    pub blocked_on: String,
    #[serde(default)]
    pub blocked_detail: String,
    #[serde(default)]
    pub window_title: String,
    #[serde(default)]
    pub next_step: String,
    #[serde(default)]
    pub done_steps: Vec<String>,
    pub saved_at: u64,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Default checkpoint path inside `crate::data_dir()`.
pub fn store_path() -> PathBuf {
    crate::data_dir().join("pending_handoff.json")
}

/// Normalizes a blocker label into the canonical set (defaulting to `"error"`).
pub fn normalize_blocker(raw: &str) -> String {
    let lo = raw.trim().to_ascii_lowercase();
    match lo.as_str() {
        "login" | "signin" | "sign_in" | "auth" | "ล็อกอิน" => "login".to_string(),
        "2fa" | "mfa" | "otp" => "2fa".to_string(),
        "uac" | "admin" | "elevate" | "elevation" => "uac".to_string(),
        "captcha" | "human" | "bot_check" => "captcha".to_string(),
        "choice" | "confirm" | "pick" | "decision" => "choice".to_string(),
        other if VALID_BLOCKERS.contains(&other) => other.to_string(),
        _ => "error".to_string(),
    }
}

fn clean_field(s: &str, max_chars: usize) -> String {
    let single_line = s.split_whitespace().collect::<Vec<_>>().join(" ");
    cap_chars(&redact_secrets(&single_line), max_chars)
}

/// Constructs a sanitized `PendingHandoff` ready for persistence.
pub fn build_handoff(
    goal: &str,
    blocked_on: &str,
    blocked_detail: &str,
    window_title: &str,
    next_step: &str,
    done_steps: Vec<String>,
) -> Result<PendingHandoff, String> {
    let clean_goal = clean_field(goal, 180);
    if clean_goal.is_empty() {
        return Err("handoff_pause requires a non-empty goal in target.".to_string());
    }
    let clean_done: Vec<String> = done_steps
        .into_iter()
        .map(|s| clean_field(&s, 100))
        .filter(|s| !s.is_empty())
        .take(MAX_DONE_STEPS)
        .collect();
    Ok(PendingHandoff {
        goal: clean_goal,
        blocked_on: normalize_blocker(blocked_on),
        blocked_detail: clean_field(blocked_detail, 180),
        window_title: clean_field(window_title, 120),
        next_step: clean_field(next_step, 180),
        done_steps: clean_done,
        saved_at: now_secs(),
    })
}

/// Atomically writes `handoff` to `path` (`.tmp` -> rename).
pub fn save_at(path: &Path, handoff: &PendingHandoff) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Could not create handoff dir: {e}"))?;
    }
    let body = serde_json::to_string_pretty(handoff).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    if let Err(e) = fs::write(&tmp, &body) {
        return Err(format!("Could not write handoff temp file: {e}"));
    }
    if fs::rename(&tmp, path).is_err() {
        let _ = fs::remove_file(&tmp);
        fs::write(path, &body).map_err(|e| format!("Could not write handoff file: {e}"))?;
    }
    Ok(())
}

/// Loads the checkpoint at `path` if present, valid JSON, and fresher than `max_age_secs`.
pub fn load_at(path: &Path, max_age_secs: u64) -> Option<PendingHandoff> {
    let raw = fs::read_to_string(path).ok()?;
    let h: PendingHandoff = serde_json::from_str(&raw).ok()?;
    if h.goal.trim().is_empty() {
        return None;
    }
    let age = now_secs().saturating_sub(h.saved_at);
    if age > max_age_secs {
        return None;
    }
    Some(h)
}

/// Removes the checkpoint at `path`, returning `true` if a file was removed.
pub fn clear_at(path: &Path) -> bool {
    if path.exists() {
        fs::remove_file(path).is_ok()
    } else {
        false
    }
}

/// Saves to the default `pending_handoff.json` and emits a proactive Feed event.
pub fn save(handoff: &PendingHandoff) -> Result<(), String> {
    save_at(&store_path(), handoff)?;
    let detail = if handoff.blocked_detail.is_empty() {
        format!("Blocked on {}", handoff.blocked_on)
    } else {
        format!("{} ({})", handoff.blocked_detail, handoff.blocked_on)
    };
    let _ = crate::events::publish_event(
        "handoff_paused",
        "handoff",
        &format!("Waiting: {}", handoff.goal),
        &detail,
        "toast_now",
    );
    Ok(())
}

/// Loads the active checkpoint from the default store (24h TTL).
pub fn load_active() -> Option<PendingHandoff> {
    load_at(&store_path(), DEFAULT_TTL_SECS)
}

/// Clears the active checkpoint from the default store.
pub fn clear() -> bool {
    clear_at(&store_path())
}

/// Formats an active checkpoint as a compact context block for Gemini Live setup.
pub fn format_for_context(h: &PendingHandoff) -> String {
    let mut lines = vec![
        "[Pending Handoff — resume when user confirms blocker is cleared]".to_string(),
        format!("- goal: {}", h.goal),
        format!("- blocked_on: {}", h.blocked_on),
    ];
    if !h.blocked_detail.is_empty() {
        lines.push(format!("- detail: {}", h.blocked_detail));
    }
    if !h.window_title.is_empty() {
        lines.push(format!("- window: {}", h.window_title));
    }
    if !h.done_steps.is_empty() {
        lines.push(format!("- done: {}", h.done_steps.join(" -> ")));
    }
    if !h.next_step.is_empty() {
        lines.push(format!("- next_step: {}", h.next_step));
    }
    cap_chars(&lines.join("\n"), MAX_CONTEXT_CHARS)
}

/// Builds the default `[Pending Handoff]` context string, or empty if none is active.
pub fn build_default_handoff_context() -> String {
    load_active()
        .map(|h| format_for_context(&h))
        .unwrap_or_default()
}

/// Converts a `PendingHandoff` into a compact tool JSON payload.
pub fn to_status_json(h: Option<&PendingHandoff>) -> Value {
    match h {
        Some(item) => json!({
            "status": "ok",
            "has_handoff": true,
            "handoff": item,
        }),
        None => json!({
            "status": "ok",
            "has_handoff": false,
            "handoff": Value::Null,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(tag: &str) -> PathBuf {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp")
            .join(format!("hark-handoff-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("tmp dir");
        dir.join("pending_handoff.json")
    }

    #[test]
    fn save_load_clear_roundtrip_and_redacts_secrets() {
        let path = temp_path("roundtrip");
        let h = build_handoff(
            "Download and configure app",
            "ล็อกอิน",
            "Waiting for login token=supersecret99",
            "Sign In - Brave",
            "Click Continue then verify download",
            vec!["Opened official page".to_string()],
        )
        .expect("build");
        assert_eq!(h.blocked_on, "login");
        assert!(!h.blocked_detail.contains("supersecret99"));
        assert!(h.blocked_detail.contains("[redacted]"));

        save_at(&path, &h).expect("save");
        let loaded = load_at(&path, DEFAULT_TTL_SECS).expect("load");
        assert_eq!(loaded.goal, "Download and configure app");
        assert_eq!(loaded.next_step, "Click Continue then verify download");
        assert_eq!(loaded.done_steps, vec!["Opened official page"]);

        let ctx = format_for_context(&loaded);
        assert!(ctx.contains("[Pending Handoff"));
        assert!(ctx.contains("blocked_on: login"));
        assert!(ctx.chars().count() <= MAX_CONTEXT_CHARS);

        assert!(clear_at(&path));
        assert!(!clear_at(&path));
        assert!(load_at(&path, DEFAULT_TTL_SECS).is_none());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn expired_or_corrupt_checkpoint_is_ignored() {
        let path = temp_path("expire");
        let mut h = build_handoff("Task", "uac", "Need admin", "", "Verify install", vec![]).unwrap();
        h.saved_at = now_secs().saturating_sub(120);
        save_at(&path, &h).unwrap();
        assert!(load_at(&path, 60).is_none(), "expired checkpoint must return None");
        assert!(load_at(&path, 300).is_some(), "fresh checkpoint must load");

        fs::write(&path, "{broken json").unwrap();
        assert!(load_at(&path, DEFAULT_TTL_SECS).is_none());
        assert!(build_handoff("   ", "login", "", "", "", vec![]).is_err());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
