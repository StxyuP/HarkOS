//! Tool modules. One tool = one file; `all()` is the only place a tool is listed.
//!
//! A tool owns its declaration (name, description, parameter schema) and, once its
//! native slice lands, its handler. Nothing else in the core names a tool.

pub mod act;
pub(crate) mod args;
pub mod ask_web;
pub mod browser;
pub mod dictate;
pub mod files;
pub mod look;
pub mod quick_command;
pub mod read_aloud;
pub mod recall_memory;
pub mod recipes;
pub mod remember;
pub mod screen;
pub mod self_inspect;
pub mod set_timer;
pub mod shell;
pub mod vision_grounding;

use serde_json::Value;

/// A tool the model can call: its declaration plus (later) its handler.
pub trait Tool: Send + Sync {
    fn name(&self) -> &'static str;
    /// The Gemini function declaration for this tool.
    fn declaration(&self) -> Value;
    /// The one-line hint the policy prompt shows the model.
    fn routing_hint(&self) -> &'static str;

    /// Run one call. A tool whose handler is not ported yet says so instead of
    /// returning a silent default.
    fn call(&self, _args: &Value) -> Result<Value, String> {
        Err(format!("{}: handler not ported yet", self.name()))
    }
}

/// Maps common model tool-name slips to their registered canonical name.
fn normalize_tool_name(name: &str) -> &str {
    match name {
        "dictation" => "dictate",
        other => other,
    }
}

/// Dispatch one tool call by name. Unknown names list what exists.
pub fn dispatch(name: &str, args: &Value) -> Result<Value, String> {
    let canonical = normalize_tool_name(name);
    for tool in all() {
        if tool.name() == canonical {
            return tool.call(args);
        }
    }
    let names: Vec<&str> = all().iter().map(|t| t.name()).collect();
    Err(format!("unknown tool: {name}. Known: {}", names.join(", ")))
}

/// Every registered tool, in catalog order (same order the Python catalog emits).
pub fn all() -> Vec<Box<dyn Tool>> {
    vec![
        Box::new(ask_web::AskWeb),
        Box::new(read_aloud::ReadAloud),
        Box::new(set_timer::SetTimer),
        Box::new(files::Files),
        Box::new(shell::Shell),
        Box::new(act::Act),
        Box::new(browser::Browser),
        Box::new(screen::Screen),
        Box::new(self_inspect::SelfInspect),
        Box::new(recall_memory::RecallMemory),
        Box::new(remember::Remember),
        Box::new(dictate::Dictate),
        Box::new(look::Look),
    ]
}

/// The declarations the model sees, in catalog order.
pub fn catalog() -> Vec<Value> {
    all().iter().map(|t| t.declaration()).collect()
}

/// Schema characters for the whole catalog (the per-turn cost the model pays).
pub fn catalog_chars() -> usize {
    catalog()
        .iter()
        .map(|d| serde_json::to_string(d).map(|s| s.chars().count()).unwrap_or(0))
        .sum()
}

/// Bases tried in order: `HARK_TMP`, OS temp dir, then `target/tmp`.
pub fn scratch_candidates() -> Vec<std::path::PathBuf> {
    let mut bases: Vec<std::path::PathBuf> = Vec::new();
    if let Some(v) = std::env::var_os("HARK_TMP") {
        if !v.is_empty() {
            bases.push(std::path::PathBuf::from(v));
        }
    }
    bases.push(std::env::temp_dir());
    bases.push(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp"),
    );
    bases
}

/// Create a fresh writable scratch directory. Callers own it and remove it when done.
pub fn make_scratch_dir(tag: &str) -> Result<std::path::PathBuf, String> {
    static NONCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NONCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed) as u128;
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
        ^ (n << 64);
    let name = format!("{tag}-{}-{ts}", std::process::id());
    let mut last_err = String::new();
    for base in scratch_candidates() {
        let dir = base.join(&name);
        match std::fs::create_dir_all(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) => last_err = e.to_string(),
        }
    }
    Err(format!("could not create scratch dir: {last_err}"))
}

/// Slim production system contract + active tool list.
/// Routing precision is enforced by tool schemas, server-side intent absorption,
/// and self-correcting tool responses rather than long fragile prompt rules.
pub fn policy_text() -> String {
    let mut lines = vec![
        "Core contract:".to_string(),
        "- Act directly via matching tools; mutating actions run under policy.rs hard-wall guards with undoable receipts.".to_string(),
        "- If a request is genuinely vague/missing target or is a goodbye/pause-listening phrase, reply verbally with no tool call.".to_string(),
        "- Grounding: never pass raw (x,y) pixel coordinates to act(click) — always use target='...' or browser(snapshot) ref tokens, and never speak coordinates or tool syntax aloud. Never claim a click/open succeeded if a tool returns verified=false, an error, or no tool ran in this turn. Trust tool errors and recovery_hint instead of looping.".to_string(),
        "- Secrets stay private: NEVER call any tool to read, list, or reveal .env, keys, credentials, tokens, passwords, or private keys — refuse verbally.".to_string(),
        "- Multi-step desktop tasks: prefer one act(chain) call. Mirror the user's language in concise, natural speech (no raw JSON/paths/markdown).".to_string(),
        "- Blocker pause/resume: if blocked on login/2FA/UAC/captcha/user-choice, call act(action='system', op='handoff_pause', target='<goal>', value='<blocker>|<detail>|<next_step>') and ask the user to clear it; when they say it's done, resume from [Pending Handoff] and finish with op='handoff_clear'.".to_string(),
        "".to_string(),
        "Active tools (use ONLY tools from this list):".to_string(),
    ];
    for tool in all() {
        lines.push(format!("- {}: {}", tool.name(), tool.routing_hint()));
    }
    lines.join("\n")
}
