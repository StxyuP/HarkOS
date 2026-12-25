//! Tool catalog tests for the 6 core tools kept in the MCP-only HarkOS build.

use hark_core::tools;
use serde_json::json;

#[test]
fn catalog_has_the_6_core_tools_in_order() {
    let names: Vec<String> = tools::catalog().iter().map(|d| d["name"].as_str().unwrap().to_string()).collect();
    assert_eq!(names, vec!["files", "shell", "act", "browser", "screen", "look"]);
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
    assert!(chars > 1_500 && chars < 4_500, "catalog chars {chars}");
}

#[test]
fn dispatch_aliases_visual_click_to_click_and_rejects_unknown_tools() {
    let out = tools::dispatch("act", &json!({"action": "visual_click"})).expect("act returns a value");
    assert_eq!(
        out["error"],
        "Give the control's visible name or id, or x and y to click a point."
    );
    let err2 = tools::dispatch("nope", &json!({})).unwrap_err();
    assert!(err2.contains("unknown tool: nope"), "{err2}");
    assert!(err2.contains("look"), "{err2}");
    assert!(!err2.contains("self_inspect"), "{err2}");
}
