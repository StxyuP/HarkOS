//! Shared scalar and whitespace helpers reused across tool modules.

use serde_json::Value;

/// Converts scalar JSON values (`String`, `Number`, `Bool`) to lowercase strings; else empty.
pub(crate) fn str_arg(args: &Value, key: &str) -> String {
    match args.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

/// Evaluates Python truthiness (note: non-empty strings including `"false"` are `true`).
pub(crate) fn truthy(val: Option<&Value>) -> bool {
    match val {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|f| f != 0.0).unwrap_or(false),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// Rounds `x` to the nearest integer using ties-to-even semantics.
pub(crate) fn py_round(x: f64) -> i64 {
    x.round_ties_even() as i64
}

/// Collapses all runs of Unicode whitespace into single ASCII spaces and trims edges.
pub(crate) fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Collapses runs of ASCII spaces and tabs within one line into single spaces and trims edges.
pub(crate) fn collapse_spaces_tabs(line: &str) -> String {
    let mut out = String::new();
    let mut prev_space = false;
    for ch in line.chars() {
        if ch == ' ' || ch == '\t' {
            if !prev_space {
                out.push(' ');
            }
            prev_space = true;
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn shared_arg_and_ws_helpers_preserve_semantics() {
        let obj = json!({"s": "hi", "n": 42, "b": true, "x": null});
        assert_eq!(str_arg(&obj, "s"), "hi");
        assert_eq!(str_arg(&obj, "n"), "42");
        assert_eq!(str_arg(&obj, "b"), "true");
        assert_eq!(str_arg(&obj, "x"), "");
        assert_eq!(str_arg(&obj, "missing"), "");

        assert!(truthy(Some(&json!("false"))));
        assert!(!truthy(Some(&json!(""))));
        assert!(!truthy(Some(&json!(0))));
        assert!(truthy(Some(&json!(1))));

        assert_eq!(py_round(2.5), 2);
        assert_eq!(py_round(3.5), 4);
        assert_eq!(collapse_ws("  a\n\tb   c  "), "a b c");
        assert_eq!(collapse_spaces_tabs("  a \t\t b  c "), "a b c");
    }
}
