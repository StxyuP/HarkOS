use super::*;

    use std::sync::atomic::{AtomicU64, Ordering};

    /// Unique scratch dir per test under `target/tmp` (this host's system temp
    /// dir is not writable from the test binary).
    fn scratch(tag: &str) -> PathBuf {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("tmp")
            .join(format!("read-aloud-{}-{}-{}", tag, std::process::id(), n));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    fn write_story(dir: &Path, name: &str, text: &str) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, text).expect("write story");
        path
    }

    #[test]
    fn start_status_next_previous_stop_list_roundtrip() {
        let dir = scratch("roundtrip");
        let state_path = dir.join("read_aloud_state.json");
        let story = write_story(
            &dir,
            "story.txt",
            &(1..=120)
                .map(|i| format!("Sentence number {i}. "))
                .collect::<String>(),
        );
        let source = story.to_string_lossy().to_string();

        let started = handle_at(
            &state_path,
            &json!({"source": source, "action": "start", "chars": 300}),
        )
        .unwrap();
        assert_eq!(started["status"], "reading");
        assert_eq!(started["title"], "story.txt");
        assert_eq!(started["mode"], "verbatim");
        assert_eq!(started["chunk"], 1);
        let total = started["total_chunks"].as_u64().unwrap();
        assert!(total >= 3, "expected multiple chunks, got {total}");
        assert_eq!(started["has_more"], true);
        assert!(!started["text"].as_str().unwrap().is_empty());
        assert!(state_path.is_file());

        let status = handle_at(&state_path, &json!({"action": "status"})).unwrap();
        assert_eq!(status["status"], "bookmarked");
        assert_eq!(status["title"], "story.txt");
        assert_eq!(status["source"], source);
        assert_eq!(status["chunk"], 1);
        assert_eq!(status["total_chunks"], total);
        assert_eq!(status["has_more"], true);

        let next = handle_at(&state_path, &json!({"action": "next"})).unwrap();
        assert_eq!(next["status"], "reading");
        assert_eq!(next["chunk"], 2);
        assert_eq!(next["total_chunks"], total);
        assert_ne!(next["text"], started["text"]);

        let prev = handle_at(&state_path, &json!({"action": "previous"})).unwrap();
        assert_eq!(prev["status"], "reading");
        assert_eq!(prev["chunk"], 1);
        assert_eq!(prev["text"], started["text"]);

        let stopped = handle_at(&state_path, &json!({"action": "stop"})).unwrap();
        assert_eq!(stopped["status"], "stopped");
        let idle = handle_at(&state_path, &json!({"action": "stop"})).unwrap();
        assert_eq!(idle["status"], "idle");

        let listed = handle_at(&state_path, &json!({"action": "list"})).unwrap();
        assert_eq!(listed["status"], "library");
        assert_eq!(listed["last"], source);
        let bookmarks = listed["bookmarks"].as_array().unwrap();
        assert_eq!(bookmarks.len(), 1);
        assert_eq!(bookmarks[0]["source"], source);
        assert_eq!(bookmarks[0]["title"], "story.txt");
        assert_eq!(bookmarks[0]["chunk"], 1);
        assert_eq!(bookmarks[0]["total"], total);
        assert_eq!(listed["files"], json!([]));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn next_at_the_end_is_finished_and_previous_stops_at_first_chunk() {
        let dir = scratch("finished");
        let state_path = dir.join("read_aloud_state.json");
        let story = write_story(&dir, "short.txt", "Hello there, this is a short story.");
        let source = story.to_string_lossy().to_string();

        let started = handle_at(&state_path, &json!({"source": source, "chars": 300})).unwrap();
        assert_eq!(started["status"], "reading");
        assert_eq!(started["chunk"], 1);
        assert_eq!(started["total_chunks"], 1);
        assert_eq!(started["has_more"], false);

        // previous on chunk 1 stays on chunk 1.
        let prev = handle_at(&state_path, &json!({"action": "previous"})).unwrap();
        assert_eq!(prev["chunk"], 1);

        let finished = handle_at(&state_path, &json!({"action": "next"})).unwrap();
        assert_eq!(finished["status"], "finished");
        assert_eq!(finished["title"], "short.txt");
        assert_eq!(finished["chunk"], 1);
        assert_eq!(finished["total_chunks"], 1);
        assert_eq!(finished["has_more"], false);
        assert_eq!(finished["note"], "Reached the end of this source.");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_actions_and_source_start_resets_to_first_chunk() {
        let dir = scratch("defaults");
        let state_path = dir.join("read_aloud_state.json");
        let story = write_story(&dir, "book.txt", &"sentence. ".repeat(120));
        let source = story.to_string_lossy().to_string();

        // No action + source => start.
        let started = handle_at(&state_path, &json!({"source": source, "chars": 300})).unwrap();
        assert_eq!(started["status"], "reading");
        assert_eq!(started["chunk"], 1);
        assert!(started["total_chunks"].as_u64().unwrap() >= 2);

        // No action + no source => next.
        let next = handle_at(&state_path, &json!({})).unwrap();
        assert_eq!(next["status"], "reading");
        assert_eq!(next["chunk"], 2);

        // Explicit start without source rewinds to the first chunk.
        let restart = handle_at(&state_path, &json!({"action": "start"})).unwrap();
        assert_eq!(restart["status"], "reading");
        assert_eq!(restart["chunk"], 1);
        assert_eq!(restart["text"], started["text"]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn state_file_persists_current_book_position_and_speaking_flag() {
        let dir = scratch("persist");
        let state_path = dir.join("read_aloud_state.json");
        let story = write_story(&dir, "persist.txt", &"alpha beta gamma. ".repeat(80));
        let source = story.to_string_lossy().to_string();

        let _ = handle_at(
            &state_path,
            &json!({"source": source, "action": "start", "chars": 300}),
        )
        .unwrap();
        let _ = handle_at(&state_path, &json!({"action": "next"})).unwrap();

        let on_disk: Value =
            serde_json::from_str(&fs::read_to_string(&state_path).unwrap()).unwrap();
        assert_eq!(on_disk["current"]["source"], source);
        assert_eq!(on_disk["current"]["index"], 1);
        assert_eq!(on_disk["current"]["chars"], 300);
        assert_eq!(on_disk["books"][&source]["index"], 1);
        assert_eq!(on_disk["last"], source);
        assert_eq!(on_disk["speaking"], true);

        let _ = handle_at(&state_path, &json!({"action": "stop"})).unwrap();
        let after_stop: Value =
            serde_json::from_str(&fs::read_to_string(&state_path).unwrap()).unwrap();
        assert_eq!(after_stop["speaking"], false);
        assert_eq!(after_stop["current"]["index"], 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bookmark_title_match_resumes_at_the_saved_chunk() {
        let dir = scratch("resume");
        let state_path = dir.join("read_aloud_state.json");
        let story = write_story(&dir, "resume-novel.txt", &"word ".repeat(240));
        let source = story.to_string_lossy().to_string();

        let _ = handle_at(
            &state_path,
            &json!({"source": source, "action": "start", "chars": 300}),
        )
        .unwrap();
        let next = handle_at(&state_path, &json!({"action": "next"})).unwrap();
        assert_eq!(next["chunk"], 2);

        // A relative name that does not resolve as a file falls back to the
        // saved bookmark whose title matches, resuming at chunk 2.
        let resumed = handle_at(
            &state_path,
            &json!({"source": "resume-novel.txt", "action": "start", "chars": 300}),
        )
        .unwrap();
        assert_eq!(resumed["status"], "reading");
        assert_eq!(resumed["title"], "resume-novel.txt");
        assert_eq!(resumed["chunk"], 2);

        let status = handle_at(&state_path, &json!({"action": "status"})).unwrap();
        assert_eq!(status["source"], source);
        assert_eq!(status["chunk"], 2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_arguments_and_empty_state_errors_mirror_python() {
        let dir = scratch("invalid");
        let state_path = dir.join("read_aloud_state.json");

        let bad_mode =
            handle_at(&state_path, &json!({"action": "start", "source": "x", "mode": "loud"}))
                .unwrap();
        assert_eq!(bad_mode["code"], "invalid_arg");
        assert_eq!(bad_mode["error"], "mode must be verbatim or summary.");

        let bad_speak =
            handle_at(&state_path, &json!({"action": "start", "source": "x", "speak": "loud"}))
                .unwrap();
        assert_eq!(bad_speak["code"], "invalid_arg");
        assert_eq!(bad_speak["error"], "speak must be voice or local.");

        let bad_chars =
            handle_at(&state_path, &json!({"action": "start", "source": "x", "chars": "many"}))
                .unwrap();
        assert_eq!(bad_chars["code"], "invalid_arg");
        assert_eq!(
            bad_chars["error"],
            "chars must be a whole number of characters per passage, for example 3500."
        );

        let no_book = handle_at(&state_path, &json!({"action": "status"})).unwrap();
        assert_eq!(
            no_book["error"],
            "Nothing is open to read yet. Pass a file path, web URL, 'clipboard', or action='list'."
        );

        let story = write_story(&dir, "known.txt", &"word ".repeat(240));
        let source = story.to_string_lossy().to_string();
        let _ = handle_at(
            &state_path,
            &json!({"source": source, "action": "start", "chars": 300}),
        )
        .unwrap();
        let bogus = handle_at(&state_path, &json!({"action": "bogus"})).unwrap();
        assert_eq!(
            bogus["error"],
            "action must be start, resume, next, previous, status, or list."
        );

        let missing = handle_at(
            &state_path,
            &json!({"action": "start", "source": dir.join("nope.txt").to_string_lossy()}),
        )
        .unwrap();
        assert!(missing["error"].as_str().unwrap().starts_with("No file at "));
        assert!(missing["note"]
            .as_str()
            .unwrap()
            .contains("No saved reading matches that name either."));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn html_source_strips_markup_and_uses_document_title() {
        let dir = scratch("html");
        let state_path = dir.join("read_aloud_state.json");
        let html = "<html><head><title>My Page</title>\
                    <style>STYLE_SHOULD_SKIP{color:red}</style></head>\
                    <body><p>Hello <b>world</b></p>\
                    <script>SCRIPT_SHOULD_SKIP()</script></body></html>";
        let page = write_story(&dir, "page.html", html);
        let source = page.to_string_lossy().to_string();

        let started =
            handle_at(&state_path, &json!({"source": source, "action": "start"})).unwrap();
        assert_eq!(started["status"], "reading");
        assert_eq!(started["title"], "My Page");
        let text = started["text"].as_str().unwrap();
        assert!(text.contains("Hello world"), "text was {text:?}");
        assert!(!text.contains("STYLE_SHOULD_SKIP"));
        assert!(!text.contains("SCRIPT_SHOULD_SKIP"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn split_chunks_prefers_sentence_and_respects_char_count() {
        let text = "First sentence. Second sentence. Third sentence.";
        let chunks = split_chunks(text, 30);
        assert!(chunks.len() >= 2);
        assert!(chunks.iter().all(|c| c.chars().count() <= 30));
        assert_eq!(chunks.concat().replace(' ', ""), text.replace(' ', ""));

        // Thai text is split by chars, never by byte index.
        let thai = "สวัสดีครับ ".repeat(40);
        let chunks = split_chunks(&thai, 100);
        assert!(chunks.len() > 1);
        assert!(chunks.iter().all(|c| c.chars().count() <= 100));

        assert!(split_chunks("   ", 300).is_empty());
    }

    #[test]
    fn inline_thai_text_starts_without_file_error_and_skips_bookmark() {
        let dir = scratch("inline");
        let state_path = dir.join("read_aloud_state.json");
        let out = handle_at(
            &state_path,
            &json!({"action": "start", "source": "สวัสดีครับ วันนี้ระบบพร้อมใช้งานแล้ว"}),
        )
        .unwrap();
        assert_eq!(out["status"], "reading");
        assert_eq!(out["title"], "Inline Text");
        assert!(out["text"].as_str().unwrap_or("").contains("พร้อมใช้งาน"));
        assert!(is_browser_page_source("page"));
        assert!(is_browser_page_source("หน้าเว็บ"));
        assert!(!looks_like_inline_text("C:\\foo\\missing.txt"));
        assert!(!looks_like_inline_text("notes.txt"));
        let _ = fs::remove_dir_all(&dir);
    }
