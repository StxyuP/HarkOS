use super::*;

pub(super) const MAX_UPLOAD_FILES: usize = 20;

pub(super) fn js_quote(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".to_string())
}

pub(super) fn ref_selector(ref_index: i64) -> String {
    format!("[data-hark-ref=\"{ref_index}\"]")
}

// --- result contract (browser_contract.py) ---------------------------------

pub(super) fn completed_result(
    action: &str,
    target: i64,
    driver: &str,
    reported_ok: Option<bool>,
    effect_confirmed: bool,
    verification: Value,
) -> Value {
    let confirmed = effect_confirmed;
    let mut checks = match verification {
        Value::Object(m) => m,
        _ => serde_json::Map::new(),
    };
    checks.insert("command_completed".to_string(), json!(true));
    checks.insert("reported_ok".to_string(), json!(reported_ok));
    checks.insert("effect_confirmed".to_string(), json!(confirmed));
    checks.insert(
        "verification_level".to_string(),
        json!(if confirmed {
            "effect_confirmed"
        } else {
            "command_acknowledged"
        }),
    );
    let mut result = serde_json::Map::new();
    result.insert(
        "status".to_string(),
        json!(if action == "click" { "clicked" } else { "filled" }),
    );
    result.insert("driver".to_string(), json!(driver));
    result.insert("ref".to_string(), json!(target));
    result.insert(
        "outcome".to_string(),
        json!(if confirmed {
            "effect_confirmed"
        } else {
            "command_completed_unverified"
        }),
    );
    result.insert("dispatch_state".to_string(), json!("dispatched"));
    result.insert("retry_safe".to_string(), json!(false));
    result.insert("retryable".to_string(), json!(false));
    result.insert(
        "recovery_action".to_string(),
        json!(if confirmed { "none" } else { "snapshot_and_inspect" }),
    );
    result.insert("verification".to_string(), Value::Object(checks));
    if !confirmed {
        result.insert(
            "recovery_hint".to_string(),
            json!("The command completed but the page-level effect is not confirmed. Take a fresh snapshot and inspect the current page state; do not repeat the action automatically."),
        );
    }
    Value::Object(result)
}

/// `BrowserActionRejected.as_result()` wrapped by browser_dispatch's error prefix.
pub(super) fn rejected_result(action: &str, detail: &str, target: i64) -> Value {
    let mut result = serde_json::Map::new();
    result.insert(
        "error".to_string(),
        json!(format!(
            "browser {action} failed: BrowserActionRejected: {detail}"
        )),
    );
    result.insert(
        "code".to_string(),
        json!("browser_action_rejected_before_dispatch"),
    );
    result.insert("action".to_string(), json!(action));
    result.insert("outcome".to_string(), json!("rejected_before_dispatch"));
    result.insert("dispatch_state".to_string(), json!("not_dispatched"));
    result.insert("action_dispatched".to_string(), json!(false));
    result.insert("retry_safe".to_string(), json!(false));
    result.insert("retryable".to_string(), json!(false));
    result.insert("recovery_action".to_string(), json!("snapshot_and_inspect"));
    result.insert(
        "recovery_hint".to_string(),
        json!("No input was dispatched. Take a fresh snapshot, inspect the target and its current state, then make a new decision before acting."),
    );
    result.insert(
        "verification".to_string(),
        json!({
            "command_completed": false, "reported_ok": null, "effect_confirmed": false,
            "verification_level": "validation_rejected",
        }),
    );
    result.insert("driver".to_string(), json!("cdp"));
    result.insert("ref".to_string(), json!(target));
    Value::Object(result)
}

/// `BrowserActionOutcomeUnknown.as_result()` wrapped by browser_dispatch's error prefix.
pub(super) fn unknown_result(action: &str, detail: &str, target: i64) -> Value {
    let mut result = serde_json::Map::new();
    result.insert(
        "error".to_string(),
        json!(format!(
            "browser {action} failed: BrowserActionOutcomeUnknown: {action} outcome unknown: {detail}"
        )),
    );
    result.insert(
        "code".to_string(),
        json!("browser_action_outcome_unknown"),
    );
    result.insert("action".to_string(), json!(action));
    result.insert("outcome".to_string(), json!("unknown"));
    result.insert("dispatch_state".to_string(), json!("unknown"));
    result.insert("retry_safe".to_string(), json!(false));
    result.insert("retryable".to_string(), json!(false));
    result.insert("recovery_action".to_string(), json!("snapshot_and_inspect"));
    result.insert(
        "recovery_hint".to_string(),
        json!("The action may have completed before the error. Take a fresh snapshot and inspect the current page state; do not repeat the action automatically."),
    );
    result.insert(
        "verification".to_string(),
        json!({
            "command_completed": false, "reported_ok": null, "effect_confirmed": false,
            "verification_level": "unknown",
        }),
    );
    result.insert("driver".to_string(), json!("cdp"));
    result.insert("ref".to_string(), json!(target));
    Value::Object(result)
}

/// Python `BrowserSession._consumed`: refs are dead, take a fresh snapshot.
pub(super) fn consumed(mut result: Value) -> Value {
    if let Some(obj) = result.as_object_mut() {
        obj.insert("snapshot_consumed".to_string(), json!(true));
    }
    result
}

// --- page scripts (each carries a /*hark:<name>:<ref>*/ token the tests match) ---

pub(super) fn elem_probe_expr(ref_index: i64) -> String {
    format!(
        r#"(() => {{ /*hark:probe:{ref}*/ const el = document.querySelector({sel}); if (!el) return {{found: false}}; const r = el.getBoundingClientRect(); const a = el.getAttribute('aria-checked'); const checked = (typeof el.checked === 'boolean') ? !!el.checked : (a === 'true' ? true : (a === 'false' ? false : null)); return {{found: true, connected: !!el.isConnected, tag: (el.tagName || '').toLowerCase(), type: String(el.type || ''), role: String(el.getAttribute('role') || ''), readOnly: !!el.readOnly, disabled: !!el.disabled, contentEditable: !!el.isContentEditable, x: r.x + r.width / 2, y: r.y + r.height / 2, width: r.width, height: r.height, visible: !!(r.width > 0 && r.height > 0), checked: checked}}; }})()"#,
        ref = ref_index,
        sel = js_quote(&ref_selector(ref_index)),
    )
}

pub(super) fn focus_expr(ref_index: i64) -> String {
    format!(
        r#"(() => {{ /*hark:focus:{ref}*/ const el = document.querySelector({sel}); if (!el) return false; el.focus(); return true; }})()"#,
        ref = ref_index,
        sel = js_quote(&ref_selector(ref_index)),
    )
}

pub(super) fn focus_select_expr(ref_index: i64) -> String {
    format!(
        r#"(() => {{ /*hark:focus-select:{ref}*/ const el = document.querySelector({sel}); if (!el) return false; el.focus(); const tag = (el.tagName || '').toLowerCase(); if (tag === 'input' || tag === 'textarea') {{ if (typeof el.select === 'function') el.select(); else if (typeof el.setSelectionRange === 'function') el.setSelectionRange(0, String(el.value || '').length); }} else {{ const r = document.createRange(); r.selectNodeContents(el); const s = window.getSelection(); if (s) {{ s.removeAllRanges(); s.addRange(r); }} }} return true; }})()"#,
        ref = ref_index,
        sel = js_quote(&ref_selector(ref_index)),
    )
}

pub(super) fn value_expr(ref_index: i64) -> String {
    format!(
        r#"(() => {{ /*hark:value:{ref}*/ const el = document.querySelector({sel}); if (!el) return null; const v = (el.value !== undefined && el.value !== null) ? el.value : ((el.innerText !== undefined && el.innerText !== null) ? el.innerText : ''); return String(v); }})()"#,
        ref = ref_index,
        sel = js_quote(&ref_selector(ref_index)),
    )
}

pub(super) fn options_expr(ref_index: i64) -> String {
    format!(
        r#"(() => {{ /*hark:options:{ref}*/ const el = document.querySelector({sel}); if (!el) return []; return Array.from(el.options || []).map(o => ({{value: String(o.value ?? ''), label: String(o.label ?? o.text ?? '').trim(), disabled: !!o.disabled}})); }})()"#,
        ref = ref_index,
        sel = js_quote(&ref_selector(ref_index)),
    )
}

pub(super) fn set_select_value_expr(ref_index: i64, value: &str) -> String {
    format!(
        r#"(() => {{ /*hark:set-value:{ref}*/ const el = document.querySelector({sel}); if (!el) return false; el.value = {val}; el.dispatchEvent(new Event('input', {{bubbles: true}})); el.dispatchEvent(new Event('change', {{bubbles: true}})); return true; }})()"#,
        ref = ref_index,
        sel = js_quote(&ref_selector(ref_index)),
        val = js_quote(value),
    )
}

pub(super) fn upload_kind_expr(ref_index: i64) -> String {
    format!(
        r#"(() => {{ /*hark:upload-kind:{ref}*/ const el = document.querySelector({sel}); if (!el) return ''; return [el.tagName.toLowerCase(), el.type || '', el.disabled ? 'dis' : '', el.multiple ? 'multi' : '', el.accept || ''].join('|'); }})()"#,
        ref = ref_index,
        sel = js_quote(&ref_selector(ref_index)),
    )
}

pub(super) fn files_expr(ref_index: i64) -> String {
    format!(
        r#"(() => {{ /*hark:files:{ref}*/ const el = document.querySelector({sel}); if (!el) return []; return Array.from(el.files || []).map(f => String(f.name || '')); }})()"#,
        ref = ref_index,
        sel = js_quote(&ref_selector(ref_index)),
    )
}

// --- ref resolution ---------------------------------------------------------

#[derive(Debug, Clone)]
pub(super) struct RefElement {
    pub(super) tag: String,
    pub(super) etype: String,
    pub(super) role: String,
    pub(super) read_only: bool,
    pub(super) disabled: bool,
    pub(super) content_editable: bool,
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) width: f64,
    pub(super) height: f64,
    pub(super) visible: bool,
    pub(super) checked: Option<bool>,
}

pub(super) fn ref_element_from_probe(v: &Value) -> Option<RefElement> {
    if v.get("found").and_then(|x| x.as_bool()) != Some(true) {
        return None;
    }
    if v.get("connected").and_then(|x| x.as_bool()) == Some(false) {
        return None;
    }
    Some(RefElement {
        tag: v
            .get("tag")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        etype: v
            .get("type")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        role: v
            .get("role")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        read_only: v.get("readOnly").and_then(|x| x.as_bool()).unwrap_or(false),
        disabled: v.get("disabled").and_then(|x| x.as_bool()).unwrap_or(false),
        content_editable: v
            .get("contentEditable")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
        x: v.get("x").and_then(|x| x.as_f64()).unwrap_or(0.0),
        y: v.get("y").and_then(|x| x.as_f64()).unwrap_or(0.0),
        width: v.get("width").and_then(|x| x.as_f64()).unwrap_or(0.0),
        height: v.get("height").and_then(|x| x.as_f64()).unwrap_or(0.0),
        visible: v.get("visible").and_then(|x| x.as_bool()).unwrap_or(false),
        checked: v.get("checked").and_then(|x| x.as_bool()),
    })
}

const PROBE_NODE_FN: &str = "function() { const el = this; if (!el || !el.getBoundingClientRect) return {found: false}; const r = el.getBoundingClientRect(); const a = el.getAttribute ? el.getAttribute('aria-checked') : null; const checked = (typeof el.checked === 'boolean') ? !!el.checked : (a === 'true' ? true : (a === 'false' ? false : null)); return {found: true, connected: !!el.isConnected, tag: (el.tagName || '').toLowerCase(), type: String(el.type || ''), role: String((el.getAttribute && el.getAttribute('role')) || ''), readOnly: !!el.readOnly, disabled: !!el.disabled, contentEditable: !!el.isContentEditable, x: r.x + r.width / 2, y: r.y + r.height / 2, width: r.width, height: r.height, visible: !!(r.width > 0 && r.height > 0), checked: checked}; }";
const FOCUS_NODE_FN: &str = "function() { if (!this || typeof this.focus !== 'function') return false; this.focus(); return true; }";
const FOCUS_SELECT_NODE_FN: &str = "function() { const el = this; if (!el || typeof el.focus !== 'function') return false; el.focus(); const tag = (el.tagName || '').toLowerCase(); if (tag === 'input' || tag === 'textarea') { if (typeof el.select === 'function') el.select(); else if (typeof el.setSelectionRange === 'function') el.setSelectionRange(0, String(el.value || '').length); } else { const r = document.createRange(); r.selectNodeContents(el); const s = window.getSelection(); if (s) { s.removeAllRanges(); s.addRange(r); } } return true; }";
const VALUE_NODE_FN: &str = "function() { const el = this; if (!el) return null; const v = (el.value !== undefined && el.value !== null) ? el.value : ((el.innerText !== undefined && el.innerText !== null) ? el.innerText : ''); return String(v); }";

/// Runs a JS function on a Shadow-DOM/AXTree element via CDP `DOM.resolveNode` + `Runtime.callFunctionOn`.
fn call_on_backend_node(cdp: &mut Cdp, backend_node_id: i64, fn_decl: &str) -> Result<Value, String> {
    let resolved = cdp.call("DOM.resolveNode", json!({"backendNodeId": backend_node_id}))?;
    let Some(obj_id) = resolved
        .get("object")
        .and_then(|o| o.get("objectId"))
        .and_then(|v| v.as_str())
    else {
        return Ok(Value::Null);
    };
    let res = cdp.call(
        "Runtime.callFunctionOn",
        json!({"objectId": obj_id, "returnByValue": true, "functionDeclaration": fn_decl}),
    )?;
    Ok(res.get("result").and_then(|r| r.get("value")).cloned().unwrap_or(Value::Null))
}

/// Python `_handle_for_ref`: snapshot must be current, the ref live, the element connected.
pub(super) fn lookup_ref(cdp: &mut Cdp, page_url: &str, ref_index: i64) -> Result<RefElement, String> {
    let (snap_url, live, backend_id) = {
        let st = lock_state();
        (
            st.snapshot_url.clone(),
            if ref_index >= 0 {
                st.snapshot_live
                    .get(ref_index as usize)
                    .copied()
                    .unwrap_or(false)
            } else {
                false
            },
            if ref_index >= 0 {
                st.snapshot_backend_nodes
                    .get(ref_index as usize)
                    .copied()
                    .flatten()
            } else {
                None
            },
        )
    };
    if snap_url.is_none() || snap_url.as_deref() != Some(page_url) {
        clear_snapshot();
        return Err("Snapshot is stale; take a new snapshot before acting.".to_string());
    }
    if !live {
        return Err("Unknown or stale ref; take a new snapshot and use one of its refs.".to_string());
    }
    let v = match backend_id {
        Some(bid) => call_on_backend_node(cdp, bid, PROBE_NODE_FN)?,
        None => cdp.eval(&elem_probe_expr(ref_index))?,
    };
    match ref_element_from_probe(&v) {
        Some(e) => Ok(e),
        None => {
            drop_ref(ref_index);
            Err("Ref is stale: its element was replaced in the page; take a new snapshot.".to_string())
        }
    }
}

/// Python `_invalidate_if_navigated`: drop the snapshot when the page moved away from it.
pub(super) fn invalidate_if_navigated(cdp: &mut Cdp) -> bool {
    let snap_url = lock_state().snapshot_url.clone();
    let Some(snap_url) = snap_url else {
        return false;
    };
    match page_info(cdp) {
        Ok((u, _)) => {
            if u != snap_url {
                clear_snapshot();
                true
            } else {
                false
            }
        }
        Err(_) => false,
    }
}

pub(super) fn probe_visible(cdp: &mut Cdp, ref_index: i64) -> bool {
    let res = match backend_node_for_ref(ref_index) {
        Some(bid) => call_on_backend_node(cdp, bid, PROBE_NODE_FN),
        None => cdp.eval(&elem_probe_expr(ref_index)),
    };
    match res {
        Ok(v) => ref_element_from_probe(&v)
            .map(|e| e.visible)
            .unwrap_or(false),
        Err(_) => false,
    }
}

pub(super) fn focus_ref(cdp: &mut Cdp, ref_index: i64) -> Result<(), String> {
    let v = match backend_node_for_ref(ref_index) {
        Some(bid) => call_on_backend_node(cdp, bid, FOCUS_NODE_FN)?,
        None => cdp.eval(&focus_expr(ref_index))?,
    };
    match v {
        Value::Bool(true) => Ok(()),
        _ => Err("element is no longer in the page".to_string()),
    }
}

pub(super) fn focus_select_ref(cdp: &mut Cdp, ref_index: i64) -> Result<(), String> {
    let v = match backend_node_for_ref(ref_index) {
        Some(bid) => call_on_backend_node(cdp, bid, FOCUS_SELECT_NODE_FN)?,
        None => cdp.eval(&focus_select_expr(ref_index))?,
    };
    match v {
        Value::Bool(true) => Ok(()),
        _ => Err("element is no longer in the page".to_string()),
    }
}

/// Read `el.value ?? el.innerText ?? ''`; None when the element is gone or the read fails.
pub(super) fn read_value(cdp: &mut Cdp, ref_index: i64) -> Option<String> {
    let res = match backend_node_for_ref(ref_index) {
        Some(bid) => call_on_backend_node(cdp, bid, VALUE_NODE_FN),
        None => cdp.eval(&value_expr(ref_index)),
    };
    match res {
        Ok(Value::String(s)) => Some(s),
        Ok(Value::Null) | Err(_) => None,
        Ok(other) => Some(other.to_string()),
    }
}

// --- mouse / keyboard input -------------------------------------------------

pub(super) fn mouse_move(cdp: &mut Cdp, x: f64, y: f64, buttons: i64) -> Result<(), String> {
    cdp.call(
        "Input.dispatchMouseEvent",
        json!({"type": "mouseMoved", "x": x, "y": y, "button": "none", "buttons": buttons}),
    )?;
    Ok(())
}

pub(super) fn mouse_press(cdp: &mut Cdp, x: f64, y: f64) -> Result<(), String> {
    cdp.call(
        "Input.dispatchMouseEvent",
        json!({"type": "mousePressed", "x": x, "y": y, "button": "left", "buttons": 1, "clickCount": 1}),
    )?;
    Ok(())
}

pub(super) fn mouse_release(cdp: &mut Cdp, x: f64, y: f64) -> Result<(), String> {
    cdp.call(
        "Input.dispatchMouseEvent",
        json!({"type": "mouseReleased", "x": x, "y": y, "button": "left", "buttons": 0, "clickCount": 1}),
    )?;
    Ok(())
}

pub(super) fn click_point(cdp: &mut Cdp, x: f64, y: f64) -> Result<(), String> {
    mouse_move(cdp, x, y, 0)?;
    mouse_press(cdp, x, y)?;
    mouse_release(cdp, x, y)
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct KeySpec {
    pub(super) key: String,
    pub(super) code: String,
    pub(super) vk: i64,
    pub(super) text: Option<String>,
    pub(super) modifiers: i64,
}

/// CDP modifiers bitmask: Alt=1, Ctrl=2, Meta=4, Shift=8 (ControlOrMeta = Control on Windows).
pub(super) fn modifier_bit(name: &str) -> Option<i64> {
    match name.trim().to_lowercase().as_str() {
        "alt" => Some(1),
        "control" | "ctrl" | "controlormeta" | "commandormeta" => Some(2),
        "meta" | "command" | "cmd" => Some(4),
        "shift" => Some(8),
        _ => None,
    }
}

pub(super) fn char_key_spec(c: char) -> KeySpec {
    let mut code = String::new();
    let mut vk: i64 = 0;
    if c.is_ascii_alphabetic() {
        code = format!("Key{}", c.to_ascii_uppercase());
        vk = c.to_ascii_uppercase() as i64;
    } else if c.is_ascii_digit() {
        code = format!("Digit{c}");
        vk = c as i64;
    } else if c == ' ' {
        code = "Space".to_string();
        vk = 32;
    }
    KeySpec {
        key: c.to_string(),
        code,
        vk,
        text: Some(c.to_string()),
        modifiers: 0,
    }
}

pub(super) fn named_key_spec(name: &str) -> Option<KeySpec> {
    let lower = name.trim().to_lowercase();
    if let Some(rest) = lower.strip_prefix('f') {
        if let Ok(n) = rest.parse::<u32>() {
            if (1..=12).contains(&n) {
                return Some(KeySpec {
                    key: format!("F{n}"),
                    code: format!("F{n}"),
                    vk: 111 + n as i64,
                    text: None,
                    modifiers: 0,
                });
            }
        }
    }
    let (key, code, vk, text): (&str, &str, i64, Option<&str>) = match lower.as_str() {
        "enter" | "return" => ("Enter", "Enter", 13, Some("\r")),
        "escape" | "esc" => ("Escape", "Escape", 27, None),
        "tab" => ("Tab", "Tab", 9, None),
        "backspace" => ("Backspace", "Backspace", 8, None),
        "delete" | "del" => ("Delete", "Delete", 46, None),
        "insert" => ("Insert", "Insert", 45, None),
        "home" => ("Home", "Home", 36, None),
        "end" => ("End", "End", 35, None),
        "pageup" => ("PageUp", "PageUp", 33, None),
        "pagedown" => ("PageDown", "PageDown", 34, None),
        "arrowup" | "up" => ("ArrowUp", "ArrowUp", 38, None),
        "arrowdown" | "down" => ("ArrowDown", "ArrowDown", 40, None),
        "arrowleft" | "left" => ("ArrowLeft", "ArrowLeft", 37, None),
        "arrowright" | "right" => ("ArrowRight", "ArrowRight", 39, None),
        "space" => (" ", "Space", 32, Some(" ")),
        "shift" => ("Shift", "ShiftLeft", 16, None),
        "control" | "ctrl" => ("Control", "ControlLeft", 17, None),
        "alt" => ("Alt", "AltLeft", 18, None),
        "meta" | "command" | "cmd" => ("Meta", "MetaLeft", 91, None),
        _ => return None,
    };
    Some(KeySpec {
        key: key.to_string(),
        code: code.to_string(),
        vk,
        text: text.map(|s| s.to_string()),
        modifiers: 0,
    })
}

/// Parse one Playwright-style key/chord: `Enter`, `a`, `Control+a`, `Shift+Tab`, `+`.
pub(super) fn parse_key_spec(spec: &str) -> Result<KeySpec, String> {
    let s = spec.trim();
    if s.is_empty() {
        // A bare space is the Space key; Python/Playwright accepts it as " ".
        if !spec.is_empty() && spec.chars().all(|c| c == ' ') {
            return Ok(char_key_spec(' '));
        }
        return Err("empty key".to_string());
    }
    let (mod_part, key_name): (String, String) = if s == "+" {
        (String::new(), "+".to_string())
    } else if let Some(stripped) = s.strip_suffix("++") {
        (stripped.to_string(), "+".to_string())
    } else {
        match s.rfind('+') {
            Some(i) => (s[..i].to_string(), s[i + 1..].to_string()),
            None => (String::new(), s.to_string()),
        }
    };
    let mut modifiers: i64 = 0;
    if !mod_part.is_empty() {
        for part in mod_part.split('+') {
            match modifier_bit(part) {
                Some(bit) => modifiers |= bit,
                None => return Err(format!("unknown key: {spec}")),
            }
        }
    }
    let key_name = key_name.trim();
    let mut out = if key_name.chars().count() == 1 {
        char_key_spec(key_name.chars().next().unwrap())
    } else {
        named_key_spec(key_name).ok_or_else(|| format!("unknown key: {spec}"))?
    };
    out.modifiers = modifiers;
    if modifiers & 8 != 0 {
        // Shift+letter produces the uppercase character (key and text).
        if out.key.chars().count() == 1 {
            let c = out.key.chars().next().unwrap();
            if c.is_ascii_alphabetic() {
                out.key = c.to_ascii_uppercase().to_string();
                if let Some(t) = out.text.clone() {
                    if t.chars().count() == 1 {
                        let tc = t.chars().next().unwrap();
                        if tc.is_ascii_alphabetic() {
                            out.text = Some(tc.to_ascii_uppercase().to_string());
                        }
                    }
                }
            }
        }
    }
    if modifiers & (1 | 2 | 4) != 0 {
        out.text = None;
    }
    Ok(out)
}

/// Comma-separated press sequence: `Control+a, Enter` -> ["Control+a", "Enter"].
pub(super) fn parse_key_sequence(key: &str) -> Vec<String> {
    key.split(',')
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty())
        .collect()
}

pub(super) fn dispatch_key(cdp: &mut Cdp, spec: &KeySpec) -> Result<(), String> {
    let mut down = json!({
        "type": "keyDown", "key": spec.key, "code": spec.code,
        "windowsVirtualKeyCode": spec.vk, "nativeVirtualKeyCode": spec.vk,
        "modifiers": spec.modifiers,
    });
    if let Some(t) = &spec.text {
        down["text"] = json!(t);
        down["unmodifiedText"] = json!(t);
    }
    cdp.call("Input.dispatchKeyEvent", down)?;
    cdp.call(
        "Input.dispatchKeyEvent",
        json!({
            "type": "keyUp", "key": spec.key, "code": spec.code,
            "windowsVirtualKeyCode": spec.vk, "nativeVirtualKeyCode": spec.vk,
            "modifiers": spec.modifiers,
        }),
    )?;
    Ok(())
}

/// Type text key-by-key (key events fire, unlike fill).
pub(super) fn type_chars(cdp: &mut Cdp, text: &str) -> Result<(), String> {
    for ch in text.chars() {
        let spec = match ch {
            '\n' | '\r' => parse_key_spec("Enter")?,
            '\t' => parse_key_spec("Tab")?,
            c => char_key_spec(c),
        };
        dispatch_key(cdp, &spec)?;
    }
    Ok(())
}
