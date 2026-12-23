//! Tool catalog parity: the Rust declaration must equal the Python one for every
//! ported tool, so the routing eval measures the same thing the app will ship.

use hark_core::tools;
use serde_json::json;

#[test]
fn catalog_has_the_13_tools_in_catalog_order() {
    let names: Vec<String> = tools::catalog().iter().map(|d| d["name"].as_str().unwrap().to_string()).collect();
    assert_eq!(
        names,
        vec![
            "ask_web", "read_aloud", "set_timer", "files", "shell", "act", "browser", "screen",
            "self_inspect", "recall_memory", "remember", "dictate", "look"
        ]
    );
}

#[test]
fn look_declaration_exposes_native_window_and_change_gate_params() {
    let got = tools::catalog().into_iter().find(|d| d["name"] == "look").expect("look");
    let props = got["parameters"]["properties"].as_object().expect("properties");
    assert_eq!(
        props["mode"],
        json!({"type": "STRING", "enum": ["window", "cursor", "desktop", "clipboard", "region"]})
    );
    assert_eq!(props["rect"]["type"], "ARRAY");
    assert_eq!(props["window"]["type"], "STRING");
    assert_eq!(props["if_changed"]["type"], "BOOLEAN");
    assert_eq!(got["parameters"]["required"], json!([]));
}

#[test]
fn catalog_chars_is_reported_and_small() {
    let chars = tools::catalog_chars();
    assert!(chars > 5_000 && chars < 9_000, "catalog chars {chars}");
}

#[test]
fn dispatch_runs_the_ported_self_inspect_status() {
    let out = tools::dispatch("self_inspect", &json!({"action": "status"})).expect("status");
    assert_eq!(out["status"], "ok");
    assert_eq!(out["core"], "hark-core");
    assert_eq!(out["tools"], 13);
    assert!(out["catalog_chars"].as_u64().unwrap() > 5_000);
}

#[test]
fn dispatch_validates_visual_click_and_rejects_unknown_tools() {
    // visual_click is live now: a missing target is an error value, not a panic.
    let out = tools::dispatch("act", &json!({"action": "visual_click"})).expect("act returns a value");
    assert_eq!(
        out["error"],
        "visual_click requires target (description of what to click on screen)."
    );
    let err2 = tools::dispatch("nope", &json!({})).unwrap_err();
    assert!(err2.contains("unknown tool: nope"), "{err2}");
    assert!(err2.contains("self_inspect"), "{err2}");
}

#[test]
fn dispatch_aliases_dictation_to_dictate() {
    let out = tools::dispatch("dictation", &json!({"action": "history", "limit": 3})).expect("dictation alias");
    assert!(out.get("error").is_none(), "unexpected error: {out}");
}
