use super::*;

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Captures a small JPEG patch around `(cx, cy)` and returns a fast content hash for verify-after-click.
#[cfg(windows)]
fn capture_patch_hash(cx: i64, cy: i64, bounds: &[i64]) -> Option<u64> {
    if bounds.len() != 4 {
        return None;
    }
    let [bl, bt, br, bb] = [bounds[0], bounds[1], bounds[2], bounds[3]];
    let w = (br - bl).min(180).max(32);
    let h = (bb - bt).min(120).max(32);
    let left = (cx - w / 2).clamp(bl, (br - w).max(bl));
    let top = (cy - h / 2).clamp(bt, (bb - h).max(bt));
    let tmp = std::env::temp_dir().join(format!("hark_patch_{}.jpg", std::process::id()));
    let ok = crate::win32_native::capture_rect_jpeg(left as i32, top as i32, w as i32, h as i32, w as i32, &tmp).is_ok();
    let hash = if ok {
        std::fs::read(&tmp).ok().filter(|b| !b.is_empty()).map(|b| fnv1a_64(&b))
    } else {
        None
    };
    let _ = std::fs::remove_file(&tmp);
    hash
}

#[cfg(not(windows))]
fn capture_patch_hash(_cx: i64, _cy: i64, _bounds: &[i64]) -> Option<u64> {
    None
}

/// Captures a zoomed-in crop around `(cx, cy)` for high-precision visual retry on small buttons/icons.
#[cfg(windows)]
fn capture_zoom_crop(cx: i64, cy: i64, bounds: &[i64]) -> Option<(String, [i64; 4])> {
    if bounds.len() != 4 {
        return None;
    }
    let [bl, bt, br, bb] = [bounds[0], bounds[1], bounds[2], bounds[3]];
    let bw = (br - bl).max(1);
    let bh = (bb - bt).max(1);
    let cw = bw.min(520).max(200).min(bw);
    let ch = bh.min(340).max(160).min(bh);
    let left = (cx - cw / 2).clamp(bl, (br - cw).max(bl));
    let top = (cy - ch / 2).clamp(bt, (bb - ch).max(bt));
    let crop_rect = [left, top, left + cw, top + ch];
    let tmp = std::env::temp_dir().join(format!("hark_zoom_{}.jpg", std::process::id()));
    let ok = crate::win32_native::capture_rect_jpeg(
        left as i32,
        top as i32,
        cw as i32,
        ch as i32,
        cw.min(960) as i32,
        &tmp,
    )
    .is_ok();
    let b64 = if ok {
        std::fs::read(&tmp)
            .ok()
            .filter(|b| !b.is_empty())
            .map(|b| crate::audio::base64_from_bytes(&b))
    } else {
        None
    };
    let _ = std::fs::remove_file(&tmp);
    b64.map(|data| (data, crop_rect))
}

#[cfg(not(windows))]
fn capture_zoom_crop(_cx: i64, _cy: i64, _bounds: &[i64]) -> Option<(String, [i64; 4])> {
    None
}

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

struct LocatedVisual {
    box_2d: Vec<i64>,
    rect: Vec<i64>,
    win_title: String,
    label: String,
}

/// Shared capture + VLM grounding pipeline for `visual_click` and `visual_point`
/// (relies on `look::screen_capture_result` for `t_capture_ms` to avoid double-counting).
fn capture_and_locate(what: &str, window: &str, clean_target: &str) -> Result<Result<LocatedVisual, Value>, String> {
    let cap = visual_capture(what, window)?;
    let image = py_or_empty(cap.get("image"));
    let rect: Vec<i64> = cap
        .get("rect")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(py_int).collect())
        .unwrap_or_default();
    let mime_raw = py_or_empty(cap.get("mime"));
    let mime = if mime_raw.is_empty() { "image/jpeg".to_string() } else { mime_raw };
    let win_title = py_or_empty(cap.get("window"));
    let t_vlm = std::time::Instant::now();
    let located = super::vision_grounding::locate_target_bbox(&image, &mime, clean_target, 18);
    crate::metrics::note_vlm_ms(t_vlm.elapsed().as_millis() as u64);
    if let Some(err) = arrival_error(clean_target, what, &located, &win_title) {
        return Ok(Err(err));
    }
    let box_2d = bbox_i64s(&located);
    if box_2d.len() != 4 || rect.len() != 4 {
        return Ok(Err(json!({
            "error": format!("Visual target '{clean_target}' was not found on screen (not visible)."),
            "window": win_title
        })));
    }
    let l = py_or_empty(located.get("label"));
    let label = if l.is_empty() { clean_target.to_string() } else { l };
    Ok(Ok(LocatedVisual { box_2d, rect, win_title, label }))
}

pub(super) fn visual_click_action(args: &Value) -> Result<Value, String> {
    let clean_target = first_truthy_str(args, &["target", "name"]).trim().to_string();
    if clean_target.is_empty() {
        return Ok(json!({"error": "visual_click requires target (description of what to click on screen)."}));
    }
    let window = first_truthy_str(args, &["browser"]);
    let LocatedVisual { box_2d, rect, win_title, label } = match capture_and_locate("visual_click", &window, &clean_target)? {
        Ok(v) => v,
        Err(err) => return Ok(err),
    };
    let (mut abs_x, mut abs_y) = super::vision_grounding::bbox_to_screen_point(&box_2d, &rect);
    let px_rect = super::vision_grounding::bbox_to_screen_rect(&box_2d, &rect);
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
    let type_text_arg = first_truthy_str(args, &["text"]);
    let should_verify = button == "left" && type_text_arg.is_empty();
    let pre_win = if should_verify { capture_window_snap() } else { None };
    let pre_hash = if should_verify { capture_patch_hash(abs_x, abs_y, &rect) } else { None };

    if let Err(err) = crate::human_interrupt::check_or_err() {
        return Ok(json!({"error": err, "aborted": true}));
    }

    // `click_action` records `t_input_ms` internally, so no duplicate wrapper here.
    let click_res = click_action(action_name, &json!({"x": abs_x, "y": abs_y}));
    if click_res.get("error").is_some() {
        return Ok(click_res);
    }

    let mut verified = true;
    let mut zoom_retried = false;
    let t_ver = std::time::Instant::now();
    if should_verify {
        std::thread::sleep(Duration::from_millis(240));
        if let Err(err) = crate::human_interrupt::check_or_err() {
            return Ok(json!({"error": err, "aborted": true}));
        }
        let win_changed = capture_window_snap() != pre_win;
        let patch_changed = pre_hash
            .zip(capture_patch_hash(abs_x, abs_y, &rect))
            .map(|(a, b)| a != b)
            .unwrap_or(true);
        verified = win_changed || patch_changed;
        // If screen did not react, perform one zoomed-in crop retry to refine small targets.
        if !verified {
            if let Some((crop_b64, crop_rect)) = capture_zoom_crop(abs_x, abs_y, &rect) {
                let t_vlm2 = std::time::Instant::now();
                let refined = super::vision_grounding::locate_target_bbox(&crop_b64, "image/jpeg", &clean_target, 12);
                crate::metrics::note_vlm_ms(t_vlm2.elapsed().as_millis() as u64);
                if let Err(err) = crate::human_interrupt::check_or_err() {
                    return Ok(json!({"error": err, "aborted": true}));
                }
                let rbox = bbox_i64s(&refined);
                if truthy(refined.get("found")) && rbox.len() == 4 {
                    let (rx, ry) = super::vision_grounding::bbox_to_screen_point(&rbox, &crop_rect);
                    if (rx - abs_x).abs() >= 4 || (ry - abs_y).abs() >= 4 {
                        if click_action(action_name, &json!({"x": rx, "y": ry})).get("error").is_none() {
                            abs_x = rx;
                            abs_y = ry;
                            zoom_retried = true;
                            std::thread::sleep(Duration::from_millis(220));
                            let win_changed2 = capture_window_snap() != pre_win;
                            let patch_changed2 = pre_hash
                                .zip(capture_patch_hash(abs_x, abs_y, &rect))
                                .map(|(a, b)| a != b)
                                .unwrap_or(true);
                            verified = win_changed2 || patch_changed2;
                        }
                    }
                }
            }
        }
        crate::metrics::note_verify_ms(t_ver.elapsed().as_millis() as u64);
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
        "verified": verified,
    });
    if zoom_retried {
        result["zoom_retried"] = json!(true);
    }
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
    let shape_raw = first_truthy_str(args, &["shape", "style"]).to_lowercase();
    let shape = match shape_raw.as_str() {
        "circle" | "ring" => "circle",
        "arrow" => "arrow",
        "point" | "dot" => "point",
        _ => "highlight",
    };
    let duration_ms = args
        .get("duration_ms")
        .and_then(py_int)
        .unwrap_or(3200)
        .clamp(1000, 10000);
    if clean_target.is_empty() {
        if let (Some(x), Some(y)) = (
            args.get("x").and_then(py_int),
            args.get("y").and_then(py_int),
        ) {
            let note_raw = first_truthy_str(args, &["text", "value", "note"]);
            let label = format!("({x}, {y})");
            let note = if note_raw.trim().is_empty() {
                format!("ตรงนี้ · {label}")
            } else {
                note_raw.trim().to_string()
            };
            let px_rect = json!({
                "x": (x - 24).max(0),
                "y": (y - 24).max(0),
                "w": 48,
                "h": 48,
                "cx": x,
                "cy": y,
            });
            return Ok(json!({
                "status": "pointed",
                "target": label,
                "label": label,
                "note": note,
                "shape": shape,
                "duration_ms": duration_ms,
                "rect": px_rect,
            }));
        }
        return Ok(json!({"error": "visual_point requires target (description of what to highlight on screen)."}));
    }
    let window = first_truthy_str(args, &["browser"]);
    let LocatedVisual { box_2d, rect, label, .. } = match capture_and_locate("visual_point", &window, &clean_target)? {
        Ok(v) => v,
        Err(err) => return Ok(err),
    };
    let px_rect = super::vision_grounding::bbox_to_screen_rect(&box_2d, &rect);
    let note_raw = first_truthy_str(args, &["text", "value", "note"]);
    let note = if note_raw.trim().is_empty() {
        format!("ตรงนี้ · {label}")
    } else {
        note_raw.trim().to_string()
    };
    Ok(json!({
        "status": "pointed",
        "target": clean_target,
        "label": label,
        "note": note,
        "shape": shape,
        "duration_ms": duration_ms,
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

