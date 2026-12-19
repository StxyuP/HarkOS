use super::*;

pub(super) fn visual_capture(what: &str, window: &str) -> Result<Value, String> {
    if !window.trim().is_empty() {
        let _ = focus_action(&json!({"target": window}));
    }
    let mut cap = super::look::screen_capture_result("window", 1280);
    let win_title = py_or_empty(cap.get("window")).to_lowercase();
    let image_empty = py_or_empty(cap.get("image")).is_empty();
    let rect_ok = cap
        .get("rect")
        .and_then(|v| v.as_array())
        .map(|a| a.len() == 4)
        .unwrap_or(false);
    // If HarkOS Orb itself has focus or window capture failed, fall back to full desktop capture.
    if image_empty || !rect_ok || win_title.contains("harkos") {
        let desktop_cap = super::look::screen_capture_result("desktop", 1280);
        if !py_or_empty(desktop_cap.get("image")).is_empty() {
            cap = desktop_cap;
        }
    }
    let image = py_or_empty(cap.get("image"));
    let rect_ok = cap
        .get("rect")
        .and_then(|v| v.as_array())
        .map(|a| a.len() == 4)
        .unwrap_or(false);
    if image.is_empty() || !rect_ok {
        let err = py_or_empty(cap.get("error"));
        if !err.is_empty() {
            return Ok(json!({"error": format!("{what} could not capture the screen: {err}")}));
        }
        return Ok(json!({"error": format!("{what} could not capture the screen.")}));
    }
    Ok(cap)
}

pub(super) fn bbox_i64s(located: &Value) -> Vec<i64> {
    located
        .get("box_2d")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(py_int).collect())
        .unwrap_or_default()
}

pub(super) fn arrival_error(clean_target: &str, what: &str, located: &Value, window: &str) -> Option<Value> {
    if let Some(err) = located.get("error") {
        return Some(json!({"error": py_or_empty(Some(err)), "window": window}));
    }
    if !truthy(located.get("found")) {
        let reason = py_or_empty(located.get("reason"));
        let reason = if reason.is_empty() { "not visible".to_string() } else { reason };
        return Some(json!({
            "error": format!("Visual target '{clean_target}' was not found on screen ({reason})."),
            "window": window,
        }));
    }
    let _ = what;
    None
}

pub(super) fn visual_click_action(args: &Value) -> Result<Value, String> {
    let clean_target = first_truthy_str(args, &["target", "name"]).trim().to_string();
    if clean_target.is_empty() {
        return Ok(json!({"error": "visual_click requires target (description of what to click on screen)."}));
    }
    let window = first_truthy_str(args, &["browser"]);
    let cap = visual_capture("visual_click", &window)?;
    let image = py_or_empty(cap.get("image"));
    let rect: Vec<i64> = cap
        .get("rect")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(py_int).collect())
        .unwrap_or_default();
    let mime_raw = py_or_empty(cap.get("mime"));
    let mime = if mime_raw.is_empty() { "image/jpeg".to_string() } else { mime_raw };
    let win_title = py_or_empty(cap.get("window"));
    let located = super::vision_grounding::locate_target_bbox(&image, &mime, &clean_target, 18);
    if let Some(err) = arrival_error(&clean_target, "visual_click", &located, &win_title) {
        return Ok(err);
    }
    let box_2d = bbox_i64s(&located);
    if box_2d.len() != 4 || rect.len() != 4 {
        return Ok(json!({"error": format!("Visual target '{clean_target}' was not found on screen (not visible)."), "window": win_title}));
    }
    let (abs_x, abs_y) = super::vision_grounding::bbox_to_screen_point(&box_2d, &rect);
    let px_rect = super::vision_grounding::bbox_to_screen_rect(&box_2d, &rect);
    let label = {
        let l = py_or_empty(located.get("label"));
        if l.is_empty() { clean_target.clone() } else { l }
    };
    let op = first_truthy_str(args, &["op"]).to_lowercase();
    let button = if op == "right" { "right" } else { "left" };
    let clicks: i64 = if op == "double" { 2 } else { 1 };
    let action_name = if button == "right" {
        "right_click"
    } else if clicks >= 2 {
        "double_click"
    } else {
        "click"
    };
    let click_res = click_action(action_name, &json!({"x": abs_x, "y": abs_y}));
    if click_res.get("error").is_some() {
        return Ok(click_res);
    }
    let mut result = json!({
        "status": "clicked",
        "target": clean_target,
        "label": label,
        "x": abs_x,
        "y": abs_y,
        "rect": px_rect,
        "bbox": box_2d,
        "window": win_title,
    });
    let type_text_arg = first_truthy_str(args, &["text"]);
    if !type_text_arg.is_empty() {
        let type_res = type_text(&type_text_arg);
        result["typed"] = json!(type_text_arg);
        if let Some(err) = type_res.get("error") {
            result["type_error"] = json!(py_or_empty(Some(err)));
        }
    }
    Ok(result)
}

pub(super) fn visual_point_action(args: &Value) -> Result<Value, String> {
    let clean_target = first_truthy_str(args, &["target", "name"]).trim().to_string();
    if clean_target.is_empty() {
        return Ok(json!({"error": "visual_point requires target (description of what to highlight on screen)."}));
    }
    let window = first_truthy_str(args, &["browser"]);
    let cap = visual_capture("visual_point", &window)?;
    let image = py_or_empty(cap.get("image"));
    let rect: Vec<i64> = cap
        .get("rect")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(py_int).collect())
        .unwrap_or_default();
    let mime_raw = py_or_empty(cap.get("mime"));
    let mime = if mime_raw.is_empty() { "image/jpeg".to_string() } else { mime_raw };
    let win_title = py_or_empty(cap.get("window"));
    let located = super::vision_grounding::locate_target_bbox(&image, &mime, &clean_target, 18);
    if let Some(err) = arrival_error(&clean_target, "visual_point", &located, &win_title) {
        return Ok(err);
    }
    let box_2d = bbox_i64s(&located);
    if box_2d.len() != 4 || rect.len() != 4 {
        return Ok(json!({"error": format!("Visual target '{clean_target}' was not found on screen (not visible)."), "window": win_title}));
    }
    let px_rect = super::vision_grounding::bbox_to_screen_rect(&box_2d, &rect);
    let label = {
        let l = py_or_empty(located.get("label"));
        if l.is_empty() { clean_target.clone() } else { l }
    };
    let note_raw = first_truthy_str(args, &["text", "value"]);
    let note = if note_raw.trim().is_empty() {
        format!("Click {label}")
    } else {
        note_raw.trim().to_string()
    };
    Ok(json!({
        "status": "pointed",
        "target": clean_target,
        "label": label,
        "note": note,
        "rect": px_rect,
        "bbox": box_2d,
    }))
}

pub(super) fn chain_action(args: &Value) -> Result<Value, String> {
    let raw_steps: &Vec<Value> = match args.get("actions") {
        Some(Value::Array(a)) => a,
        _ => match args.get("steps") {
            Some(Value::Array(a)) => a,
            _ => {
                return Ok(json!({"error": "chain requires a non-empty actions list of act step dicts."}))
            }
        },
    };
    if raw_steps.is_empty() {
        return Ok(json!({"error": "chain requires a non-empty actions list of act step dicts."}));
    }
    if raw_steps.len() > 10 {
        return Ok(json!({"error": format!("chain supports at most 10 steps (got {}).", raw_steps.len())}));
    }
    let continue_on_error = truthy(args.get("continue_on_error"));
    let mut results: Vec<Value> = Vec::new();
    let mut completed = 0usize;
    let mut saw_open = false;
    let mut pre_open_snap: Option<WindowSnap> = None;
    let mut aborted_reason: Option<&'static str> = None;
    for (idx, step) in raw_steps.iter().enumerate() {
        if !step.is_object() {
            results.push(json!({"step": idx, "error": "each chain step must be a dict"}));
            if !continue_on_error {
                break;
            }
            continue;
        }
        let sub_action = py_or_empty(step.get("action")).trim().to_lowercase();
        if sub_action == "chain" {
            results.push(json!({"step": idx, "error": "nested chain is not allowed"}));
            if !continue_on_error {
                break;
            }
            continue;
        }
        if let Some(d) = step.get("delay_ms") {
            if is_number(Some(d)) || matches!(d, Value::Bool(_)) {
                if let Some(f) = py_float(d) {
                    if f > 0.0 {
                        std::thread::sleep(Duration::from_secs_f64(f.min(1500.0) / 1000.0));
                    }
                }
            }
        }
        // If a previous `open` launched an app, wait briefly for foreground switch before typing/hotkeys.
        if saw_open && matches!(sub_action.as_str(), "type" | "hotkey") {
            if let Some(ref prev) = pre_open_snap {
                for _ in 0..6 {
                    if capture_window_snap().map(|cur| cur.hwnd != prev.hwnd).unwrap_or(true) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(150));
                }
            }
            pre_open_snap = None;
        }
        if sub_action == "open" {
            pre_open_snap = capture_window_snap();
        }
        let mut sub_res = run_step(&sub_action, step);
        // Auto-wait retry when a window/focus/tab step follows an open step.
        if saw_open
            && matches!(sub_action.as_str(), "focus" | "window" | "tab")
            && sub_res.get("error").is_some()
        {
            let wait_s = match step.get("retry_wait_s") {
                None => 0.25,
                Some(v) => py_float(v).unwrap_or(0.25),
            };
            for _ in 0..8 {
                if wait_s > 0.0 {
                    std::thread::sleep(Duration::from_secs_f64(wait_s.min(0.5)));
                }
                sub_res = run_step(&sub_action, step);
                if sub_res.get("error").is_none() {
                    break;
                }
            }
        }
        if sub_action == "open" {
            saw_open = true;
        }
        let verify_failed = sub_res
            .get("verify")
            .and_then(|v| v.get("verified"))
            .and_then(|v| v.as_bool())
            == Some(false);
        results.push(json!({"step": idx, "action": sub_action, "result": sub_res}));
        if sub_res.get("error").is_some() {
            if !continue_on_error {
                break;
            }
        } else if verify_failed {
            aborted_reason = Some("post_verify_failed");
            if !continue_on_error {
                break;
            }
        } else {
            completed += 1;
        }
    }
    let status = if completed == raw_steps.len() {
        "ok"
    } else {
        "partial"
    };
    let mut out = json!({"status": status, "completed": completed, "total": raw_steps.len(), "results": results});
    if let Some(reason) = aborted_reason {
        if let Some(obj) = out.as_object_mut() {
            obj.insert("aborted_reason".to_string(), json!(reason));
        }
    }
    Ok(out)
}

pub(super) fn run_step(sub_action: &str, step: &Value) -> Value {
    match dispatch_action(sub_action, step) {
        Ok(v) => v,
        Err(e) => json!({"error": e}),
    }
}

