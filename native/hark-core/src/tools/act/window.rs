use super::*;

pub(super) fn rect4(v: Option<&Value>) -> [i64; 4] {
    let mut out = [0i64; 4];
    if let Some(Value::Array(a)) = v {
        for (i, item) in a.iter().take(4).enumerate() {
            out[i] = py_int(item).unwrap_or(0);
        }
    }
    out
}

pub(super) fn list_windows_value(include_empty: bool) -> Value {
    match crate::win32_native::list_windows(include_empty) {
        Ok(native_wins) => {
            let wins: Vec<Value> = native_wins
                .into_iter()
                .map(|w| {
                    let proc_name = crate::win32_native::process_name_for_pid(w.pid.max(0) as u32);
                    json!({
                        "hwnd": w.hwnd,
                        "title": w.title,
                        "pid": w.pid,
                        "process": proc_name,
                        "rect": w.rect.to_vec(),
                    })
                })
                .collect();
            json!({"windows": wins, "count": wins.len()})
        }
        Err(e) => json!({"error": e}),
    }
}

pub(super) fn active_window_value() -> Result<Value, String> {
    let w = crate::win32_native::active_window()?;
    let proc_name = crate::win32_native::process_name_for_pid(w.pid.max(0) as u32);
    Ok(json!({
        "hwnd": w.hwnd,
        "title": w.title,
        "process": proc_name,
        "rect": w.rect.to_vec(),
    }))
}

pub(super) fn available_titles(wins: &[Value], limit: usize) -> Vec<String> {
    wins.iter()
        .map(|w| py_or_empty(w.get("title")))
        .filter(|t| !t.trim().is_empty())
        .take(limit)
        .collect()
}

pub(super) fn window_title_lower(w: &Value) -> String {
    py_or_empty(w.get("title")).to_lowercase()
}

pub(super) fn window_process_lower(w: &Value) -> String {
    py_or_empty(w.get("process")).to_lowercase()
}

/// Python `removesuffix(".exe")` on a lowercased string.
pub(super) fn strip_exe(s: &str) -> String {
    let low = s.trim().to_lowercase();
    if low.ends_with(".exe") {
        low[..low.len() - 4].to_string()
    } else {
        low
    }
}

/// Splits a window title on common tab/app separators (`|`, `—`, `–`, `·`, ` - `).
fn title_segments(s: &str) -> Vec<String> {
    s.split(['|', '—', '–', '·'])
        .flat_map(|seg| seg.split(" - "))
        .map(|p| p.trim().to_lowercase())
        .filter(|p| !p.is_empty())
        .collect()
}

/// Extracts lowercased alphanumeric tokens (len >= 3) excluding generic stopwords.
fn title_tokens(s: &str) -> Vec<String> {
    const STOP: &[&str] = &["the", "and", "for", "with", "from", "www", "com", "new", "tab"];
    s.split(|c: char| !c.is_alphanumeric())
        .map(|t| t.trim().to_lowercase())
        .filter(|t| t.chars().count() >= 3 && !STOP.contains(&t.as_str()))
        .collect()
}

/// Matches a lowercased query against window titles via truncated prefix, segment, or token overlap.
fn fuzzy_window_match(query: &str, windows: &[Value]) -> Option<Value> {
    let q_segs = title_segments(query);
    let mut best_seg: Option<(usize, Value)> = None;
    for w in windows {
        let title = window_title_lower(w);
        if title.is_empty() {
            continue;
        }
        // Truncated long tab titles (e.g. "... | Op" vs "... | OpenRouter - Google Chrome").
        let common_prefix = query
            .chars()
            .zip(title.chars())
            .take_while(|(a, b)| a == b)
            .count();
        let q_len = query.chars().count();
        if q_len >= 12 && common_prefix >= 12 && common_prefix * 10 >= q_len * 7 {
            let score = common_prefix * 10;
            if best_seg.as_ref().map(|(s, _)| score > *s).unwrap_or(true) {
                best_seg = Some((score, w.clone()));
            }
            continue;
        }
        // Segment-level match ignores changed suffixes like "- Google Chrome" or "| OpenRouter".
        for seg in &q_segs {
            if seg.chars().count() >= 4 && title.contains(seg.as_str()) {
                let score = seg.chars().count() * 4;
                if best_seg.as_ref().map(|(s, _)| score > *s).unwrap_or(true) {
                    best_seg = Some((score, w.clone()));
                }
            }
        }
    }
    if let Some((_, w)) = best_seg {
        return Some(w);
    }

    let q_tokens = title_tokens(query);
    if q_tokens.len() < 2 {
        return None;
    }
    let mut best_tok: Option<(usize, Value)> = None;
    for w in windows {
        let w_tokens = title_tokens(&window_title_lower(w));
        if w_tokens.is_empty() {
            continue;
        }
        let hits = q_tokens.iter().filter(|t| w_tokens.contains(t)).count();
        if hits >= 2 && hits * 10 >= q_tokens.len() * 6 {
            let score = hits * 100 / q_tokens.len();
            if best_tok.as_ref().map(|(s, _)| score > *s).unwrap_or(true) {
                best_tok = Some((score, w.clone()));
            }
        }
    }
    best_tok.map(|(_, w)| w)
}

/// Matches `target` (or expanded shared/env aliases and fuzzy fallback) against windows carrying `process`.
pub(crate) fn match_window_target(target: &str, windows: &[Value]) -> Option<Value> {
    let env_aliases = read_env_aliases();
    let queries = expand_target_aliases(target, env_aliases.as_deref());
    if queries.is_empty() {
        return None;
    }
    for cand in &queries {
        let c = cand.to_lowercase();
        let c_stem = strip_exe(&c);
        if let Some(w) = windows.iter().find(|w| {
            window_title_lower(w) == c || strip_exe(&window_process_lower(w)) == c_stem
        }) {
            return Some(w.clone());
        }
        if let Some(w) = windows.iter().find(|w| {
            window_title_lower(w).starts_with(&c) || window_process_lower(w).starts_with(&c)
        }) {
            return Some(w.clone());
        }
        if let Some(w) = windows.iter().find(|w| {
            window_title_lower(w).contains(&c) || window_process_lower(w).contains(&c)
        }) {
            return Some(w.clone());
        }
    }
    for cand in &queries {
        if let Some(w) = fuzzy_window_match(&cand.to_lowercase(), windows) {
            return Some(w);
        }
    }
    None
}

/// Resolve `target` (or the foreground window when empty) for manage_window.
pub(super) fn resolve_window_target(target: &str) -> Result<Value, Value> {
    let lw = list_windows_value(false);
    let wins: Vec<Value> = lw
        .get("windows")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if !target.trim().is_empty() {
        if let Some(w) = match_window_target(target, &wins) {
            return Ok(w);
        }
        return Err(json!({
            "error": format!("No visible window matched '{}'.", target),
            "code": "not_found",
            "available_windows": available_titles(&wins, 30),
        }));
    }
    match active_window_value() {
        Ok(w) if w.get("hwnd").and_then(|v| v.as_i64()).unwrap_or(0) != 0 => Ok(w),
        Ok(_) => Err(json!({
            "error": "No active window found.",
            "code": "not_found",
            "available_windows": available_titles(&wins, 30),
        })),
        Err(e) => Err(json!({
            "error": e,
            "code": "not_found",
            "available_windows": available_titles(&wins, 30),
        })),
    }
}

pub(super) fn focus_action(args: &Value) -> Value {
    let query = first_truthy_str(args, &["target", "title", "name", "window"])
        .trim()
        .to_string();
    if query.is_empty() {
        return json!({"error": "focus needs target=<part of the window title>. Call screen(action='list_windows') to list open windows, then pass the title."});
    }
    let lw = list_windows_value(false);
    let wins: Vec<Value> = match lw.get("windows").and_then(|v| v.as_array()) {
        Some(a) => a.clone(),
        None => return json!({"error": py_or_empty(lw.get("error"))}),
    };
    match match_window_target(&query, &wins) {
        None => json!({
            "error": format!("No visible window matched '{}'.", query),
            "code": "not_found",
            "available_windows": available_titles(&wins, 30),
        }),
        Some(w) => {
            let hwnd = w.get("hwnd").and_then(|v| v.as_i64()).unwrap_or(0);
            if let Err(e) = crate::win32_native::focus_window(hwnd) {
                return json!({"error": e});
            }
            let fresh_rect = crate::win32_native::list_windows(false)
                .ok()
                .and_then(|all| all.into_iter().find(|item| item.hwnd == hwnd))
                .map(|item| vec![item.rect[0] as i64, item.rect[1] as i64, item.rect[2] as i64, item.rect[3] as i64])
                .unwrap_or_else(|| rect4(w.get("rect")).to_vec());
            json!({
                "status": "focused",
                "hwnd": hwnd,
                "title": py_or_empty(w.get("title")),
                "rect": fresh_rect,
            })
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Monitor {
    pub(super) index: i64,
    pub(super) primary: bool,
    pub(super) bounds: [i64; 4],
    pub(super) work: [i64; 4],
}

pub(super) fn list_monitors() -> Vec<Monitor> {
    let Ok(native_mons) = crate::win32_native::list_monitors() else {
        return Vec::new();
    };
    let mut out: Vec<Monitor> = native_mons
        .into_iter()
        .map(|m| Monitor {
            index: 0,
            primary: m.primary,
            bounds: m.bounds,
            work: m.work,
        })
        .collect();
    out.sort_by(|a, b| {
        let pa = if a.primary { 0 } else { 1 };
        let pb = if b.primary { 0 } else { 1 };
        (pa, a.bounds[0], a.bounds[1]).cmp(&(pb, b.bounds[0], b.bounds[1]))
    });
    for (i, m) in out.iter_mut().enumerate() {
        m.index = i as i64 + 1;
    }
    out
}

pub(super) fn default_monitors() -> Vec<Monitor> {
    vec![Monitor {
        index: 1,
        primary: true,
        bounds: [0, 0, 1920, 1080],
        work: [0, 0, 1920, 1040],
    }]
}

/// win_windows._current_monitor_index.
pub(super) fn current_monitor_index(win_rect: Option<[i64; 4]>, monitors: &[Monitor]) -> i64 {
    if monitors.is_empty() {
        return 1;
    }
    let wr = match win_rect {
        Some(r) => r,
        None => return monitors[0].index,
    };
    let cx = (wr[0] + wr[2]) as f64 / 2.0;
    let cy = (wr[1] + wr[3]) as f64 / 2.0;
    for m in monitors {
        let l = m.bounds[0] as f64;
        let t = m.bounds[1] as f64;
        let r = m.bounds[2] as f64;
        let b = m.bounds[3] as f64;
        if l <= cx && cx < r && t <= cy && cy < b {
            return m.index;
        }
    }
    let mut best = &monitors[0];
    let mut best_d = f64::MAX;
    for m in monitors {
        let d = (cx - (m.bounds[0] + m.bounds[2]) as f64 / 2.0).abs()
            + (cy - (m.bounds[1] + m.bounds[3]) as f64 / 2.0).abs();
        if d < best_d {
            best_d = d;
            best = m;
        }
    }
    best.index
}

/// win_windows.compute_window_rect: (x, y, w, h) inside a work area.
pub(super) fn compute_window_rect(op: &str, work: [i64; 4]) -> Option<[i64; 4]> {
    let left = work[0];
    let top = work[1];
    let right = work[2];
    let bottom = work[3];
    let w = (right - left).max(1);
    let h = (bottom - top).max(1);
    let norm = op.trim().to_lowercase();
    match norm.as_str() {
        "snap_left" => Some([left, top, w / 2, h]),
        "snap_right" => {
            let half = w / 2;
            Some([left + half, top, w - half, h])
        }
        "snap_top" => Some([left, top, w, h / 2]),
        "snap_bottom" => {
            let half = h / 2;
            Some([left, top + half, w, h - half])
        }
        "center" => {
            let cw = 200.max(py_round(w as f64 * 0.75));
            let ch = 150.max(py_round(h as f64 * 0.80));
            let cx = left + floor_div(w - cw, 2);
            let cy = top + floor_div(h - ch, 2);
            Some([cx, cy, cw, ch])
        }
        _ => None,
    }
}

pub(super) const WINDOW_OPS: &[&str] = &[
    "snap_left",
    "snap_right",
    "snap_top",
    "snap_bottom",
    "center",
    "max",
    "maximize",
    "min",
    "minimize",
    "restore",
    "pin",
    "unpin",
    "move_monitor",
    "close",
    "opacity",
    "tile_pair",
    "desktop_left",
    "desktop_right",
    "desktop_new",
    "save_workspace",
    "load_workspace",
    "list_workspaces",
];

pub(super) const WIN_OP_ALIAS_KEYS: &[&str] = &[
    "maximize",
    "map",
    "full",
    "fullscreen",
    "unmaximize",
    "un_maximize",
    "minimize",
    "minimise",
    "hide",
    "left",
    "half_left",
    "right",
    "half_right",
    "top",
    "bottom",
    "always_on_top",
    "topmost",
    "transparent",
    "alpha",
    "split",
    "side_by_side",
    "prev_desktop",
    "next_desktop",
    "new_desktop",
    "workspace_save",
    "workspace_load",
    "workspaces",
];

pub(super) fn win_op_alias(op: &str) -> Option<&'static str> {
    Some(match op {
        "maximize" | "map" | "full" | "fullscreen" => "max",
        "unmaximize" | "un_maximize" => "restore",
        "minimize" | "minimise" | "hide" => "min",
        "left" | "half_left" => "snap_left",
        "right" | "half_right" => "snap_right",
        "top" => "snap_top",
        "bottom" => "snap_bottom",
        "always_on_top" | "topmost" => "pin",
        "transparent" | "alpha" => "opacity",
        "split" | "side_by_side" => "tile_pair",
        "prev_desktop" => "desktop_left",
        "next_desktop" => "desktop_right",
        "new_desktop" => "desktop_new",
        "workspace_save" => "save_workspace",
        "workspace_load" => "load_workspace",
        "workspaces" => "list_workspaces",
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// window workspaces (win_windows.save_workspace / load_workspace / list_workspaces)
// ---------------------------------------------------------------------------

pub(super) fn default_workspace_path() -> PathBuf {
    crate::state_dir().join("workspaces.json")
}

pub(super) fn load_workspace_store(path: &Path) -> serde_json::Map<String, Value> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(&raw).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

pub(super) fn now_stamp_utc() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (y, m, d) = crate::civil_from_days(secs.div_euclid(86_400));
    let rem = secs.rem_euclid(86_400);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

pub(super) fn clean_workspace_name(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn save_workspace_at(path: &Path, name: &str, wins: &[Value]) -> Value {
    let clean = clean_workspace_name(name);
    if clean.is_empty() {
        return json!({"error": "save_workspace requires a profile name, e.g. 'coding'."});
    }
    let mut entries: Vec<Value> = Vec::new();
    for w in wins {
        let Some(rect) = w.get("rect").and_then(|r| r.as_array()) else { continue };
        if rect.len() != 4 {
            continue;
        }
        let mut nums = [0i64; 4];
        let mut ok = true;
        for (i, item) in rect.iter().enumerate() {
            if let Some(n) = py_int(item) {
                nums[i] = n;
            } else {
                ok = false;
                break;
            }
        }
        if !ok {
            continue;
        }
        if (nums[2] - nums[0]) < 80 || (nums[3] - nums[1]) < 60 {
            continue;
        }
        let proc_name = py_or_empty(w.get("process"));
        let title: String = py_or_empty(w.get("title")).chars().take(120).collect();
        entries.push(json!({
            "process": proc_name,
            "title": title,
            "rect": nums.to_vec(),
        }));
    }
    let mut data = load_workspace_store(path);
    data.insert(
        clean.clone(),
        json!({
            "saved_at": now_stamp_utc(),
            "windows": entries,
        }),
    );
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(body) = serde_json::to_string_pretty(&Value::Object(data)) {
        let _ = std::fs::write(path, format!("{body}\n"));
    }
    let count = entries.len();
    json!({
        "status": "ok",
        "op": "save_workspace",
        "name": clean,
        "count": count,
        "path": path.display().to_string(),
    })
}

pub(super) fn list_workspaces_at(path: &Path) -> Value {
    let data = load_workspace_store(path);
    let mut summary = serde_json::Map::new();
    for (k, v) in data.iter() {
        if let Some(obj) = v.as_object() {
            let count = obj
                .get("windows")
                .and_then(|w| w.as_array())
                .map(|a| a.len())
                .unwrap_or(0);
            summary.insert(k.clone(), json!(count));
        }
    }
    let count = summary.len();
    json!({
        "status": "ok",
        "op": "list_workspaces",
        "count": count,
        "workspaces": Value::Object(summary),
    })
}

pub(super) fn load_workspace_at<F>(
    path: &Path,
    name: &str,
    wins: &[Value],
    mut mover: F,
) -> Value
where
    F: FnMut(i64, i64, i64, i64, i64) -> Result<(), String>,
{
    let clean = clean_workspace_name(name);
    if clean.is_empty() {
        return json!({"error": "load_workspace requires a profile name."});
    }
    let data = load_workspace_store(path);
    let key = data
        .keys()
        .find(|k| k.to_lowercase() == clean.to_lowercase())
        .cloned();
    let Some(key) = key else {
        let mut available: Vec<String> = data.keys().cloned().collect();
        available.sort();
        return json!({
            "error": format!("Workspace '{clean}' not found."),
            "available": available,
        });
    };
    let saved = data
        .get(&key)
        .and_then(|v| v.get("windows"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut used: Vec<i64> = Vec::new();
    let mut restored = 0usize;
    let mut missing: Vec<String> = Vec::new();
    for item in saved {
        let proc_q = py_or_empty(item.get("process")).to_lowercase();
        let proc_q = proc_q.strip_suffix(".exe").unwrap_or(&proc_q).to_string();
        let title_q = py_or_empty(item.get("title")).to_lowercase();
        let title_prefix: String = title_q.chars().take(24).collect();
        let mut hit: Option<Value> = None;
        for w in wins {
            let h = w.get("hwnd").and_then(py_int).unwrap_or(0);
            if h == 0 || used.contains(&h) {
                continue;
            }
            let wp_raw = py_or_empty(w.get("process")).to_lowercase();
            let wp = wp_raw.strip_suffix(".exe").unwrap_or(&wp_raw);
            let wt = py_or_empty(w.get("title")).to_lowercase();
            if (!proc_q.is_empty() && wp == proc_q)
                || (!title_q.is_empty() && wt.contains(&title_prefix))
            {
                hit = Some(w.clone());
                break;
            }
        }
        let Some(hit) = hit else {
            let label = {
                let p = py_or_empty(item.get("process"));
                if !p.is_empty() {
                    p
                } else {
                    let t = py_or_empty(item.get("title"));
                    if t.is_empty() { "unknown".to_string() } else { t }
                }
            };
            missing.push(label);
            continue;
        };
        let Some(raw_rect) = item.get("rect").and_then(|v| v.as_array()) else { continue };
        if raw_rect.len() != 4 {
            continue;
        }
        let mut nums = [0i64; 4];
        let mut ok = true;
        for (i, v) in raw_rect.iter().enumerate() {
            if let Some(n) = py_int(v) {
                nums[i] = n;
            } else {
                ok = false;
                break;
            }
        }
        if !ok {
            continue;
        }
        let hwnd = hit.get("hwnd").and_then(py_int).unwrap_or(0);
        used.push(hwnd);
        let _ = mover(hwnd, nums[0], nums[1], (nums[2] - nums[0]).max(200), (nums[3] - nums[1]).max(150));
        restored += 1;
    }
    json!({
        "status": "ok",
        "op": "load_workspace",
        "name": key,
        "restored": restored,
        "missing": missing,
    })
}

pub(super) fn winop(op: &str, hwnd: i64, x: i64, y: i64, w: i64, h: i64, alpha: i64) -> Result<(), String> {
    crate::win32_native::window_op(
        op,
        hwnd,
        x as i32,
        y as i32,
        w as i32,
        h as i32,
        alpha.clamp(0, 255) as u8,
    )
}

pub(super) fn parse_monitor_arg(monitor: &Value, monitors: &[Monitor]) -> Result<i64, Value> {
    let idx = match py_int(monitor) {
        Some(i) => i,
        None => return Err(json!({"error": "monitor must be an integer monitor index (starting at 1)."})),
    };
    if idx < 1 || idx > monitors.len() as i64 {
        return Err(json!({"error": format!("Monitor {} not found ({} active).", py_str(monitor), monitors.len())}));
    }
    Ok(idx)
}

/// Checks whether a window's actual rect/minimized state matches the requested layout op.
pub(super) fn verify_window_postcondition(
    op: &str,
    work: [i64; 4],
    actual_rect: [i64; 4],
    minimized: bool,
) -> (bool, String) {
    let [wl, wt, wr, wb] = work;
    let ww = (wr - wl).max(1);
    let wh = (wb - wt).max(1);
    let [al, at, ar, ab] = actual_rect;
    let aw = (ar - al).max(0);
    let ah = (ab - at).max(0);
    // Allow ±24px for Windows invisible DWM frame shadows.
    const TOL: i64 = 24;
    match op {
        "snap_left" => (
            !minimized && (al - wl).abs() <= TOL && aw <= ww * 58 / 100,
            format!("left edge near {wl} and width <= 58% of {ww}"),
        ),
        "snap_right" => (
            !minimized && (ar - wr).abs() <= TOL && aw <= ww * 58 / 100,
            format!("right edge near {wr} and width <= 58% of {ww}"),
        ),
        "snap_top" => (
            !minimized && (at - wt).abs() <= TOL && ah <= wh * 58 / 100,
            format!("top edge near {wt} and height <= 58% of {wh}"),
        ),
        "snap_bottom" => (
            !minimized && (ab - wb).abs() <= TOL && ah <= wh * 58 / 100,
            format!("bottom edge near {wb} and height <= 58% of {wh}"),
        ),
        "max" => (
            !minimized && aw >= ww * 90 / 100 && ah >= wh * 85 / 100,
            format!("width >= 90% of {ww} and height >= 85% of {wh}"),
        ),
        "min" => (
            minimized || al <= -16_000,
            "window minimized".to_string(),
        ),
        "restore" => (
            !minimized && aw > 120 && ah > 120,
            "window visible and not minimized".to_string(),
        ),
        "center" => {
            let acx = al + aw / 2;
            let wcx = wl + ww / 2;
            (
                !minimized && (acx - wcx).abs() <= ww / 8,
                format!("horizontal center near {wcx}"),
            )
        }
        _ => (true, String::new()),
    }
}

/// Reads a window's final rect/minimized state and records deterministic post-condition verification.
fn attach_window_verification(out: &mut Value, op: &str, hwnd: i64, work: [i64; 4], wait_ms: u64) {
    if !matches!(
        op,
        "snap_left" | "snap_right" | "snap_top" | "snap_bottom" | "max" | "min" | "restore" | "center" | "close"
    ) {
        return;
    }
    if wait_ms > 0 {
        std::thread::sleep(std::time::Duration::from_millis(wait_ms));
    }
    let wins = crate::win32_native::list_windows(false).unwrap_or_default();
    let found = wins.into_iter().find(|w| w.hwnd == hwnd);
    if op == "close" {
        let closed = found.is_none();
        out["verified"] = json!(closed);
        if !closed {
            out["verify_expected"] = json!("window handle closed");
            out["warning"] = json!("Window is still open after close request. Do not claim it closed.");
        }
        return;
    }
    let minimized = crate::win32_native::is_window_minimized(hwnd);
    let actual_rect = found.map(|w| w.rect).unwrap_or([0, 0, 0, 0]);
    if op != "min" && actual_rect == [0, 0, 0, 0] && !minimized {
        out["verified"] = json!(false);
        out["warning"] = json!("Window state could not be read back after layout op.");
        return;
    }
    let (ok, expected) = verify_window_postcondition(op, work, actual_rect, minimized);
    out["verified"] = json!(ok);
    out["actual_rect"] = json!(actual_rect.to_vec());
    if !ok {
        out["verify_expected"] = json!(expected);
        out["warning"] = json!("Window bounds did not match requested layout. Do not claim completion.");
    }
}

/// Returns the native Windows 11 snap hotkey for horizontal half-snaps (`None` for vertical/center).
pub(super) fn native_snap_hotkey(op: &str) -> Option<&'static str> {
    match op.trim().to_lowercase().as_str() {
        "snap_left" => Some("win+left"),
        "snap_right" => Some("win+right"),
        _ => None,
    }
}

/// Focuses `hwnd` and triggers Windows 11 native snap (`Win+Left`/`Win+Right`).
/// Returns `Ok(Some(actual_rect))` when snapped, `Ok(None)` when caller should fall back to `MoveWindow`.
fn try_native_snap(hwnd: i64, norm_op: &str) -> Option<[i64; 4]> {
    let hk = native_snap_hotkey(norm_op)?;
    if crate::win32_native::focus_window(hwnd).is_err() {
        return None;
    }
    std::thread::sleep(std::time::Duration::from_millis(50));
    // Guard against snapping the wrong window if Windows denied foreground focus.
    if crate::win32_native::active_window().map(|w| w.hwnd).ok() != Some(hwnd) {
        return None;
    }
    let res = hotkey_send(hk);
    if res.get("error").is_some() {
        return None;
    }
    std::thread::sleep(std::time::Duration::from_millis(75));
    crate::win32_native::list_windows(false)
        .ok()
        .and_then(|wins| wins.into_iter().find(|w| w.hwnd == hwnd))
        .map(|w| w.rect)
}

pub(super) fn tile_pair_action(target: &str, monitor_arg: &Value) -> Result<Value, String> {
    let normalized = target
        .replace(" and ", ",")
        .replace(" และ ", ",")
        .replace(" กับ ", ",");
    let mut parts: Vec<&str> = normalized
        .split(|c| c == ',' || c == '+' || c == '|' || c == '/')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if parts.len() == 1 {
        let ws_parts: Vec<&str> = parts[0].split_whitespace().collect();
        if ws_parts.len() == 2 {
            parts = ws_parts;
        }
    }
    if parts.len() < 2 {
        return Ok(json!({
            "error": "tile_pair requires two window targets separated by a comma, e.g. 'Brave, Code'.",
            "code": "invalid_arg",
            "do_not_claim_done": true,
            "suggestion": "For a single window use op='snap_left' or op='snap_right'. For two windows separate them with a comma, e.g. 'Brave, Code'.",
        }));
    }
    let w_left = match resolve_window_target(parts[0]) {
        Ok(w) => w,
        Err(e) => return Ok(e),
    };
    let w_right = match resolve_window_target(parts[1]) {
        Ok(w) => w,
        Err(e) => return Ok(e),
    };
    let mut monitors = list_monitors();
    if monitors.is_empty() {
        monitors = default_monitors();
    }
    let target_mon_idx = if !monitor_arg.is_null() {
        match parse_monitor_arg(monitor_arg, &monitors) {
            Ok(i) => i,
            Err(e) => return Ok(e),
        }
    } else {
        1
    };
    let work = monitors[(target_mon_idx - 1) as usize].work;
    let lh = w_left.get("hwnd").and_then(|v| v.as_i64()).unwrap_or(0);
    let rh = w_right.get("hwnd").and_then(|v| v.as_i64()).unwrap_or(0);
    let (l_rect, r_rect, driver) = if monitor_arg.is_null() {
        if let (Some(lr), Some(rr)) = (
            try_native_snap(lh, "snap_left"),
            try_native_snap(rh, "snap_right"),
        ) {
            (lr, rr, "win32_snap")
        } else {
            let l_rect = compute_window_rect("snap_left", work).expect("snap_left rect");
            let r_rect = compute_window_rect("snap_right", work).expect("snap_right rect");
            if let Err(e) = winop("move", lh, l_rect[0], l_rect[1], l_rect[2], l_rect[3], 0) {
                return Ok(json!({"error": e}));
            }
            if let Err(e) = winop("move", rh, r_rect[0], r_rect[1], r_rect[2], r_rect[3], 0) {
                return Ok(json!({"error": e}));
            }
            (l_rect, r_rect, "move_window")
        }
    } else {
        let l_rect = compute_window_rect("snap_left", work).expect("snap_left rect");
        let r_rect = compute_window_rect("snap_right", work).expect("snap_right rect");
        if let Err(e) = winop("move", lh, l_rect[0], l_rect[1], l_rect[2], l_rect[3], 0) {
            return Ok(json!({"error": e}));
        }
        if let Err(e) = winop("move", rh, r_rect[0], r_rect[1], r_rect[2], r_rect[3], 0) {
            return Ok(json!({"error": e}));
        }
        (l_rect, r_rect, "move_window")
    };
    Ok(json!({
        "status": "ok",
        "op": "tile_pair",
        "driver": driver,
        "monitor": target_mon_idx,
        "left": {"hwnd": lh, "title": py_or_empty(w_left.get("title")), "rect": l_rect.to_vec()},
        "right": {"hwnd": rh, "title": py_or_empty(w_right.get("title")), "rect": r_rect.to_vec()},
    }))
}

pub(super) fn window_action(args: &Value) -> Result<Value, String> {
    let op_raw = {
        let s = first_truthy_str(args, &["op", "direction", "kind"]);
        let s = if s.trim().is_empty() {
            "center".to_string()
        } else {
            s
        };
        s.trim().to_lowercase()
    };
    let target = first_truthy_str(args, &["target", "name", "title", "window"]);
    let monitor_arg = args.get("monitor").cloned().unwrap_or(Value::Null);
    let value = if let Some(v) = args.get("value") {
        v.clone()
    } else {
        args.get("amount").cloned().unwrap_or(Value::Null)
    };

    if op_raw == "list" {
        let lw = list_windows_value(false);
        if lw.get("windows").is_none() {
            return Ok(lw);
        }
        return Ok(json!({"status": "ok", "windows": lw["windows"], "count": lw["count"]}));
    }
    // Route common model aliases cleanly to focus_action instead of failing with invalid_arg.
    if matches!(op_raw.as_str(), "focus" | "activate" | "bring_to_front") {
        return Ok(focus_action(args));
    }
    let norm = win_op_alias(&op_raw)
        .unwrap_or(op_raw.as_str())
        .to_string();
    if !WINDOW_OPS.contains(&norm.as_str()) {
        let mut ops: Vec<String> = WINDOW_OPS
            .iter()
            .chain(WIN_OP_ALIAS_KEYS.iter())
            .map(|s| s.to_string())
            .collect();
        ops.sort();
        ops.dedup();
        ops.truncate(40);
        return Ok(json!({
            "error": format!("Unknown window op '{}'. Valid ops: {}. To maximize a window use op='max' (or 'map').", op_raw, ops.join(", ")),
            "code": "invalid_arg",
            "valid_ops": ops,
        }));
    }
    if norm == "list_workspaces" {
        return Ok(list_workspaces_at(&default_workspace_path()));
    }
    if norm == "save_workspace" {
        let clean = clean_workspace_name(&target);
        if clean.is_empty() {
            return Ok(json!({"error": "save_workspace requires a profile name, e.g. 'coding'."}));
        }
        let lw = list_windows_value(false);
        let wins = lw
            .get("windows")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        return Ok(save_workspace_at(&default_workspace_path(), &clean, &wins));
    }
    if norm == "load_workspace" {
        let clean = clean_workspace_name(&target);
        if clean.is_empty() {
            return Ok(json!({"error": "load_workspace requires a profile name."}));
        }
        let path = default_workspace_path();
        let data = load_workspace_store(&path);
        let key = data
            .keys()
            .find(|k| k.to_lowercase() == clean.to_lowercase())
            .cloned();
        if key.is_none() {
            let mut available: Vec<String> = data.keys().cloned().collect();
            available.sort();
            return Ok(json!({
                "error": format!("Workspace '{clean}' not found."),
                "available": available,
            }));
        }
        let lw = list_windows_value(false);
        let wins = lw
            .get("windows")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        return Ok(load_workspace_at(&path, &clean, &wins, |hwnd, x, y, w, h| {
            winop("move", hwnd, x, y, w, h, 0)
        }));
    }
    if matches!(norm.as_str(), "desktop_left" | "desktop_right" | "desktop_new") {
        let hk = match norm.as_str() {
            "desktop_left" => "win+ctrl+left",
            "desktop_right" => "win+ctrl+right",
            _ => "win+ctrl+d",
        };
        let res = hotkey_send(hk);
        if res.get("error").is_some() {
            return Ok(res);
        }
        return Ok(json!({"status": "ok", "op": norm, "hotkey": hk}));
    }
    if norm == "tile_pair" {
        let mut pair_target = target.clone();
        let has_sep = pair_target.contains(',')
            || pair_target.contains('+')
            || pair_target.contains('|')
            || pair_target.contains('/')
            || pair_target.contains(" and ")
            || pair_target.contains(" และ ")
            || pair_target.contains(" กับ ")
            || pair_target.split_whitespace().count() >= 2;
        if !has_sep {
            let second = first_truthy_str(args, &["window", "value", "browser"])
                .trim()
                .to_string();
            if !second.is_empty() && !second.eq_ignore_ascii_case(pair_target.trim()) {
                pair_target = format!("{pair_target}, {second}");
            }
        }
        return tile_pair_action(&pair_target, &monitor_arg);
    }

    let win = match resolve_window_target(&target) {
        Ok(w) => w,
        Err(e) => return Ok(e),
    };
    let hwnd = win.get("hwnd").and_then(|v| v.as_i64()).unwrap_or(0);
    let title = py_or_empty(win.get("title"));
    let win_rect: Option<[i64; 4]> = win.get("rect").and_then(|v| v.as_array()).map(|_| rect4(win.get("rect")));
    let mut monitors = list_monitors();
    if monitors.is_empty() {
        monitors = default_monitors();
    }
    let cur_idx = current_monitor_index(win_rect, &monitors);
    let mut target_mon_idx = cur_idx;
    if !monitor_arg.is_null() {
        match parse_monitor_arg(&monitor_arg, &monitors) {
            Ok(i) => target_mon_idx = i,
            Err(e) => return Ok(e),
        }
    } else if norm == "move_monitor" {
        if monitors.len() < 2 {
            return Ok(json!({"error": "Only 1 active monitor detected; cannot move to another monitor."}));
        }
        target_mon_idx = (cur_idx % monitors.len() as i64) + 1;
    }
    let work = monitors[(target_mon_idx - 1) as usize].work;
    let mut out_rect: Option<[i64; 4]> = None;
    let mut snap_driver: Option<&'static str> = None;

    match norm.as_str() {
        "snap_left" | "snap_right" | "snap_top" | "snap_bottom" | "center" => {
            if target_mon_idx == cur_idx {
                if let Some(actual) = try_native_snap(hwnd, &norm) {
                    out_rect = Some(actual);
                    snap_driver = Some("win32_snap");
                }
            }
            if out_rect.is_none() {
                let rect = match compute_window_rect(&norm, work) {
                    Some(r) => r,
                    None => return Ok(json!({"error": format!("Cannot compute rect for '{}'.", norm)})),
                };
                if let Err(e) = winop("move", hwnd, rect[0], rect[1], rect[2], rect[3], 0) {
                    return Ok(json!({"error": e}));
                }
                out_rect = Some(rect);
                snap_driver = Some("move_window");
            }
        }
        "max" | "min" | "restore" | "pin" | "unpin" | "close" => {
            if let Err(e) = winop(&norm, hwnd, 0, 0, 0, 0, 0) {
                return Ok(json!({"error": e}));
            }
        }
        "move_monitor" => {
            let mut rect = compute_window_rect("center", work);
            if let Some(cur_r) = win_rect {
                let ww = 320.max((cur_r[2] - cur_r[0]).min(work[2] - work[0]));
                let hh = 240.max((cur_r[3] - cur_r[1]).min(work[3] - work[1]));
                let x = work[0] + floor_div((work[2] - work[0]) - ww, 2);
                let y = work[1] + floor_div((work[3] - work[1]) - hh, 2);
                rect = Some([x, y, ww, hh]);
            }
            if let Some(r) = rect {
                if let Err(e) = winop("move", hwnd, r[0], r[1], r[2], r[3], 0) {
                    return Ok(json!({"error": e}));
                }
                out_rect = Some(r);
            }
        }
        "opacity" => {
            let pct: i64;
            if value.is_null() || py_str(&value).trim().is_empty() {
                pct = 80;
            } else {
                match py_float(&value) {
                    Some(f) => pct = py_round(f).clamp(20, 100),
                    None => {
                        return Ok(json!({"error": "opacity requires a percentage between 20 and 100."}))
                    }
                }
            }
            let alpha = py_round(pct as f64 * 255.0 / 100.0);
            if let Err(e) = winop("opacity", hwnd, 0, 0, 0, 0, alpha) {
                return Ok(json!({"error": e}));
            }
            return Ok(json!({
                "status": "ok",
                "op": "opacity",
                "hwnd": hwnd,
                "title": title,
                "opacity": pct,
                "monitor": target_mon_idx,
            }));
        }
        _ => {}
    }

    let mut out = json!({
        "status": "ok",
        "op": norm,
        "hwnd": hwnd,
        "title": title,
        "monitor": target_mon_idx,
    });
    if let Some(r) = out_rect {
        out["rect"] = json!(r.to_vec());
    }
    if let Some(d) = snap_driver {
        out["driver"] = json!(d);
    }
    let wait_ms = if snap_driver == Some("win32_snap") { 0 } else { 40 };
    attach_window_verification(&mut out, &norm, hwnd, work, wait_ms);
    Ok(out)
}

#[cfg(test)]
mod postcondition_tests {
    use super::verify_window_postcondition;

    #[test]
    fn verify_window_postcondition_checks_snaps_max_min_and_center() {
        let work = [0, 0, 1920, 1040];
        assert!(verify_window_postcondition("snap_left", work, [-7, 0, 967, 1047], false).0);
        assert!(!verify_window_postcondition("snap_left", work, [960, 0, 1920, 1040], false).0);
        assert!(verify_window_postcondition("snap_right", work, [953, 0, 1927, 1047], false).0);
        assert!(!verify_window_postcondition("snap_right", work, [0, 0, 1920, 1040], false).0);
        assert!(verify_window_postcondition("max", work, [-8, -8, 1928, 1048], false).0);
        assert!(!verify_window_postcondition("max", work, [100, 100, 900, 600], false).0);
        assert!(verify_window_postcondition("min", work, [-32000, -32000, -31840, -31972], true).0);
        assert!(!verify_window_postcondition("min", work, [0, 0, 960, 1040], false).0);
        assert!(verify_window_postcondition("center", work, [460, 120, 1460, 920], false).0);
        assert!(!verify_window_postcondition("center", work, [0, 0, 600, 600], false).0);
    }
}

// ---------------------------------------------------------------------------
// click / drag / scroll / type / hotkey / media
// ---------------------------------------------------------------------------

