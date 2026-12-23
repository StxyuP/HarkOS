//! Tool-loop governor for Gemini Live: dedup, circuit breaker, turn budget, and recovery hints.

use crate::win32_native;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Default maximum tool calls allowed in a single user turn.
pub const DEFAULT_MAX_CALLS_PER_TURN: usize = 5;
/// Default consecutive tool failures before opening the circuit breaker for the turn.
pub const DEFAULT_MAX_CONSECUTIVE_ERRORS: usize = 2;
/// Default maximum `look` captures allowed per user turn.
pub const DEFAULT_MAX_LOOK_PER_TURN: usize = 1;
/// How long a `look` or `browser.snapshot` remains valid for raw `(x, y)` clicks.
pub const GROUNDING_TTL: Duration = Duration::from_secs(30);
/// Consecutive unverified raw `(x, y)` clicks allowed before forcing re-grounding.
pub const MAX_UNVERIFIED_RAW_CLICKS: usize = 2;

/// Decision returned by [`LoopGuard::check_before_call`].
#[derive(Debug, Clone, PartialEq)]
pub enum GuardDecision {
    /// Proceed with executing the tool call.
    Allow { remaining_budget: usize },
    /// Short-circuit without executing the tool; send `output` back to Gemini Live immediately.
    ShortCircuit { output: Value, reason: String },
}

#[derive(Debug, Default)]
struct TurnState {
    turn_calls: usize,
    consecutive_errors: usize,
    consecutive_errors_by_tool: HashMap<String, usize>,
    look_calls: usize,
    unverified_raw_clicks: usize,
    seen_calls: HashMap<String, Value>,
}

/// Per-session tool-loop governor that keeps Gemini Live fast, bounded, and self-correcting.
pub struct LoopGuard {
    max_calls_per_turn: usize,
    max_consecutive_errors: usize,
    max_look_per_turn: usize,
    state: Mutex<TurnState>,
    last_grounding_at: Mutex<Option<Instant>>,
}

impl Default for LoopGuard {
    fn default() -> Self {
        Self::new(
            DEFAULT_MAX_CALLS_PER_TURN,
            DEFAULT_MAX_CONSECUTIVE_ERRORS,
            DEFAULT_MAX_LOOK_PER_TURN,
        )
    }
}

impl LoopGuard {
    pub fn new(
        max_calls_per_turn: usize,
        max_consecutive_errors: usize,
        max_look_per_turn: usize,
    ) -> Self {
        Self {
            max_calls_per_turn: max_calls_per_turn.max(1),
            max_consecutive_errors: max_consecutive_errors.max(1),
            max_look_per_turn: max_look_per_turn.max(1),
            state: Mutex::new(TurnState::default()),
            last_grounding_at: Mutex::new(None),
        }
    }

    /// Resets per-turn counters and dedup cache (call on `TurnComplete` / `Interrupted`).
    pub fn reset_turn(&self) {
        if let Ok(mut st) = self.state.lock() {
            *st = TurnState::default();
        }
    }

    /// Resets per-turn state only if tools already ran in the previous turn (new user speech).
    pub fn reset_if_active(&self) {
        if let Ok(mut st) = self.state.lock() {
            if st.turn_calls > 0 {
                *st = TurnState::default();
            }
        }
    }

    /// Evaluates whether a tool call should run or be short-circuited to prevent wasted loops.
    pub fn check_before_call(&self, name: &str, args: &Value) -> GuardDecision {
        let sig = canonical_call_signature(name, args);
        let Ok(mut st) = self.state.lock() else {
            return GuardDecision::Allow {
                remaining_budget: self.max_calls_per_turn,
            };
        };

        let tool_errs = st.consecutive_errors_by_tool.get(name).copied().unwrap_or(0);
        let global_cap = self.max_consecutive_errors.saturating_mul(2);
        if tool_errs >= self.max_consecutive_errors || st.consecutive_errors >= global_cap {
            return GuardDecision::ShortCircuit {
                reason: "circuit_open".to_string(),
                output: json!({
                    "error": "Tool loop paused after repeated failures in this turn.",
                    "circuit_open": true,
                    "stop_loop": true,
                    "recovery_hint": "Do not call more tools for this attempt. Tell the user concisely what failed and suggest one concrete next step."
                }),
            };
        }

        if st.turn_calls >= self.max_calls_per_turn {
            return GuardDecision::ShortCircuit {
                reason: "budget_exceeded".to_string(),
                output: json!({
                    "error": format!("Reached max {} tool calls for this turn.", self.max_calls_per_turn),
                    "budget_exceeded": true,
                    "stop_loop": true,
                    "recovery_hint": "Stop calling tools and report what succeeded or what blocked completion."
                }),
            };
        }

        if let Some(prev) = st.seen_calls.get(&sig) {
            return GuardDecision::ShortCircuit {
                reason: "duplicate_call".to_string(),
                output: json!({
                    "duplicate_call": true,
                    "stop_loop": true,
                    "previous_result": prev.clone(),
                    "recovery_hint": "This exact tool call already ran in this turn. Use previous_result or switch to a different action instead of repeating it."
                }),
            };
        }

        if name == "look" && st.look_calls >= self.max_look_per_turn {
            return GuardDecision::ShortCircuit {
                reason: "duplicate_look".to_string(),
                output: json!({
                    "error": "Screen was already captured in this turn.",
                    "stop_loop": true,
                    "recovery_hint": "Use the screen image already captured or trust active_window from act/browser instead of calling look again."
                }),
            };
        }

        if is_raw_xy_click(name, args) {
            if st.unverified_raw_clicks >= MAX_UNVERIFIED_RAW_CLICKS {
                return GuardDecision::ShortCircuit {
                    reason: "unverified_click_streak".to_string(),
                    output: json!({
                        "error": format!("Paused after {} unverified raw (x,y) clicks.", st.unverified_raw_clicks),
                        "stop_loop": true,
                        "recovery_hint": "Pass target='...' for UIA/vision grounding, or call browser(action='snapshot') / look() before clicking again."
                    }),
                };
            }
            let grounded_recently = self
                .last_grounding_at
                .lock()
                .ok()
                .and_then(|g| *g)
                .is_some_and(|t| t.elapsed() <= GROUNDING_TTL);
            if !grounded_recently {
                return GuardDecision::ShortCircuit {
                    reason: "blind_raw_click".to_string(),
                    output: json!({
                        "error": "Refusing blind raw (x,y) click without recent grounding.",
                        "blind_raw_click": true,
                        "recovery_hint": "Pass target='...' for automatic UIA/vision grounding, or call look() / browser(action='snapshot') first."
                    }),
                };
            }
        }

        st.turn_calls += 1;
        let remaining_budget = self.max_calls_per_turn.saturating_sub(st.turn_calls);
        GuardDecision::Allow { remaining_budget }
    }

    /// Records the outcome of an executed tool call and enriches `output` with
    /// live `active_window` state, budget nudges, and deterministic recovery hints.
    pub fn record_outcome(
        &self,
        name: &str,
        args: &Value,
        output: &mut Value,
        ok: bool,
        remaining_budget: usize,
    ) {
        let sig = canonical_call_signature(name, args);

        if let Some(obj) = output.as_object_mut() {
            // Attach current foreground window on desktop/browser calls so the model
            // knows focus state immediately without issuing an extra `screen`/`look` turn.
            if matches!(name, "act" | "browser") && !obj.contains_key("active_window") {
                if let Some(title) = current_non_hark_window_title() {
                    obj.insert("active_window".to_string(), json!(title));
                }
            }

            if !ok && !obj.contains_key("recovery_hint") {
                let hint = build_recovery_hint(name, args, &Value::Object(obj.clone()));
                obj.insert("recovery_hint".to_string(), json!(hint));
            }

            if remaining_budget == 0 {
                obj.insert(
                    "loop_hint".to_string(),
                    json!("Final tool call of this turn completed; answer the user now."),
                );
            } else if remaining_budget == 1 {
                obj.insert(
                    "loop_hint".to_string(),
                    json!("Only 1 tool call remaining in this turn; finish cleanly or answer the user."),
                );
            }
        }

        let is_grounding = ok
            && (name == "look"
                || (name == "browser"
                    && args
                        .get("action")
                        .and_then(|v| v.as_str())
                        .is_some_and(|a| a.eq_ignore_ascii_case("snapshot"))));
        if is_grounding {
            if let Ok(mut g) = self.last_grounding_at.lock() {
                *g = Some(Instant::now());
            }
        }
        let raw_click_verified = if is_raw_xy_click(name, args) {
            output.get("verified").and_then(|v| v.as_bool())
        } else {
            None
        };
        if raw_click_verified == Some(false) {
            if let Some(obj) = output.as_object_mut() {
                obj.entry("recovery_hint".to_string()).or_insert_with(|| {
                    json!("Click could not be verified. Pass target='...' for UIA/vision grounding or call look() / browser(action='snapshot') instead of guessing raw (x,y).")
                });
            }
        }

        let compact = compact_for_cache(output);
        if let Ok(mut st) = self.state.lock() {
            if ok {
                st.consecutive_errors = 0;
                st.consecutive_errors_by_tool.remove(name);
                // Only count a look capture once it actually succeeded so failed window lookups can fall back to desktop.
                if name == "look" && output.get("skipped").and_then(|v| v.as_bool()) != Some(true) {
                    st.look_calls += 1;
                }
            } else {
                st.consecutive_errors += 1;
                *st.consecutive_errors_by_tool.entry(name.to_string()).or_insert(0) += 1;
            }
            if is_grounding || raw_click_verified == Some(true) {
                st.unverified_raw_clicks = 0;
            } else if raw_click_verified == Some(false) {
                st.unverified_raw_clicks += 1;
            }
            st.seen_calls.insert(sig, compact);
        }
    }
}

/// Returns true for `act` click/double_click/right_click calls supplying raw `(x, y)` with no semantic target.
pub fn is_raw_xy_click(name: &str, args: &Value) -> bool {
    if name != "act" {
        return false;
    }
    let action = args
        .get("action")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if !matches!(action.as_str(), "click" | "double_click" | "right_click") {
        return false;
    }
    let has_xy = args.get("x").and_then(|v| v.as_f64()).is_some()
        && args.get("y").and_then(|v| v.as_f64()).is_some();
    if !has_xy {
        return false;
    }
    !["target", "id", "name", "text"]
        .iter()
        .any(|k| args.get(k).and_then(|v| v.as_str()).is_some_and(|s| !s.trim().is_empty()))
}

/// Returns true if a tool mutates or depends on sequential OS/browser state.
pub fn is_stateful_tool(name: &str) -> bool {
    matches!(name, "act" | "browser" | "files" | "shell" | "look")
}

/// Produces a deterministic canonical signature `name::{sorted_json}` for exact dedup.
pub fn canonical_call_signature(name: &str, args: &Value) -> String {
    let norm = canonicalize_value(args);
    let encoded = serde_json::to_string(&norm).unwrap_or_else(|_| "{}".to_string());
    format!("{}::{}", name.trim().to_ascii_lowercase(), encoded)
}

fn canonicalize_value(v: &Value) -> Value {
    match v {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let mut out = Map::with_capacity(map.len());
            for k in keys {
                out.insert(k.clone(), canonicalize_value(&map[k]));
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(canonicalize_value).collect()),
        Value::String(s) => Value::String(s.trim().to_string()),
        other => other.clone(),
    }
}

fn compact_for_cache(val: &Value) -> Value {
    const SKIP_KEYS: &[&str] = &[
        "image",
        "image_base64",
        "png_base64",
        "jpeg_base64",
        "audio_base64",
        "raw_html",
        "_receipt",
    ];
    match val {
        Value::Object(map) => {
            let mut out = Map::new();
            for (k, v) in map {
                if SKIP_KEYS.contains(&k.as_str()) {
                    continue;
                }
                out.insert(k.clone(), compact_for_cache(v));
            }
            Value::Object(out)
        }
        Value::String(s) => {
            if s.chars().count() > 240 {
                let head: String = s.chars().take(240).collect();
                Value::String(format!("{head}..."))
            } else {
                Value::String(s.clone())
            }
        }
        Value::Array(items) => Value::Array(items.iter().take(10).map(compact_for_cache).collect()),
        other => other.clone(),
    }
}

fn current_non_hark_window_title() -> Option<String> {
    let win = win32_native::active_window().ok()?;
    let title = win.title.trim();
    if title.is_empty() || title.to_ascii_lowercase().contains("harkos") {
        None
    } else {
        Some(title.to_string())
    }
}

/// Builds a concise, deterministic recovery hint from a failed tool result.
pub fn build_recovery_hint(name: &str, args: &Value, output: &Value) -> &'static str {
    let err = output
        .get("error")
        .or_else(|| output.get("message"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let code = output
        .get("code")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if code == "invalid_arg" {
        return "Fix the invalid or missing parameter shown in error before retrying once.";
    }

    match name {
        "act" => {
            let action = args
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if err.contains("not found") || err.contains("no matching") || err.contains("vision") {
                return "Target not found on the active window. Verify active_window, focus the right app first with act(focus), or try a keyboard shortcut instead of repeating click.";
            }
            if action == "focus" || action == "window" {
                return "Window not matched. Use act(open) to launch it or screen(list_windows) once to verify the exact title.";
            }
            "Do not repeat the same act call. Switch to a shortcut, focus the target window first, or inform the user."
        }
        "browser" => {
            if err.contains("no visible control matched") || err.contains("not found") {
                let target_hint = ["target", "name", "query"]
                    .iter()
                    .filter_map(|k| args.get(*k).and_then(|v| v.as_str()))
                    .map(|s| s.to_ascii_lowercase())
                    .any(|s| s.contains("search") || s.contains("ค้นหา"));
                if target_hint {
                    return "Search control not matched. Use browser(action='search_in_tab', query='...') to search the page, or browser(action='snapshot') to get exact ref tokens.";
                }
                return "Browser control not matched. Call browser(action='snapshot') first to get exact ref tokens (sXXXXXXXX:N), or pass a more specific visible target label.";
            }
            if err.contains("not supported in native")
                || err.contains("not focused")
                || err.contains("no open browser")
                || err.contains("unavailable")
            {
                return "Native UIA browser action unavailable on this control. Use act(open/click/type/hotkey) on the visible browser window instead of retrying browser.";
            }
            "Browser step failed. Do not repeat the same call; try act() or explain the blocker to the user."
        }
        "files" => {
            if err.contains("not found") || err.contains("no such file") || err.contains("cannot find") {
                return "File or folder does not exist. List the parent directory once or ask the user for the exact path.";
            }
            "File operation failed. Do not repeat the exact call; check path or inform the user."
        }
        "shell" => {
            if err.contains("blocked") || err.contains("policy") || err.contains("refused") || err.contains("denied") {
                return "Blocked by safety policy. Do not retry; tell the user clearly why it was blocked.";
            }
            "Shell command failed. Inspect stderr once before retrying with a corrected command, or inform the user."
        }
        _ => "Do not repeat the exact same tool call. Try one alternative strategy or report the issue to the user.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dedups_exact_call_with_different_key_order() {
        let guard = LoopGuard::default();
        let a1 = json!({"action": "click", "target": "Save"});
        let a2 = json!({"target": "Save ", "action": "click"});

        assert_eq!(
            guard.check_before_call("act", &a1),
            GuardDecision::Allow { remaining_budget: 4 }
        );
        let mut out = json!({"ok": true});
        guard.record_outcome("act", &a1, &mut out, true, 4);

        match guard.check_before_call("act", &a2) {
            GuardDecision::ShortCircuit { reason, output } => {
                assert_eq!(reason, "duplicate_call");
                assert_eq!(output["stop_loop"], true);
                assert_eq!(output["previous_result"]["ok"], true);
            }
            other => panic!("expected duplicate short-circuit, got {other:?}"),
        }
    }

    #[test]
    fn circuit_breaker_opens_after_two_consecutive_failures_and_resets_on_turn() {
        let guard = LoopGuard::new(5, 2, 1);

        let a1 = json!({"action": "click", "target": "Btn1"});
        assert!(matches!(
            guard.check_before_call("act", &a1),
            GuardDecision::Allow { .. }
        ));
        let mut o1 = json!({"error": "Element not found"});
        guard.record_outcome("act", &a1, &mut o1, false, 4);
        assert!(o1.get("recovery_hint").is_some());

        let a2 = json!({"action": "click", "target": "Btn2"});
        assert!(matches!(
            guard.check_before_call("act", &a2),
            GuardDecision::Allow { .. }
        ));
        let mut o2 = json!({"error": "Element not found"});
        guard.record_outcome("act", &a2, &mut o2, false, 3);

        let a3 = json!({"action": "click", "target": "Btn3"});
        match guard.check_before_call("act", &a3) {
            GuardDecision::ShortCircuit { reason, output } => {
                assert_eq!(reason, "circuit_open");
                assert_eq!(output["circuit_open"], true);
                assert_eq!(output["stop_loop"], true);
            }
            other => panic!("expected circuit_open, got {other:?}"),
        }

        guard.reset_turn();
        assert!(matches!(
            guard.check_before_call("act", &a3),
            GuardDecision::Allow { remaining_budget: 4 }
        ));
    }

    #[test]
    fn enforces_turn_budget_and_look_limit() {
        let guard = LoopGuard::new(3, 2, 1);

        assert!(matches!(
            guard.check_before_call("look", &json!({"mode": "window"})),
            GuardDecision::Allow { remaining_budget: 2 }
        ));
        guard.record_outcome("look", &json!({"mode": "window"}), &mut json!({"status": "ok"}), true, 2);
        match guard.check_before_call("look", &json!({"mode": "desktop"})) {
            GuardDecision::ShortCircuit { reason, .. } => assert_eq!(reason, "duplicate_look"),
            other => panic!("expected duplicate_look, got {other:?}"),
        }

        assert!(matches!(
            guard.check_before_call("screen", &json!({"action": "time"})),
            GuardDecision::Allow { remaining_budget: 1 }
        ));
        assert!(matches!(
            guard.check_before_call("screen", &json!({"action": "clipboard"})),
            GuardDecision::Allow { remaining_budget: 0 }
        ));
        match guard.check_before_call("screen", &json!({"action": "window"})) {
            GuardDecision::ShortCircuit { reason, output } => {
                assert_eq!(reason, "budget_exceeded");
                assert_eq!(output["budget_exceeded"], true);
            }
            other => panic!("expected budget_exceeded, got {other:?}"),
        }
    }

    #[test]
    fn recovery_hint_routes_browser_native_errors_to_act() {
        let hint = build_recovery_hint(
            "browser",
            &json!({"action": "upload"}),
            &json!({"error": "not supported in native Win32 UIA mode"}),
        );
        assert!(hint.contains("act("), "got: {hint}");

        let search_miss = build_recovery_hint(
            "browser",
            &json!({"action": "type", "target": "search", "text": "RimWorld"}),
            &json!({"error": "no visible control matched name='search' role=''"}),
        );
        assert!(search_miss.contains("search_in_tab"), "got: {search_miss}");

        let click_miss = build_recovery_hint(
            "browser",
            &json!({"action": "click", "target": "Subscribe"}),
            &json!({"error": "no visible control matched name='Subscribe' role=''"}),
        );
        assert!(click_miss.contains("snapshot"), "got: {click_miss}");
    }

    #[test]
    fn blocks_blind_raw_xy_click_without_recent_grounding_and_allows_targeted_click() {
        let guard = LoopGuard::default();
        match guard.check_before_call("act", &json!({"action": "click", "x": 400, "y": 300})) {
            GuardDecision::ShortCircuit { reason, output } => {
                assert_eq!(reason, "blind_raw_click");
                assert_eq!(output["blind_raw_click"], true);
            }
            other => panic!("expected blind_raw_click, got {other:?}"),
        }
        assert!(matches!(
            guard.check_before_call("act", &json!({"action": "click", "target": "คลิปแรก"})),
            GuardDecision::Allow { .. }
        ));
    }

    #[test]
    fn blocks_raw_xy_click_after_two_unverified_misses_until_regrounded() {
        let guard = LoopGuard::new(6, 2, 2);
        let snap_args = json!({"action": "snapshot"});
        let mut snap_out = json!({"status": "ok"});
        guard.check_before_call("browser", &snap_args);
        guard.record_outcome("browser", &snap_args, &mut snap_out, true, 5);

        for (i, (x, y)) in [(100, 100), (200, 200)].into_iter().enumerate() {
            let c = json!({"action": "click", "x": x, "y": y});
            assert!(matches!(guard.check_before_call("act", &c), GuardDecision::Allow { .. }));
            let mut out = json!({"status": "ok", "verified": false});
            guard.record_outcome("act", &c, &mut out, true, 4 - i);
            assert!(out["recovery_hint"].as_str().unwrap().contains("target"));
        }

        match guard.check_before_call("act", &json!({"action": "click", "x": 300, "y": 300})) {
            GuardDecision::ShortCircuit { reason, .. } => assert_eq!(reason, "unverified_click_streak"),
            other => panic!("expected unverified_click_streak, got {other:?}"),
        }

        // Fresh grounding resets the streak and permits a grounded retry.
        guard.check_before_call("look", &json!({"mode": "desktop"}));
        guard.record_outcome("look", &json!({"mode": "desktop"}), &mut json!({"status": "ok"}), true, 1);
        assert!(matches!(
            guard.check_before_call("act", &json!({"action": "click", "x": 320, "y": 320})),
            GuardDecision::Allow { .. }
        ));
    }

    #[test]
    fn failed_look_does_not_block_fallback_desktop_look() {
        let guard = LoopGuard::new(5, 2, 1);
        let first = json!({"window": "Missing Window"});
        assert!(matches!(guard.check_before_call("look", &first), GuardDecision::Allow { .. }));
        guard.record_outcome("look", &first, &mut json!({"error": "No visible window"}), false, 4);
        assert!(matches!(
            guard.check_before_call("look", &json!({"mode": "desktop"})),
            GuardDecision::Allow { .. }
        ));
    }

    #[test]
    fn distinct_tool_failures_do_not_trip_unrelated_tool_circuit_breaker() {
        let guard = LoopGuard::new(5, 2, 1);
        let d_args = json!({"action": "history"});
        let r_args = json!({"action": "start", "source": "page"});
        assert!(matches!(guard.check_before_call("dictation", &d_args), GuardDecision::Allow { .. }));
        guard.record_outcome("dictation", &d_args, &mut json!({"error": "unknown tool"}), false, 4);
        assert!(matches!(guard.check_before_call("read_aloud", &r_args), GuardDecision::Allow { .. }));
        guard.record_outcome("read_aloud", &r_args, &mut json!({"error": "No file"}), false, 3);
        assert!(matches!(
            guard.check_before_call("files", &json!({"action": "list"})),
            GuardDecision::Allow { .. }
        ));
    }
}
