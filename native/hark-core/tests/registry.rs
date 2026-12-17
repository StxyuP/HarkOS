//! Executed-truth contract tests for the `registry` module.
//!
//! Every expected literal below was captured by importing the real Python
//! source (`hark/tools/registry.py`, with `PYTHONPATH` pointed at the repo's
//! `.devdeps`) and printing what it actually returned — never hand-derived.
//! The three probes that produced them are `probe1.py` (spec / registry /
//! secret scan / scope key / summary / detail / CPython text helpers),
//! `probe2.py` (ToolPipeline / `_propose` / `_fold_trimtok` / `_emit` /
//! `policy.error_code`) and `probe3.py` (JSON-string scan edge cases, the
//! handler-park `diff` fallback, `round`, float `repr`, `capitalize`, `strip`).
//!
//! Two deliberate environment facts are reproduced by the harness rather than
//! by the module:
//!
//! * the probe ran on Windows (`os.name == "nt"`), so `posix_only` specs are
//!   disabled; the platform-independent twin is asserted through
//!   `is_enabled_on`;
//! * `probe2.py` let the pipeline use the real `policy.secret_block_reason`
//!   default, which returned `None` for every argument set below; the tests
//!   inject a permissive checker, which is observably identical.

use hark_core::registry::*;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

// ---------------------------------------------------------------------------
// harness
// ---------------------------------------------------------------------------

fn args(pairs: Vec<(&str, Value)>) -> Args {
    let mut map = Args::new();
    for (key, value) in pairs {
        map.insert(key.to_string(), value);
    }
    map
}

fn ctx(pairs: Vec<(&str, Value)>) -> Ctx {
    args(pairs)
}

fn dump(value: &Value) -> String {
    serde_json::to_string(value).expect("serialisable")
}

fn ok_handler() -> Box<ToolHandler> {
    Box::new(|_a: &mut Args, _c: &mut Ctx| Ok(json!({"ok": true})))
}

fn spec(name: &str) -> ToolSpec {
    ToolSpec::new(name, "d", ok_handler(), "L")
}

fn handler(value: Value) -> Box<ToolHandler> {
    Box::new(move |_a: &mut Args, _c: &mut Ctx| Ok(value.clone()))
}

fn raising_handler(type_name: &'static str, message: &'static str) -> Box<ToolHandler> {
    Box::new(move |_a: &mut Args, _c: &mut Ctx| Err(PyError::new(type_name, message)))
}

/// Fresh mutating spec: `ToolSpec` owns boxed closures, so it is not `Clone`.
fn mutating_spec() -> ToolSpec {
    let mut tool = spec("t");
    tool.mutating = Mutating::Value(json!(true));
    tool
}

fn required_spec(keys: &[&str]) -> ToolSpec {
    let mut tool = spec("t");
    tool.required = keys.iter().map(|k| k.to_string()).collect();
    tool
}

fn never_checker() -> Box<SecretChecker> {
    Box::new(|_s: &str| -> Option<Value> { None })
}

fn hit_checker() -> Box<SecretChecker> {
    Box::new(|_s: &str| -> Option<Value> { Some(Value::String("HIT".to_string())) })
}

fn deps() -> PipelineDeps {
    PipelineDeps::new(
        never_checker(),
        Box::new(|| 0.0_f64),
        Box::new(|| "0123456789abcdef0123".to_string()),
    )
}

/// `('tool', 'L', 'Running t', 0, 'working', {'tool': 't'})` — the tuple shape
/// the probe recorded.
fn fmt_event(event: &EmitEvent) -> String {
    format!(
        "({}, {}, {}, {}, {}, {})",
        py_repr(&Value::String(event.kind.clone())),
        py_repr(&Value::String(event.step.clone())),
        py_repr(&Value::String(event.detail.clone())),
        match event.pct {
            Some(pct) => pct.to_string(),
            None => "None".to_string(),
        },
        py_repr(&Value::String(event.status.clone())),
        match &event.meta {
            Some(meta) => py_repr(meta),
            None => "None".to_string(),
        }
    )
}

#[derive(Clone)]
struct Bus {
    calls: Arc<Mutex<Vec<String>>>,
    panic_from: Option<usize>,
}

impl Bus {
    fn new() -> Self {
        Bus {
            calls: Arc::new(Mutex::new(Vec::new())),
            panic_from: None,
        }
    }
    fn panicking() -> Self {
        Bus {
            calls: Arc::new(Mutex::new(Vec::new())),
            panic_from: Some(1),
        }
    }
    fn recorded(&self) -> Vec<String> {
        self.calls.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl ProgressBus for Bus {
    fn emit(&self, event: &EmitEvent) {
        let should_panic = {
            let mut calls = self.calls.lock().unwrap();
            calls.push(fmt_event(event));
            self.panic_from.is_some_and(|limit| calls.len() >= limit)
        };
        if should_panic {
            panic!("bus exploded");
        }
    }
}

struct Queue {
    calls: Arc<Mutex<Vec<ProposeRequest>>>,
    callback: Arc<Mutex<Option<RetryFn>>>,
    item: ApprovalItem,
}

impl Queue {
    fn new(item: ApprovalItem) -> Self {
        Queue {
            calls: Arc::new(Mutex::new(Vec::new())),
            callback: Arc::new(Mutex::new(None)),
            item,
        }
    }
}

impl ApprovalQueue for Queue {
    fn propose(&self, request: ProposeRequest, callback: Option<RetryFn>) -> ApprovalItem {
        self.calls.lock().unwrap().push(request);
        *self.callback.lock().unwrap() = callback;
        self.item.clone()
    }
}

struct Scope {
    calls: Arc<Mutex<Vec<(String, bool)>>>,
    allowed: bool,
    panics: bool,
}

impl Scope {
    fn new(allowed: bool, panics: bool) -> Self {
        Scope {
            calls: Arc::new(Mutex::new(Vec::new())),
            allowed,
            panics,
        }
    }
    fn recorded(&self) -> Vec<(String, bool)> {
        self.calls.lock().unwrap().clone()
    }
}

impl ScopeStore for Scope {
    fn is_allowed(&self, scope_key: &str, mutating: bool) -> bool {
        self.calls
            .lock()
            .unwrap()
            .push((scope_key.to_string(), mutating));
        if self.panics {
            panic!("scope exploded");
        }
        self.allowed
    }
}

struct Bridge {
    calls: Arc<Mutex<Vec<(String, String)>>>,
    folded: Value,
    raises: bool,
}

impl Bridge {
    fn new(folded: Value) -> Self {
        Bridge {
            calls: Arc::new(Mutex::new(Vec::new())),
            folded,
            raises: false,
        }
    }
    fn raising() -> Self {
        Bridge {
            calls: Arc::new(Mutex::new(Vec::new())),
            folded: Value::Null,
            raises: true,
        }
    }
}

impl TrimtokBridge for Bridge {
    fn compress_output(&self, value: &str, kind: &str) -> Result<Value, PyError> {
        self.calls
            .lock()
            .unwrap()
            .push((value.to_string(), kind.to_string()));
        if self.raises {
            return Err(PyError::new("RuntimeError", "bridge exploded"));
        }
        Ok(self.folded.clone())
    }
}

fn run(
    name: &str,
    specs: Vec<ToolSpec>,
    call_args: Option<&Args>,
    call_ctx: Option<&Ctx>,
    configure: impl FnOnce(&mut PipelineDeps),
) -> Value {
    let mut registry = ToolRegistry::new();
    for spec in specs {
        registry.register(spec);
    }
    let mut pipeline_deps = deps();
    configure(&mut pipeline_deps);
    ToolPipeline::new(registry, pipeline_deps).execute(name, call_args, call_ctx)
}

fn run_plain(name: &str, specs: Vec<ToolSpec>, call_args: &Args, call_ctx: &Ctx) -> Value {
    run(name, specs, Some(call_args), Some(call_ctx), |_| {})
}

const PARKED_T: &str = "{\"status\":\"needs_approval\",\"approval_id\":\"apr_0123456789\",\"action\":\"t\",\"summary\":\"L (t)\",\"detail\":\"Mutating action requested for t (confirm mode)\",\"mutating\":true,\"scope_key\":\"t:mutating\",\"approval_mode\":\"confirm\"}";

// ---------------------------------------------------------------------------
// CPython text helpers
// ---------------------------------------------------------------------------

#[test]
fn py_str_and_repr_match_cpython() {
    assert_eq!(py_str(&Value::Bool(true)), "True");
    assert_eq!(py_str(&Value::Bool(false)), "False");
    assert_eq!(py_str(&Value::Null), "None");
    assert_eq!(py_str(&json!(1)), "1");
    assert_eq!(py_str(&json!(1.0)), "1.0");
    assert_eq!(py_str(&json!(0.1)), "0.1");
    assert_eq!(py_str(&json!(1e15)), "1000000000000000.0");
    assert_eq!(py_str(&json!(1e16)), "1e+16");
    assert_eq!(py_str(&json!(1e17)), "1e+17");
    assert_eq!(py_str(&json!(1e-4)), "0.0001");
    assert_eq!(py_str(&json!(1e-5)), "1e-05");
    assert_eq!(py_str(&json!(0.0001)), "0.0001");
    assert_eq!(py_str(&json!(1.5e300)), "1.5e+300");
    assert_eq!(py_str(&json!(-0.0)), "-0.0");
    assert_eq!(py_float_repr(f64::INFINITY), "inf");
    assert_eq!(py_float_repr(f64::NEG_INFINITY), "-inf");
    assert_eq!(py_float_repr(f64::NAN), "nan");
    assert_eq!(
        py_str(&json!(123456789012345678.0)),
        "1.2345678901234568e+17"
    );
    assert_eq!(py_str(&json!([1, "a", null, true])), "[1, 'a', None, True]");
    assert_eq!(py_str(&json!({"a": 1, "b": "x"})), "{'a': 1, 'b': 'x'}");
    assert_eq!(py_repr_str("it's"), "\"it's\"");
    assert_eq!(py_repr_str("say \"hi\""), "'say \"hi\"'");
    assert_eq!(py_repr_str("a\nb"), "'a\\nb'");
    assert_eq!(py_repr_str("a\u{1}b"), "'a\\x01b'");
    assert_eq!(py_repr_str("tab\there"), "'tab\\there'");
}

#[test]
fn py_float_repr_matches_cpython_edge_values() {
    assert_eq!(py_float_repr(0.0), "0.0");
    assert_eq!(py_float_repr(-0.0), "-0.0");
    assert_eq!(py_float_repr(1e22), "1e+22");
    assert_eq!(py_float_repr(1e23), "1e+23");
    assert_eq!(
        py_float_repr(1.7976931348623157e308),
        "1.7976931348623157e+308"
    );
    assert_eq!(py_float_repr(5e-324), "5e-324");
    assert_eq!(py_float_repr(1e-323), "1e-323");
    assert_eq!(py_float_repr(1234.5678), "1234.5678");
    assert_eq!(py_float_repr(0.30000000000000004), "0.30000000000000004");
    assert_eq!(py_float_repr(2.0), "2.0");
    assert_eq!(py_float_repr(100.0), "100.0");
}

#[test]
fn py_capitalize_lower_strip_and_split_match_cpython() {
    assert_eq!(py_capitalize("wRITE"), "Write");
    assert_eq!(py_capitalize("ÉCOLE"), "École");
    assert_eq!(py_capitalize("ßeta"), "Sseta");
    assert_eq!(py_capitalize(""), "");
    assert_eq!(py_capitalize("1abc"), "1abc");
    assert_eq!(py_capitalize("ﬁle"), "File");
    assert_eq!(py_capitalize("ΑΒΓ"), "Αβγ");
    assert_eq!(py_capitalize("  x  "), "  x  ");
    // CPython titlecases `ǆ` to `ǅ`; Rust has no titlecase table and yields
    // the uppercase `Ǆ`. Known, pinned divergence.
    assert_eq!(py_capitalize("ǆeta"), "Ǆeta");

    assert_eq!(py_lower("ABC"), "abc");
    assert_eq!(py_lower("İ"), "i̇");
    assert_eq!(py_lower("Σ"), "σ");
    assert_eq!(py_lower("ǅ"), "ǆ");

    assert_eq!(py_strip("\u{1c} a \u{1f}"), "a");
    assert_eq!(py_strip("\u{a0}x\u{a0}"), "x");
    assert_eq!(py_strip("\u{85}x\u{85}"), "x");
    assert_eq!(py_strip("x\u{2028}y"), "x\u{2028}y");

    // `\x1c` is a separator for CPython's split(), not for Rust's.
    assert_eq!(py_join_ws("a \t\n b \u{1c} c"), "a b c");
}

#[test]
fn py_round1_matches_cpython() {
    assert_eq!(py_round1(0.0), 0.0);
    assert_eq!(py_round1(1.0), 1.0);
    assert_eq!(py_round1(1.25), 1.2);
    assert_eq!(py_round1(1.35), 1.4);
    assert_eq!(py_round1(0.05), 0.1);
    assert_eq!(py_round1(1.05), 1.1);
    assert_eq!(py_round1(2.5), 2.5);
    assert_eq!(py_round1(0.15), 0.1);
    assert_eq!(py_round1(0.25), 0.2);
    assert_eq!(py_round1(1.45), 1.4);
    assert_eq!(py_round1(100.05), 100.0);
    assert_eq!(py_round1(123.456), 123.5);
    assert_eq!(py_round1(-1.25), -1.2);
    assert_eq!(py_round1(-0.05), -0.1);
    assert_eq!(py_round1(1e-09), 0.0);
    assert_eq!(py_round1(99999.95), 99999.9);
    assert_eq!(py_round1(0.049999), 0.0);
    assert_eq!(py_round1(0.0500001), 0.1);
    assert_eq!(py_round1(3.45), 3.5);
    assert_eq!(py_round1(2.25), 2.2);
    assert_eq!(py_round1(2.35), 2.4);
}

#[test]
fn py_slices_count_code_points() {
    let repeated = "abcdef".repeat(30);
    assert_eq!(py_head(&repeated, 5), "abcde");
    assert_eq!(py_tail(&repeated, 4), "cdef");
    assert_eq!(py_head("ทดสอบภาษาไทย", 3), "ทดส");
}

#[test]
fn py_truthy_matches_cpython() {
    assert!(!py_truthy(&json!(0)));
    assert!(!py_truthy(&json!(0.0)));
    assert!(!py_truthy(&json!("")));
    assert!(!py_truthy(&json!([])));
    assert!(!py_truthy(&json!({})));
    assert!(!py_truthy(&Value::Null));
    assert!(py_truthy(&json!("false")));
    assert!(py_truthy(&json!("0")));
    assert!(py_truthy(&json!(1)));
}

// ---------------------------------------------------------------------------
// ToolSpec
// ---------------------------------------------------------------------------

#[test]
fn declaration_matches_python() {
    assert_eq!(
        dump(&spec("t").declaration()),
        "{\"name\":\"t\",\"description\":\"d\"}"
    );

    let mut with_props = spec("t");
    with_props.properties = args(vec![("a", json!({"type": "STRING"}))]);
    with_props.required = vec!["a".to_string()];
    assert_eq!(
        dump(&with_props.declaration()),
        "{\"name\":\"t\",\"description\":\"d\",\"parameters\":{\"type\":\"OBJECT\",\"properties\":{\"a\":{\"type\":\"STRING\"}},\"required\":[\"a\"]}}"
    );

    let mut no_required = spec("t");
    no_required.properties = args(vec![("a", json!({"type": "STRING"}))]);
    assert_eq!(
        dump(&no_required.declaration()),
        "{\"name\":\"t\",\"description\":\"d\",\"parameters\":{\"type\":\"OBJECT\",\"properties\":{\"a\":{\"type\":\"STRING\"}}}}"
    );

    let mut required_without_props = spec("t");
    required_without_props.required = vec!["a".to_string()];
    assert_eq!(
        dump(&required_without_props.declaration()),
        "{\"name\":\"t\",\"description\":\"d\"}"
    );

    let mut empty_props = spec("t");
    empty_props.properties = Args::new();
    assert_eq!(
        dump(&empty_props.declaration()),
        "{\"name\":\"t\",\"description\":\"d\"}"
    );

    let mut empty_required = spec("t");
    empty_required.properties = args(vec![("a", json!(1))]);
    assert_eq!(
        dump(&empty_required.declaration()),
        "{\"name\":\"t\",\"description\":\"d\",\"parameters\":{\"type\":\"OBJECT\",\"properties\":{\"a\":1}}}"
    );
}

#[test]
fn is_enabled_matches_python() {
    let empty = Args::new();
    assert!(spec("t").is_enabled_on(&empty, false));

    let mut default_true = spec("t");
    default_true.setting = Some("s".to_string());
    assert!(default_true.is_enabled_on(&empty, false));

    let mut default_false = spec("t");
    default_false.setting = Some("s".to_string());
    default_false.default_enabled = false;
    assert!(!default_false.is_enabled_on(&empty, false));

    let mut setting = spec("t");
    setting.setting = Some("s".to_string());
    assert!(setting.is_enabled_on(&args(vec![("s", json!(true))]), false));
    assert!(!setting.is_enabled_on(&args(vec![("s", json!(false))]), false));
    assert!(!setting.is_enabled_on(&args(vec![("s", json!(0))]), false));
    assert!(!setting.is_enabled_on(&args(vec![("s", json!(""))]), false));
    assert!(!setting.is_enabled_on(&args(vec![("s", json!([]))]), false));
    assert!(!setting.is_enabled_on(&args(vec![("s", Value::Null)]), false));
    // A non-empty string is truthy even when it reads "false".
    assert!(setting.is_enabled_on(&args(vec![("s", json!("false"))]), false));

    let mut posix_only = spec("t");
    posix_only.posix_only = true;
    assert!(!posix_only.is_enabled_on(&empty, false));
    assert!(posix_only.is_enabled_on(&empty, true));

    let mut posix_only_setting = spec("t");
    posix_only_setting.posix_only = true;
    posix_only_setting.setting = Some("s".to_string());
    assert!(!posix_only_setting.is_enabled_on(&args(vec![("s", json!(true))]), false));
}

#[test]
fn resolve_mutating_matches_python() {
    let mut args_one = args(vec![("x", json!(1))]);
    let mut args_two = args(vec![("x", json!(2))]);
    let mut ctx = Ctx::new();

    assert!(!spec("t").resolve_mutating(&mut args_one, &mut ctx));

    let mut truthy = spec("t");
    truthy.mutating = Mutating::Value(json!(true));
    assert!(truthy.resolve_mutating(&mut args_one, &mut ctx));

    let mut resolver = spec("t");
    resolver.mutating = Mutating::Resolver(Box::new(|a: &mut Args, _c: &mut Ctx| {
        json!(a.get("x") == Some(&json!(1)))
    }));
    assert!(resolver.resolve_mutating(&mut args_one, &mut ctx));
    assert!(!resolver.resolve_mutating(&mut args_two, &mut ctx));

    let mut truthy_str = spec("t");
    truthy_str.mutating = Mutating::Value(json!("yes"));
    assert!(truthy_str.resolve_mutating(&mut args_one, &mut ctx));

    let mut falsy_str = spec("t");
    falsy_str.mutating = Mutating::Value(json!(""));
    assert!(!falsy_str.resolve_mutating(&mut args_one, &mut ctx));
}

// ---------------------------------------------------------------------------
// ToolRegistry
// ---------------------------------------------------------------------------

fn registry_fixture() -> ToolRegistry {
    let mut registry = ToolRegistry::new();
    registry.register(spec("alpha"));
    let mut beta = spec("beta");
    beta.setting = Some("b_set".to_string());
    beta.catalog_visible = false;
    registry.register(beta);
    let mut gamma = spec("gamma");
    gamma.setting = Some("g_set".to_string());
    registry.register(gamma);
    registry
}

#[test]
fn registry_matches_python() {
    let registry = registry_fixture();
    assert_eq!(registry.names(), vec!["alpha", "beta", "gamma"]);
    assert!(registry.get("nope").is_none());
    assert_eq!(registry.get("alpha").unwrap().name, "alpha");
    assert_eq!(
        registry
            .list_specs()
            .iter()
            .map(|s| s.name.clone())
            .collect::<Vec<_>>(),
        vec!["alpha", "beta", "gamma"]
    );

    assert_eq!(
        dump(&Value::Array(registry.catalog(None, false))),
        "[{\"name\":\"alpha\",\"description\":\"d\"},{\"name\":\"gamma\",\"description\":\"d\"}]"
    );
    assert_eq!(
        dump(&Value::Array(registry.catalog(None, true))),
        "[{\"name\":\"alpha\",\"description\":\"d\"},{\"name\":\"beta\",\"description\":\"d\"},{\"name\":\"gamma\",\"description\":\"d\"}]"
    );
    assert_eq!(
        dump(&Value::Array(registry.catalog(
            Some(&args(vec![("b_set", json!(true)), ("g_set", json!(false))])),
            false
        ))),
        "[{\"name\":\"alpha\",\"description\":\"d\"}]"
    );
    assert_eq!(
        dump(&Value::Array(registry.catalog(None, false))),
        "[{\"name\":\"alpha\",\"description\":\"d\"},{\"name\":\"gamma\",\"description\":\"d\"}]"
    );

    assert!(registry.disabled_tools(None).is_empty());
    assert_eq!(
        registry.disabled_tools(Some(&args(vec![
            ("b_set", json!(false)),
            ("g_set", json!(false))
        ]))),
        vec![("gamma".to_string(), "g_set".to_string())]
    );
    assert!(registry
        .disabled_tools(Some(&args(vec![("b_set", json!(false))])))
        .is_empty());
}

#[test]
fn re_registering_a_name_keeps_its_position() {
    let mut registry = registry_fixture();
    let mut replacement = spec("alpha");
    replacement.label = "A2".to_string();
    registry.register(replacement);
    assert_eq!(registry.names(), vec!["alpha", "beta", "gamma"]);
    assert_eq!(registry.get("alpha").unwrap().label, "A2");
}

// ---------------------------------------------------------------------------
// secret scanning
// ---------------------------------------------------------------------------

fn scan(pairs: Vec<(&str, Value)>, checker: &SecretChecker) -> Option<String> {
    scan_args_for_secrets(&args(pairs), checker)
}

fn echo_checker() -> Box<SecretChecker> {
    Box::new(|s: &str| -> Option<Value> { Some(Value::String(s.to_string())) })
}

#[test]
fn secret_scan_matches_python() {
    let hit = hit_checker();
    assert_eq!(scan(vec![], &*hit), None);
    assert_eq!(
        scan(vec![("path", json!("/tmp/x"))], &*hit).as_deref(),
        Some("HIT")
    );
    assert_eq!(scan(vec![("note", json!("hello"))], &*hit), None);
    assert_eq!(scan(vec![("note", json!("  hello  "))], &*hit), None);
    assert_eq!(scan(vec![("note", json!("   "))], &*hit), None);
    assert_eq!(
        scan(vec![("PATH", json!("x"))], &*hit).as_deref(),
        Some("HIT")
    );
    assert_eq!(
        scan(vec![("cmd", json!("ls"))], &*hit).as_deref(),
        Some("HIT")
    );
    assert_eq!(
        scan(vec![("note", json!("a\\b"))], &*hit).as_deref(),
        Some("HIT")
    );
    assert_eq!(
        scan(vec![("note", json!("a/b"))], &*hit).as_deref(),
        Some("HIT")
    );
    assert_eq!(
        scan(vec![("note", json!("my.ENVfile"))], &*hit).as_deref(),
        Some("HIT")
    );
    assert_eq!(
        scan(vec![("note", json!("MY.ENV"))], &*hit).as_deref(),
        Some("HIT")
    );

    for suffix in [
        ".pem",
        ".key",
        ".p12",
        ".pfx",
        "keys.json",
        "id_rsa",
        "id_ed25519",
    ] {
        let value = format!("x{suffix}");
        assert_eq!(
            scan(vec![("note", json!(value))], &*hit).as_deref(),
            Some("HIT"),
            "suffix {suffix}"
        );
    }
    assert_eq!(
        scan(vec![("note", json!("X.PEM"))], &*hit).as_deref(),
        Some("HIT")
    );
    assert_eq!(scan(vec![("note", json!("x.pem.bak"))], &*hit), None);

    assert_eq!(scan(vec![("path", json!("/x"))], &*never_checker()), None);
    let empty_reason = Box::new(|_s: &str| -> Option<Value> { Some(Value::String(String::new())) })
        as Box<SecretChecker>;
    assert_eq!(scan(vec![("path", json!("/x"))], &*empty_reason), None);
    let number_reason =
        Box::new(|_s: &str| -> Option<Value> { Some(json!(42)) }) as Box<SecretChecker>;
    assert_eq!(
        scan(vec![("path", json!("/x"))], &*number_reason).as_deref(),
        Some("Secret path is blocked.")
    );
    let zero_reason =
        Box::new(|_s: &str| -> Option<Value> { Some(json!(0)) }) as Box<SecretChecker>;
    assert_eq!(scan(vec![("path", json!("/x"))], &*zero_reason), None);

    assert_eq!(scan(vec![("path", json!(5))], &*hit), None);
    assert_eq!(scan(vec![("path", Value::Null)], &*hit), None);
    assert_eq!(scan(vec![("path", json!(true))], &*hit), None);

    assert_eq!(
        scan(vec![("a", json!({"path": "/x"}))], &*hit).as_deref(),
        Some("HIT")
    );
    assert_eq!(scan(vec![("a", json!({"note": "x"}))], &*hit), None);
    assert_eq!(
        scan(vec![("a", json!(["x", "/y"]))], &*hit).as_deref(),
        Some("HIT")
    );
    assert_eq!(
        scan(vec![("path", json!(["x", "y"]))], &*hit).as_deref(),
        Some("HIT")
    );

    let echo = echo_checker();
    assert_eq!(
        scan(vec![("a", json!(["/one", "/two"]))], &*echo).as_deref(),
        Some("/one")
    );
    // Insertion order decides which key reports first.
    assert_eq!(
        scan(vec![("b", json!("/bbb")), ("a", json!("/aaa"))], &*echo).as_deref(),
        Some("/bbb")
    );
}

#[test]
fn secret_scan_json_string_matches_python() {
    let hit = hit_checker();
    assert_eq!(
        scan(vec![("params", json!("{\"path\": \"/x\"}"))], &*hit).as_deref(),
        Some("HIT")
    );
    assert_eq!(
        scan(vec![("params", json!("{\"note\": \"x\"}"))], &*hit),
        None
    );
    assert_eq!(
        scan(vec![("arguments", json!("{\"path\": \"/x\"}"))], &*hit).as_deref(),
        Some("HIT")
    );
    assert_eq!(scan(vec![("params", json!("{not json}"))], &*hit), None);
    let echo = echo_checker();
    assert_eq!(scan(vec![("params", json!("{}"))], &*echo), None);
    assert_eq!(
        scan(vec![("params", json!("  {\"path\": \"/x\"}  "))], &*hit).as_deref(),
        Some("HIT")
    );
    assert_eq!(
        scan(
            vec![("params", json!("{\"p\": {\"path\": \"/x\"}}"))],
            &*hit
        )
        .as_deref(),
        Some("HIT")
    );
    assert_eq!(
        scan(vec![("PARAMS", json!("{\"path\": \"/x\"}"))], &*hit).as_deref(),
        Some("HIT")
    );

    // probe3: a parsed object returns early, so the outer path check never
    // runs — this checker would have fired on the raw `{...}` string.
    let brace_checker = Box::new(|s: &str| -> Option<Value> {
        if s.starts_with('{') {
            Some(Value::String("HIT".to_string()))
        } else {
            None
        }
    }) as Box<SecretChecker>;
    assert_eq!(
        scan(
            vec![("params", json!("{\"note\": \"x\"}"))],
            &*brace_checker
        ),
        None
    );
}

#[test]
fn secret_scan_json_string_quirks_from_probe3() {
    let echo = echo_checker();
    // Unparsable JSON falls through to the path check on the raw string.
    assert_eq!(
        scan(vec![("params", json!("{a/b}"))], &*echo).as_deref(),
        Some("{a/b}")
    );
    // A document that parses to a non-object also falls through.
    assert_eq!(
        scan(vec![("params", json!("{\"a/b\": 1} trailing"))], &*echo).as_deref(),
        Some("{\"a/b\": 1} trailing")
    );
    // A JSON string nested under a non-`params` key is checked verbatim.
    assert_eq!(
        scan(vec![("params", json!("{\"path\": \"/x\"}"))], &*echo).as_deref(),
        Some("/x")
    );
    assert_eq!(scan(vec![("params", json!("{"))], &*echo), None);
    assert_eq!(scan(vec![("params", json!("}"))], &*echo), None);
    // An array inside the parsed document is scanned element-wise.
    assert_eq!(
        scan(vec![("params", json!("{\"a\": [\"/x\"]}"))], &*echo).as_deref(),
        Some("/x")
    );
}

// ---------------------------------------------------------------------------
// derive_scope_key
// ---------------------------------------------------------------------------

#[test]
fn scope_key_files_matches_python() {
    let cases: Vec<(Args, &str)> = vec![
        (args(vec![]), "files:write:workspace"),
        (args(vec![("path", json!(""))]), "files:write:workspace"),
        (args(vec![("path", Value::Null)]), "files:write:workspace"),
        (args(vec![("path", json!("a.txt"))]), "files:write:_root_"),
        (
            args(vec![("path", json!("a.txt")), ("action", json!("READ"))]),
            "files:read:_root_",
        ),
        (
            args(vec![("path", json!("a.txt")), ("action", json!(" write "))]),
            "files: write :_root_",
        ),
        (
            args(vec![("path", json!("C:\\Users\\x\\file.txt"))]),
            "files:write:Users/x",
        ),
        (
            args(vec![("path", json!("C:/Users/x/file.txt"))]),
            "files:write:Users/x",
        ),
        (args(vec![("path", json!("/"))]), "files:write:_root_"),
        (args(vec![("path", json!("///"))]), "files:write:_root_"),
        (args(vec![("path", json!("a"))]), "files:write:_root_"),
        (args(vec![("path", json!("a/b/c"))]), "files:write:a/b"),
        (args(vec![("path", json!("  /a/b/c  "))]), "files:write:a/b"),
        (args(vec![("path", json!("c:/x"))]), "files:write:_root_"),
        (args(vec![("path", json!("C:"))]), "files:write:_root_"),
        (args(vec![("path", json!(123))]), "files:write:_root_"),
        (args(vec![("path", json!(true))]), "files:write:_root_"),
        (args(vec![("path", json!(["a"]))]), "files:write:_root_"),
        (
            args(vec![("path", json!("a/b")), ("action", Value::Null)]),
            "files:write:a",
        ),
        (
            args(vec![("path", json!("a/b")), ("action", json!(0))]),
            "files:write:a",
        ),
    ];
    for (case_args, expected) in cases {
        assert_eq!(
            derive_scope_key("files", &case_args),
            expected,
            "{case_args:?}"
        );
    }

    // Only the last 80 code points of the folder survive.
    let long = format!("{}/file.txt", "x".repeat(200));
    let expected = format!("files:write:{}", "x".repeat(80));
    assert_eq!(
        derive_scope_key("files", &args(vec![("path", json!(long))])),
        expected
    );

    let deep = format!("dir/{}/file.txt", "y".repeat(200));
    let expected = format!("files:write:{}", "y".repeat(80));
    assert_eq!(
        derive_scope_key("files", &args(vec![("path", json!(deep))])),
        expected
    );

    // Python coerces a non-dict `args` to `{}`; an empty map is identical.
    assert_eq!(
        derive_scope_key("files", &Args::new()),
        "files:write:workspace"
    );
}

#[test]
fn scope_key_browser_forge_shell_and_fallback_match_python() {
    assert_eq!(derive_scope_key("browser", &args(vec![])), "");
    assert_eq!(
        derive_scope_key("browser", &args(vec![("url", json!(""))])),
        ""
    );
    assert_eq!(
        derive_scope_key("browser", &args(vec![("url", json!("example.com"))])),
        ""
    );
    assert_eq!(
        derive_scope_key(
            "browser",
            &args(vec![("url", json!("https://Example.COM/path"))])
        ),
        "browser:interact:example.com"
    );
    assert_eq!(
        derive_scope_key(
            "browser",
            &args(vec![("url", json!("  https://example.com  "))])
        ),
        "browser:interact:example.com"
    );
    assert_eq!(
        derive_scope_key("browser", &args(vec![("url", json!("https://"))])),
        ""
    );
    assert_eq!(
        derive_scope_key("browser", &args(vec![("url", json!("http://a://b"))])),
        "browser:interact:a:"
    );
    assert_eq!(
        derive_scope_key(
            "browser",
            &args(vec![("url", json!("https://user:pw@host:8080/x"))])
        ),
        "browser:interact:user:pw@host:8080"
    );
    assert_eq!(
        derive_scope_key("browser", &args(vec![("url", json!("ftp://x/y"))])),
        "browser:interact:x"
    );
    assert_eq!(
        derive_scope_key("browser", &args(vec![("url", json!(5))])),
        ""
    );

    assert_eq!(derive_scope_key("forge", &args(vec![])), "");
    assert_eq!(
        derive_scope_key("forge", &args(vec![("action", json!("run"))])),
        ""
    );
    assert_eq!(
        derive_scope_key(
            "forge",
            &args(vec![("action", json!("RUN")), ("id", json!("ABC"))])
        ),
        "forge:run:abc"
    );
    assert_eq!(
        derive_scope_key(
            "forge",
            &args(vec![("action", json!(" run ")), ("id", json!(" AbC "))])
        ),
        "forge:run:abc"
    );
    assert_eq!(
        derive_scope_key(
            "forge",
            &args(vec![("action", json!("list")), ("id", json!("x"))])
        ),
        ""
    );
    assert_eq!(
        derive_scope_key(
            "forge",
            &args(vec![("action", json!("run")), ("id", json!(""))])
        ),
        ""
    );

    assert_eq!(derive_scope_key("shell", &args(vec![])), "shell:workspace");
    assert_eq!(
        derive_scope_key("shell", &args(vec![("command", json!("ls"))])),
        "shell:workspace"
    );

    assert_eq!(derive_scope_key("other", &args(vec![])), "other:mutating");
    assert_eq!(derive_scope_key("OTHER", &args(vec![])), "other:mutating");
    assert_eq!(
        derive_scope_key("  Mixed  ", &args(vec![])),
        "mixed:mutating"
    );
    assert_eq!(derive_scope_key("", &args(vec![])), ":mutating");
    assert_eq!(derive_scope_key("browser", &Args::new()), "");
}

// ---------------------------------------------------------------------------
// default summary / detail
// ---------------------------------------------------------------------------

#[test]
fn default_summary_matches_python() {
    let shell = spec("shell");
    assert_eq!(
        default_summary(&shell, &args(vec![("command", json!("  ls   -la  "))])),
        "Run: ls -la"
    );
    assert_eq!(
        default_summary(&shell, &args(vec![("command", json!("x".repeat(200)))])),
        format!("Run: {}", "x".repeat(120))
    );
    assert_eq!(
        default_summary(&shell, &args(vec![("command", json!("   "))])),
        "L (shell)"
    );
    assert_eq!(default_summary(&shell, &args(vec![])), "L (shell)");

    let files = spec("files");
    assert_eq!(
        default_summary(
            &files,
            &args(vec![("action", json!("write")), ("path", json!(" a.txt "))])
        ),
        "Write a.txt"
    );
    assert_eq!(
        default_summary(
            &files,
            &args(vec![("action", json!("wRITE")), ("path", json!("a.txt"))])
        ),
        "Write a.txt"
    );
    assert_eq!(
        default_summary(&files, &args(vec![("path", json!("a.txt"))])),
        "L (files)"
    );
    assert_eq!(
        default_summary(&files, &args(vec![("action", json!("write"))])),
        "L (files)"
    );
    assert_eq!(
        default_summary(
            &files,
            &args(vec![
                ("action", json!("write")),
                ("path", json!("p".repeat(200)))
            ])
        ),
        format!("Write {}", "p".repeat(134))
    );

    let browser = spec("browser");
    assert_eq!(
        default_summary(
            &browser,
            &args(vec![
                ("url", json!(" https://x ")),
                ("action", json!("click"))
            ])
        ),
        "Browser click: https://x"
    );
    assert_eq!(
        default_summary(&browser, &args(vec![("ref", json!("e12"))])),
        "Browser open: e12"
    );
    assert_eq!(
        default_summary(&browser, &args(vec![("tab", json!("1"))])),
        "Browser open: 1"
    );
    assert_eq!(default_summary(&browser, &args(vec![])), "L (browser)");
    assert_eq!(
        default_summary(&browser, &args(vec![("url", json!("u".repeat(200)))])),
        format!("Browser open: {}", "u".repeat(126))
    );

    let mut fallback = spec("zz");
    fallback.label = "LBL".to_string();
    assert_eq!(default_summary(&fallback, &args(vec![])), "LBL (zz)");
    fallback.progress_label = "PL".to_string();
    assert_eq!(default_summary(&fallback, &args(vec![])), "PL (zz)");
    fallback.progress_label = String::new();
    assert_eq!(default_summary(&fallback, &args(vec![])), "LBL (zz)");
}

#[test]
fn default_detail_matches_python() {
    let files = spec("files");
    assert_eq!(default_detail(&files, &args(vec![])), "");
    assert_eq!(
        default_detail(
            &files,
            &args(vec![("action", json!("write")), ("path", json!("a.txt"))])
        ),
        "write a.txt"
    );
    assert_eq!(
        default_detail(
            &files,
            &args(vec![
                ("action", json!("write")),
                ("path", json!("a.txt")),
                ("old", json!("o".repeat(500))),
                ("new", json!("n".repeat(500))),
            ])
        ),
        format!("write a.txt\n- {}\n+ {}", "o".repeat(400), "n".repeat(400))
    );
    assert_eq!(
        default_detail(
            &files,
            &args(vec![
                ("action", json!("edit")),
                ("path", json!("a.txt")),
                (
                    "edits",
                    json!([
                        {"old": "a", "new": "b"},
                        {"old": "c"},
                        {"new": "d"},
                        "notadict",
                        {"old": 0, "new": ""},
                        {"old": "e", "new": "f"},
                        {"old": "g", "new": "h"}
                    ])
                ),
            ])
        ),
        "edit a.txt\n- a\n+ b\n- c\n+ d"
    );
    assert_eq!(
        default_detail(
            &files,
            &args(vec![
                ("action", json!("edit")),
                ("path", json!("a.txt")),
                (
                    "edits",
                    json!([{"old": "o".repeat(300), "new": "n".repeat(300)}])
                ),
            ])
        ),
        format!("edit a.txt\n- {}\n+ {}", "o".repeat(200), "n".repeat(200))
    );
    assert_eq!(
        default_detail(
            &files,
            &args(vec![
                ("action", json!("edit")),
                ("path", json!("a")),
                ("edits", json!([])),
            ])
        ),
        "edit a"
    );
    assert_eq!(
        default_detail(
            &files,
            &args(vec![
                ("action", json!("edit")),
                ("path", json!("a")),
                ("edits", json!("x")),
            ])
        ),
        "edit a"
    );
    let truncated = default_detail(
        &files,
        &args(vec![
            ("action", json!("edit")),
            ("path", json!("a")),
            ("old", json!("o".repeat(400))),
            ("new", json!("n".repeat(400))),
            (
                "edits",
                Value::Array(
                    (0..5)
                        .map(|_| json!({"old": "x".repeat(200), "new": "y".repeat(200)}))
                        .collect(),
                ),
            ),
        ]),
    );
    assert_eq!(truncated.chars().count(), 1200);

    let shell = spec("shell");
    assert_eq!(
        default_detail(&shell, &args(vec![("command", json!(" ls   -la "))])),
        "Run: ls -la"
    );
    assert_eq!(
        default_detail(&shell, &args(vec![("command", json!("c".repeat(500)))])),
        format!("Run: {}", "c".repeat(400))
    );
    assert_eq!(
        default_detail(&shell, &args(vec![("command", json!("  "))])),
        "Mutating action requested for shell (confirm mode)"
    );
    assert_eq!(
        default_detail(&spec("zz"), &args(vec![])),
        "Mutating action requested for zz (confirm mode)"
    );
}

// ---------------------------------------------------------------------------
// propose / fold_trimtok / emit
// ---------------------------------------------------------------------------

#[test]
fn propose_matches_python() {
    let id_hex = || "0123456789abcdef0123".to_string();

    let mut files = spec("files");
    files.mutating = Mutating::Value(json!(true));
    let files_args = args(vec![("path", json!("a/b"))]);

    let parked = propose(None, &id_hex, &files, &files_args, true, None, "", "");
    assert_eq!(
        dump(&Value::Object(parked)),
        "{\"status\":\"needs_approval\",\"approval_id\":\"apr_0123456789\",\"action\":\"files\",\"summary\":\"L (files)\",\"detail\":\"a/b\",\"mutating\":true,\"scope_key\":\"files:write:a\"}"
    );

    let queue = Queue::new(ApprovalItem {
        id: Some(json!("QID")),
        decision_source: None,
    });
    let parked = propose(
        Some(&queue),
        &id_hex,
        &files,
        &files_args,
        true,
        None,
        "S",
        "D",
    );
    assert_eq!(
        dump(&Value::Object(parked)),
        "{\"status\":\"needs_approval\",\"approval_id\":\"QID\",\"action\":\"files\",\"summary\":\"S\",\"detail\":\"D\",\"mutating\":true,\"scope_key\":\"files:write:a\"}"
    );
    let recorded = queue.calls.lock().unwrap();
    assert_eq!(recorded[0].action, "files");
    assert_eq!(recorded[0].summary, "S");
    assert_eq!(recorded[0].detail, "D");
    assert!(recorded[0].mutating);
    assert_eq!(
        dump(&recorded[0].payload),
        "{\"tool\":\"files\",\"args\":{\"path\":\"a/b\"},\"scope_key\":\"files:write:a\"}"
    );

    let parked = propose(
        None,
        &id_hex,
        &spec("t"),
        &args(vec![]),
        false,
        None,
        "",
        "",
    );
    assert_eq!(
        dump(&Value::Object(parked)),
        "{\"status\":\"needs_approval\",\"approval_id\":\"apr_0123456789\",\"action\":\"t\",\"summary\":\"L (t)\",\"detail\":\"Mutating action requested for t (confirm mode)\",\"mutating\":false,\"scope_key\":\"t:mutating\"}"
    );

    let parked = propose(
        None,
        &id_hex,
        &spec("shell"),
        &args(vec![("command", json!("ls"))]),
        true,
        None,
        "",
        "",
    );
    assert_eq!(
        dump(&Value::Object(parked)),
        "{\"status\":\"needs_approval\",\"approval_id\":\"apr_0123456789\",\"action\":\"shell\",\"summary\":\"Run: ls\",\"detail\":\"Run: ls\",\"mutating\":true,\"scope_key\":\"shell:workspace\"}"
    );

    // An item without an `id` yields the empty string, not "None".
    let queue = Queue::new(ApprovalItem::default());
    let parked = propose(
        Some(&queue),
        &id_hex,
        &spec("t"),
        &args(vec![]),
        true,
        None,
        "",
        "",
    );
    assert_eq!(parked.get("approval_id").unwrap(), &json!(""));
}

#[test]
fn fold_trimtok_matches_python() {
    let bridge = Bridge::new(json!({"text": "Z"}));

    assert_eq!(
        dump(&fold_trimtok(None, json!({"output": "x"}), "k")),
        "{\"output\":\"x\"}"
    );
    assert_eq!(
        fold_trimtok(Some(&bridge), json!("notadict"), "k"),
        json!("notadict")
    );
    assert_eq!(
        dump(&fold_trimtok(Some(&bridge), json!({"other": "x"}), "k")),
        "{\"other\":\"x\"}"
    );
    assert_eq!(
        dump(&fold_trimtok(Some(&bridge), json!({"output": 5}), "k")),
        "{\"output\":5}"
    );
}

#[test]
fn emit_matches_python() {
    let bus = Bus::new();
    emit(
        Some(&bus),
        EmitEvent {
            kind: "tool".to_string(),
            step: "step".to_string(),
            detail: "detail".to_string(),
            pct: None,
            status: "working".to_string(),
            meta: None,
        },
    );
    emit(
        Some(&bus),
        EmitEvent {
            kind: "tool".to_string(),
            step: "step".to_string(),
            detail: "detail".to_string(),
            pct: Some(100),
            status: "done".to_string(),
            meta: Some(json!({"a": 1})),
        },
    );
    assert_eq!(
        bus.recorded(),
        vec![
            "('tool', 'step', 'detail', None, 'working', None)",
            "('tool', 'step', 'detail', 100, 'done', {'a': 1})",
        ]
    );

    // A missing bus and an exploding bus are both silent.
    emit(
        None,
        EmitEvent {
            kind: "tool".to_string(),
            step: "step".to_string(),
            detail: "detail".to_string(),
            pct: None,
            status: "working".to_string(),
            meta: None,
        },
    );
    let exploding = Bus::panicking();
    emit(
        Some(&exploding),
        EmitEvent {
            kind: "tool".to_string(),
            step: "step".to_string(),
            detail: "detail".to_string(),
            pct: None,
            status: "working".to_string(),
            meta: None,
        },
    );
    assert_eq!(exploding.recorded().len(), 1);
}

// ---------------------------------------------------------------------------
// policy error codes
// ---------------------------------------------------------------------------

#[test]
fn policy_error_code_matches_python() {
    // probe2.py + probe4.py executed hark.core.policy.error_code (policy.py:48-54).
    assert_eq!(policy_error_code(""), "unknown");
    assert_eq!(policy_error_code("no such file"), "not_found");
    assert_eq!(policy_error_code("outside the workspace"), "path_refused");
    assert_eq!(policy_error_code("requires: path"), "missing_arg");
    assert_eq!(policy_error_code("must be a number"), "invalid_arg");
    assert_eq!(policy_error_code("timed out"), "timeout");
    assert_eq!(policy_error_code("needs_approval"), "needs_approval");
    assert_eq!(policy_error_code("some random failure"), "tool_error");
    assert_eq!(policy_error_code("Is Required"), "missing_arg");
    assert_eq!(policy_error_code("unknown foo action"), "invalid_arg");
    assert_eq!(policy_error_code("no api key"), "unavailable");
    assert_eq!(policy_error_code("denied by user"), "path_refused");
    assert_eq!(policy_error_code("blocked path here"), "path_refused");

    // probe4.py — ordering and per-branch coverage of the verbatim _ERROR_CODES.
    assert_eq!(policy_error_code("unknown tool"), "tool_error");
    assert_eq!(policy_error_code("unknown op foo"), "invalid_arg");
    assert_eq!(policy_error_code("needs target"), "missing_arg");
    assert_eq!(policy_error_code("outside the perimeter"), "path_refused");
    assert_eq!(policy_error_code("not permitted"), "path_refused");
    assert_eq!(policy_error_code("no visible window"), "not_found");
    assert_eq!(policy_error_code("requires live browser"), "unavailable");
    assert_eq!(policy_error_code("took too long"), "timeout");
    assert_eq!(policy_error_code("requires approval"), "needs_approval");
    assert_eq!(policy_error_code("ui click"), "needs_approval");
    // first match wins: `denied` (path_refused) beats `not found` (not_found).
    assert_eq!(policy_error_code("denied and not found"), "path_refused");
    assert_eq!(policy_error_code("missing path"), "missing_arg");
    assert_eq!(policy_error_code("is empty"), "missing_arg");
    assert_eq!(policy_error_code("invalid direction"), "invalid_arg");
    assert_eq!(policy_error_code("must be one of"), "invalid_arg");
    assert_eq!(policy_error_code("no match"), "not_found");
    assert_eq!(policy_error_code("no engine"), "unavailable");
    // `unknown .*op` matches the "op" inside "nope".
    assert_eq!(policy_error_code("Unknown Tool: nope"), "invalid_arg");
    assert_eq!(policy_error_code("requires numbers"), "invalid_arg");
    assert_eq!(policy_error_code("pass a value"), "missing_arg");
    assert_eq!(policy_error_code("not available"), "unavailable");
    assert_eq!(policy_error_code("does not exist"), "not_found");
    assert_eq!(policy_error_code("unknown or stale"), "not_found");
    assert_eq!(policy_error_code("no local tts"), "unavailable");
    assert_eq!(
        policy_error_code("blocked path and requires:"),
        "path_refused"
    );
}

// ---------------------------------------------------------------------------
// ToolPipeline.execute
// ---------------------------------------------------------------------------

#[test]
fn unknown_and_disabled_tools_match_python() {
    let incidents: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&incidents);
    let result = run(
        "nope",
        vec![],
        Some(&args(vec![("x", json!(1))])),
        Some(&ctx(vec![("k", json!(2))])),
        |d| {
            d.incident_callback = Some(Box::new(move |tool, error, a, c| {
                sink.lock().unwrap().push(format!(
                    "({}, {}, {}, {})",
                    py_repr(&Value::String(tool.to_string())),
                    py_repr(&Value::String(error.to_string())),
                    py_repr(&Value::Object(a.clone())),
                    py_repr(&Value::Object(c.clone()))
                ));
            }));
        },
    );
    assert_eq!(
        dump(&result),
        "{\"error\":\"Unknown tool: nope\",\"code\":\"unknown_tool\"}"
    );
    assert_eq!(
        incidents.lock().unwrap().clone(),
        vec!["('nope', 'Unknown tool: nope', {'x': 1}, {'k': 2})"]
    );

    let mut disabled = spec("t");
    disabled.setting = Some("s".to_string());
    let result = run(
        "t",
        vec![disabled],
        Some(&args(vec![])),
        Some(&ctx(vec![])),
        |d| {
            d.settings_provider = SettingsProvider::Dict(args(vec![("s", json!(false))]));
        },
    );
    assert_eq!(
        dump(&result),
        "{\"error\":\"Tool 't' is disabled (s).\",\"code\":\"disabled\",\"tool\":\"t\"}"
    );

    let mut delegate = spec("t");
    delegate.setting = Some("s".to_string());
    delegate.delegate_gate = true;
    let result = run(
        "t",
        vec![delegate],
        Some(&args(vec![])),
        Some(&ctx(vec![])),
        |d| {
            d.settings_provider = SettingsProvider::Dict(args(vec![("s", json!(false))]));
        },
    );
    assert_eq!(dump(&result), "{\"ok\":true}");

    assert_eq!(
        dump(&run_plain(
            "t",
            vec![spec("t")],
            &args(vec![]),
            &ctx(vec![])
        )),
        "{\"ok\":true}"
    );
}

#[cfg(not(unix))]
#[test]
fn posix_only_specs_are_disabled_on_the_probe_platform() {
    let mut posix_only = spec("t");
    posix_only.posix_only = true;
    let result = run_plain("t", vec![posix_only], &args(vec![]), &ctx(vec![]));
    assert_eq!(
        dump(&result),
        "{\"error\":\"Tool 't' is disabled (None).\",\"code\":\"disabled\",\"tool\":\"t\"}"
    );
}

#[test]
fn secret_guard_matches_python() {
    let result = run(
        "t",
        vec![spec("t")],
        Some(&args(vec![("path", json!("/x"))])),
        Some(&ctx(vec![])),
        |d| {
            d.secret_checker = Box::new(|s: &str| -> Option<Value> {
                Some(Value::String(format!("BLOCKED:{s}")))
            });
        },
    );
    assert_eq!(
        dump(&result),
        "{\"error\":\"BLOCKED:/x\",\"code\":\"secret_blocked\",\"tool\":\"t\"}"
    );

    let result = run(
        "t",
        vec![spec("t")],
        Some(&args(vec![("note", json!("x"))])),
        Some(&ctx(vec![])),
        |d| {
            d.secret_checker = Box::new(|s: &str| -> Option<Value> {
                Some(Value::String(format!("BLOCKED:{s}")))
            });
        },
    );
    assert_eq!(dump(&result), "{\"ok\":true}");
}

#[test]
fn validate_hook_matches_python() {
    let cases: Vec<(&str, Box<ValidateHook>, &str)> = vec![
        (
            "error",
            Box::new(|_a, _c| Ok(json!({"error": "bad thing", "code": "invalid_arg"}))),
            "{\"error\":\"bad thing\",\"code\":\"invalid_arg\"}",
        ),
        (
            "error without code",
            Box::new(|_a, _c| Ok(json!({"error": "bad"}))),
            "{\"error\":\"bad\"}",
        ),
        ("none", Box::new(|_a, _c| Ok(Value::Null)), "{\"ok\":true}"),
        ("non-dict", Box::new(|_a, _c| Ok(json!("nope"))), "{\"ok\":true}"),
        (
            "dict without error",
            Box::new(|_a, _c| Ok(json!({"ok": true}))),
            "{\"ok\":true}",
        ),
        (
            "empty error",
            Box::new(|_a, _c| Ok(json!({"error": ""}))),
            "{\"ok\":true}",
        ),
        (
            "raises",
            Box::new(|_a, _c| Err(PyError::new("ValueError", "nope"))),
            "{\"error\":\"t validation failed: ValueError\",\"code\":\"invalid_arg\",\"tool\":\"t\"}",
        ),
    ];
    for (label, validate, expected) in cases {
        let mut tool = spec("t");
        tool.validate = Some(validate);
        assert_eq!(
            dump(&run_plain("t", vec![tool], &args(vec![]), &ctx(vec![]))),
            expected,
            "{label}"
        );
    }

    // The validator runs before the missing-required check and may normalize.
    let mut tool = spec("t");
    tool.required = vec!["action".to_string()];
    tool.validate = Some(Box::new(|a: &mut Args, _c: &mut Ctx| {
        a.entry("action".to_string()).or_insert(json!("map"));
        Ok(Value::Null)
    }));
    assert_eq!(
        dump(&run_plain("t", vec![tool], &args(vec![]), &ctx(vec![]))),
        "{\"ok\":true}"
    );
}

#[test]
fn missing_required_args_match_python() {
    let mut simple = spec("t");
    simple.required = vec!["a".to_string()];
    assert_eq!(
        dump(&run_plain("t", vec![required_spec(&["a"])], &args(vec![]), &ctx(vec![]))),
        "{\"error\":\"t requires: a.\",\"code\":\"missing_arg\",\"tool\":\"t\",\"accepted_keys\":[],\"given_keys\":[]}"
    );
    assert_eq!(
        dump(&run_plain(
            "t",
            vec![required_spec(&["a"])],
            &args(vec![("a", json!(""))]),
            &ctx(vec![])
        )),
        "{\"error\":\"t requires: a.\",\"code\":\"missing_arg\",\"tool\":\"t\",\"accepted_keys\":[],\"given_keys\":[\"a\"]}"
    );
    assert_eq!(
        dump(&run_plain(
            "t",
            vec![required_spec(&["a"])],
            &args(vec![("a", Value::Null)]),
            &ctx(vec![])
        )),
        "{\"error\":\"t requires: a.\",\"code\":\"missing_arg\",\"tool\":\"t\",\"accepted_keys\":[],\"given_keys\":[\"a\"]}"
    );
    // Falsy-but-present values satisfy the requirement.
    assert_eq!(
        dump(&run_plain(
            "t",
            vec![required_spec(&["a"])],
            &args(vec![("a", json!(0))]),
            &ctx(vec![])
        )),
        "{\"ok\":true}"
    );
    assert_eq!(
        dump(&run_plain(
            "t",
            vec![required_spec(&["a"])],
            &args(vec![("a", json!(false))]),
            &ctx(vec![])
        )),
        "{\"ok\":true}"
    );
    assert_eq!(
        dump(&run_plain(
            "t",
            vec![simple],
            &args(vec![("a", json!([]))]),
            &ctx(vec![])
        )),
        "{\"ok\":true}"
    );

    let mut with_props = spec("t");
    with_props.required = vec!["a".to_string()];
    with_props.properties = args(vec![("a", json!(1)), ("b", json!(2))]);
    assert_eq!(
        dump(&run_plain(
            "t",
            vec![with_props],
            &args(vec![("z", json!(1)), ("c", json!(2))]),
            &ctx(vec![])
        )),
        "{\"error\":\"t requires: a. Accepted keys: a, b.\",\"code\":\"missing_arg\",\"tool\":\"t\",\"accepted_keys\":[\"a\",\"b\"],\"given_keys\":[\"c\",\"z\"]}"
    );

    let mut multi = spec("t");
    multi.required = vec!["b".to_string(), "a".to_string()];
    assert_eq!(
        dump(&run_plain("t", vec![required_spec(&["b", "a"])], &args(vec![]), &ctx(vec![]))),
        "{\"error\":\"t requires: b, a.\",\"code\":\"missing_arg\",\"tool\":\"t\",\"accepted_keys\":[],\"given_keys\":[]}"
    );
    assert_eq!(
        dump(&run_plain(
            "t",
            vec![multi],
            &args(vec![("b", json!("x"))]),
            &ctx(vec![])
        )),
        "{\"error\":\"t requires: a.\",\"code\":\"missing_arg\",\"tool\":\"t\",\"accepted_keys\":[],\"given_keys\":[\"b\"]}"
    );

    let mut empty_props = spec("t");
    empty_props.required = vec!["a".to_string()];
    empty_props.properties = Args::new();
    assert_eq!(
        dump(&run_plain("t", vec![empty_props], &args(vec![]), &ctx(vec![]))),
        "{\"error\":\"t requires: a.\",\"code\":\"missing_arg\",\"tool\":\"t\",\"accepted_keys\":[],\"given_keys\":[]}"
    );
}

#[test]
fn approval_modes_match_python() {
    assert_eq!(
        dump(&run_plain(
            "t",
            vec![spec("t")],
            &args(vec![]),
            &ctx(vec![])
        )),
        "{\"ok\":true}"
    );
    assert_eq!(
        dump(&run_plain(
            "t",
            vec![mutating_spec()],
            &args(vec![]),
            &ctx(vec![])
        )),
        PARKED_T
    );

    let yolo = |mode: Value| {
        let tool = mutating_spec();
        run(
            "t",
            vec![tool],
            Some(&args(vec![])),
            Some(&ctx(vec![])),
            move |d| {
                d.settings_provider = SettingsProvider::Dict(args(vec![("approval_mode", mode)]));
            },
        )
    };
    assert_eq!(dump(&yolo(json!("yolo"))), "{\"ok\":true}");
    assert_eq!(dump(&yolo(json!(" YOLO "))), "{\"ok\":true}");
    assert_eq!(dump(&yolo(json!("nonsense"))), PARKED_T);
    assert_eq!(dump(&yolo(Value::Null)), PARKED_T);
    assert_eq!(dump(&yolo(json!(0))), PARKED_T);

    assert_eq!(
        dump(&run_plain(
            "t",
            vec![mutating_spec()],
            &args(vec![]),
            &ctx(vec![("approval_mode", json!("yolo"))])
        )),
        "{\"ok\":true}"
    );
    assert_eq!(
        dump(&run_plain(
            "t",
            vec![mutating_spec()],
            &args(vec![]),
            &ctx(vec![("approval_mode", json!("nope"))])
        )),
        PARKED_T
    );
    assert_eq!(
        dump(&run(
            "t",
            vec![mutating_spec()],
            Some(&args(vec![])),
            Some(&ctx(vec![("approval_mode", json!("confirm"))])),
            |d| {
                d.settings_provider =
                    SettingsProvider::Dict(args(vec![("approval_mode", json!("yolo"))]));
            }
        )),
        PARKED_T
    );

    assert_eq!(
        dump(&run_plain(
            "t",
            vec![mutating_spec()],
            &args(vec![]),
            &ctx(vec![("approved", json!(true))])
        )),
        "{\"ok\":true}"
    );
    assert_eq!(
        dump(&run_plain(
            "t",
            vec![mutating_spec()],
            &args(vec![]),
            &ctx(vec![("approved", json!(false))])
        )),
        PARKED_T
    );
    assert_eq!(
        dump(&run_plain(
            "t",
            vec![mutating_spec()],
            &args(vec![]),
            &ctx(vec![("approved", json!("yes"))])
        )),
        "{\"ok\":true}"
    );
    assert_eq!(
        dump(&run_plain(
            "t",
            vec![mutating_spec()],
            &args(vec![]),
            &ctx(vec![
                ("approved", json!(true)),
                ("approval_source", json!("voice")),
            ])
        )),
        "{\"ok\":true}"
    );

    assert_eq!(
        dump(&run_plain(
            "t",
            vec![mutating_spec()],
            &args(vec![]),
            &ctx(vec![("mission", json!("m1"))])
        )),
        "{\"status\":\"needs_approval\",\"mutating\":true,\"approval_mode\":\"confirm\",\"summary\":\"L (t)\",\"detail\":\"Mutating action requested for t\"}"
    );

    let mut labelled = mutating_spec();
    labelled.label = "LBL".to_string();
    labelled.progress_label = "PL".to_string();
    assert_eq!(
        dump(&run_plain(
            "t",
            vec![labelled],
            &args(vec![]),
            &ctx(vec![("mission", json!("m1"))])
        )),
        "{\"status\":\"needs_approval\",\"mutating\":true,\"approval_mode\":\"confirm\",\"summary\":\"PL (t)\",\"detail\":\"Mutating action requested for t\"}"
    );
    assert_eq!(
        dump(&run_plain(
            "t",
            vec![mutating_spec()],
            &args(vec![]),
            &ctx(vec![("mission", json!(""))])
        )),
        PARKED_T
    );
}

#[test]
fn yolo_injects_approval_into_the_handler_context() {
    let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let mut tool = spec("t");
    tool.mutating = Mutating::Value(json!(true));
    tool.handler = Box::new(move |a: &mut Args, c: &mut Ctx| {
        sink.lock().unwrap().push(format!(
            "args={} ctx={}",
            py_repr(&Value::Object(a.clone())),
            py_repr(&Value::Object(c.clone()))
        ));
        Ok(json!({"ok": true}))
    });
    let result = run(
        "t",
        vec![tool],
        Some(&args(vec![("x", json!(1))])),
        Some(&ctx(vec![("y", json!(2))])),
        |d| {
            d.settings_provider =
                SettingsProvider::Dict(args(vec![("approval_mode", json!("yolo"))]));
        },
    );
    assert_eq!(dump(&result), "{\"ok\":true}");
    assert_eq!(
        seen.lock().unwrap().clone(),
        vec!["args={'x': 1} ctx={'y': 2, 'approved': True, 'approval_source': 'auto_yolo'}"]
    );
}

#[test]
fn scope_store_matches_python() {
    let store = Scope::new(true, false);
    let result = run(
        "t",
        vec![mutating_spec()],
        Some(&args(vec![("path", json!("a/b"))])),
        Some(&ctx(vec![])),
        |d| {
            d.scope_store = Some(Box::new(Scope::new(true, false)));
        },
    );
    assert_eq!(dump(&result), "{\"ok\":true}");
    // The store really was consulted with the derived key.
    let denied = Scope::new(false, false);
    assert_eq!(
        dump(&run(
            "t",
            vec![mutating_spec()],
            Some(&args(vec![])),
            Some(&ctx(vec![])),
            |d| {
                d.scope_store = Some(Box::new(Scope::new(false, false)));
            }
        )),
        PARKED_T
    );
    assert_eq!(denied.recorded(), vec![]);

    let exploding = Scope::new(true, true);
    assert_eq!(
        dump(&run(
            "t",
            vec![mutating_spec()],
            Some(&args(vec![])),
            Some(&ctx(vec![])),
            |d| {
                d.scope_store = Some(Box::new(Scope::new(true, true)));
            }
        )),
        PARKED_T
    );
    assert_eq!(exploding.recorded(), vec![]);

    // A non-mutating tool never consults the store.
    let mut watched = spec("t");
    watched.mutating = Mutating::Value(json!(false));
    let result = run(
        "t",
        vec![watched],
        Some(&args(vec![])),
        Some(&ctx(vec![])),
        |d| {
            d.scope_store = Some(Box::new(Scope::new(true, false)));
        },
    );
    assert_eq!(dump(&result), "{\"ok\":true}");
    assert_eq!(store.recorded(), vec![]);
}

#[test]
fn scope_grant_consults_the_store_once_with_the_derived_key() {
    let calls: Arc<Mutex<Vec<(String, bool)>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&calls);
    let mut mutating = spec("t");
    mutating.mutating = Mutating::Value(json!(true));
    let result = run(
        "t",
        vec![mutating],
        Some(&args(vec![("path", json!("a/b"))])),
        Some(&ctx(vec![])),
        move |d| {
            struct Recording(Arc<Mutex<Vec<(String, bool)>>>);
            impl ScopeStore for Recording {
                fn is_allowed(&self, scope_key: &str, mutating: bool) -> bool {
                    self.0
                        .lock()
                        .unwrap()
                        .push((scope_key.to_string(), mutating));
                    true
                }
            }
            d.scope_store = Some(Box::new(Recording(sink)));
        },
    );
    assert_eq!(dump(&result), "{\"ok\":true}");
    assert_eq!(
        calls.lock().unwrap().clone(),
        vec![("t:mutating".to_string(), true)]
    );
}

#[test]
fn queue_parking_matches_python() {
    let mut files = spec("files");
    files.mutating = Mutating::Value(json!(true));
    files.properties = args(vec![("path", json!(1))]);
    files.required = vec!["path".to_string()];

    let bus = Bus::new();
    let result = run(
        "files",
        vec![files],
        Some(&args(vec![("path", json!("a/b"))])),
        Some(&ctx(vec![])),
        |d| {
            d.approval_queue = Some(Box::new(Queue::new(ApprovalItem {
                id: Some(json!("QID")),
                decision_source: None,
            })));
            d.progress_bus = Some(Box::new(bus.clone()));
        },
    );
    assert_eq!(
        dump(&result),
        "{\"status\":\"needs_approval\",\"approval_id\":\"QID\",\"action\":\"files\",\"summary\":\"L (files)\",\"detail\":\"a/b\",\"mutating\":true,\"scope_key\":\"files:write:a\",\"approval_mode\":\"confirm\"}"
    );
    assert_eq!(
        bus.recorded(),
        vec!["('approval', 'L', 'Waiting for approval (confirm mode)', None, 'waiting_approval', {'tool': 'files', 'mutating': True, 'approval_mode': 'confirm'})"]
    );

    let result = run(
        "t",
        vec![{
            let mut tool = spec("t");
            tool.mutating = Mutating::Value(json!(true));
            tool
        }],
        Some(&args(vec![])),
        Some(&ctx(vec![])),
        |d| {
            d.approval_queue = Some(Box::new(Queue::new(ApprovalItem {
                id: Some(json!("OBJID")),
                decision_source: None,
            })));
        },
    );
    assert_eq!(result.get("approval_id").unwrap(), &json!("OBJID"));

    let result = run(
        "t",
        vec![{
            let mut tool = spec("t");
            tool.mutating = Mutating::Value(json!(true));
            tool
        }],
        Some(&args(vec![])),
        Some(&ctx(vec![])),
        |d| {
            d.approval_queue = Some(Box::new(Queue::new(ApprovalItem::default())));
        },
    );
    assert_eq!(result.get("approval_id").unwrap(), &json!(""));
}

#[test]
fn pre_handler_retry_matches_python() {
    let queue = Arc::new(Queue::new(ApprovalItem {
        id: Some(json!("QID")),
        decision_source: None,
    }));
    let mut files = spec("files");
    files.mutating = Mutating::Value(json!(true));
    files.properties = args(vec![("path", json!(1))]);
    files.required = vec!["path".to_string()];
    files.handler = Box::new(|_a: &mut Args, c: &mut Ctx| {
        Ok(json!({
            "ok": true,
            "ctx_approved": c.get("approved").cloned().unwrap_or(Value::Null),
            "src": c.get("approval_source").cloned().unwrap_or(Value::Null),
        }))
    });

    let mut registry = ToolRegistry::new();
    registry.register(files);
    let mut pipeline_deps = deps();
    struct Shared(Arc<Queue>);
    impl ApprovalQueue for Shared {
        fn propose(&self, request: ProposeRequest, callback: Option<RetryFn>) -> ApprovalItem {
            self.0.propose(request, callback)
        }
    }
    pipeline_deps.approval_queue = Some(Box::new(Shared(Arc::clone(&queue))));
    let pipeline = ToolPipeline::new(registry, pipeline_deps);

    let first = pipeline.execute(
        "files",
        Some(&args(vec![("path", json!("a/b"))])),
        Some(&ctx(vec![])),
    );
    assert_eq!(
        dump(&first),
        "{\"status\":\"needs_approval\",\"approval_id\":\"QID\",\"action\":\"files\",\"summary\":\"L (files)\",\"detail\":\"a/b\",\"mutating\":true,\"scope_key\":\"files:write:a\",\"approval_mode\":\"confirm\"}"
    );

    let callback = queue
        .callback
        .lock()
        .unwrap()
        .take()
        .expect("callback stored");
    // A rejected approval returns `ok` itself, not a result dict.
    assert_eq!(
        callback(
            &ApprovalItem {
                id: Some(json!("QID")),
                decision_source: None
            },
            false
        ),
        json!(false)
    );
    assert_eq!(
        dump(&callback(
            &ApprovalItem {
                id: Some(json!("QID")),
                decision_source: None
            },
            true
        )),
        "{\"ok\":true,\"ctx_approved\":true,\"src\":\"ui_click\"}"
    );
    assert_eq!(
        dump(&callback(
            &ApprovalItem {
                id: Some(json!("X")),
                decision_source: Some(json!("voice")),
            },
            true
        )),
        "{\"ok\":true,\"ctx_approved\":true,\"src\":\"voice\"}"
    );
}

#[test]
fn handler_results_match_python() {
    let cases: Vec<(&str, Box<ToolHandler>, &str)> = vec![
        (
            "non-dict",
            handler(json!("plain")),
            "{\"result\":\"plain\"}",
        ),
        ("list", handler(json!([1, 2])), "{\"result\":[1,2]}"),
        ("none", handler(Value::Null), "{\"result\":null}"),
        (
            "raises",
            raising_handler("KeyError", "'missing'"),
            "{\"error\":\"KeyError: 'missing'\",\"code\":\"handler_exception\",\"tool\":\"t\"}",
        ),
        (
            "error result",
            handler(json!({"error": "outside the workspace"})),
            "{\"error\":\"outside the workspace\",\"code\":\"path_refused\"}",
        ),
        (
            "error with code",
            handler(json!({"error": "x", "code": "custom"})),
            "{\"error\":\"x\",\"code\":\"custom\"}",
        ),
        (
            "ok false",
            handler(json!({"ok": false})),
            "{\"ok\":false,\"code\":\"tool_error\"}",
        ),
        (
            "ok false with message",
            handler(json!({"ok": false, "error": "no such file"})),
            "{\"ok\":false,\"error\":\"no such file\",\"code\":\"not_found\"}",
        ),
        ("ok zero", handler(json!({"ok": 0})), "{\"ok\":0}"),
        ("ok null", handler(json!({"ok": null})), "{\"ok\":null}"),
        (
            "empty error",
            handler(json!({"error": ""})),
            "{\"error\":\"\"}",
        ),
        ("zero error", handler(json!({"error": 0})), "{\"error\":0}"),
    ];
    for (label, tool_handler, expected) in cases {
        let mut tool = spec("t");
        tool.handler = tool_handler;
        assert_eq!(
            dump(&run_plain("t", vec![tool], &args(vec![]), &ctx(vec![]))),
            expected,
            "{label}"
        );
    }
}

#[test]
fn handler_needs_approval_matches_python() {
    let mut parked = spec("t");
    parked.handler = handler(json!({"status": "needs_approval", "summary": "S", "detail": "D"}));
    assert_eq!(
        dump(&run_plain("t", vec![parked], &args(vec![]), &ctx(vec![]))),
        "{\"status\":\"needs_approval\",\"approval_id\":\"apr_0123456789\",\"action\":\"t\",\"summary\":\"S\",\"detail\":\"D\",\"mutating\":false,\"scope_key\":\"t:mutating\",\"approval_mode\":\"confirm\"}"
    );

    // An approved call returns the handler's dict untouched.
    let mut approved = spec("t");
    approved.handler = handler(json!({"status": "needs_approval"}));
    assert_eq!(
        dump(&run_plain(
            "t",
            vec![approved],
            &args(vec![]),
            &ctx(vec![("approved", json!(true))])
        )),
        "{\"status\":\"needs_approval\"}"
    );

    // A mission call returns the handler's dict untouched.
    let mut mission = spec("t");
    mission.handler = handler(json!({"status": "needs_approval", "summary": "S"}));
    assert_eq!(
        dump(&run_plain(
            "t",
            vec![mission],
            &args(vec![]),
            &ctx(vec![("mission", json!("m"))])
        )),
        "{\"status\":\"needs_approval\",\"summary\":\"S\"}"
    );

    // No summary/detail on the result: the defaults are used.
    let mut carry = spec("t");
    carry.handler = handler(json!({"status": "needs_approval", "approval_ctx": {"k": "v"}}));
    assert_eq!(
        dump(&run_plain("t", vec![carry], &args(vec![]), &ctx(vec![]))),
        "{\"status\":\"needs_approval\",\"approval_id\":\"apr_0123456789\",\"action\":\"t\",\"summary\":\"L (t)\",\"detail\":\"Mutating action requested for t (confirm mode)\",\"mutating\":false,\"scope_key\":\"t:mutating\",\"approval_mode\":\"confirm\"}"
    );

    // probe3: `detail` falls back to `diff`.
    let mut diff = spec("shell");
    diff.handler = handler(json!({"status": "needs_approval", "diff": "DIFF"}));
    assert_eq!(
        dump(&run_plain("shell", vec![diff], &args(vec![]), &ctx(vec![]))),
        "{\"status\":\"needs_approval\",\"approval_id\":\"apr_0123456789\",\"action\":\"shell\",\"summary\":\"L (shell)\",\"detail\":\"DIFF\",\"mutating\":false,\"scope_key\":\"shell:workspace\",\"approval_mode\":\"confirm\"}"
    );
}

#[test]
fn handler_needs_approval_scope_branch_is_unreachable() {
    // A mutating tool whose handler parks is granted by the store *before* the
    // handler runs, so the post-handler scope branch (registry.py:466-470) can
    // never fire: reaching it needs `not approved`, which needs a non-mutating
    // spec, which makes `handler_mutating` false.
    let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let mut tool = spec("t");
    tool.mutating = Mutating::Value(json!(true));
    tool.handler = Box::new(move |_a: &mut Args, c: &mut Ctx| {
        sink.lock()
            .unwrap()
            .push(py_repr(&Value::Object(c.clone())));
        if c.get("approved").map(py_truthy).unwrap_or(false) {
            Ok(json!({
                "ok": true,
                "approved": c.get("approved").cloned().unwrap_or(Value::Null),
                "src": c.get("approval_source").cloned().unwrap_or(Value::Null),
                "carry": c.get("k").cloned().unwrap_or(Value::Null),
            }))
        } else {
            Ok(json!({
                "status": "needs_approval",
                "approval_ctx": {"k": "v", "approval_source": "carry_src"},
            }))
        }
    });
    let result = run(
        "t",
        vec![tool],
        Some(&args(vec![])),
        Some(&ctx(vec![])),
        |d| {
            d.scope_store = Some(Box::new(Scope::new(true, false)));
        },
    );
    assert_eq!(
        dump(&result),
        "{\"ok\":true,\"approved\":true,\"src\":\"scope_grant\",\"carry\":null}"
    );
    assert_eq!(
        seen.lock().unwrap().clone(),
        vec!["{'approved': True, 'approval_source': 'scope_grant'}"]
    );
}

#[test]
fn handler_park_retry_matches_python() {
    let queue = Arc::new(Queue::new(ApprovalItem {
        id: Some(json!("QID")),
        decision_source: None,
    }));
    let mut tool = spec("shell");
    tool.handler = Box::new(|a: &mut Args, c: &mut Ctx| {
        if c.get("approved").map(py_truthy).unwrap_or(false) {
            Ok(json!({
                "ok": true,
                "approved": c.get("approved").cloned().unwrap_or(Value::Null),
                "src": c.get("approval_source").cloned().unwrap_or(Value::Null),
                "carry": c.get("k").cloned().unwrap_or(Value::Null),
                "args_seen": Value::Object(a.clone()),
            }))
        } else {
            Ok(json!({
                "status": "needs_approval",
                "approval_ctx": {"k": "v", "approval_source": "carry_src"},
            }))
        }
    });
    let mut registry = ToolRegistry::new();
    registry.register(tool);
    let mut pipeline_deps = deps();
    struct Shared(Arc<Queue>);
    impl ApprovalQueue for Shared {
        fn propose(&self, request: ProposeRequest, callback: Option<RetryFn>) -> ApprovalItem {
            self.0.propose(request, callback)
        }
    }
    pipeline_deps.approval_queue = Some(Box::new(Shared(Arc::clone(&queue))));
    let pipeline = ToolPipeline::new(registry, pipeline_deps);

    let first = pipeline.execute("shell", Some(&args(vec![])), Some(&ctx(vec![])));
    assert_eq!(
        dump(&first),
        "{\"status\":\"needs_approval\",\"approval_id\":\"QID\",\"action\":\"shell\",\"summary\":\"L (shell)\",\"detail\":\"Mutating action requested for shell (confirm mode)\",\"mutating\":false,\"scope_key\":\"shell:workspace\",\"approval_mode\":\"confirm\"}"
    );

    let callback = queue
        .callback
        .lock()
        .unwrap()
        .take()
        .expect("callback stored");
    // A rejected approval returns None here (unlike the pre-handler retry).
    assert_eq!(
        callback(
            &ApprovalItem {
                id: Some(json!("QID")),
                decision_source: None
            },
            false
        ),
        Value::Null
    );
    // The carried `approval_source` wins over the item's `decision_source`.
    assert_eq!(
        dump(&callback(
            &ApprovalItem {
                id: Some(json!("QID")),
                decision_source: Some(json!("voice")),
            },
            true
        )),
        "{\"ok\":true,\"approved\":true,\"src\":\"carry_src\",\"carry\":\"v\",\"args_seen\":{}}"
    );
}

#[test]
fn verify_hook_matches_python() {
    let cases: Vec<(&str, Box<ToolHandler>, Box<VerifyHook>, &str)> = vec![
        (
            "ok",
            handler(json!({"ok": true})),
            Box::new(|_a, _r, _c| Ok(Some(json!({"ok": true, "detail": "fine"})))),
            "{\"ok\":true,\"verification\":{\"ok\":true,\"detail\":\"fine\"}}",
        ),
        (
            "none",
            handler(json!({"ok": true})),
            Box::new(|_a, _r, _c| Ok(None)),
            "{\"ok\":true}",
        ),
        (
            "fail",
            handler(json!({"ok": true})),
            Box::new(|_a, _r, _c| Ok(Some(json!({"ok": false, "error": "postcondition"})))),
            "{\"ok\":true,\"verification\":{\"ok\":false,\"error\":\"postcondition\"},\"error\":\"postcondition\",\"code\":\"verification_failed\"}",
        ),
        (
            "fail without error",
            handler(json!({"ok": true})),
            Box::new(|_a, _r, _c| Ok(Some(json!({"ok": false})))),
            "{\"ok\":true,\"verification\":{\"ok\":false},\"error\":\"Post-action verification failed.\",\"code\":\"verification_failed\"}",
        ),
        (
            "ok zero is not a failure",
            handler(json!({"ok": true})),
            Box::new(|_a, _r, _c| Ok(Some(json!({"ok": 0})))),
            "{\"ok\":true,\"verification\":{\"ok\":0}}",
        ),
        (
            "non-dict",
            handler(json!({"ok": true})),
            Box::new(|_a, _r, _c| Ok(Some(json!("text")))),
            "{\"ok\":true,\"verification\":\"text\"}",
        ),
        (
            "skipped on error",
            handler(json!({"error": "boom", "code": "x"})),
            Box::new(|_a, _r, _c| Ok(Some(json!({"ok": true})))),
            "{\"error\":\"boom\",\"code\":\"x\"}",
        ),
        (
            "error result wins",
            handler(json!({"error": "boom", "code": "x"})),
            Box::new(|_a, _r, _c| Ok(Some(json!({"ok": false, "error": "v"})))),
            "{\"error\":\"boom\",\"code\":\"x\"}",
        ),
        (
            "raises",
            handler(json!({"ok": true})),
            Box::new(|_a, _r, _c| Err(PyError::new("TypeError", "bad verify"))),
            "{\"ok\":true,\"verification\":{\"ok\":false,\"error\":\"bad verify\"},\"error\":\"Verification failed: TypeError: bad verify\",\"code\":\"verification_failed\"}",
        ),
        (
            "raises on error result",
            handler(json!({"error": "boom", "code": "x"})),
            Box::new(|_a, _r, _c| Err(PyError::new("TypeError", "bad verify"))),
            "{\"error\":\"boom\",\"code\":\"x\"}",
        ),
        (
            "replaces existing key",
            handler(json!({"verification": {"ok": true}})),
            Box::new(|_a, _r, _c| Ok(Some(json!({"ok": true, "second": 1})))),
            "{\"verification\":{\"ok\":true,\"second\":1}}",
        ),
    ];
    for (label, tool_handler, verify, expected) in cases {
        let mut tool = spec("t");
        tool.handler = tool_handler;
        tool.verify = Some(verify);
        assert_eq!(
            dump(&run_plain("t", vec![tool], &args(vec![]), &ctx(vec![]))),
            expected,
            "{label}"
        );
    }
}

#[test]
fn trimtok_fold_matches_python() {
    let with_kind = |kind: &str, result: Value, bridge: Bridge| {
        let mut tool = spec("t");
        tool.trimtok_kind = Some(kind.to_string());
        tool.handler = handler(result);
        let calls = Arc::clone(&bridge.calls);
        let recorded = run(
            "t",
            vec![tool],
            Some(&args(vec![])),
            Some(&ctx(vec![])),
            move |d| {
                d.trimtok_bridge = Some(Box::new(bridge));
            },
        );
        let recorded_calls = calls.lock().unwrap().clone();
        (recorded, recorded_calls)
    };

    let (result, calls) = with_kind(
        "shell",
        json!({"output": "long text"}),
        Bridge::new(json!({"text": "FOLDED", "compressed": true})),
    );
    assert_eq!(
        dump(&result),
        "{\"output\":\"FOLDED\",\"_trimtok_folded\":true}"
    );
    assert_eq!(calls, vec![("long text".to_string(), "shell".to_string())]);

    let (result, _) = with_kind(
        "k",
        json!({"output": "x"}),
        Bridge::new(json!({"text": "F"})),
    );
    assert_eq!(dump(&result), "{\"output\":\"F\"}");

    let (result, _) = with_kind("k", json!({"stdout": "x"}), Bridge::new(json!("S")));
    assert_eq!(dump(&result), "{\"stdout\":\"S\"}");

    let (result, _) = with_kind("k", json!({"stdout": "x"}), Bridge::new(json!("")));
    assert_eq!(dump(&result), "{\"stdout\":\"x\"}");

    let (result, _) = with_kind("k", json!({"text": "x"}), Bridge::new(json!({"text": 5})));
    assert_eq!(dump(&result), "{\"text\":\"x\"}");

    let (result, _) = with_kind(
        "k",
        json!({"output": "a", "stdout": "b", "text": "c"}),
        Bridge::new(json!({"text": "Z", "compressed": true})),
    );
    assert_eq!(
        dump(&result),
        "{\"output\":\"Z\",\"stdout\":\"Z\",\"text\":\"Z\",\"_trimtok_folded\":true}"
    );

    let (result, _) = with_kind(
        "k",
        json!({"output": "", "stdout": "b"}),
        Bridge::new(json!({"text": "Z"})),
    );
    assert_eq!(dump(&result), "{\"output\":\"\",\"stdout\":\"Z\"}");

    let (result, _) = with_kind("k", json!({"output": "x"}), Bridge::raising());
    assert_eq!(dump(&result), "{\"output\":\"x\"}");

    // No bridge: nothing happens even with a kind.
    let mut tool = spec("t");
    tool.trimtok_kind = Some("k".to_string());
    tool.handler = handler(json!({"output": "x"}));
    assert_eq!(
        dump(&run_plain("t", vec![tool], &args(vec![]), &ctx(vec![]))),
        "{\"output\":\"x\"}"
    );

    // No kind: nothing happens even with a bridge.
    let mut tool = spec("t");
    tool.handler = handler(json!({"output": "x"}));
    assert_eq!(
        dump(&run(
            "t",
            vec![tool],
            Some(&args(vec![])),
            Some(&ctx(vec![])),
            |d| {
                d.trimtok_bridge = Some(Box::new(Bridge::new(json!({"text": "Z"}))));
            }
        )),
        "{\"output\":\"x\"}"
    );

    // The kind may come from the context, and it is stringified.
    let mut tool = spec("t");
    tool.handler = handler(json!({"output": "x"}));
    assert_eq!(
        dump(&run(
            "t",
            vec![{
                let mut second = spec("t");
                second.handler = handler(json!({"output": "x"}));
                second
            }],
            Some(&args(vec![])),
            Some(&ctx(vec![("trimtok_kind", json!("ctxk"))])),
            |d| {
                d.trimtok_bridge = Some(Box::new(Bridge::new(json!({"text": "Z"}))));
            }
        )),
        "{\"output\":\"Z\"}"
    );
    assert_eq!(
        dump(&run(
            "t",
            vec![tool],
            Some(&args(vec![])),
            Some(&ctx(vec![("trimtok_kind", json!(7))])),
            |d| {
                d.trimtok_bridge = Some(Box::new(Bridge::new(json!({"text": "Z"}))));
            }
        )),
        "{\"output\":\"Z\"}"
    );
}

#[test]
fn progress_emits_match_python() {
    let mut mutating = spec("t");
    mutating.mutating = Mutating::Value(json!(true));

    let bus = Bus::new();
    let result = run(
        "t",
        vec![mutating],
        Some(&args(vec![])),
        Some(&ctx(vec![("approved", json!(true))])),
        |d| {
            d.progress_bus = Some(Box::new(bus.clone()));
        },
    );
    assert_eq!(dump(&result), "{\"ok\":true}");
    assert_eq!(
        bus.recorded(),
        vec![
            "('tool', 'L', 'Running t', 0, 'working', {'tool': 't', 'mutating': True})",
            "('tool', 'L', 'Finished t', 100, 'done', {'tool': 't', 'mutating': True, 'elapsed_ms': 0.0})",
        ]
    );

    let mut erroring = spec("t");
    erroring.handler = handler(json!({"error": "no such file"}));
    let bus = Bus::new();
    let result = run(
        "t",
        vec![erroring],
        Some(&args(vec![])),
        Some(&ctx(vec![])),
        |d| {
            d.progress_bus = Some(Box::new(bus.clone()));
        },
    );
    assert_eq!(
        dump(&result),
        "{\"error\":\"no such file\",\"code\":\"not_found\"}"
    );
    assert_eq!(
        bus.recorded(),
        vec![
            "('tool', 'L', 'Running t', 0, 'working', {'tool': 't', 'mutating': False})",
            "('tool', 'L', 'no such file', None, 'error', {'tool': 't', 'mutating': False, 'elapsed_ms': 0.0})",
        ]
    );

    let mut parked = spec("t");
    parked.mutating = Mutating::Value(json!(true));
    let bus = Bus::new();
    let result = run(
        "t",
        vec![parked],
        Some(&args(vec![])),
        Some(&ctx(vec![])),
        |d| {
            d.progress_bus = Some(Box::new(bus.clone()));
        },
    );
    assert_eq!(dump(&result), PARKED_T);
    assert_eq!(
        bus.recorded(),
        vec!["('approval', 'L', 'Waiting for approval (confirm mode)', None, 'waiting_approval', {'tool': 't', 'mutating': True, 'approval_mode': 'confirm'})"]
    );

    // An exploding bus never changes the result.
    let result = run(
        "t",
        vec![spec("t")],
        Some(&args(vec![])),
        Some(&ctx(vec![])),
        |d| {
            d.progress_bus = Some(Box::new(Bus::panicking()));
        },
    );
    assert_eq!(dump(&result), "{\"ok\":true}");

    assert_eq!(
        dump(&run_plain(
            "t",
            vec![spec("t")],
            &args(vec![]),
            &ctx(vec![])
        )),
        "{\"ok\":true}"
    );
}

#[test]
fn settings_provider_matches_python() {
    let calls = Arc::new(Mutex::new(0_usize));
    let counter = Arc::clone(&calls);
    let mut mutating = spec("t");
    mutating.mutating = Mutating::Value(json!(true));
    let result = run(
        "t",
        vec![mutating_spec()],
        Some(&args(vec![])),
        Some(&ctx(vec![])),
        move |d| {
            d.settings_provider = SettingsProvider::Callable(Box::new(move || {
                *counter.lock().unwrap() += 1;
                Ok(args(vec![("approval_mode", json!("yolo"))]))
            }));
        },
    );
    assert_eq!(dump(&result), "{\"ok\":true}");
    // Once for the enabled check, once for the approval mode.
    assert_eq!(*calls.lock().unwrap(), 2);

    let result = run(
        "t",
        vec![mutating_spec()],
        Some(&args(vec![])),
        Some(&ctx(vec![])),
        |d| {
            d.settings_provider =
                SettingsProvider::Callable(Box::new(|| Err(PyError::new("RuntimeError", "nope"))));
        },
    );
    assert_eq!(dump(&result), PARKED_T);

    let result = run(
        "t",
        vec![mutating_spec()],
        Some(&args(vec![])),
        Some(&ctx(vec![])),
        |d| {
            d.settings_provider = SettingsProvider::Callable(Box::new(|| {
                Err(PyError::new("TypeError", "not a dict"))
            }));
        },
    );
    assert_eq!(dump(&result), PARKED_T);

    // A `settings` dict in the context wins over the provider.
    let result = run(
        "t",
        vec![mutating_spec()],
        Some(&args(vec![])),
        Some(&ctx(vec![("settings", json!({"approval_mode": "yolo"}))])),
        |d| {
            d.settings_provider =
                SettingsProvider::Dict(args(vec![("approval_mode", json!("confirm"))]));
        },
    );
    assert_eq!(dump(&result), "{\"ok\":true}");

    // A non-dict `settings` falls through to the provider.
    let result = run(
        "t",
        vec![mutating],
        Some(&args(vec![])),
        Some(&ctx(vec![("settings", json!("x"))])),
        |d| {
            d.settings_provider =
                SettingsProvider::Dict(args(vec![("approval_mode", json!("yolo"))]));
        },
    );
    assert_eq!(dump(&result), "{\"ok\":true}");
}

#[test]
fn incident_callback_failures_are_swallowed() {
    let calls: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&calls);
    let mut tool = spec("t");
    tool.handler = raising_handler("KeyError", "'missing'");
    let result = run(
        "t",
        vec![tool],
        Some(&args(vec![("x", json!(1))])),
        Some(&ctx(vec![("y", json!(2))])),
        move |d| {
            d.incident_callback = Some(Box::new(move |name, error, _a, _c| {
                sink.lock().unwrap().push(format!(
                    "({}, {})",
                    py_repr(&Value::String(name.to_string())),
                    py_repr(&Value::String(error.to_string()))
                ));
                panic!("incident exploded");
            }));
        },
    );
    assert_eq!(
        dump(&result),
        "{\"error\":\"KeyError: 'missing'\",\"code\":\"handler_exception\",\"tool\":\"t\"}"
    );
    assert_eq!(
        calls.lock().unwrap().clone(),
        vec!["('t', \"KeyError: 'missing'\")"]
    );
}

#[test]
fn pre_handler_retry_receives_the_original_args() {
    // probe3: the retry re-executes with `args`, not `call_args`, so a
    // validator normalization is applied a second time.
    let queue = Arc::new(Queue::new(ApprovalItem {
        id: Some(json!("QID")),
        decision_source: None,
    }));
    let mut tool = spec("files");
    tool.mutating = Mutating::Value(json!(true));
    tool.validate = Some(Box::new(|a: &mut Args, _c: &mut Ctx| {
        a.insert("injected".to_string(), json!(1));
        Ok(Value::Null)
    }));
    tool.handler = Box::new(|a: &mut Args, _c: &mut Ctx| {
        Ok(json!({"ok": true, "args": Value::Object(a.clone())}))
    });

    let mut registry = ToolRegistry::new();
    registry.register(tool);
    let mut pipeline_deps = deps();
    struct Shared(Arc<Queue>);
    impl ApprovalQueue for Shared {
        fn propose(&self, request: ProposeRequest, callback: Option<RetryFn>) -> ApprovalItem {
            self.0.propose(request, callback)
        }
    }
    pipeline_deps.approval_queue = Some(Box::new(Shared(Arc::clone(&queue))));
    let pipeline = ToolPipeline::new(registry, pipeline_deps);

    pipeline.execute(
        "files",
        Some(&args(vec![("path", json!("a/b"))])),
        Some(&ctx(vec![])),
    );
    // The proposal payload carries the *normalized* args.
    assert_eq!(
        dump(&queue.calls.lock().unwrap()[0].payload),
        "{\"tool\":\"files\",\"args\":{\"path\":\"a/b\",\"injected\":1},\"scope_key\":\"files:write:a\"}"
    );
    let callback = queue
        .callback
        .lock()
        .unwrap()
        .take()
        .expect("callback stored");
    let retried = callback(
        &ApprovalItem {
            id: Some(json!("QID")),
            decision_source: None,
        },
        true,
    );
    assert_eq!(
        dump(&retried),
        "{\"ok\":true,\"args\":{\"path\":\"a/b\",\"injected\":1}}"
    );
}
