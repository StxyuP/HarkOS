use super::*;

pub(super) const MAX_ELEMENTS: i64 = 80;

pub(super) const ELEMENTS: &str = r#"a, button, input, select, textarea, [draggable=true], [dropzone], [data-drop], [data-dropzone], [data-drop-target], .dropzone, [class*="dropzone"], [ondrop], [ondragover], [role=button], [role=link], [role=tab], [role=menuitem], [role=option], [role=combobox], [role=switch], [role=checkbox], [role=radio], [contenteditable=true]"#;

pub(super) const SNAPSHOT_JS: &str = r#"({selector, maxRows, startRef}) => {
  document.querySelectorAll('[data-hark-ref]').forEach(el => el.removeAttribute('data-hark-ref'));
  const nodes = Array.from(document.querySelectorAll(selector));
  const candidates = [];
  for (let i = 0; i < nodes.length; i++) {
    const el = nodes[i];
    const tag = (el.tagName || '').toLowerCase();
    const inputType = tag === 'input' ? (el.type || '').toLowerCase() : '';
    const isFile = inputType === 'file';
    if (!isFile) {
      const style = window.getComputedStyle(el);
      if (style.display === 'none' || style.visibility === 'hidden' || style.opacity === '0') continue;
      const rect = el.getBoundingClientRect();
      if (rect.width <= 0 || rect.height <= 0) continue;
    }
    let name = (el.getAttribute('aria-label') || el.innerText || '').trim();
    if (!name) name = (el.getAttribute('placeholder') || el.getAttribute('name') || el.getAttribute('title') || '').trim();
    name = name.replace(/\s+/g, ' ').slice(0, 120);
    if (!name && !isFile && tag !== 'input' && tag !== 'textarea' && tag !== 'select') continue;
    let prio = 2;
    if (el.matches('a#video-title, h1 a, h2 a, h3 a, article a, main a, [role="main"] a, ytd-video-renderer a#video-title, ytd-compact-video-renderer a')) {
      prio = 0;
    } else if (tag === 'input' || tag === 'textarea' || tag === 'select' || el.isContentEditable) {
      prio = 1;
    } else if (el.closest('main, [role="main"], article, #contents')) {
      prio = 1;
    }
    candidates.push({el, tag, name, prio, idx: i, inputType});
  }
  candidates.sort((a, b) => (a.prio - b.prio) || (a.idx - b.idx));
  const picked = candidates.slice(0, maxRows);
  const out = [];
  for (let i = 0; i < picked.length; i++) {
    const c = picked[i];
    const ref = startRef + i;
    c.el.setAttribute('data-hark-ref', String(ref));
    const role = (c.el.getAttribute('role') || '').toLowerCase();
    const ariaChecked = c.el.getAttribute('aria-checked') || '';
    const effective = (c.inputType === 'checkbox' || c.inputType === 'radio')
      ? c.inputType
      : ((role === 'switch' || role === 'checkbox' || role === 'radio') ? role : '');
    const row = {ref, tag: c.tag, name: c.name};
    if (effective) {
      row.type = effective;
      if (typeof c.el.checked === 'boolean') row.checked = c.el.checked;
      else if (ariaChecked === 'true' || ariaChecked === 'false') row.checked = ariaChecked === 'true';
    } else if (c.inputType === 'file') {
      row.type = 'file';
      if (c.el.accept) row.accept = String(c.el.accept).slice(0, 120);
      if (c.el.multiple) row.multiple = true;
    }
    out.push(row);
  }
  return out;
}"#;

pub(super) const VISIBLE_TEXT_JS: &str = r#"() => {
  const start = document.body || document.documentElement;
  let out = '';
  const stack = [start];
  while (stack.length) {
    const cur = stack.pop();
    if (typeof cur === 'string') { out += cur; continue; }
    const kids = cur === start ? cur.childNodes : (cur.shadowRoot || cur).childNodes;
    for (let i = kids.length - 1; i >= 0; i--) {
      const n = kids[i];
      if (n.nodeType === 3) { stack.push(n.textContent); continue; }
      if (n.nodeType !== 1) continue;
      const cs = getComputedStyle(n);
      const rect = n.getBoundingClientRect();
      if (cs.display === 'none' || cs.visibility === 'hidden' || (rect.width === 0 && rect.height === 0)) continue;
      if (n.tagName === 'SCRIPT' || n.tagName === 'STYLE') continue;
      const block = cs.display === 'block' || cs.display === 'flex' || cs.display === 'grid' || cs.display === 'list-item';
      if (block) stack.push(String.fromCharCode(10));
      stack.push(n.shadowRoot || n);
    }
  }
  return out;
}"#;

pub(super) const PAGE_INFO_JS: &str = "({url: String(location.href || ''), title: String(document.title || '')})";
pub(super) const IFRAME_COUNT_JS: &str = "document.querySelectorAll('iframe').length";
pub(super) const AUDIBLE_JS: &str = "(() => { const m = document.querySelector('video, audio'); return !!(m && !m.paused); })()";
pub(super) const MEDIA_LEVEL_JS: &str = "(() => { const v = document.querySelector('video, audio'); return v ? {volume: v.volume, muted: !!v.muted} : null; })()";

pub(super) const MEDIA_ACTIONS: [&str; 14] = [
    "list_tracks",
    "mute",
    "next",
    "pause",
    "pick_track",
    "play",
    "previous",
    "search_in_tab",
    "seek",
    "status",
    "toggle",
    "unmute",
    "volume_down",
    "volume_up",
];

/// hark/tools/browser.py `_MEDIA_SELECTOR_DEFAULTS` (the Forge adapter overrides are not
/// available to the Rust core; the defaults are used).
pub(super) fn media_selectors() -> Value {
    json!({
        "list_tracks": "a#video-title, ytd-compact-video-renderer a#thumbnail, [data-testid=\"tracklist-row\"]",
        "pick_track": "a#video-title, ytd-compact-video-renderer a#video-title, [data-testid=\"tracklist-row\"] button",
        "next_button": ".ytp-next-button, [data-testid=\"control-button-skip-forward\"]",
        "prev_button": ".ytp-prev-button, [data-testid=\"control-button-skip-back\"]",
    })
}

pub(super) const MEDIA_JS_TEMPLATE: &str = r#"(() => { const p = __PAYLOAD__; const sel = p.selectors || {}; const v = document.querySelector('video, audio'); if (p.action === 'list_tracks') { const els = Array.from(document.querySelectorAll(sel.list_tracks || 'a#video-title')); const items = els.slice(0, 12).map((el, i) => ({index: i+1, title: (el.getAttribute('title') || el.innerText || '').trim().slice(0, 100)})).filter(x => x.title); return {ok: true, tracks: items, title: document.title}; } if (p.action === 'pick_track') { const els = Array.from(document.querySelectorAll(sel.pick_track || 'a#video-title')); let target = null; if (p.query) { const q = p.query.toLowerCase(); target = els.find(el => ((el.getAttribute('title')||el.innerText||'').toLowerCase()).includes(q)); } if (!target) target = els[Math.max(0, (p.index || 1) - 1)]; if (!target) return {ok: false, error: 'No matching track in tab.'}; target.click(); return {ok: true, picked: (target.getAttribute('title') || target.innerText || '').trim().slice(0, 100)}; } if (p.action === 'next') { const b = document.querySelector(sel.next_button || '.ytp-next-button'); if (!b) return {ok: false, error: 'No next button found in tab.'}; b.click(); return {ok: true, action: 'next'}; } if (p.action === 'previous') { const b = document.querySelector(sel.prev_button || '.ytp-prev-button'); if (!b) return {ok: false, error: 'No previous button found in tab.'}; b.click(); return {ok: true, action: 'previous'}; } if (!v) return {ok: false, error: 'No video/audio element found in tab.', title: document.title}; if (p.action === 'play') v.play(); else if (p.action === 'pause') v.pause(); else if (p.action === 'toggle') { if (v.paused) v.play(); else v.pause(); } else if (p.action === 'seek') { const nextT = p.mode === 'delta' ? (v.currentTime + p.seconds) : p.seconds; v.currentTime = Math.max(0, Math.min(v.duration || nextT, nextT)); } else if (p.action === 'mute') v.muted = true; else if (p.action === 'unmute') v.muted = false; else if (p.action === 'volume_down') { v.muted = false; v.volume = Math.max(0, Math.min(1, (v.volume || 0) - 0.1)); } else if (p.action === 'volume_up') { v.muted = false; v.volume = Math.max(0, Math.min(1, (v.volume || 0) + 0.1)); } return {ok: true, title: document.title, paused: v.paused, muted: !!v.muted, volume: Math.round((v.volume || 0) * 100) / 100, currentTime: Math.round(v.currentTime || 0), duration: Math.round(v.duration || 0)}; })()"#;

// ---------------------------------------------------------------------------
// read / snapshot shaping (pure)
// ---------------------------------------------------------------------------

/// Port of `BrowserSession.read` head/tail capping.
pub(super) fn clip_read_text(raw: &str, limit: i64) -> (String, usize, bool) {
    let cap = if limit == 0 { 4000 } else { limit }.clamp(200, 16000) as usize;
    let chars = raw.chars().count();
    if chars <= cap {
        return (raw.to_string(), chars, false);
    }
    let cut = cap - 28;
    let head = ((cut * 2) / 3).max(1);
    let tail = (cut - head).max(1);
    let head_str: String = raw.chars().take(head).collect();
    let tail_str: String = raw
        .chars()
        .skip(chars.saturating_sub(tail))
        .collect();
    let omitted = chars - head - tail;
    let clipped = format!("{head_str}\n\u{2026}[{omitted} chars omitted]\u{2026}\n{tail_str}");
    (clipped, chars, true)
}

pub(super) fn snapshot_expr(max_rows: i64) -> String {
    let call_args = json!({"selector": ELEMENTS, "maxRows": max_rows, "startRef": 0});
    format!("({SNAPSHOT_JS})({call_args})")
}

/// Port of the snapshot row re-indexing: refs are 0..n in row order, names capped at 120
/// chars, optional type/checked/accept/multiple carried through.
pub(super) fn shape_snapshot_rows(val: &Value, max_rows: usize) -> Vec<Value> {
    let mut rows: Vec<Value> = Vec::new();
    let Some(items) = val.as_array() else {
        return rows;
    };
    for item in items {
        if rows.len() >= max_rows {
            break;
        }
        let Some(obj) = item.as_object() else {
            continue;
        };
        let actual_ref = rows.len();
        let name = obj.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let label: String = name.chars().take(120).collect();
        let mut row = serde_json::Map::new();
        row.insert("ref".to_string(), json!(actual_ref));
        row.insert("eid".to_string(), json!(format!("@e{actual_ref}")));
        row.insert(
            "tag".to_string(),
            json!(obj.get("tag").and_then(|v| v.as_str()).unwrap_or("")),
        );
        row.insert("name".to_string(), json!(label));
        if let Some(t) = obj.get("type") {
            if !t.is_null() {
                row.insert("type".to_string(), t.clone());
            }
        }
        if let Some(c) = obj.get("checked") {
            if !c.is_null() {
                row.insert("checked".to_string(), json!(truthy(c)));
            }
        }
        if let Some(a) = obj.get("accept") {
            if let Some(s) = a.as_str() {
                if !s.is_empty() {
                    row.insert("accept".to_string(), json!(s.chars().take(120).collect::<String>()));
                }
            }
        }
        if obj.get("multiple").map(truthy).unwrap_or(false) {
            row.insert("multiple".to_string(), json!(true));
        }
        rows.push(Value::Object(row));
    }
    rows
}

const INTERACTIVE_AX_ROLES: [&str; 14] = [
    "button", "link", "textbox", "searchbox", "combobox", "checkbox", "radio",
    "switch", "tab", "menuitem", "option", "slider", "spinbutton", "listbox",
];

/// Extracts interactive Shadow-DOM/ARIA nodes from CDP `Accessibility.getFullAXTree`.
pub(super) fn parse_ax_tree_rows(
    ax_result: &Value,
    start_ref: usize,
    max_rows: usize,
    existing_names: &std::collections::HashSet<String>,
) -> Vec<(Value, i64)> {
    let mut out: Vec<(Value, i64)> = Vec::new();
    let Some(nodes) = ax_result.get("nodes").and_then(|v| v.as_array()) else {
        return out;
    };
    let mut seen_names = existing_names.clone();
    for node in nodes {
        if start_ref + out.len() >= max_rows {
            break;
        }
        if node.get("ignored").and_then(|v| v.as_bool()).unwrap_or(false) {
            continue;
        }
        let role = node
            .get("role")
            .and_then(|v| v.get("value"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_lowercase();
        if !INTERACTIVE_AX_ROLES.contains(&role.as_str()) {
            continue;
        }
        let Some(backend_id) = node.get("backendDOMNodeId").and_then(|v| v.as_i64()) else {
            continue;
        };
        let name_raw = node
            .get("name")
            .and_then(|v| v.get("value"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if name_raw.is_empty() {
            continue;
        }
        let key = name_raw.to_lowercase();
        if !seen_names.insert(key) {
            continue;
        }
        let actual_ref = start_ref + out.len();
        let label: String = name_raw.chars().take(120).collect();
        out.push((
            json!({
                "ref": actual_ref,
                "eid": format!("@e{actual_ref}"),
                "tag": role,
                "name": label,
                "source": "ax",
            }),
            backend_id,
        ));
    }
    out
}

pub(super) fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(false),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

// ---------------------------------------------------------------------------
// WebSocket-backed actions
// ---------------------------------------------------------------------------

pub(super) fn page_info(cdp: &mut Cdp) -> Result<(String, String), String> {
    let v = cdp.eval(PAGE_INFO_JS)?;
    Ok((
        v.get("url").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        v.get("title").and_then(|x| x.as_str()).unwrap_or("").to_string(),
    ))
}

/// Navigate one target and wait for DOMContentLoaded (cross-document navigations only).
pub(super) fn navigate_target(base: &str, target: &Value, url: &str, timeout: Duration) -> Result<Cdp, String> {
    let mut cdp = Cdp::connect(target, base, Duration::from_secs(5))?;
    cdp.call("Page.enable", json!({}))?;
    let res = cdp.call("Page.navigate", json!({"url": url}))?;
    if let Some(err) = res.get("errorText").and_then(|v| v.as_str()) {
        if !err.is_empty() {
            return Err(format!("navigation failed: {err}"));
        }
    }
    let cross_doc = res.get("loaderId").map(|v| !v.is_null()).unwrap_or(false);
    if cross_doc {
        cdp.wait_any_event(&["Page.domContentEventFired"], Instant::now() + timeout)?;
    }
    Ok(cdp)
}

pub(super) fn open_impl(url: &str) -> Result<Value, String> {
    let base = cdp_base()?;
    let targets = list_targets(&base)?;
    let target = active_or_first(&targets)?;
    let id = target["id"].as_str().unwrap_or("").to_string();
    clear_snapshot();
    let mut cdp = navigate_target(&base, &target, url, Duration::from_secs(20))?;
    set_active(Some(id));
    let (u, title) = page_info(&mut cdp)?;
    Ok(json!({"status": "opened", "url": u, "title": title}))
}

pub(super) fn read_impl(limit: i64) -> Result<Value, String> {
    let base = cdp_base()?;
    let targets = list_targets(&base)?;
    let target = active_or_first(&targets)?;
    let mut cdp = Cdp::connect(&target, &base, Duration::from_secs(5))?;
    let (url, title) = page_info(&mut cdp)?;
    let text_val = cdp.eval(&format!("({VISIBLE_TEXT_JS})()"))?;
    let raw = text_val.as_str().unwrap_or("").trim().to_string();
    let (clipped, chars, truncated) = clip_read_text(&raw, limit);
    let iframes = cdp
        .eval(IFRAME_COUNT_JS)
        .ok()
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let mut out = json!({
        "status": "ok", "url": url, "title": title, "text": clipped, "chars": chars,
        "frames": if raw.is_empty() { 0 } else { 1 },
    });
    if truncated {
        out["truncated"] = json!(true);
    }
    if iframes > 0 {
        out["iframes_skipped"] = json!(iframes);
    }
    Ok(out)
}

pub(super) fn snapshot_impl(limit: i64) -> Result<Value, String> {
    let base = cdp_base()?;
    let targets = list_targets(&base)?;
    let target = active_or_first(&targets)?;
    let mut cdp = Cdp::connect(&target, &base, Duration::from_secs(5))?;
    clear_snapshot();
    let (url, title) = page_info(&mut cdp)?;
    if url.is_empty() || url == "about:blank" {
        return Ok(json!({
            "status": "snapshot", "url": url, "title": title, "count": 0, "elements": [],
            "note": "no page is open (about:blank); run browser action='open' with a URL first",
        }));
    }
    let max_rows = limit.clamp(1, MAX_ELEMENTS);
    let rows_val = cdp.eval(&snapshot_expr(max_rows))?;
    let mut rows = shape_snapshot_rows(&rows_val, max_rows as usize);
    let mut backend_nodes: Vec<Option<i64>> = vec![None; rows.len()];
    let mut ax_added = 0usize;
    if rows.len() < max_rows as usize {
        if let Ok(ax_res) = cdp.call("Accessibility.getFullAXTree", json!({})) {
            let existing: std::collections::HashSet<String> = rows
                .iter()
                .filter_map(|r| r["name"].as_str().map(|s| s.trim().to_lowercase()))
                .filter(|s| !s.is_empty())
                .collect();
            for (ax_row, backend_id) in parse_ax_tree_rows(&ax_res, rows.len(), max_rows as usize, &existing) {
                rows.push(ax_row);
                backend_nodes.push(Some(backend_id));
                ax_added += 1;
            }
        }
    }
    let labels: Vec<String> = rows
        .iter()
        .map(|r| r["name"].as_str().unwrap_or("").to_string())
        .collect();
    set_snapshot_with_nodes(url.clone(), labels, backend_nodes);
    let iframes = cdp
        .eval(IFRAME_COUNT_JS)
        .ok()
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let count = rows.len();
    let mut out = json!({
        "status": "snapshot", "url": url, "title": title, "count": count, "elements": rows,
    });
    if ax_added > 0 {
        out["ax_nodes_added"] = json!(ax_added);
    }
    if iframes > 0 {
        out["iframes_skipped"] = json!(iframes);
    }
    Ok(out)
}

pub(super) fn scroll_impl(direction: &str, amount: i64) -> Result<Value, String> {
    let base = cdp_base()?;
    let targets = list_targets(&base)?;
    let target = active_or_first(&targets)?;
    let mut cdp = Cdp::connect(&target, &base, Duration::from_secs(5))?;
    let d = direction.trim().to_lowercase();
    let d = if d.is_empty() { "down".to_string() } else { d };
    let amt = if amount == 0 { 600 } else { amount.abs() };
    let js = if d == "top" {
        "(() => { window.scrollTo(0, 0); return String(location.href || ''); })()".to_string()
    } else if d == "bottom" {
        "(() => { window.scrollTo(0, document.body ? document.body.scrollHeight : 0); return String(location.href || ''); })()".to_string()
    } else {
        let dy = if d == "up" { -amt } else { amt };
        format!("(() => {{ window.scrollBy(0, {dy}); return String(location.href || ''); }})()")
    };
    let url = cdp.eval(&js)?.as_str().unwrap_or("").to_string();
    Ok(json!({"status": "scrolled", "direction": d, "url": url}))
}

pub(super) fn history_impl(forward: bool) -> Result<Value, String> {
    let base = cdp_base()?;
    let targets = list_targets(&base)?;
    let target = active_or_first(&targets)?;
    clear_snapshot();
    let mut cdp = Cdp::connect(&target, &base, Duration::from_secs(5))?;
    let (before_url, _) = page_info(&mut cdp)?;
    let hist = cdp.call("Page.getNavigationHistory", json!({}))?;
    let idx = hist.get("currentIndex").and_then(|v| v.as_i64()).unwrap_or(0);
    let entries = hist
        .get("entries")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let new_idx = if forward { idx + 1 } else { idx - 1 };
    let status = if forward { "forward" } else { "back" };
    if new_idx < 0 || new_idx as usize >= entries.len() {
        return Ok(json!({
            "status": status, "url": before_url, "navigated": false, "snapshot_consumed": true,
        }));
    }
    let entry_id = entries[new_idx as usize]
        .get("id")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    cdp.call("Page.navigateToHistoryEntry", json!({"entryId": entry_id}))?;
    drop(cdp);
    std::thread::sleep(Duration::from_millis(250));
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut fresh = Cdp::connect(&target, &base, Duration::from_secs(5))?;
    loop {
        match page_info(&mut fresh) {
            Ok((u, t)) => {
                if u != before_url || Instant::now() >= deadline {
                    return Ok(json!({
                        "status": status, "url": u, "title": t, "navigated": true,
                        "snapshot_consumed": true,
                    }));
                }
            }
            Err(e) => {
                if Instant::now() >= deadline {
                    return Err(format!("history navigation did not settle: {e}"));
                }
            }
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

pub(super) fn reload_impl() -> Result<Value, String> {
    let base = cdp_base()?;
    let targets = list_targets(&base)?;
    let target = active_or_first(&targets)?;
    clear_snapshot();
    let mut cdp = Cdp::connect(&target, &base, Duration::from_secs(5))?;
    cdp.call("Page.enable", json!({}))?;
    cdp.call("Page.reload", json!({}))?;
    let waited = cdp.wait_any_event(&["Page.domContentEventFired"], Instant::now() + Duration::from_secs(20));
    if waited.is_err() {
        // The read may have timed out mid-frame; read the page info on a fresh connection.
        std::thread::sleep(Duration::from_millis(250));
        let mut fresh = Cdp::connect(&target, &base, Duration::from_secs(5))?;
        let (u, t) = page_info(&mut fresh)?;
        return Ok(json!({"status": "reloaded", "url": u, "title": t, "snapshot_consumed": true}));
    }
    let (u, t) = page_info(&mut cdp)?;
    Ok(json!({"status": "reloaded", "url": u, "title": t, "snapshot_consumed": true}))
}

// ---------------------------------------------------------------------------
// media_tab (port of BrowserSession.media_tab)
// ---------------------------------------------------------------------------

/// Parse '+30', '-15', '120', or '2:15' into ('delta'|'abs', seconds).
pub(super) fn parse_seek_delta(seek: &str) -> Result<(String, f64), String> {
    const BAD: &str = "seek must be a time such as '+30', '-15', '120', or '2:15'.";
    let s = seek.trim().to_lowercase();
    let s = s.trim_end_matches('s');
    if s.is_empty() {
        return Ok(("delta".to_string(), 0.0));
    }
    let first = s.chars().next().unwrap_or(' ');
    if first == '+' || first == '-' {
        return match s.parse::<f64>() {
            Ok(v) => Ok(("delta".to_string(), v)),
            Err(_) => Err(BAD.to_string()),
        };
    }
    if s.contains(':') {
        let parts: Vec<&str> = s.split(':').collect();
        let mut nums: Vec<f64> = Vec::with_capacity(parts.len());
        for p in &parts {
            match p.trim().parse::<f64>() {
                Ok(v) => nums.push(v),
                Err(_) => return Err(BAD.to_string()),
            }
        }
        if nums.len() == 2 {
            return Ok(("abs".to_string(), nums[0] * 60.0 + nums[1]));
        }
        if nums.len() == 3 {
            return Ok((
                "abs".to_string(),
                nums[0] * 3600.0 + nums[1] * 60.0 + nums[2],
            ));
        }
        return Err(BAD.to_string());
    }
    match s.parse::<f64>() {
        Ok(v) => Ok(("abs".to_string(), v)),
        Err(_) => Err(BAD.to_string()),
    }
}

pub(super) fn url_host(url: &str) -> String {
    let s = url.trim();
    let after_scheme = match s.find("://") {
        Some(i) => &s[i + 3..],
        None => s,
    };
    let authority = after_scheme
        .split(|c| c == '/' || c == '?' || c == '#')
        .next()
        .unwrap_or("");
    let hostport = authority.rsplit('@').next().unwrap_or(authority);
    let host = if hostport.starts_with('[') {
        hostport
    } else {
        hostport.split(':').next().unwrap_or("")
    };
    host.to_lowercase().trim_end_matches('.').to_string()
}

pub(super) fn host_matches(url: &str, domains: &[&str]) -> bool {
    let host = url_host(url);
    if host.is_empty() {
        return false;
    }
    domains
        .iter()
        .any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

pub(super) fn media_domains(site: &str) -> Option<&'static [&'static str]> {
    match site {
        "youtube" => Some(&["youtube.com", "youtu.be"]),
        "spotify" => Some(&["open.spotify.com"]),
        "auto" => Some(&["youtube.com", "youtu.be", "open.spotify.com"]),
        _ => None,
    }
}

pub(super) fn media_search_url(site_is_spotify: bool, query: &str) -> String {
    if site_is_spotify {
        format!(
            "https://open.spotify.com/search/{}",
            percent_encode(query, false, true)
        )
    } else {
        format!(
            "https://www.youtube.com/results?search_query={}",
            percent_encode(query, true, false)
        )
    }
}

pub(super) fn media_tab_impl(args: &Value) -> Result<Value, String> {
    let act = {
        let s = or_empty(args, "media_action").trim().to_lowercase();
        if s.is_empty() {
            "status".to_string()
        } else {
            s
        }
    };
    if !MEDIA_ACTIONS.contains(&act.as_str()) {
        return Ok(json!({
            "error": format!("media_action must be one of: {}.", MEDIA_ACTIONS.join(", ")),
            "code": "invalid_arg",
        }));
    }
    let site = {
        let s = or_empty(args, "site").trim().to_lowercase();
        if s.is_empty() {
            "auto".to_string()
        } else {
            s
        }
    };
    let index: Option<i64> = match args.get("index") {
        None | Some(Value::Null) => None,
        Some(v) => match int_arg(Some(v)) {
            Some(i) => Some(i),
            None => return Ok(int_arg_error("index")),
        },
    };
    let (mode, sec) = match parse_seek_delta(&or_empty(args, "seek")) {
        Ok(x) => x,
        Err(e) => return Ok(json!({"error": e, "code": "invalid_arg"})),
    };
    let query = or_empty(args, "query");

    let base = cdp_base()?;
    let targets = list_targets(&base)?;
    let mut page: Option<Value> = None;
    if let Some(domains) = media_domains(&site) {
        for t in &targets {
            if host_matches(t.get("url").and_then(|v| v.as_str()).unwrap_or(""), domains) {
                page = Some(t.clone());
                break;
            }
        }
    }
    if page.is_none() && site == "auto" {
        for t in &targets {
            let Ok(mut cdp) = Cdp::connect(t, &base, Duration::from_secs(3)) else {
                continue;
            };
            if let Ok(v) = cdp.eval(AUDIBLE_JS) {
                if v.as_bool() == Some(true) {
                    page = Some(t.clone());
                    break;
                }
            }
        }
    }
    let Some(page) = page else {
        if act == "search_in_tab" && !query.trim().is_empty() {
            let target_url = media_search_url(site == "spotify", &query);
            let active = active_or_first(&targets)?;
            let id = active["id"].as_str().unwrap_or("").to_string();
            clear_snapshot();
            navigate_target(&base, &active, &target_url, Duration::from_secs(20))?;
            set_active(Some(id.clone()));
            return Ok(json!({
                "ok": true, "status": "navigated", "driver": "cdp", "same_tab": false,
                "url": target_url, "tab_id": id,
            }));
        }
        return Ok(json!({
            "error": format!("No open {site} media tab found. Use media_action='search_in_tab' with a query to open one."),
        }));
    };
    let page_id = page.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let tab_url = page.get("url").and_then(|v| v.as_str()).unwrap_or("").to_string();
    set_active(Some(page_id.clone()));
    clear_snapshot();
    if act == "search_in_tab" {
        if query.trim().is_empty() {
            return Ok(json!({"error": "query is required for search_in_tab."}));
        }
        let is_spotify = site == "spotify" || tab_url.to_lowercase().contains("spotify.com");
        let target_url = media_search_url(is_spotify, &query);
        navigate_target(&base, &page, &target_url, Duration::from_secs(20))?;
        return Ok(json!({
            "ok": true, "status": "navigated", "driver": "cdp", "same_tab": true,
            "url": target_url, "tab_id": page_id,
        }));
    }
    let payload = json!({
        "action": act,
        "mode": mode,
        "seconds": sec,
        "index": index.unwrap_or(1),
        "query": query,
        "selectors": media_selectors(),
    });
    let payload_json = serde_json::to_string(&payload).map_err(|e| format!("payload: {e}"))?;
    let js = MEDIA_JS_TEMPLATE.replace("__PAYLOAD__", &payload_json);
    let mut cdp = Cdp::connect(&page, &base, Duration::from_secs(5))?;
    let track_change = act == "next" || act == "previous" || act == "pick_track";
    let pre_level: Option<Value> = if track_change {
        cdp.eval(MEDIA_LEVEL_JS).ok().filter(|v| v.is_object())
    } else {
        None
    };
    let data = match cdp.eval(&js) {
        Ok(v) => v,
        Err(e) => {
            return Ok(json!({"error": format!("cdp media action failed: {e}"), "driver": "cdp"}))
        }
    };
    clear_snapshot();
    if !data.is_object() {
        return Ok(json!({
            "error": "cdp media action returned no structured result.", "driver": "cdp",
            "raw": cap_chars(&data.to_string(), 400),
        }));
    }
    let mut out = serde_json::Map::new();
    out.insert("driver".to_string(), json!("cdp"));
    if let Some(obj) = data.as_object() {
        for (k, v) in obj {
            out.insert(k.clone(), v.clone());
        }
    }
    if track_change && data.get("ok") == Some(&json!(true)) {
        if let Some(pre) = pre_level.filter(|p| p.get("volume").and_then(|v| v.as_f64()).is_some()) {
            let pre_json = serde_json::to_string(&pre).unwrap_or_else(|_| "{}".to_string());
            let set_js = format!(
                "((args) => {{ const v = document.querySelector('video, audio'); if (v) {{ v.volume = Math.max(0, Math.min(1, Number(args.volume))); v.muted = !!args.muted; }} }})({pre_json})"
            );
            for _attempt in 0..20 {
                match cdp.eval(MEDIA_LEVEL_JS) {
                    Ok(level) if level.is_object() => {
                        if cdp.eval(&set_js).is_ok() {
                            out.insert("volume_preserved".to_string(), pre["volume"].clone());
                            out.insert(
                                "muted_preserved".to_string(),
                                json!(pre.get("muted").and_then(|v| v.as_bool()).unwrap_or(false)),
                            );
                        }
                        break;
                    }
                    _ => std::thread::sleep(Duration::from_millis(250)),
                }
            }
        }
    }
    Ok(Value::Object(out))
}

// ---------------------------------------------------------------------------
// Ref-based input over CDP (port of BrowserSession.click/fill/type/press/
// select/check/hover/drag/upload + browser_contract.py result shapes)
// ---------------------------------------------------------------------------

