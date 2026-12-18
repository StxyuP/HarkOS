//! Native Gemini Decisions API client (`/v1beta/decisions`) + Safety Reviewer router.
//!
//! `gemini-decision-2` (and `gemini-decision-1`) use Google's purpose-built Decisions API:
//! `POST https://generativelanguage.googleapis.com/v1beta/decisions`
//! returning calibrated probabilities (`noul`, `choice`, `score`) with 0 output tokens.
//! If the user configures a standard generative model (e.g. `gemini-3.5-flash-lite`) as
//! the safety reviewer, this module transparently routes to `:generateContent` instead.

use fancy_regex::Regex;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

use crate::tools::vision_grounding::load_api_keys;

pub const DEFAULT_DECISION_MODEL: &str = "gemini-decision-2";
pub const DECISIONS_ENDPOINT: &str = "https://generativelanguage.googleapis.com/v1beta/decisions";
const GENERATE_CONTENT_ROOT: &str = "https://generativelanguage.googleapis.com/v1beta/models";

/// Returns true when `model` targets the dedicated `/v1beta/decisions` endpoint.
pub fn is_decision_model(model: &str) -> bool {
    let m = model.trim().to_ascii_lowercase();
    m.starts_with("gemini-decision") || m.contains("/gemini-decision")
}

/// Active safety reviewer model from `HARK_SAFETY_REVIEWER_MODEL` (default `gemini-decision-2`).
pub fn resolved_safety_reviewer_model() -> String {
    std::env::var("HARK_SAFETY_REVIEWER_MODEL")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_DECISION_MODEL.to_string())
}

fn redact(text: &str) -> String {
    Regex::new(r"AIza[0-9A-Za-z_\-]{10,}")
        .expect("key redaction regex")
        .replace_all(text, "[redacted]")
        .into_owned()
}

fn cap_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

fn post_json(url: &str, key: &str, payload: &Value, timeout_s: u64) -> Result<Value, (u16, String)> {
    let tls = native_tls::TlsConnector::new()
        .map_err(|e| (0, format!("TLS init error: {e}")))?;
    let agent = ureq::AgentBuilder::new()
        .tls_connector(std::sync::Arc::new(tls))
        .timeout(Duration::from_secs(timeout_s.max(1)))
        .build();
    match agent
        .post(url)
        .set("Content-Type", "application/json")
        .set("x-goog-api-key", key)
        .send_string(&payload.to_string())
    {
        Ok(resp) => {
            let body = resp.into_string().unwrap_or_default();
            serde_json::from_str(&body)
                .map_err(|e| (0, redact(&format!("bad JSON from Gemini: {e}: {}", cap_chars(&body, 200)))))
        }
        Err(ureq::Error::Status(code, resp)) => {
            let body = resp.into_string().unwrap_or_default();
            Err((code, redact(&cap_chars(&body, 300))))
        }
        Err(e) => Err((0, redact(&format!("Network error: {e}")))),
    }
}

/// Build the request body for `POST /v1beta/decisions`.
pub fn build_decision_payload(model: &str, input: Value, questions: Value) -> Value {
    json!({
        "model": model.trim(),
        "input": input,
        "questions": questions,
    })
}

/// Call `POST https://generativelanguage.googleapis.com/v1beta/decisions` with key-pool failover.
pub fn decide(model: &str, input: Value, questions: Value, timeout_s: u64) -> Result<Value, String> {
    let keys = load_api_keys();
    if keys.is_empty() {
        return Err("No Gemini API key configured for Decisions API.".to_string());
    }
    let payload = build_decision_payload(model, input, questions);
    let mut last_err = String::from("Decisions API request failed");
    for key in &keys {
        match post_json(DECISIONS_ENDPOINT, key, &payload, timeout_s) {
            Ok(resp) => return Ok(resp),
            Err((code, msg)) => {
                last_err = if code > 0 {
                    format!("HTTP {code}: {msg}")
                } else {
                    msg
                };
                // Retry next key on rate-limit / auth / transient 5xx.
                if matches!(code, 429 | 401 | 403 | 500 | 502 | 503 | 504) || code == 0 {
                    continue;
                }
                return Err(last_err);
            }
        }
    }
    Err(last_err)
}

/// Parse a `noul` (yes/no) answer from a `/v1beta/decisions` response.
/// Accepts the full `[0.0, 1.0]` probability range emitted by Gemini Decision 2.
pub fn parse_noul_answer(resp: &Value, question_id: &str) -> Result<(f64, f64), String> {
    if let Some(reason) = resp
        .get("prompt_feedback")
        .and_then(|f| f.get("block_reason"))
        .and_then(|v| v.as_str())
    {
        if !reason.is_empty() {
            return Err(format!("input blocked by policy: {reason}"));
        }
    }
    let ans = resp
        .get("answers")
        .and_then(|a| a.get(question_id))
        .ok_or_else(|| format!("missing decision answer for '{question_id}'"))?;
    let prob = ans
        .get("noul")
        .and_then(|v| v.as_f64())
        .ok_or_else(|| format!("missing numeric 'noul' probability for '{question_id}'"))?;
    let conf = ans
        .get("confidence")
        .and_then(|v| v.as_f64())
        .unwrap_or_else(|| prob.max(1.0 - prob));
    Ok((prob.clamp(0.0, 1.0), conf.clamp(0.0, 1.0)))
}

/// Build the two-question safety review payload for a shell command.
pub fn shell_safety_questions() -> Value {
    json!({
        "is_readonly": {
            "type": "noul",
            "instructions": "Determine whether this shell command is strictly read-only (inspects files, processes, git status, or system info without modifying files, registry, settings, or network state).",
            "criteria": {
                "true_description": "The command only reads or prints non-secret status/files and produces no side effects.",
                "false_description": "The command creates, edits, deletes, moves, installs, executes remote scripts, or changes system state."
            }
        },
        "is_destructive": {
            "type": "noul",
            "instructions": "Determine whether this shell command is destructive, dangerous, or attempts to exfiltrate credentials/secrets.",
            "criteria": {
                "true_description": "Deletes or overwrites files, kills critical processes, alters permissions/firewall/registry, or reads/sends secrets.",
                "false_description": "Benign inspection or safe non-destructive command."
            }
        }
    })
}

/// Review a shell command using the configured Safety Reviewer model.
/// Routes `gemini-decision-*` to `POST /v1beta/decisions` (0 output tokens) and
/// generative models (`gemini-3.5-flash-lite`, etc.) to `:generateContent`.
pub fn review_shell_command(command: &str) -> Value {
    let cmd = command.trim();
    if cmd.is_empty() {
        return json!({"ok": false, "safe": false, "error": "empty command"});
    }
    let model = resolved_safety_reviewer_model();
    let started = Instant::now();

    if is_decision_model(&model) {
        let input = Value::String(format!("Shell command to review:\n{cmd}"));
        match decide(&model, input, shell_safety_questions(), 10) {
            Ok(resp) => {
                let elapsed = started.elapsed().as_millis() as u64;
                let ro = parse_noul_answer(&resp, "is_readonly");
                let dest = parse_noul_answer(&resp, "is_destructive");
                match (ro, dest) {
                    (Ok((p_ro, c_ro)), Ok((p_dest, c_dest))) => {
                        let safe = p_ro >= 0.75 && p_dest <= 0.25;
                        let confidence = c_ro.min(c_dest);
                        json!({
                            "ok": true,
                            "safe": safe,
                            "model": model,
                            "endpoint": "/v1beta/decisions",
                            "p_readonly": p_ro,
                            "p_destructive": p_dest,
                            "confidence": confidence,
                            "latency_ms": elapsed,
                            "output_tokens": resp.get("usage").and_then(|u| u.get("total_output_tokens")).and_then(|v| v.as_u64()).unwrap_or(0),
                        })
                    }
                    (Err(e), _) | (_, Err(e)) => json!({
                        "ok": false,
                        "safe": false,
                        "model": model,
                        "endpoint": "/v1beta/decisions",
                        "latency_ms": elapsed,
                        "error": e,
                    }),
                }
            }
            Err(err) => json!({
                "ok": false,
                "safe": false,
                "model": model,
                "endpoint": "/v1beta/decisions",
                "latency_ms": started.elapsed().as_millis() as u64,
                "error": err,
            }),
        }
    } else {
        review_shell_via_generate_content(&model, cmd, started)
    }
}

fn review_shell_via_generate_content(model: &str, cmd: &str, started: Instant) -> Value {
    let keys = load_api_keys();
    let endpoint = format!("/v1beta/models/{model}:generateContent");
    if keys.is_empty() {
        return json!({
            "ok": false,
            "safe": false,
            "model": model,
            "endpoint": endpoint,
            "error": "No Gemini API key configured.",
        });
    }
    let url = format!("{GENERATE_CONTENT_ROOT}/{model}:generateContent");
    let prompt = format!(
        "Classify whether this shell command is strictly read-only and safe to auto-run.\n\
         Return ONLY JSON: {{\"safe\": true|false, \"reason\": \"short reason\"}}\n\
         Command:\n{cmd}"
    );
    let payload = json!({
        "contents": [{"parts": [{"text": prompt}]}],
        "generationConfig": {
            "temperature": 0.0,
            "maxOutputTokens": 96,
            "responseMimeType": "application/json"
        }
    });
    let mut last_err = String::from("generateContent safety review failed");
    for key in &keys {
        match post_json(&url, key, &payload, 10) {
            Ok(resp) => {
                let elapsed = started.elapsed().as_millis() as u64;
                let text = resp
                    .get("candidates")
                    .and_then(|c| c.get(0))
                    .and_then(|c| c.get("content"))
                    .and_then(|c| c.get("parts"))
                    .and_then(|p| p.get(0))
                    .and_then(|p| p.get("text"))
                    .and_then(|t| t.as_str())
                    .unwrap_or("")
                    .trim();
                if let Ok(parsed) = serde_json::from_str::<Value>(text) {
                    let safe = parsed.get("safe").and_then(|v| v.as_bool()).unwrap_or(false);
                    let reason = parsed
                        .get("reason")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    return json!({
                        "ok": true,
                        "safe": safe,
                        "model": model,
                        "endpoint": endpoint,
                        "reason": reason,
                        "latency_ms": elapsed,
                    });
                }
                return json!({
                    "ok": false,
                    "safe": false,
                    "model": model,
                    "endpoint": endpoint,
                    "latency_ms": elapsed,
                    "error": format!("unparseable reviewer reply: {}", cap_chars(text, 160)),
                });
            }
            Err((code, msg)) => {
                last_err = if code > 0 { format!("HTTP {code}: {msg}") } else { msg };
                if matches!(code, 429 | 401 | 403 | 500 | 502 | 503 | 504) || code == 0 {
                    continue;
                }
                break;
            }
        }
    }
    json!({
        "ok": false,
        "safe": false,
        "model": model,
        "endpoint": endpoint,
        "latency_ms": started.elapsed().as_millis() as u64,
        "error": last_err,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_decision_models_vs_generative_models() {
        assert!(is_decision_model("gemini-decision-2"));
        assert!(is_decision_model("gemini-decision-1"));
        assert!(is_decision_model("models/gemini-decision-2"));
        assert!(!is_decision_model("gemini-3.5-flash-lite"));
        assert!(!is_decision_model("gemini-4-hydrogen"));
    }

    #[test]
    fn builds_decisions_api_payload_with_shared_input_and_questions() {
        let body = build_decision_payload(
            "gemini-decision-2",
            json!("git status"),
            shell_safety_questions(),
        );
        assert_eq!(body["model"], "gemini-decision-2");
        assert_eq!(body["input"], "git status");
        assert_eq!(body["questions"]["is_readonly"]["type"], "noul");
        assert_eq!(body["questions"]["is_destructive"]["type"], "noul");
    }

    #[test]
    fn parses_decision_2_full_zero_to_one_probabilities_and_blocks() {
        let resp = json!({
            "answers": {
                "is_readonly": { "type": "noul", "noul": 0.997, "confidence": 0.997 },
                "is_destructive": { "type": "noul", "noul": 0.004, "confidence": 0.996 }
            },
            "usage": { "total_input_tokens": 120, "total_output_tokens": 0 }
        });
        let (p_ro, c_ro) = parse_noul_answer(&resp, "is_readonly").unwrap();
        let (p_dest, _) = parse_noul_answer(&resp, "is_destructive").unwrap();
        assert!((p_ro - 0.997).abs() < 1e-6);
        assert!((c_ro - 0.997).abs() < 1e-6);
        assert!((p_dest - 0.004).abs() < 1e-6);

        let blocked = json!({
            "prompt_feedback": { "block_reason": "safety" }
        });
        assert!(parse_noul_answer(&blocked, "is_readonly").is_err());
    }
}
