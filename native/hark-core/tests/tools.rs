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
fn look_declaration_matches_the_python_catalog() {
    let got = tools::catalog().into_iter().find(|d| d["name"] == "look").expect("look");
    let want = json!({
        "name": "look",
        "description": "See the screen or clipboard image (mode=window|cursor|desktop|clipboard). Pixels only: to click or type use act, for window/clipboard text use screen.",
        "parameters": {
            "type": "OBJECT",
            "properties": {
                "mode": {"type": "STRING", "enum": ["window", "cursor", "desktop", "clipboard"]}
            },
            "required": []
        }
    });
    assert_eq!(got, want);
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
fn dispatch_reports_unported_handlers_instead_of_defaulting() {
    // act(visual_click) needs vision grounding and stays unported — it must say so.
    let err = tools::dispatch("act", &json!({"action": "visual_click"})).unwrap_err();
    assert!(err.contains("not ported yet"), "{err}");
    let err2 = tools::dispatch("nope", &json!({})).unwrap_err();
    assert!(err2.contains("unknown tool: nope"), "{err2}");
    assert!(err2.contains("self_inspect"), "{err2}");
}
