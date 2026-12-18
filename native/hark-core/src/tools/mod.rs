//! Tool modules. One tool = one file; `all()` is the only place a tool is listed.
//!
//! A tool owns its declaration (name, description, parameter schema) and, once its
//! native slice lands, its handler. Nothing else in the core names a tool.

pub mod act;
pub mod ask_web;
pub mod browser;
pub mod dictate;
pub mod files;
pub mod look;
pub mod ps_bridge;
pub mod read_aloud;
pub mod recall_memory;
pub mod remember;
pub mod screen;
pub mod self_inspect;
pub mod set_timer;
pub mod shell;
pub mod vision_grounding;

use serde_json::{json, Value};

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

/// Dispatch one tool call by name. Unknown names list what exists.
pub fn dispatch(name: &str, args: &Value) -> Result<Value, String> {
    for tool in all() {
        if tool.name() == name {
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

/// The "Active tools" block of the policy prompt, generated from the catalog.
pub fn policy_text() -> String {
    let mut lines = vec!["Active tools (use ONLY tools from this list):".to_string()];
    for tool in all() {
        lines.push(format!("- {}: {}", tool.name(), tool.routing_hint()));
    }
    lines.join("
")
}

/// Helper for the `parameters` object every declaration carries.
#[allow(dead_code)]
pub fn parameters(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "OBJECT",
        "properties": properties,
        "required": required,
    })
}
