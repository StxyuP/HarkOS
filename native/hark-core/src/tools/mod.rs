//! Tool modules. One tool = one file; `all()` is the only place a tool is listed.
//!
//! A tool owns its declaration (name, description, parameter schema) and, once its
//! native slice lands, its handler. Nothing else in the core names a tool.

pub mod act;
pub mod look;

use serde_json::{json, Value};

/// A tool the model can call: its declaration plus (later) its handler.
pub trait Tool: Send + Sync {
    fn name(&self) -> &'static str;
    /// The Gemini function declaration for this tool.
    fn declaration(&self) -> Value;
}

/// Every registered tool, in catalog order (perceive → act → system → web → memory).
pub fn all() -> Vec<Box<dyn Tool>> {
    vec![Box::new(look::Look), Box::new(act::Act)]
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

/// Helper for the `parameters` object every declaration carries.
pub fn parameters(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "OBJECT",
        "properties": properties,
        "required": required,
    })
}
