//! Pure argument, ref, and URL validation helpers for the browser tool.

use fancy_regex::Regex;
use serde_json::{json, Value};
use std::sync::OnceLock;

// ---------------------------------------------------------------------------
// Argument & URL helpers
// ---------------------------------------------------------------------------

pub(super) fn scalar_string(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(b)) => {
            if *b {
                "True".to_string()
            } else {
                String::new()
            }
        }
        Some(Value::Number(n)) => {
            if n.as_f64().map(|f| f == 0.0).unwrap_or(false) {
                String::new()
            } else {
                n.to_string()
            }
        }
        Some(_) => String::new(),
    }
}

pub(super) fn or_empty(args: &Value, key: &str) -> String {
    scalar_string(args.get(key))
}

pub(super) fn int_arg(val: Option<&Value>) -> Option<i64> {
    match val {
        None | Some(Value::Null) => None,
        Some(Value::Bool(_)) => None,
        Some(Value::Number(n)) => {
            if let Some(i) = n.as_i64() {
                Some(i)
            } else if let Some(u) = n.as_u64() {
                i64::try_from(u).ok()
            } else {
                let f = n.as_f64()?;
                if f.is_finite() && f.fract() == 0.0 {
                    Some(f as i64)
                } else {
                    None
                }
            }
        }
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                None
            } else {
                t.parse::<i64>().ok()
            }
        }
        _ => None,
    }
}

pub(super) fn ref_arg(val: Option<&Value>) -> Option<i64> {
    if let Some(n) = int_arg(val) {
        return Some(n);
    }
    let s = val?.as_str()?.trim();
    let rest = s
        .strip_prefix("@e")
        .or_else(|| s.strip_prefix("@E"))
        .or_else(|| s.strip_prefix('e'))
        .or_else(|| s.strip_prefix('E'))?;
    if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    rest.parse::<i64>().ok()
}

pub(super) fn missing_ref_error(action: &str) -> Value {
    json!({
        "error": format!("browser {action} requires ref from the latest snapshot."),
        "code": "invalid_arg", "tool": "browser"
    })
}

pub(super) fn int_arg_error(field: &str) -> Value {
    let message = match field {
        "limit" => "limit must be a whole number, for example 4000.",
        "amount" => "amount must be a whole number, for example 600.",
        "index" => "index must be a whole number, for example 1.",
        _ => "ref must be the integer ref number from the latest snapshot.",
    };
    json!({"error": message, "code": "invalid_arg"})
}

pub(super) fn optional_int(args: &Value, key: &str, default: i64, field: &str) -> Result<i64, Value> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::String(s)) if s.is_empty() => Ok(default),
        Some(v) => match int_arg(Some(v)) {
            Some(i) => Ok(i),
            None => Err(int_arg_error(field)),
        },
    }
}

pub(super) fn tab_target_arg(args: &Value) -> String {
    for key in ["tab", "url", "query"] {
        let v = or_empty(args, key);
        if !v.is_empty() {
            return v;
        }
    }
    if let Some(idx) = args.get("index").and_then(|v| v.as_i64()) {
        return idx.to_string();
    }
    String::new()
}

fn scheme_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^([A-Za-z][A-Za-z0-9+.-]*):").expect("scheme regex"))
}

fn domain_like_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?(?:\.[A-Za-z0-9-]+)+(?:[:/?#].*)?$")
            .expect("domain regex")
    })
}

fn local_path_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(file:|[a-zA-Z]:[\\/]|\\\\|/)").expect("local path regex"))
}

fn has_netloc(text: &str, scheme: &str) -> bool {
    let rest = &text[scheme.len() + 1..];
    let Some(after) = rest.strip_prefix("//") else {
        return false;
    };
    let authority = after
        .split(|c| c == '/' || c == '?' || c == '#')
        .next()
        .unwrap_or("");
    !authority.is_empty()
}

pub(super) fn normalize_http_url(raw: &str) -> (Option<String>, Option<String>) {
    let text = raw.trim();
    let generic = || Some("open needs an http(s) url.".to_string());
    if text.is_empty() || text.chars().any(|c| c == '\r' || c == '\n' || c == '\0') {
        return (None, generic());
    }
    if let Ok(Some(caps)) = scheme_re().captures(text) {
        let scheme = caps
            .get(1)
            .map(|m| m.as_str().to_lowercase())
            .unwrap_or_default();
        if scheme == "http" || scheme == "https" {
            if !has_netloc(text, &scheme) {
                return (None, generic());
            }
            return (Some(text.to_string()), None);
        }
        return (
            None,
            Some(format!(
                "open needs an http(s) url (scheme '{scheme}:' is not allowed)."
            )),
        );
    }
    if domain_like_re().is_match(text).unwrap_or(false) && !text.contains(' ') {
        return (Some(format!("https://{text}")), None);
    }
    (None, generic())
}

pub(super) fn open_instead(raw: &str) -> String {
    let text = raw.trim();
    if text.is_empty() {
        return "browser open needs url=<http(s) url or bare domain>. To launch an app or a local file use act(action='open', target=<app name or path>).".to_string();
    }
    if local_path_re().is_match(text).unwrap_or(false) {
        return "browser cannot open local paths. Use act(action='open', target=<path>) to open it in its app, or files(action='read', path=<path>) to read the text here.".to_string();
    }
    "Pass a full http(s) url or a bare domain (example.com). To launch a local app or file use act(action='open', target=<app name or path>).".to_string()
}

