use super::*;
use fancy_regex::Regex;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};


    /// Scratch dir under the crate's target dir: this host's system temp dir refuses
    /// directory creation from the cargo test binary.
    fn scratch_dir(tag: &str) -> PathBuf {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp")
            .join(format!("screen-tests-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    #[test]
    fn time_returns_python_shaped_clock_string() {
        let tool = Screen;
        let out = tool.call(&json!({"action": "time"})).expect("time");
        assert_eq!(out["status"], "ok");
        let t = out["time"].as_str().expect("time string");
        let re = Regex::new(
            r"^(Sunday|Monday|Tuesday|Wednesday|Thursday|Friday|Saturday) \d{2} (January|February|March|April|May|June|July|August|September|October|November|December) \d{4}, \d{2}:\d{2}:\d{2}",
        )
        .expect("time regex");
        assert!(re.is_match(t).unwrap_or(false), "{t}");
        let (date, clock) = t.split_once(", ").expect("comma between date and clock");
        let year: i32 = date.rsplit(' ').next().unwrap().parse().expect("year");
        assert!(year >= 2024, "year {year}");
        let hms: Vec<&str> = clock.split(':').collect();
        assert_eq!(hms.len(), 3, "{clock}");
        assert!(hms[0].parse::<u32>().unwrap() < 24);
        assert!(hms[1].parse::<u32>().unwrap() < 60);
        assert!(hms[2].split(' ').next().unwrap().parse::<u32>().unwrap() < 60);
    }

    #[test]
    fn format_time_matches_python_strftime_layout() {
        assert_eq!(
            format_time(2026, 12, 17, 4, 23, 29, 41, "SE Asia Standard Time"),
            "Thursday 17 December 2026, 23:29:41 SE Asia Standard Time"
        );
        // zero-padded day / clock, single-digit month
        assert_eq!(
            format_time(2026, 1, 5, 1, 9, 3, 7, "UTC"),
            "Monday 05 January 2026, 09:03:07 UTC"
        );
    }

    #[test]
    fn civil_from_unix_matches_known_dates() {
        assert_eq!(civil_from_unix(0), (1970, 1, 1, 4, 0, 0, 0));
        assert_eq!(civil_from_unix(1_000_000_000), (2001, 9, 9, 0, 1, 46, 40));
        assert_eq!(civil_from_unix(1_797_524_981), (2026, 12, 17, 4, 16, 29, 41));
        // negative seconds (pre-epoch) stay well-formed
        let (y, m, d, _, _, _, _) = civil_from_unix(-86_400);
        assert_eq!((y, m, d), (1969, 12, 31));
    }

    #[test]
    fn utf8_preamble_lands_right_after_param() {
        let body = "\nparam([string]$ArgFile)\n$cfg = 1\n";
        let out = ps_bridge::with_utf8_preamble(body);
        assert!(
            out.starts_with("\nparam([string]$ArgFile)\n[Console]::OutputEncoding"),
            "{out}"
        );
        assert!(
            out.contains("$OutputEncoding = [System.Text.UTF8Encoding]::new($false)\n$cfg = 1\n"),
            "{out}"
        );
        let plain = ps_bridge::with_utf8_preamble("Get-Date\n");
        assert!(plain.starts_with("[Console]::OutputEncoding"), "{plain}");
        assert!(plain.ends_with("Get-Date\n"), "{plain}");
        // every shipped script keeps param() as the first statement
        for script in [UI_TREE_PS] {
            let prepped = ps_bridge::with_utf8_preamble(script);
            let first = prepped.trim_start().lines().next().unwrap_or("");
            assert!(first.starts_with("param("), "{first}");
            let second = prepped.trim_start().lines().nth(1).unwrap_or("");
            assert!(second.starts_with("[Console]::OutputEncoding"), "{second}");
        }
    }

    #[test]
    fn parse_last_json_line_uses_the_final_line_and_caps_errors() {
        let v = ps_bridge::parse_last_json_line("noise\r\n{\"a\":1}\r\n").expect("json");
        assert_eq!(v["a"], 1);
        let err = ps_bridge::parse_last_json_line(&"x".repeat(900)).expect_err("not json");
        assert_eq!(err.chars().count(), 400);
    }

    #[test]
    fn clean_tree_dedupes_drops_secrets_and_caps_fields() {
        let long_name = format!("{}tail", "n".repeat(130));
        let rows = json!([
            {"role": "Button", "name": "  Save  "},
            {"role": "Button", "name": "Save"},
            {"role": "Button", "name": "password=hunter2"},
            {"role": "Button", "name": "   "},
            {"role": "Edit", "name": long_name, "id": "  el-1  "},
            {"role": 7, "name": "Numeric role"},
            {"role": 0, "name": "Zero role"},
            "not an object",
            {"role": "Button", "name": "Third"},
            {"role": "Button", "name": "Fourth"}
        ]);
        let clean = clean_tree(&rows, 4);
        assert_eq!(clean.len(), 4);
        assert_eq!(clean[0], json!({"role": "Button", "name": "Save"}));
        assert_eq!(clean[1]["role"], "Edit");
        assert_eq!(clean[1]["name"].as_str().unwrap().chars().count(), 120);
        assert_eq!(clean[1]["id"], "el-1");
        assert_eq!(clean[2], json!({"role": "7", "name": "Numeric role"}));
        // Python `str(0 or "")` is empty, so the zero role is ""
        assert_eq!(clean[3], json!({"role": "", "name": "Zero role"}));
        // non-list input yields nothing, like Python's isinstance(rows, list) guard
        assert!(clean_tree(&json!({"role": "Button", "name": "Solo"}), 10).is_empty());
        assert!(clean_tree(&Value::Null, 10).is_empty());
    }

    #[test]
    fn secret_clip_re_matches_keys_and_ignores_plain_text() {
        for s in [
            "sk-abcdefghijklmnop1234",
            "AIzaSyA1234567890abcdefghijklmnopq",
            "ghp_abcdefghijklmnopqrstuvwxyz0123",
            "-----BEGIN RSA PRIVATE KEY-----",
            "xoxb-1234567890-abcdef",
            "api_key = abc123",
            "PASSWORD: hunter2",
        ] {
            assert!(is_secret_text(s), "{s}");
        }
        for s in [
            "hello world",
            "the password field is empty",
            "sk-short",
            "task-123",
        ] {
            assert!(!is_secret_text(s), "{s}");
        }
    }

    #[test]
    fn normalize_windows_accepts_array_single_object_and_garbage() {
        let one = json!({"hwnd": 10, "title": "A", "pid": 2, "rect": [1, 2, 3, 4]});
        assert_eq!(
            normalize_windows(Some(&json!([one.clone()]))),
            vec![one.clone()]
        );
        assert_eq!(normalize_windows(Some(&one)), vec![one]);
        assert!(normalize_windows(Some(&Value::Null)).is_empty());
        assert!(normalize_windows(None).is_empty());
        let missing = normalize_windows(Some(&json!([{"title": "Only"}])));
        assert_eq!(
            missing,
            vec![json!({"hwnd": 0, "title": "Only", "pid": 0, "rect": [0, 0, 0, 0]})]
        );
        assert_eq!(normalize_rect(Some(&json!([1, 2]))), vec![1, 2, 0, 0]);
        assert_eq!(normalize_rect(Some(&json!([1, 2, 3, 4, 5]))), vec![1, 2, 3, 4]);
        assert_eq!(normalize_rect(None), vec![0, 0, 0, 0]);
    }

    #[test]
    fn action_alias_and_invalid_args_match_python() {
        assert_eq!(normalize_action(" windows "), "list_windows");
        assert_eq!(normalize_action("WINDOW"), "window");
        assert_eq!(normalize_action("time"), "time");

        let tool = Screen;
        let bad = tool.call(&json!({"action": "bogus"})).expect("invalid returns a value");
        assert_eq!(
            bad["error"],
            "screen action must be one of: clip_history, clipboard, downloads, list_windows, system, time, ui, window."
        );
        assert_eq!(bad["code"], "invalid_arg");
        assert_eq!(bad["tool"], "screen");
        let missing = tool.call(&json!({})).expect("missing action returns a value");
        assert_eq!(missing["code"], "invalid_arg");

        let bad_limit = tool.call(&json!({"action": "ui", "limit": "big"})).expect("invalid limit");
        assert_eq!(
            bad_limit["error"],
            "limit must be a number of elements, for example 40."
        );
        let bool_limit = tool.call(&json!({"action": "ui", "limit": true})).expect("bool limit");
        assert_eq!(
            bool_limit["error"],
            "limit must be a number of elements, for example 40."
        );
    }

    #[test]
    fn clip_history_ring_buffer_records_dedupes_caps_and_persists() {
        let dir = scratch_dir("clip-history");
        let path = dir.join("screen_clip_history.json");

        // Missing file reads as an empty history.
        let empty = get_clip_history_at(&path, 10);
        assert_eq!(empty["status"], "ok");
        assert_eq!(empty["count"], 0);
        assert_eq!(empty["items"], json!([]));

        // Blank and secret text are never recorded.
        assert!(!record_clipboard_at(&path, "   \n\t "));
        assert!(!record_clipboard_at(&path, "sk-abcdefghijklmnopqrstuvwx"));
        assert!(!record_clipboard_at(&path, "password=hunter2"));
        assert_eq!(get_clip_history_at(&path, 10)["count"], 0);

        // Newest first, repeats of the newest entry dropped.
        assert!(record_clipboard_at(&path, "hello hark"));
        assert!(!record_clipboard_at(&path, "hello hark"));
        assert!(record_clipboard_at(&path, "second item"));
        let hist = get_clip_history_at(&path, 5);
        assert_eq!(hist["count"], 2);
        assert_eq!(hist["items"][0]["text"], "second item");
        assert_eq!(hist["items"][1]["text"], "hello hark");
        assert_eq!(hist["items"][1]["chars"], 10);
        let at = hist["items"][0]["at"].as_f64().expect("at");
        assert!(at > 1_700_000_000.0, "at {at}");
        assert_eq!(at, (at * 100.0).round() / 100.0);

        // The JSON file itself is a newest-first array of objects.
        let on_disk: Vec<Value> =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("file")).expect("array");
        assert_eq!(on_disk.len(), 2);
        assert_eq!(on_disk[0]["text"], "second item");

        // Long text is clipped to 1500 chars but `chars` keeps the full length.
        let long = "ก".repeat(1600);
        assert!(record_clipboard_at(&path, &long));
        let newest = get_clip_history_at(&path, 1);
        let top = &newest["items"][0];
        assert_eq!(top["text"].as_str().unwrap().chars().count(), 1500);
        assert_eq!(top["chars"], 1600);

        // Ring holds at most 20 rows, newest first.
        for i in 0..25 {
            assert!(record_clipboard_at(&path, &format!("item {i}")));
        }
        let capped = get_clip_history_at(&path, 100);
        assert_eq!(capped["count"], 20);
        assert_eq!(capped["items"][0]["text"], "item 24");
        assert_eq!(capped["items"][19]["text"], "item 5");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn get_clip_history_limit_defaults_clamps_and_tolerates_corrupt_files() {
        let dir = scratch_dir("clip-limit");
        let path = dir.join("screen_clip_history.json");
        for i in 0..25 {
            assert!(record_clipboard_at(&path, &format!("row {i}")));
        }
        // limit 0 falls back to the default 10, like Python `limit or 10`.
        assert_eq!(get_clip_history_at(&path, 0)["count"], 10);
        assert_eq!(get_clip_history_at(&path, 10)["count"], 10);
        assert_eq!(get_clip_history_at(&path, 3)["count"], 3);
        assert_eq!(get_clip_history_at(&path, 3)["items"][0]["text"], "row 24");
        // Clamped to 1..=20.
        assert_eq!(get_clip_history_at(&path, 99)["count"], 20);
        assert_eq!(get_clip_history_at(&path, -5)["count"], 1);

        // A corrupt or non-array file reads as empty instead of erroring.
        std::fs::write(&path, "{not json").expect("corrupt");
        let broken = get_clip_history_at(&path, 10);
        assert_eq!(broken["status"], "ok");
        assert_eq!(broken["count"], 0);
        std::fs::write(&path, r#"{"text":"not an array"}"#).expect("object");
        assert_eq!(get_clip_history_at(&path, 10)["count"], 0);

        // Non-object rows inside an array are skipped.
        std::fs::write(&path, r#"[{"text":"ok","chars":2,"at":1.5},7,"junk"]"#).expect("mixed");
        let mixed = get_clip_history_at(&path, 10);
        assert_eq!(mixed["count"], 1);
        assert_eq!(mixed["items"][0]["text"], "ok");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_tasklist_csv_matches_python_row_shape() {
        let sample = "\"chrome.exe\",\"1234\",\"Console\",\"1\",\"204,800 K\"\r\n\
                      \"NOTEPAD.EXE\",\"55\",\"Console\",\"1\",\"1,024 K\"\r\n\
                      \"zero.exe\",\"7\",\"Services\",\"0\",\"0 K\"\r\n\
                      garbage line\r\n\
                      \"pidless.exe\",\"nope\",\"Console\",\"1\",\"512 K\"\r\n";
        let rows = parse_tasklist_csv(sample, 10);
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0], json!({"name": "chrome", "pid": 1234, "ram_mb": 200.0}));
        assert_eq!(rows[1], json!({"name": "NOTEPAD", "pid": 55, "ram_mb": 1.0}));
        assert_eq!(rows[2], json!({"name": "pidless", "pid": 0, "ram_mb": 0.5}));
        assert_eq!(rows[3], json!({"name": "zero", "pid": 7, "ram_mb": 0.0}));
        // limit truncates after the RAM sort
        let two = parse_tasklist_csv(sample, 2);
        assert_eq!(two.len(), 2);
        assert_eq!(two[0]["name"], "chrome");
        assert!(parse_tasklist_csv("", 8).is_empty());
    }

    #[test]
    fn round_to_matches_python_rounding() {
        assert_eq!(round_to(204_800.0 / 1024.0, 1), 200.0);
        assert_eq!(round_to(12_345.0 / 1024.0, 1), 12.1);
        assert_eq!(round_to(15.999, 2), 16.0);
        assert_eq!(round_to(1.005, 2), 1.0);
        assert_eq!(round_to(1_797_524_981.23456, 2), 1_797_524_981.23);
    }

    #[cfg(windows)]
    #[test]
    fn system_reports_memory_disk_uptime_monitors_and_top_ram() {
        let out = Screen
            .call(&json!({"action": "system", "limit": 3}))
            .expect("system");
        assert_eq!(out["status"], "ok", "{out}");
        assert!(out.get("note").is_none(), "{out}");

        let total = out["ram_total_gb"].as_f64().expect("ram_total_gb");
        let free = out["ram_free_gb"].as_f64().expect("ram_free_gb");
        let used = out["ram_used_gb"].as_f64().expect("ram_used_gb");
        let pct = out["ram_pct"].as_f64().expect("ram_pct");
        assert!(total > 0.0, "{out}");
        assert!(free >= 0.0 && free <= total, "{out}");
        assert_eq!(used, round_to(total - free, 2), "{out}");
        assert!((0.0..=100.0).contains(&pct), "{out}");

        let disk_total = out["disk_total_gb"].as_f64().expect("disk_total_gb");
        let disk_free = out["disk_free_gb"].as_f64().expect("disk_free_gb");
        assert!(disk_total > 0.0, "{out}");
        assert!(disk_free >= 0.0 && disk_free <= disk_total, "{out}");
        assert!(out["uptime_hours"].as_f64().expect("uptime_hours") > 0.0, "{out}");

        // Monitors: empty or well-formed rows with sequential 1-based indexes.
        let monitors = out["monitors"].as_array().expect("monitors");
        for (i, m) in monitors.iter().enumerate() {
            assert_eq!(m["index"], i as i64 + 1, "{m}");
            assert!(m["primary"].is_boolean(), "{m}");
            assert_eq!(m["bounds"].as_array().expect("bounds").len(), 4, "{m}");
            assert_eq!(m["work"].as_array().expect("work").len(), 4, "{m}");
            let w = m["width"].as_i64().expect("width");
            let h = m["height"].as_i64().expect("height");
            assert!(w > 0 && h > 0, "{m}");
        }

        // Top RAM: `tasklist` either produced rows (capped at limit) or reported why not.
        let top = out["top_ram"].as_array().expect("top_ram");
        assert!(top.len() <= 3, "{out}");
        if out.get("top_ram_error").is_none() {
            assert!(!top.is_empty(), "{out}");
            for row in top {
                assert!(row["name"].is_string(), "{row}");
                assert!(row["pid"].is_i64(), "{row}");
                assert!(row["ram_mb"].as_f64().unwrap() >= 0.0, "{row}");
            }
            // Sorted biggest first.
            let sizes: Vec<f64> = top.iter().map(|r| r["ram_mb"].as_f64().unwrap()).collect();
            let mut sorted = sizes.clone();
            sorted.sort_by(|a, b| b.partial_cmp(a).unwrap());
            assert_eq!(sizes, sorted, "{out}");
        }

        // limit 0 falls back to the default 8 and clamps at 20.
        let defaulted = system_result(0);
        assert!(defaulted["top_ram"].as_array().unwrap().len() <= 8);
        assert!(system_result(99)["top_ram"].as_array().unwrap().len() <= 20);
    }

    #[test]
    fn safe_int_and_truthy_mirror_python() {
        assert_eq!(safe_int(None, 10), 10);
        assert_eq!(safe_int(Some(&json!(null)), 10), 10);
        assert_eq!(safe_int(Some(&json!(true)), 10), 10);
        assert_eq!(safe_int(Some(&json!("")), 10), 10);
        assert_eq!(safe_int(Some(&json!(" 5 ")), 10), 5);
        assert_eq!(safe_int(Some(&json!("12.5")), 10), 10);
        assert_eq!(safe_int(Some(&json!(7)), 10), 7);
        assert_eq!(safe_int(Some(&json!(7.9)), 10), 7);
        assert_eq!(safe_int(Some(&json!(-3.2)), 10), -3);
        assert_eq!(safe_int(Some(&json!([])), 10), 10);

        assert!(!truthy(None));
        assert!(!truthy(Some(&json!(null))));
        assert!(!truthy(Some(&json!(false))));
        assert!(!truthy(Some(&json!(0))));
        assert!(!truthy(Some(&json!(""))));
        assert!(truthy(Some(&json!(true))));
        assert!(truthy(Some(&json!(1))));
        assert!(truthy(Some(&json!("false")))); // Python bool("false") is True
    }

    #[test]
    fn recent_downloads_lists_newest_first_and_skips_partial_hidden_and_dirs() {
        let dir = scratch_dir("downloads");
        let write = |name: &str, bytes: usize| -> PathBuf {
            let p = dir.join(name);
            std::fs::write(&p, vec![b'x'; bytes]).expect("write");
            p
        };
        let old = write("old.pdf", 10);
        let new = write("new.pdf", 20);
        let partial = write("big.zip.crdownload", 30);
        let _ = write(".hidden", 5);
        let _ = write("desktop.ini", 5);
        let notes = write("notes.txt", 6);
        std::fs::create_dir(dir.join("folder")).expect("dir");
        let now = SystemTime::now();
        let set = |p: &Path, secs_ago: u64| {
            let f = std::fs::OpenOptions::new()
                .write(true)
                .open(p)
                .expect("open");
            f.set_modified(now - Duration::from_secs(secs_ago))
                .expect("set mtime");
        };
        set(&old, 300);
        set(&new, 30);
        set(&partial, 10);
        set(&notes, 100);

        let all = recent_downloads(10, "", &dir);
        assert_eq!(all["status"], "ok");
        assert_eq!(all["dir"], dir.to_string_lossy().as_ref());
        assert_eq!(all["count"], 4);
        let files = all["files"].as_array().expect("files");
        let names: Vec<&str> = files.iter().map(|f| f["name"].as_str().unwrap()).collect();
        assert_eq!(
            names,
            vec!["big.zip.crdownload", "new.pdf", "notes.txt", "old.pdf"]
        );
        assert_eq!(files[0]["in_progress"], true);
        assert_eq!(files[1]["in_progress"], false);
        assert_eq!(files[1]["size_bytes"], 20);
        assert_eq!(files[1]["path"], new.to_string_lossy().as_ref());
        let ago = files[0]["modified_ago_sec"].as_i64().expect("ago");
        assert!((5..=60).contains(&ago), "ago {ago}");

        // limit + query filter (query is case-insensitive)
        let limited = recent_downloads(2, "", &dir);
        assert_eq!(limited["count"], 2);
        assert_eq!(limited["files"][0]["name"], "big.zip.crdownload");
        assert_eq!(limited["files"][1]["name"], "new.pdf");
        let filtered = recent_downloads(10, "PDF", &dir);
        let fnames: Vec<&str> = filtered["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["name"].as_str().unwrap())
            .collect();
        assert_eq!(fnames, vec!["new.pdf", "old.pdf"]);
        // limit 0 falls back to the default 10
        assert_eq!(recent_downloads(0, "", &dir)["count"], 4);

        let missing = recent_downloads(10, "", &dir.join("nope"));
        assert!(missing["error"]
            .as_str()
            .unwrap()
            .starts_with("Downloads folder not found: "));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn ps_file_bridge_round_trips_utf8_payload() {
        const ECHO_PS: &str = r#"
param([string]$ArgFile)
$cfg = Get-Content -Raw -Encoding UTF8 $ArgFile | ConvertFrom-Json
@{ limit = [int]$cfg.limit; query = [string]$cfg.query } | ConvertTo-Json -Compress
"#;
        let out = ps_file(ECHO_PS, &json!({"limit": 7, "query": "ทดสอบ"}), 15.0);
        assert!(out.get("error").is_none(), "{out}");
        assert_eq!(out["limit"], 7);
        assert_eq!(out["query"], "ทดสอบ");
    }

    #[cfg(windows)]
    #[test]
    fn ps_file_bridge_reports_script_failure_as_error() {
        const BOOM_PS: &str = "param([string]$ArgFile)\nthrow 'boom'\n";
        let out = ps_file(BOOM_PS, &json!({}), 15.0);
        let err = out.get("error").and_then(|v| v.as_str()).unwrap_or("");
        assert!(!err.is_empty(), "{out}");
    }

    #[test]
    #[ignore = "needs a live desktop session"]
    fn window_live_returns_active_window_shape() {
        let out = Screen.call(&json!({"action": "window"})).expect("window");
        assert!(out.get("error").is_none(), "{out}");
        assert_eq!(out["status"], "ok");
        assert!(out["hwnd"].is_i64(), "{out}");
        assert!(out["title"].is_string(), "{out}");
        assert!(out["window"].is_string(), "{out}");
        assert_eq!(out["rect"].as_array().expect("rect").len(), 4);
    }

    #[test]
    #[ignore = "needs a live desktop session"]
    fn list_windows_live_returns_visible_windows() {
        let out = Screen
            .call(&json!({"action": "list_windows"}))
            .expect("list_windows");
        assert!(out.get("error").is_none(), "{out}");
        assert_eq!(out["status"], "ok");
        let wins = out["windows"].as_array().expect("windows");
        assert_eq!(out["count"].as_u64().unwrap() as usize, wins.len());
        for w in wins {
            assert!(w["hwnd"].is_i64(), "{w}");
            assert!(w["title"].is_string(), "{w}");
            assert!(w["pid"].is_i64(), "{w}");
            assert_eq!(w["rect"].as_array().expect("rect").len(), 4, "{w}");
        }
    }

    #[test]
    #[ignore = "needs a live desktop session"]
    fn ui_live_returns_element_tree() {
        let out = Screen
            .call(&json!({"action": "ui", "limit": 5}))
            .expect("ui");
        assert_eq!(out["status"], "ok");
        assert!(out["window"].is_string(), "{out}");
        let els = out["elements"].as_array().expect("elements");
        assert!(els.len() <= 5, "{out}");
        assert_eq!(out["count"].as_u64().unwrap() as usize, els.len());
    }

    #[test]
    #[ignore = "needs a live clipboard"]
    fn clipboard_live_returns_text_empty_or_refused() {
        let out = Screen
            .call(&json!({"action": "clipboard"}))
            .expect("clipboard");
        assert!(out.get("error").is_none(), "{out}");
        let status = out["status"].as_str().unwrap_or("");
        assert!(
            status == "ok" || status == "empty" || out["refused"] == true,
            "{out}"
        );
    }
