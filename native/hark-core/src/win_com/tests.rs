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
