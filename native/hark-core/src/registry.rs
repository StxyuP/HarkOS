//! Tool registry and pipeline middleware: declarative `ToolSpec` container,
//! secret scanning, scope-key derivation, approval parking and the
//! `ToolPipeline.execute` middleware runner.
//!
//! Ported from `hark/tools/registry.py:1-524` with Python semantics preserved
//! verbatim, including the quirks the executed probes in
//! `native/hark-core/tests/registry.rs` pin:
//!
//! * `str()` / truthiness / `capitalize()` / `strip()` / `split()` / `round()`
//!   follow CPython, not Rust, because the Python source formats every error
//!   message through them.
//! * `dict` ordering is insertion order, and re-registering a name replaces the
//!   value in place (Python dict semantics).
//! * JSON string scanning (`params` / `arguments`) returns early when the
//!   embedded document parses to an object, so the outer path check never runs.
//! * The post-handler `scope_grant` re-execute (registry.py:466-470) is
//!   unreachable: reaching it needs `not approved`, which needs `mutating ==
//!   false`, which makes `handler_mutating` false. It is ported verbatim anyway.
//!
//! Impure seams are injected, never emulated: the secret checker, the policy
//! error-code map, the monotonic clock, the approval-id generator, the progress
//! bus, the approval queue, the scope store and the trimtok bridge.
//!
//! Not ported (they are seams onto other modules, not pure logic):
//! * `noop_emit` (registry.py:29-31) — a shared no-op emitter for dispatchers
//!   that have no progress bus; in Rust the bus is an optional injected trait.
//! * `core_from_resolver` (registry.py:34-38) — reads `sys.modules["hark_core"]`.
//! * `validate_http_url_fallback` (registry.py:41-46) — imports
//!   `hark.tools.browser.normalize_http_url`; the browser module owns it.
//! * the live-session url fallback inside `derive_scope_key`
//!   (registry.py:200-212) — reads `hark.tools.browser.SESSION`.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, OnceLock};

use fancy_regex::Regex;
use serde_json::{Map, Value};

/// Argument / context maps. `serde_json` must be built with `preserve_order`
/// so that iteration and `str()` match Python dict insertion order.
pub type Args = Map<String, Value>;
pub type Ctx = Map<String, Value>;

// ---------------------------------------------------------------------------
// CPython text helpers
// ---------------------------------------------------------------------------

/// `str.isprintable`-adjacent whitespace test: CPython's `str.strip()` /
/// `str.split()` treat the ASCII file/group/record/unit separators as
/// whitespace, and Rust's `char::is_whitespace` does not.
pub fn is_py_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// Python `s.strip()`.
pub fn py_strip(s: &str) -> &str {
    s.trim_matches(is_py_space)
}

/// Python `s.lower()` (full Unicode mapping, like `str::to_lowercase`).
pub fn py_lower(s: &str) -> String {
    s.to_lowercase()
}

/// Python `str.capitalize()`: first character **titlecased**, rest lowercased.
///
/// Rust has no titlecase mapping, so the first character is uppercased and any
/// extra characters the uppercase expansion produced are lowercased. That
/// reproduces every multi-character case in CPython (`ß` -> `Ss`, `ﬁ` -> `Fi`)
/// but not the single-character titlecase digraphs (`ǆ` -> `ǅ`, where the
/// uppercase form is `Ǆ`); the test pins that known divergence.
pub fn py_capitalize(s: &str) -> String {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out = String::new();
    let upper: String = first.to_uppercase().collect();
    let mut upper_chars = upper.chars();
    if let Some(c) = upper_chars.next() {
        out.push(c);
    }
    for c in upper_chars {
        out.extend(c.to_lowercase());
    }
    for c in chars {
        out.extend(c.to_lowercase());
    }
    out
}

/// Python `" ".join(s.split())`.
pub fn py_join_ws(s: &str) -> String {
    s.split(is_py_space)
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Python `s[:n]` over code points.
pub fn py_head(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Python `s[-n:]` over code points.
pub fn py_tail(s: &str, n: usize) -> String {
    let total = s.chars().count();
    s.chars().skip(total.saturating_sub(n)).collect()
}

/// Python `repr()` of a float: shortest round-trip digits, positional notation
/// for decimal exponents in `(-4, 16]`, `e`-notation otherwise.
pub fn py_float_repr(x: f64) -> String {
    if x.is_nan() {
        return "nan".to_string();
    }
    if x.is_infinite() {
        return if x > 0.0 {
            "inf".to_string()
        } else {
            "-inf".to_string()
        };
    }
    let sign = if x.is_sign_negative() { "-" } else { "" };
    // Rust's LowerExp prints the shortest round-trip digits.
    let sci = format!("{:e}", x.abs());
    let (mantissa, exponent) = sci
        .split_once('e')
        .expect("LowerExp always emits an exponent");
    let exponent: i32 = exponent
        .parse()
        .expect("LowerExp emits an integer exponent");
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let digits = digits.trim_end_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    let decpt = exponent + 1;

    if decpt <= -4 || decpt > 16 {
        let mut out = String::from(sign);
        out.push_str(&digits[..1]);
        if digits.len() > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push_str(&format!("e{:+03}", decpt - 1));
        return out;
    }
    let mut out = String::from(sign);
    if decpt <= 0 {
        out.push_str("0.");
        for _ in 0..-decpt {
            out.push('0');
        }
        out.push_str(digits);
    } else if decpt as usize >= digits.len() {
        out.push_str(digits);
        for _ in 0..(decpt as usize - digits.len()) {
            out.push('0');
        }
        out.push_str(".0");
    } else {
        out.push_str(&digits[..decpt as usize]);
        out.push('.');
        out.push_str(&digits[decpt as usize..]);
    }
    out
}

/// Python `repr()` of a `str`.
pub fn py_repr_str(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            // CPython escapes every non-ASCII space (Zs/Zl/Zp) in repr().
            c if c.is_whitespace() && c != ' ' => {
                let cp = c as u32;
                if cp < 0x100 {
                    out.push_str(&format!("\\x{:02x}", cp));
                } else if cp < 0x1_0000 {
                    out.push_str(&format!("\\u{:04x}", cp));
                } else {
                    out.push_str(&format!("\\U{:08x}", cp));
                }
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// Python `str(value)` for a JSON-shaped value.
pub fn py_str(v: &Value) -> String {
    match v {
        Value::Null => "None".to_string(),
        Value::Bool(true) => "True".to_string(),
        Value::Bool(false) => "False".to_string(),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(u) = n.as_u64() {
                u.to_string()
            } else {
                py_float_repr(n.as_f64().unwrap_or(f64::NAN))
            }
        }
        Value::String(s) => s.clone(),
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(py_repr).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(map) => {
            let parts: Vec<String> = map
                .iter()
                .map(|(k, v)| format!("{}: {}", py_repr_str(k), py_repr(v)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

/// Python `repr(value)`: strings are quoted, everything else is `str()`.
pub fn py_repr(v: &Value) -> String {
    match v {
        Value::String(s) => py_repr_str(s),
        other => py_str(other),
    }
}

/// Python `bool(value)` for a JSON-shaped value.
pub fn py_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i != 0
            } else if let Some(u) = n.as_u64() {
                u != 0
            } else {
                // NaN is truthy in Python; every other float is truthy unless zero.
                match n.as_f64() {
                    Some(f) => f != 0.0 || f.is_nan(),
                    None => false,
                }
            }
        }
        Value::String(s) => !s.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

/// Python `str(v or fallback)`: falls back on any falsy value, including `0`
/// and `""`, not just on absence.
pub fn py_str_or(v: Option<&Value>, fallback: &str) -> String {
    match v {
        Some(x) if py_truthy(x) => py_str(x),
        _ => fallback.to_string(),
    }
}

/// First truthy value in an `or` chain, if any.
fn first_truthy<'a>(candidates: &[Option<&'a Value>]) -> Option<&'a Value> {
    candidates.iter().copied().flatten().find(|v| py_truthy(v))
}

/// Python `round(x, 1)` as a float.
///
/// An exact tie at one decimal is impossible for a binary double (it would
/// need `n/20` with `n` odd, which is not representable), so rounding the exact
/// value to one decimal digit is unambiguous and matches CPython's
/// correctly-rounded result.
pub fn py_round1(x: f64) -> f64 {
    if !x.is_finite() {
        return x;
    }
    format!("{:.1}", x).parse::<f64>().unwrap_or(x)
}

/// Build a JSON object preserving the given insertion order.
fn obj(pairs: Vec<(&str, Value)>) -> Value {
    let mut map = Args::new();
    for (k, v) in pairs {
        map.insert(k.to_string(), v);
    }
    Value::Object(map)
}

// ---------------------------------------------------------------------------
// Secret scanning (registry.py:48-171)
// ---------------------------------------------------------------------------

/// registry.py:48 — `_PATH_KEYS`, in the order the source literal lists them.
pub const PATH_KEYS: [&str; 11] = [
    "path", "root", "file", "target", "source", "dest", "dst", "src", "cwd", "command", "cmd",
];

/// registry.py:153 — the filename suffixes `_scan_value_for_secrets` treats as
/// secret-bearing.
pub const SECRET_SUFFIXES: [&str; 7] = [
    ".pem",
    ".key",
    ".p12",
    ".pfx",
    "keys.json",
    "id_rsa",
    "id_ed25519",
];

/// A secret checker: the Python callable returns a reason (usually a `str`) or
/// `None`. The reason is re-inspected by the caller, so it stays a `Value`.
pub type SecretChecker = dyn Fn(&str) -> Option<Value>;

/// registry.py:135-164 — `_scan_value_for_secrets`.
pub fn scan_value_for_secrets(val: &Value, key: &str, checker: &SecretChecker) -> Option<String> {
    if let Value::String(raw) = val {
        let s = py_strip(raw);
        if s.is_empty() {
            return None;
        }
        let key_lower = py_lower(key);
        if (key_lower == "params" || key_lower == "arguments")
            && s.starts_with('{')
            && s.ends_with('}')
        {
            // `json.loads` + `isinstance(parsed, dict)`: anything else (bad
            // JSON, an array, a scalar) falls through to the path check below.
            // serde_json rejects `NaN`/`Infinity` where Python accepts them;
            // that input then falls through like a `ValueError` would.
            if let Ok(Value::Object(parsed)) = serde_json::from_str::<Value>(s) {
                return scan_args_for_secrets(&parsed, checker);
            }
        }
        let lowered = py_lower(s);
        if PATH_KEYS.contains(&key_lower.as_str())
            || s.contains('\\')
            || s.contains('/')
            || lowered.contains(".env")
            || SECRET_SUFFIXES
                .iter()
                .any(|suffix| lowered.ends_with(suffix))
        {
            if let Some(reason) = checker(s) {
                if py_truthy(&reason) {
                    return Some(match reason {
                        Value::String(text) => text,
                        _ => "Secret path is blocked.".to_string(),
                    });
                }
            }
        }
        return None;
    }
    if let Value::Object(map) = val {
        return scan_args_for_secrets(map, checker);
    }
    if let Value::Array(items) = val {
        for item in items {
            if let Some(reason) = scan_value_for_secrets(item, key, checker) {
                if !reason.is_empty() {
                    return Some(reason);
                }
            }
        }
    }
    None
}

/// registry.py:167-171 — `_scan_args_for_secrets`.
pub fn scan_args_for_secrets(args: &Args, checker: &SecretChecker) -> Option<String> {
    for (key, val) in args.iter() {
        if let Some(reason) = scan_value_for_secrets(val, key, checker) {
            if !reason.is_empty() {
                return Some(reason);
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// ToolSpec (registry.py:59-97)
// ---------------------------------------------------------------------------

/// registry.py:95-97 — `mutating` is either a literal or a resolver.
pub enum Mutating {
    Value(Value),
    Resolver(Box<dyn Fn(&mut Args, &mut Ctx) -> Value>),
}

impl Default for Mutating {
    fn default() -> Self {
        Mutating::Value(Value::Bool(false))
    }
}

/// A Python exception seen by the pipeline: `type(exc).__name__` and `str(exc)`.
#[derive(Debug, Clone)]
pub struct PyError {
    pub type_name: String,
    pub message: String,
}

impl PyError {
    pub fn new(type_name: &str, message: impl Into<String>) -> Self {
        PyError {
            type_name: type_name.to_string(),
            message: message.into(),
        }
    }
}

pub type ToolHandler = dyn Fn(&mut Args, &mut Ctx) -> Result<Value, PyError>;
pub type ValidateHook = dyn Fn(&mut Args, &mut Ctx) -> Result<Value, PyError>;
pub type VerifyHook = dyn Fn(&mut Args, &mut Value, &mut Ctx) -> Result<Option<Value>, PyError>;

/// registry.py:59-97 — the frozen dataclass, field for field.
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub handler: Box<ToolHandler>,
    pub label: String,
    pub properties: Args,
    pub required: Vec<String>,
    pub mutating: Mutating,
    pub validate: Option<Box<ValidateHook>>,
    pub progress_label: String,
    pub setting: Option<String>,
    pub default_enabled: bool,
    pub posix_only: bool,
    pub delegate_gate: bool,
    pub async_reply: bool,
    pub where_: String,
    pub verify: Option<Box<VerifyHook>>,
    pub trimtok_kind: Option<String>,
    pub routing_hint: String,
    pub group: String,
    pub catalog_visible: bool,
}

impl ToolSpec {
    /// A spec with the dataclass defaults and the four mandatory fields set.
    pub fn new(name: &str, description: &str, handler: Box<ToolHandler>, label: &str) -> Self {
        ToolSpec {
            name: name.to_string(),
            description: description.to_string(),
            handler,
            label: label.to_string(),
            properties: Args::new(),
            required: Vec::new(),
            mutating: Mutating::default(),
            validate: None,
            progress_label: String::new(),
            setting: None,
            default_enabled: true,
            posix_only: false,
            delegate_gate: false,
            async_reply: false,
            where_: "server".to_string(),
            verify: None,
            trimtok_kind: None,
            routing_hint: String::new(),
            group: "general".to_string(),
            catalog_visible: true,
        }
    }

    /// registry.py:82-88 — `declaration()`.
    pub fn declaration(&self) -> Value {
        let mut decl = Args::new();
        decl.insert("name".to_string(), Value::String(self.name.clone()));
        decl.insert(
            "description".to_string(),
            Value::String(self.description.clone()),
        );
        if !self.properties.is_empty() {
            let mut parameters = Args::new();
            parameters.insert("type".to_string(), Value::String("OBJECT".to_string()));
            parameters.insert(
                "properties".to_string(),
                Value::Object(self.properties.clone()),
            );
            if !self.required.is_empty() {
                parameters.insert(
                    "required".to_string(),
                    Value::Array(self.required.iter().cloned().map(Value::String).collect()),
                );
            }
            decl.insert("parameters".to_string(), Value::Object(parameters));
        }
        Value::Object(decl)
    }

    /// registry.py:90-93 — `is_enabled()` with the host platform resolved.
    pub fn is_enabled(&self, settings: &Args) -> bool {
        self.is_enabled_on(settings, os_name_is_posix())
    }

    /// registry.py:90-93 — `is_enabled()` with `os.name == "posix"` injected.
    pub fn is_enabled_on(&self, settings: &Args, posix: bool) -> bool {
        if self.posix_only && !posix {
            return false;
        }
        match &self.setting {
            None => true,
            Some(setting) => match settings.get(setting) {
                Some(value) => py_truthy(value),
                None => self.default_enabled,
            },
        }
    }

    /// registry.py:95-97 — `resolve_mutating()`.
    pub fn resolve_mutating(&self, args: &mut Args, ctx: &mut Ctx) -> bool {
        match &self.mutating {
            Mutating::Value(value) => py_truthy(value),
            Mutating::Resolver(resolver) => py_truthy(&resolver(args, ctx)),
        }
    }
}

/// `os.name == "posix"` for the running host.
pub fn os_name_is_posix() -> bool {
    cfg!(unix)
}

// ---------------------------------------------------------------------------
// ToolRegistry (registry.py:100-132)
// ---------------------------------------------------------------------------

/// registry.py:100-132 — an insertion-ordered name -> spec mapping.
#[derive(Clone, Default)]
pub struct ToolRegistry {
    specs: Vec<Arc<ToolSpec>>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        ToolRegistry { specs: Vec::new() }
    }

    /// registry.py:106-108 — `register()` replaces in place, keeping position.
    pub fn register(&mut self, spec: ToolSpec) -> Arc<ToolSpec> {
        let spec = Arc::new(spec);
        match self.specs.iter().position(|s| s.name == spec.name) {
            Some(index) => self.specs[index] = Arc::clone(&spec),
            None => self.specs.push(Arc::clone(&spec)),
        }
        spec
    }

    /// registry.py:110-111 — `get()`.
    pub fn get(&self, name: &str) -> Option<Arc<ToolSpec>> {
        self.specs.iter().find(|s| s.name == name).cloned()
    }

    /// registry.py:113-114 — `names()`.
    pub fn names(&self) -> Vec<String> {
        self.specs.iter().map(|s| s.name.clone()).collect()
    }

    /// registry.py:116-117 — `list_specs()`.
    pub fn list_specs(&self) -> Vec<Arc<ToolSpec>> {
        self.specs.clone()
    }

    /// registry.py:119-124 — `catalog()`.
    pub fn catalog(&self, settings: Option<&Args>, include_hidden: bool) -> Vec<Value> {
        let empty = Args::new();
        let cfg = settings.unwrap_or(&empty);
        self.specs
            .iter()
            .filter(|s| (include_hidden || s.catalog_visible) && s.is_enabled(cfg))
            .map(|s| s.declaration())
            .collect()
    }

    /// registry.py:126-132 — `disabled_tools()`.
    pub fn disabled_tools(&self, settings: Option<&Args>) -> Vec<(String, String)> {
        let empty = Args::new();
        let cfg = settings.unwrap_or(&empty);
        self.specs
            .iter()
            .filter(|s| {
                s.catalog_visible
                    && s.setting.as_deref().map(|v| !v.is_empty()).unwrap_or(false)
                    && !s.is_enabled(cfg)
            })
            .map(|s| (s.name.clone(), s.setting.clone().unwrap_or_default()))
            .collect()
    }
}

// ---------------------------------------------------------------------------
// Scope key (registry.py:185-225)
// ---------------------------------------------------------------------------

/// registry.py:194 — `[A-Za-z]:` drive-letter segments are dropped.
fn drive_letter_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[A-Za-z]:$").expect("valid drive-letter pattern"))
}

/// registry.py:185-225 — `derive_scope_key()`.
///
/// Python coerces a non-dict `args` to `{}`; an empty `Args` is observably
/// identical, so the Rust signature takes a map.
pub fn derive_scope_key(tool_name: &str, args: &Args) -> String {
    let name = py_lower(py_strip(tool_name));
    if name == "files" {
        let raw_owned = py_str_or(args.get("path"), "").replace('\\', "/");
        let raw = py_strip(&raw_owned);
        let action = py_lower(&py_str_or(args.get("action"), "write"));
        if raw.is_empty() {
            return format!("files:{action}:workspace");
        }
        let parts: Vec<&str> = raw
            .split('/')
            .filter(|p| !p.is_empty() && !drive_letter_regex().is_match(p).unwrap_or(false))
            .collect();
        let folder = if parts.len() > 1 {
            parts[..parts.len() - 1].join("/")
        } else {
            String::new()
        };
        let folder = if folder.is_empty() {
            "_root_".to_string()
        } else {
            folder
        };
        return format!("files:{action}:{}", py_tail(&folder, 80));
    }
    if name == "browser" {
        let url_owned = py_str_or(args.get("url"), "");
        let url = py_strip(&url_owned);
        // The live-session fallbacks (registry.py:200-212) read the browser
        // session; this port has no session, so an absent url stays empty.
        if !url.contains("://") {
            return String::new();
        }
        let after_scheme = url.splitn(2, "://").nth(1).unwrap_or("");
        let domain = py_lower(after_scheme.splitn(2, '/').next().unwrap_or(""));
        return if domain.is_empty() {
            String::new()
        } else {
            format!("browser:interact:{domain}")
        };
    }
    if name == "forge" {
        let act = py_lower(py_strip(&py_str_or(args.get("action"), "")));
        let iid = py_lower(py_strip(&py_str_or(args.get("id"), "")));
        if act == "run" && !iid.is_empty() {
            return format!("forge:run:{iid}");
        }
        return String::new();
    }
    if name == "shell" {
        return "shell:workspace".to_string();
    }
    format!("{name}:mutating")
}

// ---------------------------------------------------------------------------
// Approval summary / detail (registry.py:228-272)
// ---------------------------------------------------------------------------

/// registry.py:228-243 — `_default_summary()`.
pub fn default_summary(spec: &ToolSpec, args: &Args) -> String {
    let name = &spec.name;
    if name == "shell" {
        let cmd = py_head(&py_join_ws(&py_str_or(args.get("command"), "")), 120);
        if !cmd.is_empty() {
            return format!("Run: {cmd}");
        }
    }
    if name == "files" {
        let act = py_lower(py_strip(&py_str_or(args.get("action"), "")));
        let path = py_strip(&py_str_or(args.get("path"), "")).to_string();
        if !act.is_empty() && !path.is_empty() {
            return py_head(&format!("{} {}", py_capitalize(&act), path), 140);
        }
    }
    if name == "browser" {
        let target = py_strip(&py_str_or(
            first_truthy(&[args.get("url"), args.get("ref"), args.get("tab")]),
            "",
        ))
        .to_string();
        if !target.is_empty() {
            let action = py_str_or(args.get("action"), "open");
            return py_head(&format!("Browser {action}: {target}"), 140);
        }
    }
    format!("{} ({})", progress_label_or_label(spec), name)
}

/// registry.py:246-272 — `_default_detail()`.
pub fn default_detail(spec: &ToolSpec, args: &Args) -> String {
    let name = &spec.name;
    if name == "files" {
        let act = py_lower(py_strip(&py_str_or(args.get("action"), "")));
        let path = py_strip(&py_str_or(args.get("path"), "")).to_string();
        let old = py_str_or(args.get("old"), "");
        let new = py_str_or(args.get("new"), "");
        let mut parts: Vec<String> = vec![py_strip(&format!("{act} {path}")).to_string()];
        if !old.is_empty() {
            parts.push(format!("- {}", py_head(&old, 400)));
        }
        if !new.is_empty() {
            parts.push(format!("+ {}", py_head(&new, 400)));
        }
        if let Some(Value::Array(edits)) = args.get("edits") {
            if !edits.is_empty() {
                for edit in edits.iter().take(5) {
                    if let Value::Object(map) = edit {
                        if let Some(value) = map.get("old") {
                            if py_truthy(value) {
                                parts.push(format!("- {}", py_head(&py_str(value), 200)));
                            }
                        }
                        if let Some(value) = map.get("new") {
                            if py_truthy(value) {
                                parts.push(format!("+ {}", py_head(&py_str(value), 200)));
                            }
                        }
                    }
                }
            }
        }
        let joined = parts
            .iter()
            .filter(|p| !p.is_empty())
            .cloned()
            .collect::<Vec<_>>()
            .join("\n");
        return py_head(&joined, 1200);
    }
    if name == "shell" {
        let cmd = py_head(&py_join_ws(&py_str_or(args.get("command"), "")), 400);
        if !cmd.is_empty() {
            return format!("Run: {cmd}");
        }
    }
    format!("Mutating action requested for {name} (confirm mode)")
}

fn progress_label_or_label(spec: &ToolSpec) -> &str {
    if spec.progress_label.is_empty() {
        &spec.label
    } else {
        &spec.progress_label
    }
}

// ---------------------------------------------------------------------------
// Pipeline seams
// ---------------------------------------------------------------------------

/// registry.py:275-292 — the `queue.propose(...)` call shape.
#[derive(Debug, Clone)]
pub struct ProposeRequest {
    pub action: String,
    pub summary: String,
    pub detail: String,
    pub mutating: bool,
    pub payload: Value,
}

/// The two attributes the Python source reads back off a proposed item.
#[derive(Debug, Clone, Default)]
pub struct ApprovalItem {
    pub id: Option<Value>,
    pub decision_source: Option<Value>,
}

pub type RetryFn = Box<dyn Fn(&ApprovalItem, bool) -> Value>;

pub trait ApprovalQueue {
    fn propose(&self, request: ProposeRequest, callback: Option<RetryFn>) -> ApprovalItem;
}

pub trait ScopeStore {
    fn is_allowed(&self, scope_key: &str, mutating: bool) -> bool;
}

pub trait TrimtokBridge {
    fn compress_output(&self, value: &str, kind: &str) -> Result<Value, PyError>;
}

#[derive(Debug, Clone)]
pub struct EmitEvent {
    pub kind: String,
    pub step: String,
    pub detail: String,
    pub pct: Option<i64>,
    pub status: String,
    pub meta: Option<Value>,
}

pub trait ProgressBus {
    fn emit(&self, event: &EmitEvent);
}

/// registry.py:323 — `settings_provider` is a dict, a callable or nothing.
pub enum SettingsProvider {
    None,
    Dict(Args),
    Callable(Box<dyn Fn() -> Result<Args, PyError>>),
}

impl Default for SettingsProvider {
    fn default() -> Self {
        SettingsProvider::None
    }
}

pub type IncidentHook = dyn Fn(&str, &str, &Args, &Ctx);

/// Everything `ToolPipeline.__init__` takes, minus the registry.
pub struct PipelineDeps {
    pub settings_provider: SettingsProvider,
    pub approval_queue: Option<Box<dyn ApprovalQueue>>,
    pub scope_store: Option<Box<dyn ScopeStore>>,
    pub progress_bus: Option<Box<dyn ProgressBus>>,
    pub trimtok_bridge: Option<Box<dyn TrimtokBridge>>,
    pub incident_callback: Option<Box<IncidentHook>>,
    /// registry.py:338 — Python defaults to `_policy_secret_check`, which reads
    /// the home directory through `policy.secret_block_reason`; it is injected
    /// here so this module stays pure.
    pub secret_checker: Box<SecretChecker>,
    /// Monotonic seconds, for `elapsed_ms`.
    pub clock: Box<dyn Fn() -> f64>,
    /// `uuid.uuid4().hex[:10]`, for the queue-less approval id.
    pub approval_id_hex: Box<dyn Fn() -> String>,
}

impl PipelineDeps {
    pub fn new(
        secret_checker: Box<SecretChecker>,
        clock: Box<dyn Fn() -> f64>,
        approval_id_hex: Box<dyn Fn() -> String>,
    ) -> Self {
        PipelineDeps {
            settings_provider: SettingsProvider::None,
            approval_queue: None,
            scope_store: None,
            progress_bus: None,
            trimtok_bridge: None,
            incident_callback: None,
            secret_checker,
            clock,
            approval_id_hex,
        }
    }
}

/// registry.py:174-182 — `_emit()`.
pub fn emit(bus: Option<&dyn ProgressBus>, event: EmitEvent) {
    let Some(bus) = bus else { return };
    // Python swallows every exception from the bus; a panic is swallowed too.
    let _ = catch_unwind(AssertUnwindSafe(|| bus.emit(&event)));
}

/// registry.py:295-313 — `_fold_trimtok()`.
pub fn fold_trimtok(bridge: Option<&dyn TrimtokBridge>, result: Value, kind: &str) -> Value {
    let Some(bridge) = bridge else { return result };
    let Value::Object(mut updated) = result else {
        return result;
    };
    for key in ["output", "stdout", "text"] {
        let Some(Value::String(value)) = updated.get(key) else {
            continue;
        };
        if value.is_empty() {
            continue;
        }
        let value = value.clone();
        let folded = catch_unwind(AssertUnwindSafe(|| bridge.compress_output(&value, kind)));
        match folded {
            Ok(Ok(Value::Object(folded))) => {
                if let Some(Value::String(text)) = folded.get("text") {
                    updated.insert(key.to_string(), Value::String(text.clone()));
                    if py_truthy(folded.get("compressed").unwrap_or(&Value::Null)) {
                        updated.insert("_trimtok_folded".to_string(), Value::Bool(true));
                    }
                }
            }
            Ok(Ok(Value::String(text))) => {
                if !text.is_empty() {
                    updated.insert(key.to_string(), Value::String(text));
                }
            }
            // Strict fail-open: an exception or a panic leaves the value alone.
            _ => {}
        }
    }
    Value::Object(updated)
}

/// registry.py:275-292 — `_propose()`.
pub fn propose(
    queue: Option<&dyn ApprovalQueue>,
    approval_id_hex: &dyn Fn() -> String,
    spec: &ToolSpec,
    args: &Args,
    mutating: bool,
    retry: Option<RetryFn>,
    summary: &str,
    detail: &str,
) -> Args {
    let summary = if summary.is_empty() {
        default_summary(spec, args)
    } else {
        summary.to_string()
    };
    let detail = if detail.is_empty() {
        default_detail(spec, args)
    } else {
        detail.to_string()
    };
    let scope_key = derive_scope_key(&spec.name, args);
    let payload = obj(vec![
        ("tool", Value::String(spec.name.clone())),
        ("args", Value::Object(args.clone())),
        ("scope_key", Value::String(scope_key.clone())),
    ]);
    let approval_id = match queue {
        Some(queue) => {
            let item = queue.propose(
                ProposeRequest {
                    action: spec.name.clone(),
                    summary: summary.clone(),
                    detail: detail.clone(),
                    mutating,
                    payload,
                },
                retry,
            );
            match item.id {
                Some(ref id) => py_str(id),
                None => String::new(),
            }
        }
        // registry.py:287 — `f"apr_{uuid.uuid4().hex[:10]}"`: only the first ten
        // hex digits of the injected uuid make it into the id.
        None => format!("apr_{}", py_head(&approval_id_hex(), 10)),
    };
    let mut out = Args::new();
    out.insert(
        "status".to_string(),
        Value::String("needs_approval".to_string()),
    );
    out.insert("approval_id".to_string(), Value::String(approval_id));
    out.insert("action".to_string(), Value::String(spec.name.clone()));
    out.insert("summary".to_string(), Value::String(summary));
    out.insert("detail".to_string(), Value::String(detail));
    out.insert("mutating".to_string(), Value::Bool(mutating));
    out.insert("scope_key".to_string(), Value::String(scope_key));
    out
}

// ---------------------------------------------------------------------------
// Policy error codes (hark/core/policy.py:19-53), inlined so the pipeline's
// `result["code"]` fallback is covered by executed truth.
// ---------------------------------------------------------------------------

/// policy.py:19-27 — `_ERROR_CODES`, verbatim and in source order (first match wins).
const ERROR_CODES: [(&str, &str); 7] = [
    (
        r"outside the (allowed|project|workspace|perimeter)|refused|not permitted|denied|blocked path",
        "path_refused",
    ),
    (
        r"is required|needs |must be provided|missing |pass a |requires:|needs (target|text|keys)|is empty",
        "missing_arg",
    ),
    (
        r"must be a whole number|must be an integer|must be a number|must be one of|must be a time|choose one of|unknown .*action|unknown .*op|invalid.*(action|op|direction)|requires.*(numbers|integer)|must be a number",
        "invalid_arg",
    ),
    (
        r"no such file|not found|no visible window|does not exist|unknown or stale|not in the file|no match|no window matched",
        "not_found",
    ),
    (
        r"requires live browser|not available|no local tts|no api key|unavailable|no engine",
        "unavailable",
    ),
    (r"timed out|timeout|took too long", "timeout"),
    (
        r"needs_approval|requires approval|ui click",
        "needs_approval",
    ),
];

/// policy.py:48-54 — `error_code()`: lower-case the message, return the first
/// matching code, else `"tool_error"` for non-empty text and `"unknown"` for empty.
pub fn policy_error_code(message: &str) -> String {
    let text = py_lower(message);
    for (pattern, code) in ERROR_CODES.iter() {
        let regex = Regex::new(pattern).expect("valid error-code pattern");
        if regex.is_match(&text).unwrap_or(false) {
            return code.to_string();
        }
    }
    if text.is_empty() {
        "unknown".to_string()
    } else {
        "tool_error".to_string()
    }
}

// ---------------------------------------------------------------------------
// ToolPipeline (registry.py:316-524)
// ---------------------------------------------------------------------------

struct PipelineInner {
    registry: ToolRegistry,
    deps: PipelineDeps,
}

/// registry.py:316-524 — `ToolPipeline`.
#[derive(Clone)]
pub struct ToolPipeline {
    inner: Arc<PipelineInner>,
}

impl ToolPipeline {
    pub fn new(registry: ToolRegistry, deps: PipelineDeps) -> Self {
        ToolPipeline {
            inner: Arc::new(PipelineInner { registry, deps }),
        }
    }

    /// registry.py:369-524 — `execute()`.
    pub fn execute(&self, name: &str, args: Option<&Args>, ctx: Option<&Ctx>) -> Value {
        execute_inner(&self.inner, name, args, ctx)
    }

    /// registry.py:340-349 — `_scope_allows()`.
    pub fn scope_allows(&self, scope_key: &str, mutating: bool) -> bool {
        scope_allows(&self.inner, scope_key, mutating)
    }
}

fn scope_allows(inner: &PipelineInner, scope_key: &str, mutating: bool) -> bool {
    let Some(store) = inner.deps.scope_store.as_ref() else {
        return false;
    };
    catch_unwind(AssertUnwindSafe(|| store.is_allowed(scope_key, mutating))).unwrap_or(false)
}

/// registry.py:351-360 — `_load_settings()`.
fn load_settings(inner: &PipelineInner, ctx: &Ctx) -> Args {
    if let Some(Value::Object(settings)) = ctx.get("settings") {
        return settings.clone();
    }
    match &inner.deps.settings_provider {
        SettingsProvider::Callable(provider) => {
            match catch_unwind(AssertUnwindSafe(|| provider())) {
                Ok(Ok(settings)) => settings,
                _ => Args::new(),
            }
        }
        SettingsProvider::Dict(settings) => settings.clone(),
        SettingsProvider::None => Args::new(),
    }
}

/// registry.py:362-367 — `_notify_incident()`.
fn notify_incident(inner: &PipelineInner, tool: &str, error: &str, args: &Args, ctx: &Ctx) {
    let Some(callback) = inner.deps.incident_callback.as_ref() else {
        return;
    };
    let _ = catch_unwind(AssertUnwindSafe(|| callback(tool, error, args, ctx)));
}

fn execute_inner(
    inner: &Arc<PipelineInner>,
    name: &str,
    args: Option<&Args>,
    ctx: Option<&Ctx>,
) -> Value {
    let mut call_args: Args = args.cloned().unwrap_or_default();
    let mut call_ctx: Ctx = ctx.cloned().unwrap_or_default();

    let spec = match inner.registry.get(name) {
        Some(spec) => spec,
        None => {
            let err = format!("Unknown tool: {name}");
            notify_incident(inner, name, &err, &call_args, &call_ctx);
            return obj(vec![
                ("error", Value::String(err)),
                ("code", Value::String("unknown_tool".to_string())),
            ]);
        }
    };

    if !spec.delegate_gate && !spec.is_enabled(&load_settings(inner, &call_ctx)) {
        let setting = spec.setting.clone().unwrap_or_else(|| "None".to_string());
        return obj(vec![
            (
                "error",
                Value::String(format!("Tool '{}' is disabled ({}).", spec.name, setting)),
            ),
            ("code", Value::String("disabled".to_string())),
            ("tool", Value::String(spec.name.clone())),
        ]);
    }

    if let Some(reason) = scan_args_for_secrets(&call_args, &*inner.deps.secret_checker) {
        if !reason.is_empty() {
            notify_incident(inner, &spec.name, &reason, &call_args, &call_ctx);
            return obj(vec![
                ("error", Value::String(reason)),
                ("code", Value::String("secret_blocked".to_string())),
                ("tool", Value::String(spec.name.clone())),
            ]);
        }
    }

    // Validate runs before the missing-required check (registry.py:390-400).
    if let Some(validate) = spec.validate.as_ref() {
        let verr = match validate(&mut call_args, &mut call_ctx) {
            Ok(value) => value,
            Err(exc) => obj(vec![
                (
                    "error",
                    Value::String(format!(
                        "{} validation failed: {}",
                        spec.name, exc.type_name
                    )),
                ),
                ("code", Value::String("invalid_arg".to_string())),
                ("tool", Value::String(spec.name.clone())),
            ]),
        };
        if let Value::Object(map) = &verr {
            if let Some(error) = map.get("error") {
                if py_truthy(error) {
                    notify_incident(inner, &spec.name, &py_str(error), &call_args, &call_ctx);
                    return verr;
                }
            }
        }
    }

    let missing: Vec<String> = spec
        .required
        .iter()
        .filter(|key| match call_args.get(*key) {
            None | Some(Value::Null) => true,
            Some(Value::String(s)) => s.is_empty(),
            Some(_) => false,
        })
        .cloned()
        .collect();
    if !missing.is_empty() {
        let accepted_keys: Vec<String> = if spec.properties.is_empty() {
            Vec::new()
        } else {
            let mut keys: Vec<String> = spec.properties.keys().cloned().collect();
            keys.sort();
            keys
        };
        let mut given_keys: Vec<String> = call_args.keys().cloned().collect();
        given_keys.sort();
        let mut err = format!("{} requires: {}.", spec.name, missing.join(", "));
        if !accepted_keys.is_empty() {
            err.push_str(&format!(" Accepted keys: {}.", accepted_keys.join(", ")));
        }
        notify_incident(inner, &spec.name, &err, &call_args, &call_ctx);
        return obj(vec![
            ("error", Value::String(err)),
            ("code", Value::String("missing_arg".to_string())),
            ("tool", Value::String(spec.name.clone())),
            (
                "accepted_keys",
                Value::Array(accepted_keys.into_iter().map(Value::String).collect()),
            ),
            (
                "given_keys",
                Value::Array(given_keys.into_iter().map(Value::String).collect()),
            ),
        ]);
    }

    let mutating = spec.resolve_mutating(&mut call_args, &mut call_ctx);

    let settings = load_settings(inner, &call_ctx);
    let mut approval_mode = py_lower(py_strip(&py_str_or(
        settings.get("approval_mode"),
        "confirm",
    )));
    if approval_mode != "confirm" && approval_mode != "yolo" {
        approval_mode = "confirm".to_string();
    }
    let ctx_override = py_lower(py_strip(&py_str_or(call_ctx.get("approval_mode"), "")));
    if ctx_override == "confirm" || ctx_override == "yolo" {
        approval_mode = ctx_override;
    }

    let mut approved: bool;
    if approval_mode == "yolo" && mutating {
        approved = true;
        call_ctx.insert("approved".to_string(), Value::Bool(true));
        call_ctx.insert(
            "approval_source".to_string(),
            Value::String("auto_yolo".to_string()),
        );
    } else {
        approved = call_ctx.get("approved").map(py_truthy).unwrap_or(false);
        // registry.py:427 — `source` is assigned and then never read; the only
        // read of `approval_source` is in the scope-grant branch below.
    }

    let scope_key = derive_scope_key(&spec.name, &call_args);
    if mutating && !approved && scope_allows(inner, &scope_key, mutating) {
        approved = true;
        call_ctx.insert("approved".to_string(), Value::Bool(true));
        call_ctx.insert(
            "approval_source".to_string(),
            Value::String("scope_grant".to_string()),
        );
    }
    if mutating && !approved {
        if call_ctx.get("mission").map(py_truthy).unwrap_or(false) {
            return obj(vec![
                ("status", Value::String("needs_approval".to_string())),
                ("mutating", Value::Bool(true)),
                ("approval_mode", Value::String(approval_mode)),
                (
                    "summary",
                    Value::String(format!(
                        "{} ({})",
                        progress_label_or_label(&spec),
                        spec.name
                    )),
                ),
                (
                    "detail",
                    Value::String(format!("Mutating action requested for {}", spec.name)),
                ),
            ]);
        }
        // registry.py:439-440 — the retry re-executes with the ORIGINAL `args`,
        // not with `call_args`, so validator normalizations are re-applied.
        let inner_for_retry = Arc::clone(inner);
        let retry_name = spec.name.clone();
        let original_args: Option<Args> = args.cloned();
        let ctx_snapshot = call_ctx.clone();
        let retry: RetryFn = Box::new(move |item, ok| {
            if !ok {
                return Value::Bool(false);
            }
            let mut retry_ctx = ctx_snapshot.clone();
            retry_ctx.insert("approved".to_string(), Value::Bool(true));
            retry_ctx.insert(
                "approval_source".to_string(),
                decision_source_or_ui_click(item),
            );
            execute_inner(
                &inner_for_retry,
                &retry_name,
                original_args.as_ref(),
                Some(&retry_ctx),
            )
        });
        let mut parked = propose(
            inner.deps.approval_queue.as_deref(),
            &*inner.deps.approval_id_hex,
            &spec,
            &call_args,
            mutating,
            Some(retry),
            "",
            "",
        );
        parked.insert(
            "approval_mode".to_string(),
            Value::String(approval_mode.clone()),
        );
        emit(
            inner.deps.progress_bus.as_deref(),
            EmitEvent {
                kind: "approval".to_string(),
                step: progress_label_or_label(&spec).to_string(),
                detail: "Waiting for approval (confirm mode)".to_string(),
                pct: None,
                status: "waiting_approval".to_string(),
                meta: Some(obj(vec![
                    ("tool", Value::String(spec.name.clone())),
                    ("mutating", Value::Bool(true)),
                    ("approval_mode", Value::String(approval_mode.clone())),
                ])),
            },
        );
        return Value::Object(parked);
    }

    let step = progress_label_or_label(&spec).to_string();
    let t0 = (inner.deps.clock)();
    emit(
        inner.deps.progress_bus.as_deref(),
        EmitEvent {
            kind: "tool".to_string(),
            step: step.clone(),
            detail: format!("Running {}", spec.name),
            pct: Some(0),
            status: "working".to_string(),
            meta: Some(obj(vec![
                ("tool", Value::String(spec.name.clone())),
                ("mutating", Value::Bool(mutating)),
            ])),
        },
    );

    let handler_result = (spec.handler)(&mut call_args, &mut call_ctx);
    let mut result = match handler_result {
        Ok(Value::Object(map)) => Value::Object(map),
        Ok(other) => obj(vec![("result", other)]),
        Err(exc) => {
            let err = format!("{}: {}", exc.type_name, exc.message);
            emit(
                inner.deps.progress_bus.as_deref(),
                EmitEvent {
                    kind: "tool".to_string(),
                    step: step.clone(),
                    detail: err.clone(),
                    pct: None,
                    status: "error".to_string(),
                    meta: Some(obj(vec![
                        ("tool", Value::String(spec.name.clone())),
                        ("mutating", Value::Bool(mutating)),
                    ])),
                },
            );
            notify_incident(inner, &spec.name, &err, &call_args, &call_ctx);
            return obj(vec![
                ("error", Value::String(err)),
                ("code", Value::String("handler_exception".to_string())),
                ("tool", Value::String(spec.name.clone())),
            ]);
        }
    };

    let result_is_needs_approval = result
        .get("status")
        .map(|v| v == &Value::String("needs_approval".to_string()))
        .unwrap_or(false);
    if result_is_needs_approval && !approved {
        let handler_mutating = mutating;
        // registry.py:465 — `dict(result.get("approval_ctx") or {})`.
        let carry: Args = match result.get("approval_ctx") {
            Some(Value::Object(map)) if !map.is_empty() => map.clone(),
            _ => Args::new(),
        };
        // registry.py:466-470 — unreachable in practice (see module docs), but
        // ported verbatim rather than deleted.
        if handler_mutating && scope_allows(inner, &scope_key, handler_mutating) {
            let mut retry_ctx = call_ctx.clone();
            retry_ctx.insert("approved".to_string(), Value::Bool(true));
            retry_ctx.insert(
                "approval_source".to_string(),
                Value::String("scope_grant".to_string()),
            );
            for (key, value) in carry.iter() {
                retry_ctx.insert(key.clone(), value.clone());
            }
            return execute_inner(inner, &spec.name, Some(&call_args), Some(&retry_ctx));
        }
        if call_ctx.get("mission").map(py_truthy).unwrap_or(false) {
            return result;
        }

        let inner_for_retry = Arc::clone(inner);
        let retry_name = spec.name.clone();
        let retry_args = call_args.clone();
        let ctx_snapshot = call_ctx.clone();
        let carry_for_retry = carry.clone();
        let retry_handler: RetryFn = Box::new(move |item, ok| {
            if !ok {
                return Value::Null;
            }
            let mut retry_ctx = ctx_snapshot.clone();
            retry_ctx.insert("approved".to_string(), Value::Bool(true));
            retry_ctx.insert(
                "approval_source".to_string(),
                decision_source_or_ui_click(item),
            );
            // registry.py:478 — `**_carry` is spread last, so a carried
            // `approval_source` wins over the item's `decision_source`.
            for (key, value) in carry_for_retry.iter() {
                retry_ctx.insert(key.clone(), value.clone());
            }
            execute_inner(
                &inner_for_retry,
                &retry_name,
                Some(&retry_args),
                Some(&retry_ctx),
            )
        });
        let summary = py_str_or(result.get("summary"), "");
        let detail = py_str_or(
            first_truthy(&[result.get("detail"), result.get("diff")]),
            "",
        );
        let mut parked = propose(
            inner.deps.approval_queue.as_deref(),
            &*inner.deps.approval_id_hex,
            &spec,
            &call_args,
            handler_mutating,
            Some(retry_handler),
            &summary,
            &detail,
        );
        parked.insert(
            "approval_mode".to_string(),
            Value::String(approval_mode.clone()),
        );
        emit(
            inner.deps.progress_bus.as_deref(),
            EmitEvent {
                kind: "approval".to_string(),
                step: progress_label_or_label(&spec).to_string(),
                detail: "Waiting for approval (confirm mode)".to_string(),
                pct: None,
                status: "waiting_approval".to_string(),
                meta: Some(obj(vec![
                    ("tool", Value::String(spec.name.clone())),
                    ("mutating", Value::Bool(handler_mutating)),
                    ("approval_mode", Value::String(approval_mode.clone())),
                ])),
            },
        );
        return Value::Object(parked);
    }

    // registry.py:489-503 — verify-after-act. A `verify_after_act` callable can
    // only live on the spec here; a JSON context cannot carry a callable.
    if let Some(verify) = spec.verify.as_ref() {
        let has_error = result.get("error").map(py_truthy).unwrap_or(false);
        if !has_error {
            match verify(&mut call_args, &mut result, &mut call_ctx) {
                Ok(Some(vres)) => {
                    let vres_is_failed = match &vres {
                        Value::Object(map) => map.get("ok") == Some(&Value::Bool(false)),
                        _ => false,
                    };
                    let vres_error = match &vres {
                        Value::Object(map) => map.get("error").cloned(),
                        _ => None,
                    };
                    if let Value::Object(map) = &mut result {
                        map.insert("verification".to_string(), vres);
                        if vres_is_failed && !map.get("error").map(py_truthy).unwrap_or(false) {
                            map.insert(
                                "error".to_string(),
                                Value::String(py_str_or(
                                    vres_error.as_ref(),
                                    "Post-action verification failed.",
                                )),
                            );
                            map.insert(
                                "code".to_string(),
                                Value::String("verification_failed".to_string()),
                            );
                        }
                    }
                }
                Ok(None) => {}
                Err(exc) => {
                    let verify_error =
                        format!("Verification failed: {}: {}", exc.type_name, exc.message);
                    let verification = obj(vec![
                        ("ok", Value::Bool(false)),
                        ("error", Value::String(exc.message.clone())),
                    ]);
                    if let Value::Object(map) = &mut result {
                        map.insert("verification".to_string(), verification);
                        if !map.get("error").map(py_truthy).unwrap_or(false) {
                            map.insert("error".to_string(), Value::String(verify_error));
                            map.insert(
                                "code".to_string(),
                                Value::String("verification_failed".to_string()),
                            );
                        }
                    }
                }
            }
        }
    }

    // registry.py:505-507 — `spec.trimtok_kind or ctx["trimtok_kind"]`.
    let tk_kind = match &spec.trimtok_kind {
        Some(kind) if !kind.is_empty() => Some(Value::String(kind.clone())),
        _ => call_ctx.get("trimtok_kind").cloned(),
    };
    if let Some(kind) = tk_kind {
        if py_truthy(&kind) && inner.deps.trimtok_bridge.is_some() {
            result = fold_trimtok(inner.deps.trimtok_bridge.as_deref(), result, &py_str(&kind));
        }
    }

    let elapsed_ms = py_round1(((inner.deps.clock)() - t0) * 1000.0);
    let verification_failed = match result.get("verification") {
        Some(Value::Object(map)) => map.get("ok") == Some(&Value::Bool(false)),
        _ => false,
    };
    let has_error = result.get("error").map(py_truthy).unwrap_or(false);
    let ok_false = result.get("ok") == Some(&Value::Bool(false));
    if has_error || ok_false || verification_failed {
        let verification_error = match result.get("verification") {
            Some(Value::Object(map)) if verification_failed => map.get("error"),
            _ => None,
        };
        let err_msg = match first_truthy(&[result.get("error"), verification_error]) {
            Some(value) => py_str(value),
            None => "tool returned ok=False".to_string(),
        };
        emit(
            inner.deps.progress_bus.as_deref(),
            EmitEvent {
                kind: "tool".to_string(),
                step: step.clone(),
                detail: py_head(&err_msg, 200),
                pct: None,
                status: "error".to_string(),
                meta: Some(obj(vec![
                    ("tool", Value::String(spec.name.clone())),
                    ("mutating", Value::Bool(mutating)),
                    ("elapsed_ms", json_f64(elapsed_ms)),
                ])),
            },
        );
        if let Value::Object(map) = &mut result {
            if !map.get("code").map(py_truthy).unwrap_or(false) {
                map.insert(
                    "code".to_string(),
                    Value::String(policy_error_code(&err_msg)),
                );
            }
        }
        notify_incident(inner, &spec.name, &err_msg, &call_args, &call_ctx);
    } else {
        emit(
            inner.deps.progress_bus.as_deref(),
            EmitEvent {
                kind: "tool".to_string(),
                step: step.clone(),
                detail: format!("Finished {}", spec.name),
                pct: Some(100),
                status: "done".to_string(),
                meta: Some(obj(vec![
                    ("tool", Value::String(spec.name.clone())),
                    ("mutating", Value::Bool(mutating)),
                    ("elapsed_ms", json_f64(elapsed_ms)),
                ])),
            },
        );
    }
    result
}

/// `getattr(item, "decision_source", None) or "ui_click"`.
fn decision_source_or_ui_click(item: &ApprovalItem) -> Value {
    match &item.decision_source {
        Some(value) if py_truthy(value) => value.clone(),
        _ => Value::String("ui_click".to_string()),
    }
}

fn json_f64(value: f64) -> Value {
    serde_json::Number::from_f64(value)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}
