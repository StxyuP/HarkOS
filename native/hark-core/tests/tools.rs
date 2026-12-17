//! Tool catalog parity: the Rust declaration must equal the Python one for every
//! ported tool, so the routing eval measures the same thing the app will ship.

use hark_core::tools;
use serde_json::json;

#[test]
fn catalog_lists_look_first() {
    let cat = tools::catalog();
    assert!(!cat.is_empty());
    assert_eq!(cat[0]["name"], "look");
}

#[test]
fn look_declaration_matches_the_python_catalog() {
    let got = tools::catalog().into_iter().find(|d| d["name"] == "look").expect("look");
    let want = json!({
        "name": "look",
        "description": "See screen or clipboard image (mode=window|cursor|desktop|clipboard). Check screen(action='window') first if vision isn't needed.",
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
    assert!(chars > 100 && chars < 9_000, "catalog chars {chars}");
}
