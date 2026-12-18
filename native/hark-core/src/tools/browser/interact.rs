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

/// Python `_handle_for_ref`: snapshot must be current, the ref live, the element connected.
pub(super) fn lookup_ref(cdp: &mut Cdp, page_url: &str, ref_index: i64) -> Result<RefElement, String> {
    let (snap_url, live) = {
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
        )
    };
    if snap_url.is_none() || snap_url.as_deref() != Some(page_url) {
        clear_snapshot();
        return Err("Snapshot is stale; take a new snapshot before acting.".to_string());
    }
    if !live {
        return Err("Unknown or stale ref; take a new snapshot and use one of its refs.".to_string());
    }
    let v = cdp.eval(&elem_probe_expr(ref_index))?;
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
    match cdp.eval(&elem_probe_expr(ref_index)) {
        Ok(v) => ref_element_from_probe(&v)
            .map(|e| e.visible)
            .unwrap_or(false),
        Err(_) => false,
    }
}

pub(super) fn focus_ref(cdp: &mut Cdp, ref_index: i64) -> Result<(), String> {
    match cdp.eval(&focus_expr(ref_index))? {
        Value::Bool(true) => Ok(()),
        _ => Err("element is no longer in the page".to_string()),
    }
}

pub(super) fn focus_select_ref(cdp: &mut Cdp, ref_index: i64) -> Result<(), String> {
    match cdp.eval(&focus_select_expr(ref_index))? {
        Value::Bool(true) => Ok(()),
        _ => Err("element is no longer in the page".to_string()),
    }
}

/// Read `el.value ?? el.innerText ?? ''`; None when the element is gone or the read fails.
pub(super) fn read_value(cdp: &mut Cdp, ref_index: i64) -> Option<String> {
    match cdp.eval(&value_expr(ref_index)) {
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

// --- per-action validation (pure; mirrors BrowserSession.* pre-dispatch checks) ---

pub(super) fn fill_rejection(e: &RefElement) -> Option<String> {
    if e.tag == "select" {
        return Some("ref points to a <select>; fill cannot set dropdowns — use browser action='select' with ref and text=<option label or value>.".to_string());
    }
    if e.disabled {
        return Some("ref points to a disabled element; it cannot be filled.".to_string());
    }
    if e.read_only {
        return Some("ref points to a readonly element; it cannot be filled.".to_string());
    }
    let etype = e.etype.as_str();
    if matches!(etype, "checkbox" | "radio" | "file")
        || matches!(e.role.as_str(), "switch" | "checkbox" | "radio")
    {
        let label = if matches!(etype, "checkbox" | "radio" | "file") {
            etype
        } else {
            e.role.as_str()
        };
        let hint = if label == "file" {
            "use browser action='upload' with ref and text=<local file path; comma-separate paths for multiple>"
        } else {
            "use browser action='check' with ref and text='true' or 'false' (or click only to toggle)"
        };
        return Some(format!("ref points to a {label}; fill cannot set it — {hint}."));
    }
    if etype == "password" {
        return Some("ref points to a password field; browser fill refuses to type secrets. Ask the user to type it, or use press on visible fields only.".to_string());
    }
    None
}

pub(super) fn type_rejection(e: &RefElement) -> Option<String> {
    let tag = e.tag.as_str();
    if tag != "input" && tag != "textarea" && !e.content_editable {
        return Some("ref does not point to a text entry (input, textarea, or contenteditable). Use fill to set a value, click to activate, or press with ref for keys.".to_string());
    }
    if tag == "select" {
        return Some("ref points to a <select>; type cannot set dropdowns — use browser action='select' with ref and text=<option label or value>.".to_string());
    }
    if matches!(e.etype.as_str(), "checkbox" | "radio" | "file") {
        let hint = if e.etype == "file" {
            "use browser action='upload' with ref and text=<local file path>"
        } else {
            "use browser action='check' with ref and text='true' or 'false'"
        };
        return Some(format!(
            "ref points to a {}; type cannot set it — {hint}.",
            e.etype
        ));
    }
    if e.disabled {
        return Some("ref points to a disabled element; it cannot be typed into.".to_string());
    }
    if e.read_only {
        return Some("ref points to a readonly element; it cannot be typed into.".to_string());
    }
    if e.etype == "password" {
        return Some("ref points to a password field; browser type refuses to type secrets. Ask the user to type it, or use press on visible fields only.".to_string());
    }
    None
}

pub(super) fn effective_check_kind(e: &RefElement) -> String {
    if e.tag == "input" && (e.etype == "checkbox" || e.etype == "radio") {
        return e.etype.clone();
    }
    match e.role.as_str() {
        "switch" | "checkbox" | "radio" => e.role.clone(),
        _ => String::new(),
    }
}

pub(super) fn check_state_arg(text: &str) -> Option<bool> {
    match text.trim().to_lowercase().as_str() {
        "true" | "1" | "yes" | "on" | "check" | "checked" => Some(true),
        "false" | "0" | "no" | "off" | "uncheck" | "unchecked" => Some(false),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct SelectOption {
    pub(super) value: String,
    pub(super) label: String,
    pub(super) disabled: bool,
}

pub(super) fn parse_select_options(v: &Value) -> Vec<SelectOption> {
    let mut out = Vec::new();
    let Some(items) = v.as_array() else {
        return out;
    };
    for item in items {
        if !item.is_object() {
            continue;
        }
        out.push(SelectOption {
            value: item
                .get("value")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            label: item
                .get("label")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            disabled: item
                .get("disabled")
                .and_then(|x| x.as_bool())
                .unwrap_or(false),
        });
    }
    out
}

/// Pick one option: exact value, then exact label, then case-insensitive label.
pub(super) fn choose_option(options: &[SelectOption], wanted: &str) -> Result<SelectOption, String> {
    let exact_value: Vec<&SelectOption> = options.iter().filter(|o| o.value == wanted).collect();
    let exact_label: Vec<&SelectOption> = options.iter().filter(|o| o.label == wanted).collect();
    let folded: Vec<&SelectOption> = options
        .iter()
        .filter(|o| o.label.to_lowercase() == wanted.to_lowercase())
        .collect();
    let matches = if !exact_value.is_empty() {
        exact_value
    } else if !exact_label.is_empty() {
        exact_label
    } else {
        folded
    };
    let available = options
        .iter()
        .take(20)
        .map(|o| format!("{}={}", o.label, o.value))
        .collect::<Vec<_>>()
        .join(", ");
    if matches.is_empty() {
        return Err(format!("no option matching '{wanted}'. Available: {available}."));
    }
    let mut values: Vec<&str> = matches.iter().map(|o| o.value.as_str()).collect();
    values.sort_unstable();
    values.dedup();
    if values.len() > 1 {
        return Err(format!(
            "option '{wanted}' is ambiguous (more than one value matches). Available: {available}. Use an exact option value."
        ));
    }
    let chosen = matches[0].clone();
    if chosen.disabled {
        return Err(format!(
            "option '{}' is disabled and cannot be selected.",
            chosen.label
        ));
    }
    Ok(chosen)
}

pub(super) fn parse_upload_paths(text: Option<&Value>) -> Vec<String> {
    let raw: Vec<String> = match text {
        Some(Value::Array(items)) => items
            .iter()
            .map(|v| scalar_string(Some(v)).trim().to_string())
            .collect(),
        other => scalar_string(other)
            .split(',')
            .map(|p| p.trim().to_string())
            .collect(),
    };
    raw.into_iter().filter(|p| !p.is_empty()).collect()
}

/// ntpath.isabs-like: `/x`, `\\server\share`, `C:\x`, `C:/x`.
pub(super) fn is_abs_path(p: &str) -> bool {
    if p.starts_with('/') || p.starts_with('\\') {
        return true;
    }
    let b = p.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'/' || b[2] == b'\\')
}

pub(super) fn parse_upload_kind(v: &Value) -> (bool, String) {
    let s = v.as_str().unwrap_or("");
    let parts: Vec<&str> = s.split('|').collect();
    let multi = parts.get(3).copied() == Some("multi");
    let accept = if parts.len() > 4 {
        parts[4..].join("|")
    } else {
        String::new()
    };
    (multi, accept)
}

// --- CDP action cores (take an open Cdp; exercised by the mock-server tests) ---

pub(super) fn click_cdp(cdp: &mut Cdp, ref_index: i64) -> Result<Value, String> {
    let (before_url, before_title) = page_info(cdp)?;
    let elem = match lookup_ref(cdp, &before_url, ref_index) {
        Ok(e) => e,
        Err(detail) => return Ok(rejected_result("click", &detail, ref_index)),
    };
    // Consume the snapshot before dispatch: a timeout may happen after the click landed.
    clear_snapshot();
    if let Err(e) = click_point(cdp, elem.x, elem.y) {
        clear_snapshot();
        return Ok(unknown_result("click", &e, ref_index));
    }
    std::thread::sleep(Duration::from_millis(150));
    let target_visible = probe_visible(cdp, ref_index);
    let (after_url, after_title) = match page_info(cdp) {
        Ok(x) => x,
        Err(e) => {
            clear_snapshot();
            return Ok(unknown_result("click", &e, ref_index));
        }
    };
    clear_snapshot();
    let url_changed = after_url != before_url;
    let title_changed = after_title != before_title;
    let mut result = completed_result(
        "click",
        ref_index,
        "cdp",
        Some(true),
        false,
        json!({
            "dispatched": true,
            "url_changed": url_changed,
            "title_changed": title_changed,
            "target_visible": target_visible,
            "observable_change": url_changed || title_changed || !target_visible,
        }),
    );
    result["url"] = json!(after_url);
    Ok(consumed(result))
}

pub(super) fn hover_cdp(cdp: &mut Cdp, ref_index: i64) -> Result<Value, String> {
    let (before_url, before_title) = page_info(cdp)?;
    let elem = match lookup_ref(cdp, &before_url, ref_index) {
        Ok(e) => e,
        Err(detail) => return Ok(rejected_result("hover", &detail, ref_index)),
    };
    // Hover only reveals UI; keep the snapshot so revealed items stay reachable.
    if let Err(e) = mouse_move(cdp, elem.x, elem.y, 0) {
        return Ok(unknown_result("hover", &e, ref_index));
    }
    std::thread::sleep(Duration::from_millis(150));
    let target_visible = probe_visible(cdp, ref_index);
    let (after_url, after_title) = match page_info(cdp) {
        Ok(x) => x,
        Err(e) => return Ok(unknown_result("hover", &e, ref_index)),
    };
    let url_changed = after_url != before_url;
    let title_changed = after_title != before_title;
    let mut result = completed_result(
        "hover",
        ref_index,
        "cdp",
        Some(true),
        false,
        json!({
            "dispatched": true,
            "url_changed": url_changed,
            "title_changed": title_changed,
            "target_visible": target_visible,
            "observable_change": url_changed || title_changed || !target_visible,
        }),
    );
    result["url"] = json!(after_url);
    Ok(result)
}

pub(super) fn type_cdp(cdp: &mut Cdp, ref_index: i64, text: &str) -> Result<Value, String> {
    let (page_url, _) = page_info(cdp)?;
    let elem = match lookup_ref(cdp, &page_url, ref_index) {
        Ok(e) => e,
        Err(detail) => return Ok(rejected_result("type", &detail, ref_index)),
    };
    if let Some(detail) = type_rejection(&elem) {
        return Ok(rejected_result("type", &detail, ref_index));
    }
    drop_ref(ref_index);
    if let Err(e) = focus_ref(cdp, ref_index) {
        invalidate_if_navigated(cdp);
        return Ok(unknown_result("type", &e, ref_index));
    }
    if let Err(e) = type_chars(cdp, text) {
        invalidate_if_navigated(cdp);
        return Ok(unknown_result("type", &e, ref_index));
    }
    let value = read_value(cdp, ref_index);
    let value_observed = value.is_some();
    let value = value.unwrap_or_default();
    let navigated = invalidate_if_navigated(cdp);
    // Typing appends; success is that the typed text is present.
    let confirmed = value_observed && value.contains(text);
    let result = completed_result(
        "type",
        ref_index,
        "cdp",
        Some(confirmed),
        confirmed,
        json!({"ok": confirmed, "value": value, "typed": text, "value_observed": value_observed}),
    );
    Ok(if navigated { consumed(result) } else { result })
}

pub(super) fn fill_cdp(cdp: &mut Cdp, ref_index: i64, text: &str) -> Result<Value, String> {
    let (page_url, _) = page_info(cdp)?;
    let elem = match lookup_ref(cdp, &page_url, ref_index) {
        Ok(e) => e,
        Err(detail) => return Ok(rejected_result("fill", &detail, ref_index)),
    };
    if let Some(detail) = fill_rejection(&elem) {
        return Ok(rejected_result("fill", &detail, ref_index));
    }
    // Drop only this ref before dispatch so an ambiguous timeout cannot replay it.
    drop_ref(ref_index);
    if let Err(e) = focus_select_ref(cdp, ref_index) {
        invalidate_if_navigated(cdp);
        return Ok(unknown_result("fill", &e, ref_index));
    }
    let inserted = if text.is_empty() {
        // Clear the selection with a Backspace key event (insertText ignores empty text).
        parse_key_spec("Backspace").and_then(|spec| dispatch_key(cdp, &spec))
    } else {
        cdp.call("Input.insertText", json!({"text": text})).map(|_| ())
    };
    if let Err(e) = inserted {
        invalidate_if_navigated(cdp);
        return Ok(unknown_result("fill", &e, ref_index));
    }
    let value = read_value(cdp, ref_index);
    let value_observed = value.is_some();
    let value = value.unwrap_or_default();
    let navigated = invalidate_if_navigated(cdp);
    let value_matches = value_observed && value == text;
    let result = completed_result(
        "fill",
        ref_index,
        "cdp",
        Some(value_matches),
        value_matches,
        json!({"ok": value_matches, "value": value, "value_observed": value_observed}),
    );
    Ok(if navigated { consumed(result) } else { result })
}

pub(super) fn select_cdp(cdp: &mut Cdp, ref_index: i64, text: &str) -> Result<Value, String> {
    let wanted = text.trim().to_string();
    if wanted.is_empty() {
        return Ok(rejected_result(
            "select",
            "text is required: the option label or value shown in the snapshot.",
            ref_index,
        ));
    }
    let (page_url, _) = page_info(cdp)?;
    if let Err(detail) = lookup_ref(cdp, &page_url, ref_index) {
        return Ok(rejected_result("select", &detail, ref_index));
    }
    let raw_options = cdp.eval(&options_expr(ref_index)).unwrap_or(Value::Null);
    let options = parse_select_options(&raw_options);
    if options.is_empty() {
        return Ok(rejected_result(
            "select",
            "ref does not point to a native <select> with options. Use fill for text inputs or click for checkboxes, radios, and custom dropdowns.",
            ref_index,
        ));
    }
    let choice = match choose_option(&options, &wanted) {
        Ok(c) => c,
        Err(detail) => return Ok(rejected_result("select", &detail, ref_index)),
    };
    drop_ref(ref_index);
    if let Err(e) = cdp.eval(&set_select_value_expr(ref_index, &choice.value)) {
        invalidate_if_navigated(cdp);
        return Ok(unknown_result("select", &e, ref_index));
    }
    let observed = read_value(cdp, ref_index).unwrap_or_default();
    let confirmed = observed == choice.value;
    let navigated = invalidate_if_navigated(cdp);
    let result = completed_result(
        "select",
        ref_index,
        "cdp",
        Some(confirmed),
        confirmed,
        json!({
            "ok": confirmed,
            "value": observed,
            "label": choice.label,
            "requested": wanted,
            "value_observed": !observed.is_empty() || confirmed,
        }),
    );
    Ok(if navigated { consumed(result) } else { result })
}

pub(super) fn check_cdp(cdp: &mut Cdp, ref_index: i64, text: &str) -> Result<Value, String> {
    let Some(wanted) = check_state_arg(text) else {
        return Ok(rejected_result(
            "check",
            "text must be 'true' or 'false' (the desired checked state).",
            ref_index,
        ));
    };
    let (page_url, _) = page_info(cdp)?;
    let elem = match lookup_ref(cdp, &page_url, ref_index) {
        Ok(e) => e,
        Err(detail) => return Ok(rejected_result("check", &detail, ref_index)),
    };
    let effective = effective_check_kind(&elem);
    if effective.is_empty() {
        return Ok(rejected_result(
            "check",
            "ref does not point to a checkbox, radio, or switch. Use fill for text inputs, select for native dropdowns, or click to toggle.",
            ref_index,
        ));
    }
    if elem.disabled {
        return Ok(rejected_result(
            "check",
            "ref points to a disabled element; it cannot be changed.",
            ref_index,
        ));
    }
    if effective == "radio" && !wanted {
        return Ok(rejected_result(
            "check",
            "a radio cannot be unchecked directly; check another radio in the same group instead.",
            ref_index,
        ));
    }
    drop_ref(ref_index);
    let current = elem.checked.unwrap_or(false);
    if current != wanted {
        if let Err(e) = click_point(cdp, elem.x, elem.y) {
            invalidate_if_navigated(cdp);
            return Ok(unknown_result("check", &e, ref_index));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let after = cdp
        .eval(&elem_probe_expr(ref_index))
        .ok()
        .and_then(|v| ref_element_from_probe(&v));
    let (checked, observed_ok) = match after {
        Some(e) => (e.checked.unwrap_or(false), true),
        None => (false, false),
    };
    let confirmed = observed_ok && checked == wanted;
    let navigated = invalidate_if_navigated(cdp);
    let result = completed_result(
        "check",
        ref_index,
        "cdp",
        Some(confirmed),
        confirmed,
        json!({
            "ok": confirmed,
            "checked": checked,
            "type": effective,
            "requested": wanted,
            "value_observed": observed_ok,
        }),
    );
    Ok(if navigated { consumed(result) } else { result })
}

pub(super) fn set_file_input(cdp: &mut Cdp, ref_index: i64, paths: &[String]) -> Result<(), String> {
    let doc = cdp.call("DOM.getDocument", json!({"depth": 0}))?;
    let root = doc
        .get("root")
        .and_then(|r| r.get("nodeId"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    if root <= 0 {
        return Err("DOM.getDocument returned no root node".to_string());
    }
    let q = cdp.call(
        "DOM.querySelector",
        json!({"nodeId": root, "selector": ref_selector(ref_index)}),
    )?;
    let node_id = q.get("nodeId").and_then(|v| v.as_i64()).unwrap_or(0);
    if node_id <= 0 {
        return Err("file input element not found for upload".to_string());
    }
    cdp.call(
        "DOM.setFileInputFiles",
        json!({"files": paths, "nodeId": node_id}),
    )?;
    Ok(())
}

pub(super) fn upload_cdp(cdp: &mut Cdp, ref_index: i64, text: Option<&Value>) -> Result<Value, String> {
    let paths = parse_upload_paths(text);
    if paths.is_empty() {
        return Ok(rejected_result(
            "upload",
            "text is required: a local file path (comma-separate paths, or pass a list, for multiple files).",
            ref_index,
        ));
    }
    if paths.len() > MAX_UPLOAD_FILES {
        return Ok(rejected_result(
            "upload",
            &format!(
                "too many files ({}); upload at most {MAX_UPLOAD_FILES} at once.",
                paths.len()
            ),
            ref_index,
        ));
    }
    let (page_url, _) = page_info(cdp)?;
    let elem = match lookup_ref(cdp, &page_url, ref_index) {
        Ok(e) => e,
        Err(detail) => return Ok(rejected_result("upload", &detail, ref_index)),
    };
    if elem.tag != "input" || elem.etype != "file" {
        return Ok(rejected_result(
            "upload",
            "ref does not point to a file input. Use fill for text inputs, select for native dropdowns, check for checkbox/radio/switch, or click to toggle.",
            ref_index,
        ));
    }
    if elem.disabled {
        return Ok(rejected_result(
            "upload",
            "ref points to a disabled file input; it cannot receive files.",
            ref_index,
        ));
    }
    let kind = cdp.eval(&upload_kind_expr(ref_index)).unwrap_or(Value::Null);
    let (multi, accept) = parse_upload_kind(&kind);
    if !multi && paths.len() > 1 {
        return Ok(rejected_result(
            "upload",
            &format!(
                "this file input accepts a single file, but {} paths were given. Pass one path or use a multiple file input.",
                paths.len()
            ),
            ref_index,
        ));
    }
    // Validate every local path before dispatch: a partially valid upload must never
    // become an ambiguous outcome.
    for path in &paths {
        if !is_abs_path(path) {
            return Ok(rejected_result(
                "upload",
                &format!(
                    "file path must be absolute: '{path}'. Resolve it first (for example with files action='list')."
                ),
                ref_index,
            ));
        }
        if !Path::new(path).is_file() {
            return Ok(rejected_result(
                "upload",
                &format!("file path does not exist or is not a file: {path}."),
                ref_index,
            ));
        }
    }
    let names: Vec<String> = paths
        .iter()
        .map(|p| {
            Path::new(p)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string()
        })
        .collect();
    drop_ref(ref_index);
    if let Err(e) = set_file_input(cdp, ref_index, &paths) {
        invalidate_if_navigated(cdp);
        return Ok(unknown_result("upload", &e, ref_index));
    }
    let (observed, observed_ok) = match cdp.eval(&files_expr(ref_index)) {
        Ok(Value::Array(items)) => (
            items
                .iter()
                .map(|x| x.as_str().unwrap_or("").to_string())
                .collect::<Vec<_>>(),
            true,
        ),
        _ => (Vec::new(), false),
    };
    let confirmed = observed_ok && observed == names;
    let navigated = invalidate_if_navigated(cdp);
    let result = completed_result(
        "upload",
        ref_index,
        "cdp",
        Some(confirmed),
        confirmed,
        json!({
            "ok": confirmed,
            "files": observed,
            "requested": names,
            "accept": accept,
            "multiple": multi,
            "value_observed": observed_ok,
        }),
    );
    Ok(if navigated { consumed(result) } else { result })
}

pub(super) fn drag_cdp(cdp: &mut Cdp, ref_index: i64, target_ref: i64) -> Result<Value, String> {
    let (before_url, before_title) = page_info(cdp)?;
    let src = match lookup_ref(cdp, &before_url, ref_index) {
        Ok(e) => e,
        Err(detail) => return Ok(rejected_result("drag", &detail, ref_index)),
    };
    let dst = match lookup_ref(cdp, &before_url, target_ref) {
        Ok(e) => e,
        Err(detail) => return Ok(rejected_result("drag", &detail, ref_index)),
    };
    if ref_index == target_ref {
        return Ok(rejected_result(
            "drag",
            "source and target refs are the same element.",
            ref_index,
        ));
    }
    clear_snapshot();
    let dispatched = (|| -> Result<(), String> {
        if src.width <= 0.0 || src.height <= 0.0 || dst.width <= 0.0 || dst.height <= 0.0 {
            return Err("source or target has no bounding box (not visible).".to_string());
        }
        mouse_move(cdp, src.x, src.y, 0)?;
        mouse_press(cdp, src.x, src.y)?;
        std::thread::sleep(Duration::from_millis(60));
        let steps = 12;
        for i in 1..=steps {
            let t = i as f64 / steps as f64;
            let x = src.x + (dst.x - src.x) * t;
            let y = src.y + (dst.y - src.y) * t;
            mouse_move(cdp, x, y, 1)?;
        }
        std::thread::sleep(Duration::from_millis(60));
        mouse_release(cdp, dst.x, dst.y)?;
        std::thread::sleep(Duration::from_millis(150));
        Ok(())
    })();
    if let Err(e) = dispatched {
        clear_snapshot();
        return Ok(unknown_result("drag", &e, ref_index));
    }
    let (after_url, after_title) = match page_info(cdp) {
        Ok(x) => x,
        Err(e) => {
            clear_snapshot();
            return Ok(unknown_result("drag", &e, ref_index));
        }
    };
    clear_snapshot();
    let url_changed = after_url != before_url;
    let title_changed = after_title != before_title;
    let mut result = completed_result(
        "drag",
        ref_index,
        "cdp",
        Some(true),
        false,
        json!({
            "dispatched": true,
            "target_ref": target_ref,
            "url_changed": url_changed,
            "title_changed": title_changed,
            "observable_change": url_changed || title_changed,
        }),
    );
    result["url"] = json!(after_url);
    Ok(consumed(result))
}

pub(super) fn press_cdp(cdp: &mut Cdp, key: &str, ref_index: Option<i64>) -> Result<Value, String> {
    let pressed_key = key.trim().to_string();
    let keys = parse_key_sequence(&pressed_key);
    let specs: Vec<KeySpec> = keys
        .iter()
        .map(|k| parse_key_spec(k))
        .collect::<Result<Vec<_>, _>>()?;
    match ref_index {
        None => {
            clear_snapshot();
            for spec in &specs {
                dispatch_key(cdp, spec)?;
            }
            let (url, _) = page_info(cdp)?;
            let out = json!({"status": "pressed", "key": pressed_key, "keys": keys, "url": url});
            Ok(consumed(out))
        }
        Some(idx) => {
            let (before_url, before_title) = page_info(cdp)?;
            if let Err(detail) = lookup_ref(cdp, &before_url, idx) {
                return Ok(rejected_result("press", &detail, idx));
            }
            clear_snapshot();
            if let Err(e) = focus_ref(cdp, idx) {
                clear_snapshot();
                return Ok(unknown_result("press", &e, idx));
            }
            for spec in &specs {
                if let Err(e) = dispatch_key(cdp, spec) {
                    clear_snapshot();
                    return Ok(unknown_result("press", &e, idx));
                }
            }
            std::thread::sleep(Duration::from_millis(150));
            let (after_url, after_title) = match page_info(cdp) {
                Ok(x) => x,
                Err(e) => {
                    clear_snapshot();
                    return Ok(unknown_result("press", &e, idx));
                }
            };
            clear_snapshot();
            let url_changed = after_url != before_url;
            let title_changed = after_title != before_title;
            let mut result = completed_result(
                "press",
                idx,
                "cdp",
                Some(true),
                false,
                json!({
                    "dispatched": true,
                    "key": pressed_key,
                    "keys": keys,
                    "url_changed": url_changed,
                    "title_changed": title_changed,
                }),
            );
            result["url"] = json!(after_url);
            Ok(consumed(result))
        }
    }
}

// --- action entry points (connect to the active tab, then run the CDP core) ---

pub(super) fn with_active_cdp<F>(f: F) -> Result<Value, String>
where
    F: FnOnce(&mut Cdp) -> Result<Value, String>,
{
    let base = cdp_base()?;
    let targets = list_targets(&base)?;
    let target = active_or_first(&targets)?;
    let mut cdp = Cdp::connect(&target, &base, Duration::from_secs(5))?;
    f(&mut cdp)
}

pub(super) fn click_impl(ref_index: i64) -> Result<Value, String> {
    with_active_cdp(|cdp| click_cdp(cdp, ref_index))
}

pub(super) fn hover_impl(ref_index: i64) -> Result<Value, String> {
    with_active_cdp(|cdp| hover_cdp(cdp, ref_index))
}

pub(super) fn type_impl(ref_index: i64, text: &str) -> Result<Value, String> {
    with_active_cdp(|cdp| type_cdp(cdp, ref_index, text))
}

pub(super) fn fill_impl(ref_index: i64, text: &str) -> Result<Value, String> {
    with_active_cdp(|cdp| fill_cdp(cdp, ref_index, text))
}

pub(super) fn select_impl(ref_index: i64, text: &str) -> Result<Value, String> {
    with_active_cdp(|cdp| select_cdp(cdp, ref_index, text))
}

pub(super) fn check_impl(ref_index: i64, text: &str) -> Result<Value, String> {
    with_active_cdp(|cdp| check_cdp(cdp, ref_index, text))
}

pub(super) fn upload_impl(ref_index: i64, text: Option<&Value>) -> Result<Value, String> {
    with_active_cdp(|cdp| upload_cdp(cdp, ref_index, text))
}

pub(super) fn drag_impl(ref_index: i64, target_ref: i64) -> Result<Value, String> {
    with_active_cdp(|cdp| drag_cdp(cdp, ref_index, target_ref))
}

pub(super) fn press_impl(key: &str, ref_index: Option<i64>) -> Result<Value, String> {
    with_active_cdp(|cdp| press_cdp(cdp, key, ref_index))
}

/// `browser close`: detach only. The CDP driver does not own the user's browser, so closing
/// it would kill their real tabs; forget the remembered active tab and snapshot instead.
pub(super) fn close_impl() -> Value {
    clear_snapshot();
    set_active(None);
    json!({"status": "closed", "driver": "cdp"})
}

