use super::*;


    /// Unique scratch dir per test so parallel tests never share timers.json.
    /// Lives under the crate's target dir because this host's system temp dir
    /// refuses directory creation.
    fn scratch(tag: &str) -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("set-timer-tests")
            .join(format!("{}-{}-{}", tag, std::process::id(), n));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("timers.json")
    }

    #[test]
    fn set_list_cancel_roundtrip() {
        let path = scratch("roundtrip");
        let mut table = Table::default();

        let set = handle(&json!({"minutes": 2, "label": "Tea"}), &path, &mut table).expect("set");
        assert_eq!(set["status"], "set");
        assert_eq!(set["label"], "Tea");
        assert_eq!(set["seconds"], 120);
        let id = set["id"].as_str().expect("id").to_string();
        assert!(id.starts_with("t-"), "{id}");
        assert_eq!(id.len(), 8, "{id}");

        // Pending timer persisted to disk.
        let rows: Vec<Value> =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("timers.json")).expect("rows");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["id"], id.as_str());
        assert_eq!(rows[0]["label"], "Tea");

        let listed = handle(&json!({"action": "list"}), &path, &mut table).expect("list");
        assert_eq!(listed["status"], "ok");
        let timers = listed["timers"].as_array().expect("timers array");
        assert_eq!(timers.len(), 1);
        assert_eq!(timers[0]["id"], id.as_str());
        assert_eq!(timers[0]["label"], "Tea");
        assert_eq!(timers[0]["fired"], false);
        let left = timers[0]["seconds_left"].as_i64().expect("seconds_left");
        assert!((119..=120).contains(&left), "seconds_left {left}");

        // A fresh table seeds itself from disk and sees the same pending timer.
        let mut reloaded = Table::default();
        let listed2 = handle(&json!({"action": "list"}), &path, &mut reloaded).expect("list reloaded");
        let rows2 = listed2["timers"].as_array().expect("timers array");
        assert_eq!(rows2.len(), 1);
        assert_eq!(rows2[0]["id"], id.as_str());
        assert_eq!(rows2[0]["fired"], false);

        let cancelled =
            handle(&json!({"action": "cancel", "timer_id": id}), &path, &mut table).expect("cancel");
        assert_eq!(cancelled["status"], "cancelled");
        assert_eq!(cancelled["id"], id.as_str());
        assert_eq!(cancelled["label"], "Tea");

        let after = handle(&json!({"action": "list"}), &path, &mut table).expect("list after");
        assert!(after["timers"].as_array().expect("timers array").is_empty());
        let saved: Vec<Value> =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("timers.json")).expect("rows");
        assert!(saved.is_empty());

        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn default_action_is_set_and_seconds_alone_works() {
        let path = scratch("default-action");
        let mut table = Table::default();
        let out = handle(&json!({"seconds": 30}), &path, &mut table).expect("set");
        assert_eq!(out["status"], "set");
        assert_eq!(out["seconds"], 30);
        assert_eq!(out["label"], "Reminder");
        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn cancel_with_empty_id_removes_the_only_timer() {
        let path = scratch("cancel-empty");
        let mut table = Table::default();
        let out = handle(&json!({"minutes": 1, "label": "Only"}), &path, &mut table).expect("set");
        let id = out["id"].as_str().expect("id").to_string();

        let cancelled = handle(&json!({"action": "cancel"}), &path, &mut table).expect("cancel");
        assert_eq!(cancelled["status"], "cancelled");
        assert_eq!(cancelled["id"], id.as_str());
        assert_eq!(cancelled["label"], "Only");
        assert!(table.timers.is_empty());

        // Nothing left to cancel.
        let again = handle(&json!({"action": "cancel"}), &path, &mut table).expect("cancel again");
        assert_eq!(again["error"], "No matching timer to cancel.");
        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn cancel_with_empty_id_needs_exactly_one_timer() {
        let path = scratch("cancel-ambiguous");
        let mut table = Table::default();
        handle(&json!({"minutes": 1, "label": "A"}), &path, &mut table).expect("set a");
        handle(&json!({"minutes": 2, "label": "B"}), &path, &mut table).expect("set b");
        let out = handle(&json!({"action": "cancel", "timer_id": ""}), &path, &mut table).expect("cancel");
        assert_eq!(out["error"], "No matching timer to cancel.");
        assert_eq!(table.timers.len(), 2);

        let unknown =
            handle(&json!({"action": "cancel", "timer_id": "t-zzzzzz"}), &path, &mut table).expect("cancel unknown");
        assert_eq!(unknown["error"], "No matching timer to cancel.");
        assert_eq!(table.timers.len(), 2);
        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn set_validates_seconds_and_minutes() {
        let path = scratch("validation");
        let mut table = Table::default();
        let too_short = handle(&json!({"seconds": 0}), &path, &mut table).expect("short");
        assert_eq!(too_short["error"], "Timer must be between 1 second and 24 hours.");
        let too_long = handle(&json!({"minutes": 1441}), &path, &mut table).expect("long");
        assert_eq!(too_long["error"], "Timer must be between 1 second and 24 hours.");
        let junk = handle(&json!({"seconds": "soon"}), &path, &mut table).expect("junk");
        assert_eq!(junk["error"], "Provide seconds or minutes as a number.");
        assert!(table.timers.is_empty());
        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn list_drops_fired_timers_older_than_five_minutes() {
        let path = scratch("prune");
        let mut table = Table::default();
        let now = now_secs();
        table.timers.push(Timer { id: "t-old".into(), label: "Old".into(), ends_at: now - 301.0, fired: true });
        table.timers.push(Timer { id: "t-recent".into(), label: "Recent".into(), ends_at: now - 60.0, fired: true });
        table.timers.push(Timer { id: "t-live".into(), label: "Live".into(), ends_at: now + 45.0, fired: false });
        table.loaded = true;

        let listed = handle(&json!({"action": "list"}), &path, &mut table).expect("list");
        let timers = listed["timers"].as_array().expect("timers array");
        let ids: Vec<&str> = timers.iter().map(|t| t["id"].as_str().unwrap()).collect();
        assert_eq!(ids, vec!["t-recent", "t-live"]);
        assert_eq!(timers[0]["seconds_left"], 0);
        assert_eq!(timers[1]["seconds_left"], 45);
        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn watch_validates_kind_and_process_target() {
        let path = scratch("watch-validate");
        let watch_path = watchers_file(&path);
        let mut table = Table::default();

        let bad_kind = handle(
            &json!({"action": "watch", "watch": "bogus", "target": "x"}),
            &path,
            &mut table,
        )
        .expect("bad kind");
        assert_eq!(bad_kind["error"], "watch kind must be 'process' or 'download'.");

        let no_target = handle(
            &json!({"action": "watch", "watch": "process"}),
            &path,
            &mut table,
        )
        .expect("missing target");
        assert_eq!(
            no_target["error"],
            "Watching a process requires target=<process name or PID>."
        );

        // Default kind is process when neither `watch` nor `kind` is given.
        let defaulted =
            handle(&json!({"action": "watch", "target": "  "}), &path, &mut table).expect("default");
        assert_eq!(
            defaulted["error"],
            "Watching a process requires target=<process name or PID>."
        );

        // `kind` is accepted as an alias for `watch` (desktop_local reads both).
        let alias = handle(
            &json!({"action": "watch", "kind": "nope", "target": "x"}),
            &path,
            &mut table,
        )
        .expect("kind alias");
        assert_eq!(alias["error"], "watch kind must be 'process' or 'download'.");

        // Nothing was registered, so no watcher state file was written.
        assert!(!watch_path.exists(), "{}", watch_path.display());

        // Cancelling an unknown watcher id reports the Python error.
        let missing =
            handle(&json!({"action": "cancel", "timer_id": "w-abc123"}), &path, &mut table)
                .expect("cancel");
        assert_eq!(missing["error"], "No matching watcher to cancel.");

        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn watch_process_not_running_returns_not_running_without_registering() {
        let path = scratch("watch-not-running");
        let watch_path = watchers_file(&path);
        let mut table = Table::default();

        // Injected probe: the process is already gone at registration time.
        let out = watch_target_at(
            "process",
            "fake.exe",
            "",
            3600.0,
            3.0,
            &watch_path,
            || Some(Observation::Process(false)),
            false,
        );
        assert_eq!(out["status"], "not_running");
        assert_eq!(out["kind"], "process");
        assert_eq!(out["target"], "fake.exe");
        assert_eq!(out["note"], "Process 'fake.exe' is not currently running.");
        assert!(!watch_path.exists());

        // Real `handle` path: the live `tasklist` probe does not know this name.
        let real = handle(
            &json!({"action": "watch", "watch": "process", "target": "hark-no-such-process-xyz"}),
            &path,
            &mut table,
        )
        .expect("real watch");
        assert_eq!(real["status"], "not_running", "{real}");
        assert_eq!(
            real["note"],
            "Process 'hark-no-such-process-xyz' is not currently running."
        );
        assert!(!watch_path.exists());

        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn watch_process_registers_watcher_and_step_fires_when_it_exits() {
        let path = scratch("watch-process");
        let watch_path = watchers_file(&path);

        // Registration probe says "running"; spawn=false so no thread starts.
        let out = watch_target_at(
            "process",
            "ffmpeg.exe",
            "ffmpeg done",
            3600.0,
            3.0,
            &watch_path,
            || Some(Observation::Process(true)),
            false,
        );
        assert_eq!(out["status"], "watching");
        let id = out["id"].as_str().expect("id").to_string();
        assert!(id.starts_with("w-"), "{id}");
        assert_eq!(id.len(), 8, "{id}");
        assert_eq!(out["kind"], "process");
        assert_eq!(out["target"], "ffmpeg.exe");
        assert_eq!(out["label"], "ffmpeg done");

        // The watcher record is in the state file, not yet fired.
        let rows = load_watchers(&watch_path);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, id);
        assert_eq!(rows[0].kind, "process");
        assert_eq!(rows[0].label, "ffmpeg done");
        assert!(!rows[0].fired);
        assert_eq!(rows[0].timeout_sec, 3600.0);

        // Drive the pure polling state machine: running, running, probe failure, exited.
        let checks = vec![
            Some(Observation::Process(true)),
            Some(Observation::Process(true)),
            None,
            Some(Observation::Process(false)),
        ];
        let mut checks = checks.into_iter();
        let mut probe = move || checks.next().flatten();
        let mut state = WatchState::new(WatchKind::Process, &DownloadScan::default());
        assert!(!state.step(&mut probe));
        assert!(!state.step(&mut probe));
        assert!(!state.step(&mut probe));
        assert!(state.step(&mut probe));

        // Firing flips the persisted record; `list` reports it as fired.
        mark_watcher_fired(&watch_path, &id);
        let listed = list_watchers_at(&watch_path);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0]["id"], id.as_str());
        assert_eq!(listed[0]["fired"], true);
        assert_eq!(listed[0]["kind"], "process");
        assert_eq!(listed[0]["target"], "ffmpeg.exe");
        assert_eq!(listed[0]["label"], "ffmpeg done");
        assert!(listed[0]["elapsed_sec"].as_i64().unwrap() >= 0);

        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn watch_download_step_fires_when_partial_disappears() {
        let initial = DownloadScan {
            partials: vec!["installer.exe.crdownload".into()],
            files: BTreeMap::new(),
        };
        let mut state = WatchState::new(WatchKind::Download, &initial);
        assert!(state.had_partial);

        // Still downloading: partial present, nothing fires.
        assert!(!state.step(|| {
            Some(Observation::Download(DownloadScan {
                partials: vec!["installer.exe.crdownload".into()],
                files: BTreeMap::new(),
            }))
        }));
        // Partial gone -> download finished.
        assert!(state.step(|| Some(Observation::Download(DownloadScan::default()))));

        // A watcher that never saw a partial does not fire on an empty scan...
        let mut quiet = WatchState::new(WatchKind::Download, &DownloadScan::default());
        assert!(!quiet.step(|| Some(Observation::Download(DownloadScan::default()))));
        // ...but a partial appearing later arms it, and its disappearance fires it.
        assert!(!quiet.step(|| {
            Some(Observation::Download(DownloadScan {
                partials: vec!["big.zip.part".into()],
                files: BTreeMap::new(),
            }))
        }));
        assert!(quiet.had_partial);
        assert!(quiet.step(|| Some(Observation::Download(DownloadScan::default()))));

        // Probe failures never fire.
        let mut failing = WatchState::new(WatchKind::Download, &initial);
        assert!(!failing.step(|| None));
    }

    #[test]
    fn watch_download_step_fires_when_new_file_size_stabilizes() {
        let initial = DownloadScan {
            partials: Vec::new(),
            files: BTreeMap::from([("old.pdf".to_string(), 100)]),
        };
        let scan = |name: &str, size: i64| DownloadScan {
            partials: Vec::new(),
            files: BTreeMap::from([
                ("old.pdf".to_string(), 100),
                (name.to_string(), size),
            ]),
        };

        let mut state = WatchState::new(WatchKind::Download, &initial);
        // First sighting of the new file: no previous size to compare with.
        let first = scan("report.pdf", 500);
        assert!(!state.step(|| Some(Observation::Download(first.clone()))));
        // Same size again -> stable -> fired.
        assert!(state.step(|| Some(Observation::Download(first.clone()))));

        // A zero-byte new file never counts as finished.
        let mut zero = WatchState::new(WatchKind::Download, &initial);
        let empty = scan("empty.pdf", 0);
        assert!(!zero.step(|| Some(Observation::Download(empty.clone()))));
        assert!(!zero.step(|| Some(Observation::Download(empty.clone()))));

        // A file that is still growing does not fire until its size repeats.
        let mut growing = WatchState::new(WatchKind::Download, &initial);
        assert!(!growing.step(|| Some(Observation::Download(scan("big.zip", 100)))));
        assert!(!growing.step(|| Some(Observation::Download(scan("big.zip", 200)))));
        assert!(growing.step(|| Some(Observation::Download(scan("big.zip", 200)))));
    }

    #[test]
    fn watch_labels_default_and_truncate_like_python() {
        let path = scratch("watch-labels");
        let watch_path = watchers_file(&path);
        let no_files = || Some(Observation::Download(DownloadScan::default()));

        let proc_default = watch_target_at(
            "PROCESS",
            " ffmpeg.exe ",
            "",
            3600.0,
            3.0,
            &watch_path,
            || Some(Observation::Process(true)),
            false,
        );
        assert_eq!(proc_default["kind"], "process");
        assert_eq!(proc_default["target"], "ffmpeg.exe");
        assert_eq!(proc_default["label"], "Process ffmpeg.exe finished");

        let dl_default = watch_target_at(
            "download",
            "report.pdf",
            "",
            3600.0,
            3.0,
            &watch_path,
            no_files,
            false,
        );
        assert_eq!(dl_default["label"], "Download finished: report.pdf");

        let dl_any = watch_target_at("download", "", "", 3600.0, 3.0, &watch_path, no_files, false);
        assert_eq!(dl_any["label"], "Download finished");

        let long_label = "L".repeat(200);
        let custom = watch_target_at(
            "download",
            "x",
            &long_label,
            3600.0,
            3.0,
            &watch_path,
            no_files,
            false,
        );
        assert_eq!(custom["label"].as_str().unwrap().chars().count(), 120);

        // timeout clamps to 1..=86400, poll to >= 0.02 like watch_target.
        let _ = watch_target_at("download", "y", "tiny", 0.5, 3.0, &watch_path, no_files, false);
        let _ = watch_target_at("download", "z", "huge", 999_999.0, 3.0, &watch_path, no_files, false);
        let rows = load_watchers(&watch_path);
        assert_eq!(rows.len(), 6);
        assert_eq!(rows[4].timeout_sec, 1.0);
        assert_eq!(rows[5].timeout_sec, 86400.0);

        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn list_and_cancel_watchers_from_state_file() {
        let path = scratch("watch-list-cancel");
        let watch_path = watchers_file(&path);
        let mut table = Table::default();
        let now = now_secs();

        append_watcher(
            &watch_path,
            &Watcher {
                id: "w-oldfired".into(),
                kind: "process".into(),
                target: "a.exe".into(),
                label: "Old fired".into(),
                started_at: now - 400.0,
                timeout_sec: 3600.0,
                fired: true,
            },
        );
        append_watcher(
            &watch_path,
            &Watcher {
                id: "w-recentfired".into(),
                kind: "download".into(),
                target: "x".into(),
                label: "Recent fired".into(),
                started_at: now - 60.0,
                timeout_sec: 3600.0,
                fired: true,
            },
        );
        append_watcher(
            &watch_path,
            &Watcher {
                id: "w-live".into(),
                kind: "process".into(),
                target: "b.exe".into(),
                label: "Live".into(),
                started_at: now - 10.0,
                timeout_sec: 3600.0,
                fired: false,
            },
        );

        // `list` reports watchers alongside timers and prunes the long-fired one.
        let listed = handle(&json!({"action": "list"}), &path, &mut table).expect("list");
        assert_eq!(listed["status"], "ok");
        assert_eq!(listed["timers"], json!([]));
        let watchers = listed["watchers"].as_array().expect("watchers");
        let ids: Vec<&str> = watchers.iter().map(|w| w["id"].as_str().unwrap()).collect();
        assert_eq!(ids, vec!["w-recentfired", "w-live"]);
        assert_eq!(watchers[0]["fired"], true);
        assert_eq!(watchers[1]["fired"], false);
        let elapsed = watchers[1]["elapsed_sec"].as_i64().expect("elapsed");
        assert!((9..=12).contains(&elapsed), "elapsed {elapsed}");
        assert_eq!(load_watchers(&watch_path).len(), 2);

        // cancel by w- id removes the row and reports the Python shape.
        let cancelled =
            handle(&json!({"action": "cancel", "timer_id": "w-live"}), &path, &mut table)
                .expect("cancel");
        assert_eq!(cancelled["status"], "cancelled");
        assert_eq!(cancelled["id"], "w-live");
        assert_eq!(cancelled["label"], "Live");
        assert_eq!(load_watchers(&watch_path).len(), 1);

        let again = handle(&json!({"action": "cancel", "timer_id": "w-live"}), &path, &mut table)
            .expect("cancel again");
        assert_eq!(again["error"], "No matching watcher to cancel.");

        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn process_running_in_matches_name_substring_or_pid() {
        let sample = "\"chrome.exe\",\"1234\",\"Console\",\"1\",\"204,800 K\"\r\n\
                      \"notepad.exe\",\"55\",\"Console\",\"1\",\"10,000 K\"\r\n\
                      \"System\",\"4\",\"Services\",\"0\",\"144 K\"\r\n";
        assert!(process_running_in(sample, "chrome"));
        assert!(process_running_in(sample, "CHROME.EXE"));
        assert!(process_running_in(sample, "notep"));
        assert!(process_running_in(sample, "1234"));
        assert!(process_running_in(sample, "4"));
        assert!(!process_running_in(sample, "9999"));
        assert!(!process_running_in(sample, "firefox"));
        assert!(!process_running_in(sample, ""));
        assert!(!process_running_in("", "chrome"));
    }

    #[test]
    fn scan_download_state_lists_partials_and_matching_files() {
        let path = scratch("watch-scan");
        let dir = path.parent().expect("parent").to_path_buf();
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(dir.join("big.zip.crdownload"), vec![b'x'; 10]).expect("partial");
        std::fs::write(dir.join("report.pdf"), vec![b'y'; 20]).expect("report");
        std::fs::write(dir.join("other.txt"), vec![b'z'; 5]).expect("other");
        std::fs::write(dir.join(".hidden.part"), vec![b'h'; 1]).expect("hidden");
        std::fs::write(dir.join("desktop.ini"), vec![b'd'; 1]).expect("ini");
        std::fs::create_dir(dir.join("folder.part")).expect("folder");

        let all = scan_download_state("", &dir);
        assert_eq!(all.partials, vec!["big.zip.crdownload".to_string()]);
        assert_eq!(all.files.len(), 2);
        assert_eq!(all.files.get("report.pdf"), Some(&20));
        assert_eq!(all.files.get("other.txt"), Some(&5));

        let filtered = scan_download_state("REPORT", &dir);
        assert!(filtered.partials.is_empty());
        assert_eq!(filtered.files.len(), 1);
        assert_eq!(filtered.files.get("report.pdf"), Some(&20));

        let missing = scan_download_state("", &dir.join("nope"));
        assert_eq!(missing, DownloadScan::default());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn spawned_watcher_thread_marks_the_state_file_fired() {
        let path = scratch("watch-thread");
        let watch_path = watchers_file(&path);

        // Registration probe sees it running; the thread's next tick sees it gone.
        let calls = Arc::new(AtomicU64::new(0));
        let probe_calls = Arc::clone(&calls);
        let out = watch_target_at(
            "process",
            "short.exe",
            "short done",
            30.0,
            0.02,
            &watch_path,
            move || {
                let n = probe_calls.fetch_add(1, Ordering::SeqCst);
                Some(Observation::Process(n == 0))
            },
            true,
        );
        assert_eq!(out["status"], "watching", "{out}");
        let id = out["id"].as_str().expect("id").to_string();

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut fired = false;
        while Instant::now() < deadline {
            if let Some(row) = load_watchers(&watch_path).into_iter().find(|w| w.id == id) {
                if row.fired {
                    fired = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(fired, "watcher {id} never fired");
        assert!(calls.load(Ordering::SeqCst) >= 2);

        // The fired watcher is listed and can still be cancelled away.
        let listed = list_watchers_at(&watch_path);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0]["fired"], true);
        let cancelled = cancel_watcher_at(&watch_path, &id).expect("cancel");
        assert_eq!(cancelled["status"], "cancelled");
        assert!(load_watchers(&watch_path).is_empty());

        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn cancel_watcher_signals_the_stop_flag() {
        let path = scratch("watch-stop");
        let watch_path = watchers_file(&path);
        let out = watch_target_at(
            "process",
            "long.exe",
            "",
            30.0,
            0.05,
            &watch_path,
            || Some(Observation::Process(true)),
            true,
        );
        assert_eq!(out["status"], "watching", "{out}");
        let id = out["id"].as_str().expect("id").to_string();
        assert!(watch_stops()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(&id));

        let cancelled = cancel_watcher_at(&watch_path, &id).expect("cancel");
        assert_eq!(cancelled["id"], id.as_str());
        assert!(!watch_stops()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(&id));
        assert!(load_watchers(&watch_path).is_empty());

        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }
