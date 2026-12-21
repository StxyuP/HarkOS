use super::*;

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
    if tag == "select" {
        return Some("ref points to a <select>; type cannot set dropdowns — use browser action='select' with ref and text=<option label or value>.".to_string());
    }
    if tag != "input" && tag != "textarea" && !e.content_editable {
        return Some("ref does not point to a text entry (input, textarea, or contenteditable). Use fill to set a value, click to activate, or press with ref for keys.".to_string());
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

