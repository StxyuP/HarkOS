//! `self_inspect` — Check status or safe setting
//!
//! Declaration generated from the Python catalog by scripts/gen_rust_tool_modules.py;
//! keep the two byte-equal (scripts/rust_catalog_parity.py is the gate).

use super::Tool;
use serde_json::Value;
use std::path::PathBuf;

pub const ALLOWED_CONFIGURE_KEYS: [&str; 11] = [
    "primary_language",
    "turn_detection",
    "model",
    "voice",
    "persona",
    "screen_look",
    "deep_think_voice",
    "visual_widgets_mode",
    "project_root",
    "voice_approval",
    "browser_tools",
];

pub struct SelfInspect;

/// `config.json` next to the rest of hark's state: $HARK_HOME, else the temp dir.
fn settings_path() -> PathBuf {
    crate::state_dir().join("config.json")
}

/// Apply one allowlisted setting to the JSON settings file, keeping every other key.
fn configure_at(path: &std::path::Path, key: &str, value: &Value) -> Result<Value, String> {
    if !ALLOWED_CONFIGURE_KEYS.contains(&key) {
        return Ok(serde_json::json!({
            "error": format!("Setting '{key}' cannot be changed via self_inspect (secrets and fs_access_mode are forbidden)."),
            "allowed_keys": ALLOWED_CONFIGURE_KEYS,
        }));
    }
    if value.is_null() {
        return Err("value is required for self_inspect configure.".to_string());
    }
    let mut doc: Value = std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .filter(|v: &Value| v.is_object())
        .unwrap_or_else(|| serde_json::json!({}));
    let obj = doc.as_object_mut().expect("object");
    obj.insert(key.to_string(), value.clone());
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let body = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
    std::fs::write(path, body).map_err(|e| e.to_string())?;
    Ok(serde_json::json!({ "status": "updated", "key": key, "value": value }))
}

fn build_status_probe() -> Value {
    let integrity = crate::win32_native::process_integrity_level();
    let ocr_lang = {
        #[cfg(windows)]
        {
            crate::win_com::ocr_profile_language()
        }
        #[cfg(not(windows))]
        {
            String::new()
        }
    };
    let thai_ocr = ocr_lang.to_lowercase().starts_with("th");
    let mcp_schema = if std::env::var("HARK_MCP_SCHEMA")
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "scoped" | "intent" | "1"))
        .unwrap_or(false)
    {
        "scoped"
    } else {
        "legacy"
    };
    let allow_shell = std::env::var("HARK_MCP_ALLOW_SHELL")
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false);
    let mut out = serde_json::json!({
        "status": "ok",
        "core": "hark-core",
        "protocol": 1,
        "tools": super::all().len(),
        "catalog_chars": super::catalog_chars(),
        "integrity_level": integrity,
        "ocr_language": ocr_lang,
        "thai_ocr_installed": thai_ocr,
        "mcp_schema": mcp_schema,
        "allow_shell": allow_shell,
        "browser_driver": "win32_uia_native",
        "privacy_mask_enabled": crate::privacy_mask::is_enabled(),
        "private_allowlist_active": crate::privacy_mask::is_private_allowlist_active(),
    });
    if matches!(integrity, "Low" | "Untrusted") {
        if let Some(obj) = out.as_object_mut() {
            obj.insert(
                "integrity_warning".to_string(),
                serde_json::json!("Process is running at Low/Untrusted Integrity; Windows UIPI will block SetCursorPos, SendInput, and UIA. Fix folder/exe label with icacls /setintegritylevel Medium."),
            );
        }
    }
    out
}

impl Tool for SelfInspect {
    fn name(&self) -> &'static str {
        "self_inspect"
    }

    fn declaration(&self) -> Value {
        serde_json::from_str(r#"{"name": "self_inspect", "description": "Check Hark's own runtime status (tools, API quota, latency) or configure an allowlisted Hark setting (voice, persona/theme, language, turn_detection). Never use to search code or files in a project.", "parameters": {"type": "OBJECT", "properties": {"action": {"type": "STRING", "enum": ["status", "configure"]}, "key": {"type": "STRING"}, "value": {"type": "STRING"}}, "required": ["action"]}}"#).expect("static declaration")
    }

    fn routing_hint(&self) -> &'static str {
        "Hark's own status & settings: status (active tools, API quota เช็คโควต้า API, latency) or configure (change Hark persona/theme เปลี่ยน theme/persona, voice, primary_language, turn_detection, screen_look). Never use for searching code/files in a project (use files)."
    }

    fn call(&self, args: &Value) -> Result<Value, String> {
        let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("status");
        match action {
            "status" => Ok(build_status_probe()),
            "configure" => {
                let key = args.get("key").and_then(|v| v.as_str()).unwrap_or("").trim();
                if key.is_empty() {
                    return Err("key is required for self_inspect configure.".to_string());
                }
                let value = args.get("value").cloned().unwrap_or(Value::Null);
                configure_at(&settings_path(), key, &value)
            }
            other => Err(format!("self_inspect action must be 'status' or 'configure', got '{other}'")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // NOTE: std::env::temp_dir() is not writable for the test binary on this host
    // (Access is denied), so scratch dirs live under the crate's target/.
    fn tmp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp")
            .join(format!("hark-self-inspect-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("tmp dir");
        dir
    }

    #[test]
    fn configure_writes_only_the_allowlisted_key_and_keeps_the_rest() {
        let dir = tmp_dir("ok");
        let path = dir.join("config.json");
        std::fs::write(&path, r#"{"primary_language":"th","voice":"mika"}"#).unwrap();

        let out = configure_at(&path, "screen_look", &json!(true)).unwrap();
        assert_eq!(out["status"], "updated");
        assert_eq!(out["key"], "screen_look");

        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["screen_look"], json!(true));
        assert_eq!(saved["primary_language"], json!("th"), "other keys survive");
        assert_eq!(saved["voice"], json!("mika"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn configure_refuses_keys_outside_the_allowlist() {
        let dir = tmp_dir("deny");
        let path = dir.join("config.json");
        let out = configure_at(&path, "fs_access_mode", &json!("full")).unwrap();
        assert!(out["error"].as_str().unwrap().contains("cannot be changed"));
        assert!(!path.exists(), "nothing written for a forbidden key");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn configure_requires_a_value() {
        let dir = tmp_dir("novalue");
        let path = dir.join("config.json");
        assert!(configure_at(&path, "voice", &Value::Null).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dispatch_routes_configure_through_call() {
        let out = super::super::dispatch("self_inspect", &json!({"action": "configure"})).unwrap_err();
        assert!(out.contains("key is required"), "{out}");
        let bad = super::super::dispatch("self_inspect", &json!({"action": "bogus"})).unwrap_err();
        assert!(bad.contains("status") && bad.contains("configure"), "{bad}");
    }

    #[test]
    fn status_probe_reports_capability_fields() {
        let st = super::super::dispatch("self_inspect", &json!({"action": "status"})).expect("status");
        assert_eq!(st["status"], "ok");
        assert_eq!(st["browser_driver"], "win32_uia_native");
        assert!(!st["integrity_level"].as_str().unwrap_or("").is_empty(), "{st}");
        assert!(st["mcp_schema"].is_string());
        assert!(st["allow_shell"].is_boolean());
        assert!(st["thai_ocr_installed"].is_boolean());
        assert!(st["privacy_mask_enabled"].is_boolean());
        assert!(st["private_allowlist_active"].is_boolean());
    }
}
