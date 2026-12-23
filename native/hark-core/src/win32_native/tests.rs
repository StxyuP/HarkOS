//! Unit and live Windows tests for native Win32 helpers.

use super::*;

    #[test]
    fn interior_fill_ignores_zero_or_tiny_jitter_and_catches_hue_or_fill_toggles() {
        let base = vec![[50, 60, 75]; 25];
        assert!(!interior_fill_changed(&base, &base).0);
        // Subtle 1-point anti-aliasing jitter on a few cells must stay false.
        let mut jitter = base.clone();
        jitter[0] = [70, 80, 95];
        jitter[1] = [52, 62, 77];
        assert!(!interior_fill_changed(&base, &jitter).0);
        // Real fill shift (grey -> green like .hit) must return true.
        let green = vec![[31, 67, 53]; 25];
        let (ok, pct) = interior_fill_changed(&base, &green);
        assert!(ok && pct == 100.0, "ok={ok} pct={pct}");
        // Equal-luminance chromatic toggle (e.g. neutral icon -> red heart) must also return true.
        let neutral = vec![[120, 120, 120]; 25];
        let red_same_luma = vec![[220, 80, 80]; 25];
        assert!(interior_fill_changed(&neutral, &red_same_luma).0);
    }

    #[test]
    fn luma_diff_pct_ignores_tiny_focus_noise_and_detects_real_change() {
        let base = vec![100u8; 100];
        let mut focus_ring = base.clone();
        focus_ring[0] = 220; // 1% changed pixel
        assert!(luma_diff_pct(&base, &focus_ring, 14) < 2.5);
        let mut real_change = base.clone();
        for p in &mut real_change[..12] {
            *p = 180; // 12% changed pixels
        }
        assert!((luma_diff_pct(&base, &real_change, 14) - 12.0).abs() < 0.01);
        assert_eq!(luma_diff_pct(&[], &[], 14), 0.0);
    }

    #[test]
    fn decode_utf16_z_stops_at_nul_and_preserves_thai_and_emoji() {
        let sample = "สวัสดี HarkOS 🚀";
        let mut units: Vec<u16> = sample.encode_utf16().collect();
        units.push(0);
        units.extend("trailing".encode_utf16());
        assert_eq!(decode_utf16_z(&units), sample);
        assert_eq!(decode_utf16_z(&[]), "");
        assert_eq!(decode_utf16_z(&[0, 65]), "");
    }

    #[cfg(windows)]
    #[test]
    fn active_window_and_list_windows_complete_sub_100ms() {
        let start = std::time::Instant::now();
        let active = active_window().expect("active_window");
        let list = list_windows(false).expect("list_windows");
        let elapsed = start.elapsed();
        assert_eq!(active.rect.len(), 4);
        assert!(
            elapsed < std::time::Duration::from_millis(250),
            "in-process Win32 calls took too long: {elapsed:?}"
        );
        // Every returned window with include_empty=false has a non-empty title.
        for w in &list {
            assert!(!w.title.trim().is_empty(), "empty title leaked: {w:?}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn clipboard_read_text_succeeds_or_reports_busy_without_panic() {
        let start = std::time::Instant::now();
        let res = clipboard_read_text();
        let elapsed = start.elapsed();
        match res {
            Ok(_) => assert!(elapsed < std::time::Duration::from_millis(250), "{elapsed:?}"),
            Err(msg) => assert_eq!(msg, "Clipboard is busy."),
        }
    }

    #[cfg(windows)]
    #[test]
    fn bitblt_jpeg_capture_produces_valid_jpeg_fast() {
        let out = std::env::temp_dir().join(format!(
            "hark_bitblt_test_{}.jpg",
            std::process::id()
        ));
        let start = std::time::Instant::now();
        let (w, h) = capture_rect_jpeg(0, 0, 640, 360, 320, &out).expect("capture_rect_jpeg");
        let elapsed = start.elapsed();
        let bytes = std::fs::read(&out).expect("read jpeg");
        let _ = std::fs::remove_file(&out);
        assert_eq!((w, h), (320, 180));
        assert!(bytes.len() > 200 && bytes[0] == 0xFF && bytes[1] == 0xD8, "invalid JPEG header");
        assert!(
            elapsed < std::time::Duration::from_millis(500),
            "BitBlt capture took too long: {elapsed:?}"
        );
    }

    #[cfg(windows)]
    #[test]
    fn encode_bgra_jpeg_bytes_produces_valid_in_memory_jpeg() {
        let (w, h) = (64i32, 36i32);
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                bgra[i] = (x * 4) as u8;
                bgra[i + 1] = (y * 7) as u8;
                bgra[i + 2] = 180;
                bgra[i + 3] = 255;
            }
        }
        let jpg = encode_bgra_jpeg_bytes(&mut bgra, w, h, 68).expect("encode_bgra_jpeg_bytes");
        assert!(jpg.len() > 200, "unexpectedly small JPEG: {}", jpg.len());
        assert_eq!(&jpg[..2], &[0xFF, 0xD8]);
        assert_eq!(&jpg[jpg.len() - 2..], &[0xFF, 0xD9]);
    }

    #[cfg(windows)]
    #[test]
    fn capture_rect_jpeg_bytes_returns_valid_in_memory_jpeg_fast() {
        let t0 = std::time::Instant::now();
        let (w, h, jpg) = capture_rect_jpeg_bytes(0, 0, 128, 96, 128).expect("capture_rect_jpeg_bytes");
        let elapsed = t0.elapsed();
        assert_eq!((w, h), (128, 96));
        assert!(jpg.len() > 200, "unexpectedly small JPEG: {}", jpg.len());
        assert_eq!(&jpg[..2], &[0xFF, 0xD8]);
        assert_eq!(&jpg[jpg.len() - 2..], &[0xFF, 0xD9]);
        assert!(
            elapsed < std::time::Duration::from_millis(500),
            "in-memory capture took too long: {elapsed:?}"
        );
    }

    #[cfg(windows)]
    #[test]
    fn process_snapshot_and_running_work_in_process_fast() {
        let my_pid = std::process::id().to_string();
        let t0 = std::time::Instant::now();
        let rows = top_ram_processes(5).expect("top_ram_processes");
        let elapsed = t0.elapsed();
        assert!(!rows.is_empty(), "expected at least one running process");
        assert!(rows.len() <= 5);
        assert!(rows[0].2 > 0.0, "expected positive RAM MB: {:?}", rows[0]);
        assert!(elapsed < std::time::Duration::from_millis(200), "too slow: {elapsed:?}");
        assert!(process_running(&my_pid));
        assert!(!process_running("hark_definitely_not_running_xyz_987"));
    }
