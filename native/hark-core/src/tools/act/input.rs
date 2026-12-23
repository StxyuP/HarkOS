use super::*;

#[cfg(windows)]
pub(crate) mod win32_input {
    use std::mem::size_of;
    use std::thread;
    use std::time::Duration;

    const INPUT_MOUSE: u32 = 0;
    const INPUT_KEYBOARD: u32 = 1;
    const MOUSEEVENTF_MOVE: u32 = 0x0001;
    const MOUSEEVENTF_LEFTDOWN: u32 = 0x0002;
    const MOUSEEVENTF_LEFTUP: u32 = 0x0004;
    const MOUSEEVENTF_RIGHTDOWN: u32 = 0x0008;
    const MOUSEEVENTF_RIGHTUP: u32 = 0x0010;
    const MOUSEEVENTF_WHEEL: u32 = 0x0800;
    const MOUSEEVENTF_HWHEEL: u32 = 0x01000;
    const KEYEVENTF_KEYUP: u32 = 0x0002;
    const KEYEVENTF_UNICODE: u32 = 0x0004;
    const VK_RETURN: u16 = 0x0D;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct MouseInput {
        dx: i32,
        dy: i32,
        mouse_data: u32,
        dw_flags: u32,
        time: u32,
        dw_extra_info: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct KeybdInput {
        w_vk: u16,
        w_scan: u16,
        dw_flags: u32,
        time: u32,
        dw_extra_info: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct HardwareInput {
        u_msg: u32,
        w_param_l: u16,
        w_param_h: u16,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    union InputUnion {
        mi: MouseInput,
        ki: KeybdInput,
        hi: HardwareInput,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub(super) struct Input {
        r#type: u32,
        u: InputUnion,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[link(name = "user32")]
    extern "system" {
        fn SetCursorPos(x: i32, y: i32) -> i32;
        fn GetCursorPos(lp_point: *mut Point) -> i32;
        fn SendInput(c_inputs: u32, p_inputs: *const Input, cb_size: i32) -> u32;
    }

    fn move_cursor_verified(x: i32, y: i32) -> Result<(), String> {
        crate::human_interrupt::record_agent_cursor(x, y);
        let ok = unsafe { SetCursorPos(x, y) };
        if ok == 0 {
            return Err(format!(
                "Win32 SetCursorPos({x}, {y}) failed (blocked by Windows UIPI, secure desktop, or sandbox)."
            ));
        }
        thread::sleep(Duration::from_millis(8));
        let mut actual = Point::default();
        if unsafe { GetCursorPos(&mut actual) } != 0 {
            let dx = (actual.x - x).abs();
            let dy = (actual.y - y).abs();
            if dx > 12 || dy > 12 {
                return Err(format!(
                    "Cursor did not move to target ({x}, {y}) — actual position is ({}, {}). Input may be blocked by Windows UIPI or sandbox.",
                    actual.x, actual.y
                ));
            }
        }
        Ok(())
    }

    fn ensure_dpi() {
        crate::win32_native::ensure_per_monitor_dpi();
    }

    fn mouse_ev(flags: u32, data: u32) -> Input {
        Input {
            r#type: INPUT_MOUSE,
            u: InputUnion {
                mi: MouseInput {
                    dx: 0,
                    dy: 0,
                    mouse_data: data,
                    dw_flags: flags,
                    time: 0,
                    dw_extra_info: 0,
                },
            },
        }
    }

    fn key_ev(vk: u16, scan: u16, flags: u32) -> Input {
        Input {
            r#type: INPUT_KEYBOARD,
            u: InputUnion {
                ki: KeybdInput {
                    w_vk: vk,
                    w_scan: scan,
                    dw_flags: flags,
                    time: 0,
                    dw_extra_info: 0,
                },
            },
        }
    }

    fn send_all(events: &[Input]) -> Result<(), String> {
        if events.is_empty() {
            return Ok(());
        }
        let sent = unsafe {
            SendInput(
                events.len() as u32,
                events.as_ptr(),
                size_of::<Input>() as i32,
            )
        };
        if sent == 0 {
            Err("Win32 SendInput failed: target window may be running as Administrator (Windows UIPI blocks input from non-admin apps).".to_string())
        } else {
            Ok(())
        }
    }

    pub(super) fn click_point(x: i32, y: i32, button: &str, clicks: i64) -> Result<bool, String> {
        crate::human_interrupt::check_or_err()?;
        ensure_dpi();
        let mut prev = Point::default();
        let has_prev = unsafe { GetCursorPos(&mut prev) != 0 };
        move_cursor_verified(x, y)?;
        crate::human_interrupt::check_or_err()?;
        let (down, up) = if button == "right" {
            (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP)
        } else {
            (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP)
        };
        let n = clicks.clamp(1, 3);
        let mut click_res = Ok(());
        for i in 0..n {
            if let Err(e) = crate::human_interrupt::check_or_err() {
                click_res = Err(e);
                break;
            }
            if let Err(e) = send_all(&[mouse_ev(down, 0), mouse_ev(up, 0)]) {
                click_res = Err(e);
                break;
            }
            if i + 1 < n {
                thread::sleep(Duration::from_millis(35));
            }
        }
        // Immediately restore the user's real cursor position so Hark doesn't hijack the mouse.
        let mut restored = false;
        if has_prev && ((prev.x - x).abs() > 2 || (prev.y - y).abs() > 2) {
            thread::sleep(Duration::from_millis(12));
            crate::human_interrupt::record_agent_cursor(prev.x, prev.y);
            restored = unsafe { SetCursorPos(prev.x, prev.y) != 0 };
        }
        click_res.map(|()| restored)
    }

    pub(super) fn drag(x1: i32, y1: i32, x2: i32, y2: i32, duration_ms: u64) -> Result<(), String> {
        crate::human_interrupt::check_or_err()?;
        ensure_dpi();
        move_cursor_verified(x1, y1)?;
        thread::sleep(Duration::from_millis(4));
        send_all(&[mouse_ev(MOUSEEVENTF_LEFTDOWN, 0)])?;
        let steps = 12i32;
        let ms = duration_ms.clamp(0, 5000);
        let step_sleep_ms = if ms == 0 { 0 } else { (ms / steps as u64).max(1) };
        for i in 1..=steps {
            if let Err(err) = crate::human_interrupt::check_or_err() {
                let _ = send_all(&[mouse_ev(MOUSEEVENTF_LEFTUP, 0)]);
                return Err(err);
            }
            let nx = x1 + ((x2 - x1) * i) / steps;
            let ny = y1 + ((y2 - y1) * i) / steps;
            crate::human_interrupt::record_agent_cursor(nx, ny);
            unsafe {
                let _ = SetCursorPos(nx, ny);
            }
            if step_sleep_ms > 0 {
                thread::sleep(Duration::from_millis(step_sleep_ms));
            }
        }
        send_all(&[mouse_ev(MOUSEEVENTF_LEFTUP, 0)])?;
        Ok(())
    }

    pub(crate) fn hover_point(x: i32, y: i32) -> Result<(), String> {
        crate::human_interrupt::check_or_err()?;
        ensure_dpi();
        move_cursor_verified(x, y)?;
        // Tiny 1px relative wobble ensures Chromium/JS reliably fires pointerenter/mouseenter.
        let wobble = [
            Input { r#type: INPUT_MOUSE, u: InputUnion { mi: MouseInput { dx: 1, dy: 0, mouse_data: 0, dw_flags: MOUSEEVENTF_MOVE, time: 0, dw_extra_info: 0 } } },
            Input { r#type: INPUT_MOUSE, u: InputUnion { mi: MouseInput { dx: -1, dy: 0, mouse_data: 0, dw_flags: MOUSEEVENTF_MOVE, time: 0, dw_extra_info: 0 } } },
        ];
        let _ = send_all(&wobble);
        thread::sleep(Duration::from_millis(280));
        Ok(())
    }

    pub(super) fn scroll(direction: &str, clicks: i64, pos: Option<(i32, i32)>) -> Result<(), String> {
        crate::human_interrupt::check_or_err()?;
        ensure_dpi();
        if let Some((x, y)) = pos {
            move_cursor_verified(x, y)?;
        }
        crate::human_interrupt::check_or_err()?;
        let (flag, sign): (u32, i32) = match direction {
            "up" => (MOUSEEVENTF_WHEEL, 1),
            "down" => (MOUSEEVENTF_WHEEL, -1),
            "right" => (MOUSEEVENTF_HWHEEL, 1),
            "left" => (MOUSEEVENTF_HWHEEL, -1),
            _ => (MOUSEEVENTF_WHEEL, -1),
        };
        let delta = (120 * (clicks as i32) * sign) as u32;
        send_all(&[mouse_ev(flag, delta)])
    }

    pub(super) fn type_text(text: &str) -> Result<(), String> {
        crate::human_interrupt::check_or_err()?;
        let mut batch: Vec<Input> = Vec::with_capacity(64);
        let mut prev_cr = false;
        for ch in text.chars() {
            if ch == '\r' {
                prev_cr = true;
                batch.push(key_ev(VK_RETURN, 0, 0));
                batch.push(key_ev(VK_RETURN, 0, KEYEVENTF_KEYUP));
            } else if ch == '\n' {
                if !prev_cr {
                    batch.push(key_ev(VK_RETURN, 0, 0));
                    batch.push(key_ev(VK_RETURN, 0, KEYEVENTF_KEYUP));
                }
                prev_cr = false;
            } else {
                prev_cr = false;
                let mut buf = [0u16; 2];
                for u in ch.encode_utf16(&mut buf).iter().copied() {
                    batch.push(key_ev(0, u, KEYEVENTF_UNICODE));
                    batch.push(key_ev(0, u, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
                }
            }
            if batch.len() >= 64 {
                crate::human_interrupt::check_or_err()?;
                send_all(&batch)?;
                batch.clear();
                thread::sleep(Duration::from_millis(2));
            }
        }
        if !batch.is_empty() {
            crate::human_interrupt::check_or_err()?;
            send_all(&batch)?;
        }
        Ok(())
    }

    pub(super) fn send_hotkey(vk_codes: &[i64]) -> Result<(), String> {
        crate::human_interrupt::check_or_err()?;
        let mut downs = Vec::with_capacity(vk_codes.len());
        let mut ups = Vec::with_capacity(vk_codes.len());
        for &vk in vk_codes {
            downs.push(key_ev(vk as u16, 0, 0));
        }
        for &vk in vk_codes.iter().rev() {
            ups.push(key_ev(vk as u16, 0, KEYEVENTF_KEYUP));
        }
        send_all(&downs)?;
        thread::sleep(Duration::from_millis(18));
        send_all(&ups)
    }

    pub(super) fn send_media_key(vk: i64, steps: i64) -> Result<(), String> {
        let n = steps.clamp(1, 10);
        for i in 0..n {
            crate::human_interrupt::check_or_err()?;
            send_all(&[
                key_ev(vk as u16, 0, 0),
                key_ev(vk as u16, 0, KEYEVENTF_KEYUP),
            ])?;
            if i + 1 < n {
                thread::sleep(Duration::from_millis(35));
            }
        }
        Ok(())
    }
}

#[cfg(windows)]
fn resolve_target_hwnd(window_query: &str) -> Option<(i64, String)> {
    let q = window_query.trim().to_lowercase();
    if q.is_empty() {
        return crate::win32_native::active_window()
            .ok()
            .filter(|w| w.hwnd != 0)
            .map(|w| (w.hwnd, w.title));
    }
    let wins = crate::win32_native::list_windows(false).ok()?;
    wins.into_iter()
        .find(|w| w.hwnd != 0 && w.title.to_lowercase().contains(&q))
        .map(|w| (w.hwnd, w.title))
}

type UiaStateSig = (String, usize, Vec<(String, String, String)>);

/// Shared verification helper comparing window snapshot, UIA signature, or local luma patch.
#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn verify_click_outcome(
    cx: i32,
    cy: i32,
    btn: &str,
    has_text: bool,
    bounds: &[i64; 4],
    pre_win: Option<&WindowSnap>,
    pre_luma: Option<&[u8]>,
    pre_uia: Option<&UiaStateSig>,
    active_hwnd: i64,
    wait_ms: u64,
) -> bool {
    if btn != "left" || has_text {
        return true;
    }
    if let Some((pre_url, pre_count, pre_sig)) = pre_uia {
        let t_ver = std::time::Instant::now();
        std::thread::sleep(Duration::from_millis(wait_ms));
        let win_changed = capture_window_snap() != pre_win.cloned();
        let uia_changed = crate::tools::browser::uia_state_sig(active_hwnd, 120)
            .map(|(post_url, post_count, post_sig)| {
                (!pre_url.is_empty() && post_url != *pre_url)
                    || post_count != *pre_count
                    || post_sig != *pre_sig
            })
            .unwrap_or(false);
        crate::metrics::note_verify_ms(t_ver.elapsed().as_millis() as u64);
        return win_changed || uia_changed;
    }
    super::vision::verify_click_change(cx as i64, cy as i64, bounds, pre_win, pre_luma, wait_ms)
}

/// Appends optional post-click typing result onto a click JSON response.
#[cfg(windows)]
fn attach_optional_type(res: &mut Value, text: &str) {
    if text.is_empty() {
        return;
    }
    let type_res = type_text(text);
    res["typed"] = json!(text);
    if let Some(err) = type_res.get("error") {
        res["type_error"] = json!(py_or_empty(Some(err)));
    }
}

/// Builds a uniform click response with explicit `via`, `verified`, and fallback `tried` trace.
#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn build_click_response(
    hit: &crate::win_com::UiHit,
    btn: &str,
    clicks: i64,
    via: &str,
    verified: bool,
    tried: &[&str],
    cursor_moved: Option<bool>,
    cursor_restored: Option<bool>,
    warning_msg: &str,
) -> Value {
    let mut res = json!({
        "status": if verified { "clicked" } else { "unverified" },
        "name": hit.name,
        "role": hit.role,
        "x": hit.cx,
        "y": hit.cy,
        "button": btn,
        "clicks": clicks,
        "via": via,
        "verified": verified,
    });
    if !tried.is_empty() {
        res["tried"] = json!(tried);
    }
    if let Some(moved) = cursor_moved {
        res["cursor_moved"] = json!(moved);
    }
    if let Some(restored) = cursor_restored {
        res["cursor_restored"] = json!(restored);
    }
    if !verified {
        res["warning"] = json!(warning_msg);
    }
    res
}

/// Executes an explicit raw `(x, y)` click (background `PostMessageW` or foreground `SendInput`).
#[cfg(windows)]
fn click_raw_xy(xi: i64, yi: i64, btn: &str, clicks: i64, use_background: bool, target_window: &str) -> Value {
    if use_background {
        if let Some((hwnd, win_title)) = resolve_target_hwnd(target_window) {
            let t_in = std::time::Instant::now();
            let ok = crate::win32_native::post_click_window(hwnd, xi as i32, yi as i32, btn, clicks).is_ok();
            crate::metrics::note_input_ms(t_in.elapsed().as_millis() as u64);
            if ok {
                return json!({
                    "status": "clicked",
                    "x": xi,
                    "y": yi,
                    "button": btn,
                    "clicks": clicks,
                    "window": win_title,
                    "background": true,
                    "via": "background_post_message",
                });
            }
        }
    }
    let t_in = std::time::Instant::now();
    let pre_win = if btn == "left" { capture_window_snap() } else { None };
    let bounds = super::vision::active_verify_bounds(xi, yi);
    let pre_luma = if btn == "left" { super::vision::capture_patch_luma(xi, yi, &bounds) } else { None };
    let res = win32_input::click_point(xi as i32, yi as i32, btn, clicks);
    crate::metrics::note_input_ms(t_in.elapsed().as_millis() as u64);
    match res {
        Ok(restored) => {
            let verified = verify_click_outcome(
                xi as i32,
                yi as i32,
                btn,
                false,
                &bounds,
                pre_win.as_ref(),
                pre_luma.as_deref(),
                None,
                0,
                180,
            );
            let mut out = json!({
                "status": if verified { "clicked" } else { "unverified" },
                "x": xi,
                "y": yi,
                "button": btn,
                "clicks": clicks,
                "via": "send_input",
                "cursor_restored": restored,
                "verified": verified,
            });
            if !verified {
                out["warning"] = json!("Screen did not visually change after click. Do not repeat the same click blindly — tell the user honestly or inspect once with look()/browser(snapshot).");
            }
            out
        }
        Err(e) => json!({"error": e}),
    }
}

/// Strictly non-intrusive background click (UIA Invoke/Toggle -> `PostMessageW`; never moves cursor).
#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn click_background_named(
    target_window: &str,
    name: &str,
    role: &str,
    element_id: &str,
    action: &str,
    btn: &str,
    clicks: i64,
    type_text_arg: &str,
) -> Value {
    let Some((hwnd, win_title)) = resolve_target_hwnd(target_window) else {
        return json!({
            "error": format!("Background click target window '{}' was not found.", target_window),
            "background": true,
        });
    };
    if crate::privacy_mask::is_window_title_excluded(&win_title) {
        return json!({
            "refused": true,
            "layer": "privacy_mask",
            "window": win_title,
            "background": true,
            "error": format!("Refused to click inside private/excluded window '{win_title}'."),
        });
    }
    let allow_invoke = action == "click" && type_text_arg.is_empty();
    let t_uia = std::time::Instant::now();
    let uia_res = crate::win_com::ui_invoke_control_in_hwnd(hwnd, name, role, element_id, allow_invoke);
    crate::metrics::note_uia_ms(t_uia.elapsed().as_millis() as u64);
    if let Ok((hit, via)) = uia_res {
        if crate::win_com::is_background_uia_via(via) {
            return json!({
                "status": "clicked",
                "name": hit.name,
                "role": hit.role,
                "x": hit.cx,
                "y": hit.cy,
                "window": win_title,
                "background": true,
                "via": via,
            });
        }
        let t_in = std::time::Instant::now();
        let post_ok = crate::win32_native::post_click_window(hwnd, hit.cx, hit.cy, btn, clicks).is_ok();
        crate::metrics::note_input_ms(t_in.elapsed().as_millis() as u64);
        if post_ok {
            return json!({
                "status": "clicked",
                "name": hit.name,
                "role": hit.role,
                "x": hit.cx,
                "y": hit.cy,
                "button": btn,
                "clicks": clicks,
                "window": win_title,
                "background": true,
                "via": "background_post_message",
            });
        }
    }
    json!({
        "error": format!(
            "Background click could not find control '{}' in window '{}'. Focus/restore the window first if it is minimized or requires visual/OCR clicking.",
            name, win_title
        ),
        "window": win_title,
        "background": true,
    })
}

/// Tier 1 foreground click via COM UIA (Invoke/Select/Toggle -> `PostMessageW` -> `SendInput`).
#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn try_uia_click(
    name: &str,
    role: &str,
    element_id: &str,
    action: &str,
    btn: &str,
    clicks: i64,
    type_text_arg: &str,
    tried: &mut Vec<&'static str>,
) -> Option<Value> {
    let allow_invoke = action == "click" && type_text_arg.is_empty();
    let active_hwnd = resolve_target_hwnd("").map(|(h, _)| h).unwrap_or(0);
    let pre_win = capture_window_snap();
    let pre_uia = if allow_invoke && active_hwnd != 0 {
        crate::tools::browser::uia_state_sig(active_hwnd, 120)
    } else {
        None
    };
    let t_uia = std::time::Instant::now();
    let uia_res = crate::win_com::ui_invoke_control_in_hwnd(0, name, role, element_id, allow_invoke);
    crate::metrics::note_uia_ms(t_uia.elapsed().as_millis() as u64);
    let Ok((hit, via)) = uia_res else {
        tried.push("com_uia_miss");
        return None;
    };
    let bounds = super::vision::active_verify_bounds(hit.cx as i64, hit.cy as i64);
    if crate::win_com::is_background_uia_via(via) {
        let verified = verify_click_outcome(
            hit.cx,
            hit.cy,
            btn,
            !type_text_arg.is_empty(),
            &bounds,
            pre_win.as_ref(),
            None,
            pre_uia.as_ref(),
            active_hwnd,
            180,
        );
        let via_label = via.strip_prefix("background_").unwrap_or(via);
        return Some(build_click_response(
            &hit,
            btn,
            clicks,
            via_label,
            verified,
            tried,
            Some(false),
            None,
            "UIA invoke returned ok but window/UIA state did not change. Do not repeat blindly — report unverified honestly.",
        ));
    }
    if allow_invoke && active_hwnd != 0 {
        let t_in = std::time::Instant::now();
        let post_ok = crate::win32_native::post_click_window(active_hwnd, hit.cx, hit.cy, btn, clicks).is_ok();
        crate::metrics::note_input_ms(t_in.elapsed().as_millis() as u64);
        if post_ok
            && verify_click_outcome(
                hit.cx,
                hit.cy,
                btn,
                false,
                &bounds,
                pre_win.as_ref(),
                None,
                pre_uia.as_ref(),
                active_hwnd,
                180,
            )
        {
            return Some(build_click_response(
                &hit,
                btn,
                clicks,
                "post_message",
                true,
                tried,
                Some(false),
                None,
                "",
            ));
        }
        tried.push("post_message_miss");
    }
    let pre_luma = if btn == "left" && type_text_arg.is_empty() && pre_uia.is_none() {
        super::vision::capture_patch_luma(hit.cx as i64, hit.cy as i64, &bounds)
    } else {
        None
    };
    let t_in = std::time::Instant::now();
    let click_res = win32_input::click_point(hit.cx, hit.cy, btn, clicks);
    crate::metrics::note_input_ms(t_in.elapsed().as_millis() as u64);
    let Ok(restored) = click_res else {
        tried.push("send_input_error");
        return None;
    };
    let verified = verify_click_outcome(
        hit.cx,
        hit.cy,
        btn,
        !type_text_arg.is_empty(),
        &bounds,
        pre_win.as_ref(),
        pre_luma.as_deref(),
        pre_uia.as_ref(),
        active_hwnd,
        180,
    );
    let mut res = build_click_response(
        &hit,
        btn,
        clicks,
        "com_uia",
        verified,
        tried,
        None,
        Some(restored),
        "Screen did not visually change after click. Do not repeat blindly — report unverified honestly or inspect once.",
    );
    attach_optional_type(&mut res, type_text_arg);
    Some(res)
}

/// Tier 2 offline zero-token click via native WinRT OCR on the active window.
#[cfg(windows)]
fn try_ocr_click(
    name: &str,
    btn: &str,
    clicks: i64,
    type_text_arg: &str,
    tried: &mut Vec<&'static str>,
) -> Option<Value> {
    if name.is_empty() {
        return None;
    }
    let Ok(hit) = crate::win_com::ocr_find_text_in_hwnd(0, name) else {
        tried.push("winrt_ocr_miss");
        return None;
    };
    let bounds = super::vision::active_verify_bounds(hit.cx as i64, hit.cy as i64);
    let pre_win = if btn == "left" && type_text_arg.is_empty() { capture_window_snap() } else { None };
    let pre_luma = if btn == "left" && type_text_arg.is_empty() {
        super::vision::capture_patch_luma(hit.cx as i64, hit.cy as i64, &bounds)
    } else {
        None
    };
    let t_in = std::time::Instant::now();
    let click_res = win32_input::click_point(hit.cx, hit.cy, btn, clicks);
    crate::metrics::note_input_ms(t_in.elapsed().as_millis() as u64);
    let Ok(restored) = click_res else {
        tried.push("ocr_send_input_error");
        return None;
    };
    let verified = verify_click_outcome(
        hit.cx,
        hit.cy,
        btn,
        !type_text_arg.is_empty(),
        &bounds,
        pre_win.as_ref(),
        pre_luma.as_deref(),
        None,
        0,
        180,
    );
    let mut res = build_click_response(
        &hit,
        btn,
        clicks,
        "winrt_ocr",
        verified,
        tried,
        None,
        Some(restored),
        "Screen did not visually change after OCR click. Do not repeat blindly — report unverified honestly.",
    );
    attach_optional_type(&mut res, type_text_arg);
    Some(res)
}

/// Dispatches clicks through a single linear ladder: raw `(x,y)` | background | UIA -> WinRT OCR -> Vision.
pub(super) fn click_action(action: &str, args: &Value) -> Value {
    let background = args.get("background").and_then(|v| v.as_bool()).unwrap_or(false);
    let target_window = first_truthy_str(args, &["window"]);
    let use_background = background || !target_window.is_empty();
    let btn = if action == "right_click" { "right" } else { "left" };
    let clicks = if action == "double_click" { 2 } else { 1 };

    let raw_name = first_truthy_str(args, &["name", "target"]);
    let name = cap_chars(raw_name.trim(), 120);
    let role = cap_chars(py_or_empty(args.get("role")).trim(), 30);
    let element_id = cap_chars(py_or_empty(args.get("id")).trim(), 80);

    let x = args.get("x");
    let y = args.get("y");
    if name.is_empty() && element_id.is_empty() && is_number(x) && is_number(y) {
        let xi = x.and_then(py_int).unwrap_or(0);
        let yi = y.and_then(py_int).unwrap_or(0);
        #[cfg(windows)]
        return click_raw_xy(xi, yi, btn, clicks, use_background, &target_window);
        #[cfg(not(windows))]
        {
            let _ = (xi, yi, btn, clicks, use_background, target_window);
            return json!({"error": "Desktop input is only available on Windows."});
        }
    }

    if name.is_empty() && element_id.is_empty() {
        return json!({"error": "Give the control's visible name or id, or x and y to click a point."});
    }
    let index: i64 = match args.get("index") {
        Some(v) if truthy(Some(v)) => py_int(v).unwrap_or(0),
        _ => 0,
    };
    let type_text_arg = first_truthy_str(args, &["text"]);
    let mut tried: Vec<&'static str> = Vec::new();

    #[cfg(windows)]
    if index == 0 {
        if use_background {
            return click_background_named(
                &target_window,
                &name,
                &role,
                &element_id,
                action,
                btn,
                clicks,
                &type_text_arg,
            );
        }
        if let Some(res) = try_uia_click(&name, &role, &element_id, action, btn, clicks, &type_text_arg, &mut tried) {
            return res;
        }
        if let Some(res) = try_ocr_click(&name, btn, clicks, &type_text_arg, &mut tried) {
            return res;
        }
    }
    #[cfg(not(windows))]
    let _ = (btn, clicks, use_background, &target_window, index);

    let skip_vision = args.get("no_vision").and_then(|v| v.as_bool()).unwrap_or(false);
    let mut vision_err_opt: Option<Value> = None;
    if !skip_vision && !name.is_empty() {
        let op = match action {
            "right_click" => "right",
            "double_click" => "double",
            _ => "",
        };
        let mut vis_args = json!({ "target": name, "op": op });
        if let Some(browser) = args.get("browser").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            vis_args["browser"] = json!(browser);
        }
        if !type_text_arg.is_empty() {
            vis_args["text"] = json!(type_text_arg);
        }
        if let Ok(mut vis_res) = visual_click_action(&vis_args) {
            if vis_res.get("error").is_none() {
                if let Some(obj) = vis_res.as_object_mut() {
                    obj.insert("via".to_string(), json!("vision"));
                    obj.insert("fallback".to_string(), json!("vision"));
                    if !tried.is_empty() {
                        obj.insert("tried".to_string(), json!(tried));
                    }
                }
                return vis_res;
            }
            tried.push("vision_miss");
            vision_err_opt = vis_res.get("error").cloned();
        }
    }
    let mut out = json!({
        "error": format!("no visible control matched name='{name}' role='{role}'"),
        "matched": 0,
        "tried": tried,
    });
    if let Some(vis_err) = vision_err_opt {
        if let Some(obj) = out.as_object_mut() {
            obj.insert("vision_error".to_string(), vis_err);
        }
    }
    out
}

pub(super) fn drag_action(args: &Value) -> Value {
    let mut nums = [0i64; 4];
    for (i, k) in ["x1", "y1", "x2", "y2"].iter().enumerate() {
        match args.get(*k).and_then(py_int) {
            Some(n) => nums[i] = n,
            None => return json!({"error": "drag requires integer x1, y1, x2, y2."}),
        }
    }
    let duration_ms = args
        .get("duration_ms")
        .and_then(py_int)
        .map(|n| n.clamp(0, 5000) as u64)
        .unwrap_or(120);
    #[cfg(windows)]
    {
        match win32_input::drag(
            nums[0] as i32,
            nums[1] as i32,
            nums[2] as i32,
            nums[3] as i32,
            duration_ms,
        ) {
            Ok(()) => json!({"status": "dragged", "from": [nums[0], nums[1]], "to": [nums[2], nums[3]], "duration_ms": duration_ms}),
            Err(e) => json!({"error": e}),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (nums, duration_ms);
        json!({"error": "Desktop input is only available on Windows."}) 
    }
}

pub(super) fn scroll_action(args: &Value) -> Value {
    let direction_raw = {
        let s = first_truthy_str(args, &["direction"]);
        if s.trim().is_empty() {
            "down".to_string()
        } else {
            s
        }
    };
    let direction = direction_raw.trim().to_lowercase();
    let clicks: i64 = {
        let base = match args.get("amount") {
            Some(v) if truthy(Some(v)) => v.clone(),
            _ => match args.get("steps") {
                Some(v) if truthy(Some(v)) => v.clone(),
                _ => json!(3),
            },
        };
        match py_float(&base) {
            Some(f) => (f as i64).clamp(1, 30),
            None => {
                return json!({"error": "scroll amount must be a number of wheel steps, for example 3."})
            }
        }
    };
    if !["up", "down", "left", "right"].contains(&direction.as_str()) {
        return json!({"error": format!("Invalid direction '{}'.", direction_raw)});
    }
    let opt_pos = match (args.get("x"), args.get("y")) {
        (Some(x), Some(y)) if is_number(Some(x)) && is_number(Some(y)) => {
            Some((py_int(x).unwrap_or(0) as i32, py_int(y).unwrap_or(0) as i32))
        }
        _ => None,
    };
    #[cfg(windows)]
    {
        match win32_input::scroll(&direction, clicks, opt_pos) {
            Ok(()) => json!({"status": "scrolled", "direction": direction, "amount": clicks}),
            Err(e) => json!({"error": e}),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (direction, clicks, opt_pos);
        json!({"error": "Desktop input is only available on Windows."})
    }
}

/// Types `text` (or its normalized alias keys) via clipboard-safe native Win32 input.
pub(super) fn type_action(args: &Value) -> Value {
    let text = first_truthy_str(args, TYPE_TEXT_KEYS);
    type_text(&text)
}

pub(crate) fn type_text_native_direct(text: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        win32_input::type_text(text)
    }
    #[cfg(not(windows))]
    {
        let _ = text;
        Err("Windows API unavailable".to_string())
    }
}

pub(super) fn type_text(text: &str) -> Value {
    if text.is_empty() {
        return json!({"error": "Text is required."});
    }
    #[cfg(windows)]
    {
        match win32_input::type_text(text) {
            Ok(()) => json!({
                "status": "typed",
                "chars": text.chars().count(),
                "clipboard_restored": true,
            }),
            Err(e) => json!({"error": e}),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = text;
        json!({"error": "Desktop input is only available on Windows."})
    }
}

/// desktop._VK_MAP.
pub(super) fn vk_code(name: &str) -> Option<i64> {
    Some(match name {
        "ctrl" | "control" => 0x11,
        "alt" => 0x12,
        "shift" => 0x10,
        "win" | "meta" => 0x5B,
        "enter" | "return" => 0x0D,
        "tab" => 0x09,
        "esc" | "escape" => 0x1B,
        "space" => 0x20,
        "backspace" => 0x08,
        "delete" | "del" => 0x2E,
        "insert" => 0x2D,
        "home" => 0x24,
        "end" => 0x23,
        "pageup" | "pgup" => 0x21,
        "pagedown" | "pgdn" => 0x22,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "f1" => 0x70,
        "f2" => 0x71,
        "f3" => 0x72,
        "f4" => 0x73,
        "f5" => 0x74,
        "f6" => 0x75,
        "f7" => 0x76,
        "f8" => 0x77,
        "f9" => 0x78,
        "f10" => 0x79,
        "f11" => 0x7A,
        "f12" => 0x7B,
        "0" => 0x30,
        "1" => 0x31,
        "2" => 0x32,
        "3" => 0x33,
        "4" => 0x34,
        "5" => 0x35,
        "6" => 0x36,
        "7" => 0x37,
        "8" => 0x38,
        "9" => 0x39,
        "/" | "slash" => 0xBF,
        "-" | "minus" => 0xBD,
        "=" | "equal" | "equals" | "plus" => 0xBB,
        "." | "period" => 0xBE,
        "," | "comma" => 0xBC,
        ";" | "semicolon" => 0xBA,
        "[" | "lbracket" => 0xDB,
        "]" | "rbracket" => 0xDD,
        "\\" | "backslash" => 0xDC,
        "`" | "backtick" | "grave" => 0xC0,
        "'" | "quote" => 0xDE,
        _ => {
            let chars: Vec<char> = name.chars().collect();
            if chars.len() == 1 && chars[0].is_ascii_alphabetic() {
                chars[0].to_ascii_uppercase() as i64
            } else {
                return None;
            }
        }
    })
}

/// desktop.parse_hotkey: "ctrl+shift+esc" -> VK codes; unknown names raise.
pub(super) fn parse_hotkey(keys: &str) -> Result<Vec<i64>, String> {
    let parts: Vec<String> = keys
        .split('+')
        .map(|p| p.trim().to_lowercase())
        .filter(|p| !p.is_empty())
        .collect();
    if parts.is_empty() {
        return Err("Hotkey string is empty.".to_string());
    }
    let mut codes = Vec::with_capacity(parts.len());
    for p in &parts {
        match vk_code(p) {
            Some(vk) => codes.push(vk),
            None => return Err(format!("Unknown key name: '{}'", p)),
        }
    }
    Ok(codes)
}

pub(super) fn hotkey_action(args: &Value) -> Value {
    let keys = first_truthy_str(args, &["keys", "target"]);
    hotkey_send(&keys)
}

pub(super) fn hotkey_send(keys: &str) -> Value {
    let codes = match parse_hotkey(keys) {
        Ok(c) => c,
        Err(e) => return json!({"error": e}),
    };
    #[cfg(windows)]
    {
        match win32_input::send_hotkey(&codes) {
            Ok(()) => json!({"status": "sent", "keys": keys, "vk_codes": codes}),
            Err(e) => json!({"error": e}),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (keys, codes);
        json!({"error": "Desktop input is only available on Windows."})
    }
}

pub(super) const WIN_MEDIA_KEYS: &[(&str, i64)] = &[
    ("play_pause", 0xB3),
    ("next", 0xB0),
    ("previous", 0xB1),
    ("stop", 0xB2),
    ("volume_up", 0xAF),
    ("volume_down", 0xAE),
    ("mute", 0xAD),
];

pub(super) const WIN_MEDIA_KEYS_SORTED: &str = "mute, next, play_pause, previous, stop, volume_down, volume_up";

pub(super) fn media_alias(raw: &str) -> Option<&'static str> {
    Some(match raw {
        "play" | "pause" | "toggle" => "play_pause",
        "prev" => "previous",
        "vol_up" => "volume_up",
        "vol_down" => "volume_down",
        _ => return None,
    })
}

pub(super) fn media_action(args: &Value) -> Value {
    let raw = first_truthy_str(args, &["media_action", "command", "target"])
        .trim()
        .to_lowercase();
    let action = media_alias(&raw).unwrap_or(raw.as_str()).to_string();
    let vk = match WIN_MEDIA_KEYS.iter().find(|(k, _)| *k == action) {
        Some((_, v)) => *v,
        None => {
            return json!({
                "error": format!("Unknown action. Choose one of: {}.", WIN_MEDIA_KEYS_SORTED),
                "code": "invalid_arg",
            })
        }
    };
    let mut steps: i64 = match args.get("steps") {
        Some(v) if truthy(Some(v)) => match py_int(v) {
            Some(i) => i,
            None => {
                return json!({
                    "error": "steps must be a whole number of key presses, for example 3.",
                    "code": "invalid_arg",
                })
            }
        },
        _ => 1,
    };
    steps = steps.clamp(1, 10);
    if action != "volume_up" && action != "volume_down" {
        steps = 1;
    }
    #[cfg(windows)]
    {
        match win32_input::send_media_key(vk, steps) {
            Ok(()) => json!({"status": "ok", "action": action, "steps": steps}),
            Err(e) => json!({"error": format!("Could not control media: {e}")}),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (action, vk, steps);
        json!({"error": "Media key control is only available on Windows."})
    }
}

#[cfg(all(test, windows, target_pointer_width = "64"))]
mod win32_input_abi_tests {
    use super::win32_input::Input;

    #[test]
    fn win32_input_struct_matches_x64_abi_size() {
        assert_eq!(std::mem::size_of::<Input>(), 40);
    }
}

// ---------------------------------------------------------------------------
// apps (Start Menu .lnk scan + PATH builtins; app_discovery.AppCatalog.search)
// ---------------------------------------------------------------------------
