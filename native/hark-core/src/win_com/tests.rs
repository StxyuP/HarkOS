//! Live Windows COM, UIA, DXGI, and WASAPI loopback tests.

use super::*;

    #[test]
    fn com_core_audio_reads_master_volume_without_error() {
        let res = audio_master_op(-1, -1);
        // On a Windows desktop with an audio device, returns 0..=100; on headless CI without audio
        // endpoint, returns a structured Err without panicking.
        if let Ok((pct, _muted)) = res {
            assert!((0..=100).contains(&pct), "pct out of range: {pct}");
        }
    }

    #[test]
    fn com_ui_automation_lists_active_window_without_panic() {
        let res = ui_tree_active(10);
        if let Ok(items) = res {
            assert!(items.len() <= 10);
        }
    }

    #[test]
    fn dxgi_rejects_invalid_rect_gracefully_for_gdi_fallback() {
        assert!(capture_rect_dxgi_bgra(-10, 0, 100, 100).is_err());
        assert!(capture_rect_dxgi_bgra(0, 0, 0, 100).is_err());
    }

    #[test]
    #[ignore = "needs a live Windows audio render device"]
    fn wasapi_loopback_live_writes_valid_wav() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp")
            .join(format!("wasapi-loopback-live-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let out = dir.join("loop.wav");
        let bytes = capture_system_audio_wasapi_wav(0.6, &out).expect("wasapi loopback wav");
        let data = std::fs::read(&out).expect("read wav");
        assert_eq!(bytes, data.len() as u64);
        assert!(data.len() > 1000, "wav too small: {}", data.len());
        assert_eq!(&data[0..4], b"RIFF");
        assert_eq!(&data[8..12], b"WAVE");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ocr_hit_targets_exact_word_and_multiword_span_instead_of_full_navbar_line() {
        let navbar = OcrLine {
            text: "หน้าแรก วิดีโอ Shorts Sign In".to_string(),
            rect: [0, 100, 800, 130],
            words: vec![
                OcrWord { text: "หน้าแรก".to_string(), rect: [10, 100, 90, 130] },
                OcrWord { text: "วิดีโอ".to_string(), rect: [110, 100, 170, 130] },
                OcrWord { text: "Shorts".to_string(), rect: [200, 100, 280, 130] },
                OcrWord { text: "Sign".to_string(), rect: [640, 100, 690, 130] },
                OcrWord { text: "In".to_string(), rect: [700, 100, 730, 130] },
            ],
        };

        // Single Thai word on left of navbar MUST hit x=140, not navbar center x=400!
        let videos = find_best_ocr_hit(&[navbar.clone()], "วิดีโอ").expect("videos hit");
        assert_eq!((videos.cx, videos.cy), (140, 115));

        // Multi-word phrase "Sign In" MUST hit union [640..730] center x=685!
        let sign_in = find_best_ocr_hit(&[navbar], "sign in").expect("sign in hit");
        assert_eq!((sign_in.cx, sign_in.cy), (685, 115));

        // Unspaced Thai token falls back to proportional char-offset interpolation.
        let unspaced = OcrLine {
            text: "หน้าแรกวิดีโอ".to_string(),
            rect: [0, 200, 130, 230],
            words: vec![OcrWord {
                text: "หน้าแรกวิดีโอ".to_string(),
                rect: [0, 200, 130, 230],
            }],
        };
        let thai_sub = find_best_ocr_hit(&[unspaced], "วิดีโอ").expect("thai sub hit");
        assert!(thai_sub.cx > 75 && thai_sub.cx < 130, "expected right-half x, got {}", thai_sub.cx);
    }

    #[test]
    #[cfg(windows)]
    fn role_to_control_type_maps_normalized_aliases() {
        use windows::Win32::UI::Accessibility::{
            UIA_ButtonControlTypeId, UIA_ComboBoxControlTypeId, UIA_EditControlTypeId,
            UIA_HyperlinkControlTypeId, UIA_TabItemControlTypeId,
        };
        assert_eq!(imp::role_to_control_type("button"), Some(UIA_ButtonControlTypeId));
        assert_eq!(imp::role_to_control_type("link"), Some(UIA_HyperlinkControlTypeId));
        assert_eq!(imp::role_to_control_type("input"), Some(UIA_EditControlTypeId));
        assert_eq!(imp::role_to_control_type("tab"), Some(UIA_TabItemControlTypeId));
        assert_eq!(imp::role_to_control_type("select"), Some(UIA_ComboBoxControlTypeId));
        assert_eq!(imp::role_to_control_type(""), None);
        assert_eq!(imp::role_to_control_type("unknown"), None);
    }

    #[test]
    #[cfg(windows)]
    #[ignore = "live Windows UIA benchmark comparing uncached vs cached traversal"]
    fn bench_uia_find_uncached_vs_cached() {
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED,
        };
        use windows::Win32::UI::Accessibility::{
            AutomationElementMode_Full, CUIAutomation, IUIAutomation, TreeScope_Descendants,
            TreeScope_Element, UIA_AutomationIdPropertyId, UIA_BoundingRectanglePropertyId,
            UIA_ControlTypePropertyId, UIA_IsOffscreenPropertyId, UIA_IsPasswordPropertyId,
            UIA_NamePropertyId,
        };
        use windows::Win32::Foundation::HWND;
        use std::ffi::c_void;

        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL).unwrap();
            let cond = uia.CreateTrueCondition().unwrap();
            let wins = crate::win32_native::list_windows(false).unwrap_or_default();
            let mut target: Option<(String, windows::Win32::UI::Accessibility::IUIAutomationElement)> = None;
            for w in &wins {
                let h = HWND(w.hwnd as *mut c_void);
                if let Ok(r) = uia.ElementFromHandle(h) {
                    if let Ok(arr) = r.FindAll(TreeScope_Descendants, &cond) {
                        if arr.Length().unwrap_or(0) >= 20 {
                            target = Some((w.title.clone(), r));
                            break;
                        }
                    }
                }
            }
            let Some((win_title, root)) = target else {
                println!("UIA_BENCH skipped: no accessible desktop window with >=20 UIA nodes in sandbox");
                return;
            };

            // BEFORE: FindAll + per-element Current* IPCs
            let t0 = std::time::Instant::now();
            let all_raw = root.FindAll(TreeScope_Descendants, &cond).unwrap();
            let n_raw = all_raw.Length().unwrap_or(0);
            let mut raw_named = 0usize;
            for i in 0..n_raw {
                if let Ok(el) = all_raw.GetElement(i) {
                    let _ = el.CurrentIsPassword();
                    let _ = el.CurrentIsOffscreen();
                    let _ = el.CurrentControlType();
                    let _ = el.CurrentAutomationId();
                    if let Ok(name) = el.CurrentName() {
                        if !name.to_string().is_empty() {
                            raw_named += 1;
                        }
                    }
                    let _ = el.CurrentBoundingRectangle();
                }
            }
            let before_ms = t0.elapsed().as_secs_f64() * 1000.0;

            // AFTER: FindAllBuildCache + Cached* (1 IPC roundtrip)
            let t1 = std::time::Instant::now();
            let cache = uia.CreateCacheRequest().unwrap();
            for &prop in &[
                UIA_IsPasswordPropertyId,
                UIA_IsOffscreenPropertyId,
                UIA_ControlTypePropertyId,
                UIA_AutomationIdPropertyId,
                UIA_NamePropertyId,
                UIA_BoundingRectanglePropertyId,
            ] {
                let _ = cache.AddProperty(prop);
            }
            let _ = cache.SetTreeScope(TreeScope_Element);
            let _ = cache.SetAutomationElementMode(AutomationElementMode_Full);
            let all_cached = root.FindAllBuildCache(TreeScope_Descendants, &cond, &cache).unwrap();
            let n_cached = all_cached.Length().unwrap_or(0);
            let mut cached_named = 0usize;
            for i in 0..n_cached {
                if let Ok(el) = all_cached.GetElement(i) {
                    let _ = el.CachedIsPassword();
                    let _ = el.CachedIsOffscreen();
                    let _ = el.CachedControlType();
                    let _ = el.CachedAutomationId();
                    if let Ok(name) = el.CachedName() {
                        if !name.to_string().is_empty() {
                            cached_named += 1;
                        }
                    }
                    let _ = el.CachedBoundingRectangle();
                }
            }
            let after_ms = t1.elapsed().as_secs_f64() * 1000.0;
            println!(
                "UIA_BENCH window='{win_title}' nodes={n_raw}/{n_cached} named={raw_named}/{cached_named} BEFORE={before_ms:.2}ms AFTER={after_ms:.2}ms speedup={:.2}x",
                before_ms / after_ms.max(0.01)
            );
        }
    }

    #[test]
    fn background_uia_via_covers_all_headless_patterns_only() {
        for via in [
            "background_uia_invoke",
            "background_uia_select",
            "background_uia_toggle",
            "background_uia_expand",
            "background_uia_collapse",
        ] {
            assert!(is_background_uia_via(via), "expected {via} to be background UIA");
        }
        assert!(!is_background_uia_via("uia_rect_only"));
        assert!(!is_background_uia_via("send_input"));
    }
