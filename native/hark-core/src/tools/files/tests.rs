use super::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};


    /// Scratch base for tests: `target/tmp` inside the crate. `std::env::temp_dir()` is not
    /// writable from the cargo test binary on this host (TMP=/tmp resolves to an unwritable C:\tmp).
    fn temp_base() -> PathBuf {
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target").join("tmp");
        fs::create_dir_all(&base).expect("create target/tmp");
        base
    }

    fn make_temp(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = temp_base().join(format!("hark_files_test_{}_{}_{}", tag, std::process::id(), nanos));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn write(root: &Path, rel: &str, body: &str) {
        let p = root.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).expect("mkdir parent");
        }
        fs::write(&p, body).expect("write fixture");
    }

    /// Build the fixture tree shared by the read/list/find/grep tests.
    fn fixture(tag: &str) -> PathBuf {
        let root = make_temp(tag);
        write(&root, "alpha.txt", "hello world\nsecond line\nthird needle line\n");
        write(&root, "beta.md", "Needle in markdown\nother\n");
        write(&root, "sub/gamma.txt", "gamma content\n");
        write(&root, "sub/deep/delta.txt", "deep needle\n");
        write(&root, ".hidden.txt", "hidden\n");
        write(&root, ".git/config", "[core]\n");
        write(&root, "alpha.txt.bak-123", "backup\n");
        write(&root, "blob.dat", "abc\0def");
        root
    }

    #[test]
    fn read_returns_numbered_lines_and_windows() {
        let root = fixture("read");
        let p = root.join("alpha.txt").to_string_lossy().to_string();

        let out = fs_read(&p, 1, 400);
        assert_eq!(out["lines"], 3, "{out}");
        assert_eq!(out["from"], 1);
        assert_eq!(out["to"], 3);
        let text = out["text"].as_str().unwrap();
        assert_eq!(text, "    1  hello world\n    2  second line\n    3  third needle line");

        let win = fs_read(&p, 2, 1);
        assert_eq!(win["from"], 2);
        assert_eq!(win["to"], 2);
        assert_eq!(win["text"], "    2  second line");

        let binary = fs_read(&root.join("blob.dat").to_string_lossy(), 1, 400);
        assert!(binary["error"].as_str().unwrap().contains("Binary file"), "{binary}");

        let missing = fs_read(&root.join("nope.txt").to_string_lossy(), 1, 400);
        assert!(missing["error"].as_str().unwrap().contains("File not found"), "{missing}");

        let dir = fs_read(&root.to_string_lossy(), 1, 400);
        assert!(dir["error"].as_str().unwrap().contains("Path is a directory"), "{dir}");

        // Hard secret blocklist applies to read.
        write(&root, "api_secret.txt", "top secret\n");
        let blocked = fs_read(&root.join("api_secret.txt").to_string_lossy(), 1, 400);
        assert!(
            blocked["error"].as_str().unwrap().contains("Access denied by secret blocklist"),
            "{blocked}"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn list_walks_sorted_and_skips_hidden_and_skip_dirs() {
        let root = fixture("list");
        let out = fs_list(&root.to_string_lossy(), 2, false, 0);
        assert_eq!(out["truncated"], false);
        let entries = out["entries"].as_array().unwrap();
        let paths: Vec<&str> = entries.iter().map(|e| e["path"].as_str().unwrap()).collect();
        assert_eq!(
            paths,
            vec![
                "sub/",
                "sub/deep/",
                "sub/gamma.txt",
                "alpha.txt",
                "alpha.txt.bak-123",
                "beta.md",
                "blob.dat"
            ],
            "{out}"
        );
        // Dirs first, with depth and trailing slash; files carry size + depth.
        assert_eq!(entries[0]["type"], "dir");
        assert_eq!(entries[0]["depth"], 1);
        assert_eq!(entries[1]["depth"], 2);
        assert_eq!(entries[2]["type"], "file");
        assert_eq!(entries[2]["depth"], 2);
        assert_eq!(entries[3]["path"], "alpha.txt");
        assert_eq!(entries[3]["size"], 42);
        assert_eq!(entries[3]["depth"], 1);
        assert_eq!(entries[5]["depth"], 1);
        assert_eq!(out["count"], 7);

        // offset pages through the same ordered list.
        let page = fs_list(&root.to_string_lossy(), 1, false, 2);
        assert_eq!(page["offset"], 2);
        let paged: Vec<&str> = page["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["path"].as_str().unwrap())
            .collect();
        assert_eq!(paged, vec!["alpha.txt.bak-123", "beta.md", "blob.dat"], "{page}");

        // include_hidden surfaces dotfiles but still skips .git.
        let hidden = fs_list(&root.to_string_lossy(), 2, true, 0);
        let hpaths: Vec<&str> = hidden["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["path"].as_str().unwrap())
            .collect();
        assert!(hpaths.contains(&".hidden.txt"), "{hidden}");
        assert!(!hpaths.iter().any(|p| p.starts_with(".git")), "{hidden}");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn find_ranks_names_and_reports_no_match_content_hits() {
        let root = fixture("find");
        let r = root.to_string_lossy().to_string();

        // Exact name wins; stem match next.
        let out = fs_find("alpha", &r, 40, true);
        let matches = out["matches"].as_array().unwrap();
        assert_eq!(matches.len(), 1, "{out}");
        assert_eq!(matches[0]["rel"], "alpha.txt");
        assert_eq!(matches[0]["name"], "alpha.txt");

        // Substring ranking: depth then name length then rel (dotfiles are candidates).
        let sub = fs_find("txt", &r, 40, true);
        let rels: Vec<&str> = sub["matches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["rel"].as_str().unwrap())
            .collect();
        assert_eq!(
            rels,
            vec!["alpha.txt", ".hidden.txt", "sub/gamma.txt", "sub/deep/delta.txt"],
            "{sub}"
        );
        assert_eq!(sub["total"], 4);

        // Backups are skipped and hidden dirs are not walked.
        let bak = fs_find("bak", &r, 40, false);
        assert_eq!(bak["count"], 0, "{bak}");
        assert!(bak["suggestions"].is_array(), "{bak}");

        // No filename match: content_hits finds the text inside files.
        let miss = fs_find("needle", &r, 40, true);
        // "needle" is not in any filename, but is inside alpha.txt / beta.md / sub/deep/delta.txt.
        assert_eq!(miss["count"], 0, "{miss}");
        let hits = miss["content_hits"].as_array().unwrap();
        let hit_rels: Vec<&str> = hits.iter().map(|h| h["rel"].as_str().unwrap()).collect();
        assert!(hit_rels.contains(&"alpha.txt"), "{miss}");
        assert!(hit_rels.contains(&"beta.md"), "{miss}");
        assert!(hit_rels.contains(&"sub/deep/delta.txt"), "{miss}");
        assert_eq!(hits[0]["line"], 3, "{miss}");

        // Glob mode matches filenames directly.
        let glob = fs_find("*.md", &r, 40, false);
        assert_eq!(glob["count"], 1, "{glob}");
        assert_eq!(glob["matches"][0]["rel"], "beta.md");

        // limit clamps and marks truncation.
        let lim = fs_find("txt", &r, 1, false);
        assert_eq!(lim["count"], 1);
        assert_eq!(lim["truncated"], true);
        assert_eq!(lim["total"], 4);

        let empty = fs_find("  ", &r, 40, true);
        assert!(empty["error"].as_str().unwrap().contains("search pattern"), "{empty}");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn grep_searches_text_inside_files() {
        let root = fixture("grep");
        let r = root.to_string_lossy().to_string();

        // ignore_case defaults to true, so "Needle" in beta.md matches.
        let out = fs_grep("needle", &r, "*", true, 30);
        assert_eq!(out["truncated"], false);
        let hits = out["hits"].as_array().unwrap();
        assert_eq!(hits.len(), 3, "{out}");
        let rels: Vec<&str> = hits.iter().map(|h| h["rel"].as_str().unwrap()).collect();
        assert!(rels.contains(&"alpha.txt"), "{out}");
        assert!(rels.contains(&"beta.md"), "{out}");
        assert!(rels.contains(&"sub/deep/delta.txt"), "{out}");
        let alpha = hits.iter().find(|h| h["rel"] == "alpha.txt").unwrap();
        assert_eq!(alpha["line"], 3);
        assert_eq!(alpha["text"], "third needle line");
        assert!(alpha["path"].as_str().unwrap().ends_with("alpha.txt"));

        // glob narrows the file set; backups/binary/hidden are never searched.
        let md = fs_grep("needle", &r, "*.md", true, 30);
        assert_eq!(md["count"], 1, "{md}");
        assert_eq!(md["hits"][0]["rel"], "beta.md");

        // Regex works; case-sensitive when ignore_case=false.
        let rx = fs_grep("n[eE]edle\\s+line", &r, "*", false, 30);
        assert!(rx["count"].as_u64().unwrap() >= 1, "{rx}");
        let sensitive = fs_grep("Needle", &r, "*", false, 30);
        assert_eq!(sensitive["count"], 1, "{sensitive}");

        // limit truncates.
        let lim = fs_grep("needle", &r, "*", true, 1);
        assert_eq!(lim["count"], 1);
        assert_eq!(lim["truncated"], true);

        // Invalid regex falls back to a literal search and says so.
        let bad = fs_grep("[", &r, "*", true, 30);
        assert_eq!(bad["count"], 0, "{bad}");
        assert!(
            bad["note"].as_str().unwrap().contains("searched literally"),
            "{bad}"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn call_routes_actions_and_edit_alias() {
        let root = fixture("call");
        let r = root.to_string_lossy().to_string();

        let read = super::super::dispatch("files", &json!({"action": "read", "path": root.join("alpha.txt").to_string_lossy()}))
            .expect("read ok");
        assert_eq!(read["from"], 1, "{read}");
        assert_eq!(read["lines"], 3);

        let list = super::super::dispatch("files", &json!({"action": "list", "path": r, "depth": 1})).expect("list ok");
        assert!(list["entries"].as_array().unwrap().len() >= 4, "{list}");

        let find = super::super::dispatch("files", &json!({"action": "find", "path": r, "pattern": "gamma"})).expect("find ok");
        assert_eq!(find["matches"][0]["rel"], "sub/gamma.txt");

        let grep = super::super::dispatch("files", &json!({"action": "grep", "path": r, "word": "gamma"})).expect("grep ok");
        assert_eq!(grep["hits"][0]["rel"], "sub/gamma.txt");

        let missing = super::super::dispatch("files", &json!({"action": "read"})).expect("missing path is an error payload");
        assert_eq!(missing["code"], "missing_arg");

        // write -> undo -> mkdir -> move all run through dispatch now.
        let target = root.join("call_edit.txt").to_string_lossy().to_string();
        let created = super::super::dispatch("files", &json!({"action": "write", "path": target, "mode": "create", "new": "one\n"}))
            .expect("write ok");
        assert_eq!(created["status"], "applied", "{created}");
        // content/text fallback aliases for new on create/append
        let via_content = root.join("call_content_alias.txt").to_string_lossy().to_string();
        let created_alias = super::super::dispatch("files", &json!({"action": "write", "path": via_content, "mode": "create", "content": "alias body\n"}))
            .expect("content alias ok");
        assert_eq!(created_alias["status"], "applied", "{created_alias}");
        assert_eq!(fs::read_to_string(&via_content).unwrap(), "alias body\n");
        let appended_alias = super::super::dispatch("files", &json!({"action": "write", "path": via_content, "mode": "append", "text": "more\n"}))
            .expect("text alias ok");
        assert_eq!(appended_alias["status"], "applied", "{appended_alias}");
        assert_eq!(fs::read_to_string(&via_content).unwrap(), "alias body\nmore\n");
        let edited = super::super::dispatch("files", &json!({"action": "edit", "path": target, "old": "one", "new": "two"}))
            .expect("edit alias ok");
        assert_eq!(edited["status"], "applied", "{edited}");
        assert_eq!(fs::read_to_string(&target).unwrap(), "two\n");
        let undone = super::super::dispatch("files", &json!({"action": "undo", "path": target})).expect("undo ok");
        assert_eq!(undone["status"], "restored", "{undone}");
        assert_eq!(fs::read_to_string(&target).unwrap(), "one\n");
        let made = super::super::dispatch("files", &json!({"action": "mkdir", "path": root.join("call_dir").to_string_lossy()}))
            .expect("mkdir ok");
        assert_eq!(made["status"], "created", "{made}");
        let moved = super::super::dispatch("files", &json!({
            "action": "move",
            "path": root.join("call_dir").to_string_lossy(),
            "dst": root.join("call_dir2").to_string_lossy()
        }))
        .expect("move ok");
        assert_eq!(moved["status"], "moved", "{moved}");

        let bogus = super::super::dispatch("files", &json!({"action": "dance"})).expect("unknown action is an error payload");
        assert!(bogus["error"].as_str().unwrap().contains("files action must be"), "{bogus}");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn write_create_edit_append_roundtrip_with_read() {
        let root = make_temp("write");
        let p = root.join("note.txt").to_string_lossy().to_string();

        // create: no backup, digest of the new text.
        let created = fs_write(&p, "create", "", "hello world\nsecond line\n", None, None);
        assert_eq!(created["status"], "applied", "{created}");
        assert_eq!(created["mode"], "create");
        assert!(created["backup"].is_null(), "{created}");
        assert_eq!(created["digest"], sha256_hex("hello world\nsecond line\n"));
        let back = fs_read(&p, 1, 400);
        assert_eq!(back["lines"], 2, "{back}");
        assert!(back["text"].as_str().unwrap().contains("hello world"));

        // edit: old -> new, backup keeps the previous text.
        let edited = fs_write(&p, "edit", "second line", "SECOND line", None, None);
        assert_eq!(edited["status"], "applied", "{edited}");
        let backup = edited["backup"].as_str().expect("backup name");
        assert!(backup.starts_with("note.txt.bak-"), "{backup}");
        let backup_text = fs::read_to_string(root.join(backup)).unwrap();
        assert_eq!(backup_text, "hello world\nsecond line\n");
        assert_eq!(fs::read_to_string(&p).unwrap(), "hello world\nSECOND line\n");
        let diff = edited["diff"].as_str().unwrap();
        assert!(diff.starts_with("--- a/note.txt\n+++ b/note.txt\n@@ -"), "{diff}");
        assert!(diff.contains("-second line\n+SECOND line\n"), "{diff}");

        // append adds a newline separator when the file does not end with one.
        let appended = fs_write(&p, "append", "", "third", None, None);
        assert_eq!(appended["status"], "applied", "{appended}");
        assert_eq!(fs::read_to_string(&p).unwrap(), "hello world\nSECOND line\nthird");

        // create over an existing file is refused; edit of a missing file too.
        let again = fs_write(&p, "create", "", "x", None, None);
        assert!(
            again["error"].as_str().unwrap().starts_with("File already exists: "),
            "{again}"
        );
        let missing = fs_write(&root.join("nope.txt").to_string_lossy(), "edit", "a", "b", None, None);
        assert!(
            missing["error"].as_str().unwrap().starts_with("Cannot edit missing file: "),
            "{missing}"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn write_edits_list_hunk_errors_and_digest_guard() {
        let root = make_temp("hunks");
        let p = root.join("multi.txt").to_string_lossy().to_string();
        fs_write(&p, "create", "", "a one\nb two\nc two\nd three\n", None, None);

        // Multi-hunk edits, second hunk replaces every occurrence.
        let edits = json!([
            {"old": "a one", "new": "A ONE"},
            {"old": "two", "new": "TWO", "replace_all": true}
        ]);
        let ok = fs_write(&p, "edit", "", "", Some(edits.as_array().unwrap()), None);
        assert_eq!(ok["status"], "applied", "{ok}");
        assert_eq!(fs::read_to_string(&p).unwrap(), "A ONE\nb TWO\nc TWO\nd three\n");

        // Hunk errors mirror the Python texts.
        let miss = fs_write(&p, "edit", "zzz", "y", None, None);
        assert_eq!(miss["error"], "Edit hunk #1 target not found.", "{miss}");
        let dup = fs_write(&p, "edit", "TWO", "x", None, None);
        assert_eq!(
            dup["error"],
            "Edit hunk #1 matched 2 times; provide more context or replace_all=True.",
            "{dup}"
        );
        let empty = fs_write(&p, "edit", "", "x", None, None);
        assert_eq!(empty["error"], "Edit hunk #1 requires non-empty 'old' text.", "{empty}");
        let bad_mode = fs_write(&p, "replace", "a", "b", None, None);
        assert_eq!(bad_mode["error"], "Unsupported mode 'replace'. Use edit, create, overwrite, or append.", "{bad_mode}");
        let ow = fs_write(&p, "overwrite", "", "TEMP_OVERWRITE\n", None, None);
        assert_eq!(ow["status"], "applied", "{ow}");
        assert_eq!(fs::read_to_string(&p).unwrap(), "TEMP_OVERWRITE\n");
        let undone = fs_undo(&p);
        assert_eq!(undone["status"], "restored", "{undone}");
        assert_eq!(fs::read_to_string(&p).unwrap(), "A ONE\nb TWO\nc TWO\nd three\n");

        // TOCTOU guard: a stale expected_digest refuses the write and leaves the file alone.
        let stale = fs_write(&p, "edit", "d three", "d FOUR", None, Some("deadbeef"));
        assert_eq!(
            stale["error"],
            "File changed since preview (TOCTOU digest mismatch). Re-read and retry.",
            "{stale}"
        );
        assert_eq!(fs::read_to_string(&p).unwrap(), "A ONE\nb TWO\nc TWO\nd three\n");
        let good_digest = sha256_hex("A ONE\nb TWO\nc TWO\nd three\n");
        let fresh = fs_write(&p, "edit", "d three", "d FOUR", None, Some(&good_digest));
        assert_eq!(fresh["status"], "applied", "{fresh}");
        assert_eq!(fs::read_to_string(&p).unwrap(), "A ONE\nb TWO\nc TWO\nd FOUR\n");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn undo_restores_newest_backup_and_marks_it_used() {
        let root = make_temp("undo");
        let p = root.join("doc.txt").to_string_lossy().to_string();
        fs_write(&p, "create", "", "v1\n", None, None);
        let w2 = fs_write(&p, "edit", "v1", "v2", None, None);
        let bak2 = w2["backup"].as_str().unwrap().to_string();
        let w3 = fs_write(&p, "edit", "v2", "v3", None, None);
        let bak3 = w3["backup"].as_str().unwrap().to_string();
        assert_ne!(bak2, bak3, "each write stamps its own backup");
        assert_eq!(fs::read_to_string(&p).unwrap(), "v3\n");

        // Newest backup wins: v3 -> v2, and a .redo-* copy of v3 is kept aside.
        let first = fs_undo(&p);
        assert_eq!(first["status"], "restored", "{first}");
        assert_eq!(first["from"], bak3.as_str());
        assert_eq!(fs::read_to_string(&p).unwrap(), "v2\n");
        assert!(root.join(format!("{bak3}.used")).is_file(), "backup marked used");
        let redos: Vec<String> = fs::read_dir(&root)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.starts_with("doc.txt.redo-"))
            .collect();
        assert_eq!(redos.len(), 1, "{redos:?}");
        assert_eq!(fs::read_to_string(root.join(&redos[0])).unwrap(), "v3\n");

        // Second undo falls back to the older backup (v2 -> v1).
        let second = fs_undo(&p);
        assert_eq!(second["status"], "restored", "{second}");
        assert_eq!(second["from"], bak2.as_str());
        assert_eq!(fs::read_to_string(&p).unwrap(), "v1\n");

        // Nothing left to restore.
        let third = fs_undo(&p);
        assert_eq!(third["error"], format!("No backup found for {p}."), "{third}");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn mkdir_creates_parents_and_reports_existing() {
        let root = make_temp("mkdir");
        let deep = root.join("a").join("b").join("c");
        let made = fs_mkdir(&deep.to_string_lossy());
        assert_eq!(made["status"], "created", "{made}");
        assert!(deep.is_dir());

        let again = fs_mkdir(&deep.to_string_lossy());
        assert_eq!(again["status"], "exists", "{again}");

        write(&root, "plain.txt", "x\n");
        let over_file = fs_mkdir(&root.join("plain.txt").to_string_lossy());
        assert_eq!(
            over_file["error"].as_str().unwrap(),
            format!("Cannot create directory over existing file: {}", root.join("plain.txt").to_string_lossy()),
            "{over_file}"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn undo_uses_receipt_journal_for_move_and_mkdir() {
        let root = make_temp("undo_journal");
        let journal = make_temp("journal").join("actions.jsonl");
        crate::receipt::with_journal(journal, || {
            // move -> undo moves the file back where it came from
            write(&root, "a.txt", "payload\n");
            let src = root.join("a.txt").to_string_lossy().to_string();
            let dst = root.join("moved").join("b.txt").to_string_lossy().to_string();
            let moved = super::super::dispatch("files", &json!({"action":"move","path":src,"dst":dst})).unwrap();
            assert_eq!(moved["status"], "moved", "{moved}");
            let entry = crate::receipt::record(
                "files",
                &json!({"action":"move","path":src,"dst":dst}),
                &moved,
            )
            .expect("move receipt");
            assert_eq!(entry["undo"], format!("files undo path={dst}"));

            let undone = super::super::dispatch("files", &json!({"action":"undo","path":dst})).unwrap();
            assert_eq!(undone["status"], "restored", "{undone}");
            assert_eq!(undone["kind"], "move");
            assert!(root.join("a.txt").is_file());
            assert!(!root.join("moved").join("b.txt").exists());

            // undo twice -> nothing left to undo
            let again = super::super::dispatch("files", &json!({"action":"undo","path":dst})).unwrap();
            assert!(again["error"].as_str().unwrap().contains("Nothing to undo"), "{again}");

            // mkdir -> undo removes an empty directory
            let dir = root.join("newdir");
            let dir_s = dir.to_string_lossy().to_string();
            let made = super::super::dispatch("files", &json!({"action":"mkdir","path":dir_s})).unwrap();
            assert_eq!(made["status"], "created", "{made}");
            crate::receipt::record("files", &json!({"action":"mkdir","path":dir_s}), &made)
                .expect("mkdir receipt");
            let removed = super::super::dispatch("files", &json!({"action":"undo","path":dir_s})).unwrap();
            assert_eq!(removed["status"], "removed", "{removed}");
            assert!(!dir.exists());

            // non-empty mkdir is refused, and the folder stays put
            let full = root.join("full");
            let full_s = full.to_string_lossy().to_string();
            let made_full = super::super::dispatch("files", &json!({"action":"mkdir","path":full_s})).unwrap();
            write(&full, "keep.txt", "x\n");
            crate::receipt::record("files", &json!({"action":"mkdir","path":full_s}), &made_full)
                .expect("mkdir receipt");
            let refused = super::super::dispatch("files", &json!({"action":"undo","path":full_s})).unwrap();
            assert_eq!(refused["code"], "not_empty", "{refused}");
            assert!(full.join("keep.txt").is_file());
        });
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn move_renames_files_and_dirs_without_overwriting() {
        let root = make_temp("move");
        write(&root, "src.txt", "payload\n");
        write(&root, "keep.txt", "keep\n");
        write(&root, "dir/inner.txt", "inner\n");

        // File rename into a not-yet-existing folder.
        let src = root.join("src.txt").to_string_lossy().to_string();
        let dst = root.join("nested").join("dst.txt").to_string_lossy().to_string();
        let moved = fs_move(&src, &dst);
        assert_eq!(moved["status"], "moved", "{moved}");
        assert_eq!(moved["dst"], dst.as_str());
        assert!(!root.join("src.txt").exists());
        assert_eq!(fs::read_to_string(&dst).unwrap(), "payload\n");

        // Directory rename.
        let dir_src = root.join("dir").to_string_lossy().to_string();
        let dir_dst = root.join("dir2").to_string_lossy().to_string();
        let dir_moved = fs_move(&dir_src, &dir_dst);
        assert_eq!(dir_moved["status"], "moved", "{dir_moved}");
        assert!(root.join("dir2").join("inner.txt").is_file());

        // Refusals: destination exists, source missing.
        let clash = fs_move(&dst, &root.join("keep.txt").to_string_lossy());
        assert!(
            clash["error"].as_str().unwrap().starts_with("Destination already exists (move will not overwrite): "),
            "{clash}"
        );
        let absent = fs_move(&root.join("ghost.txt").to_string_lossy(), &root.join("ghost2.txt").to_string_lossy());
        assert!(
            absent["error"].as_str().unwrap().starts_with("Source not found: "),
            "{absent}"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn secret_paths_are_refused_for_every_mutation() {
        let root = make_temp("secret");
        let env = root.join(".env").to_string_lossy().to_string();
        let secret_dir = root.join("my_secret_notes").join("a.txt").to_string_lossy().to_string();

        let w = fs_write(&env, "create", "", "KEY=1\n", None, None);
        assert_eq!(w["error"], format!("Access denied by secret blocklist: {env}"), "{w}");
        assert!(!root.join(".env").exists());

        let w2 = fs_write(&secret_dir, "create", "", "x\n", None, None);
        assert!(w2["error"].as_str().unwrap().starts_with("Access denied by secret blocklist: "), "{w2}");

        let m = fs_mkdir(&root.join("keys.json").to_string_lossy());
        assert!(m["error"].as_str().unwrap().starts_with("Access denied by secret blocklist: "), "{m}");
        assert!(!root.join("keys.json").exists());

        write(&root, "ok.txt", "fine\n");
        let mv = fs_move(&root.join("ok.txt").to_string_lossy(), &root.join("id_rsa").to_string_lossy());
        assert!(mv["error"].as_str().unwrap().starts_with("Access denied by secret blocklist: "), "{mv}");
        let mv2 = fs_move(&env, &root.join("plain.txt").to_string_lossy());
        assert!(mv2["error"].as_str().unwrap().starts_with("Access denied by secret blocklist: "), "{mv2}");

        let u = fs_undo(&root.join("credentials").to_string_lossy());
        assert!(u["error"].as_str().unwrap().starts_with("Access denied by secret blocklist: "), "{u}");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn call_reports_missing_args_for_mutations() {
        let root = make_temp("missing");
        let p = root.join("f.txt").to_string_lossy().to_string();

        for action in ["write", "undo", "mkdir"] {
            let out = super::super::dispatch("files", &json!({"action": action})).expect("payload");
            assert_eq!(out["code"], "missing_arg", "{out}");
            assert_eq!(out["error"], format!("files action='{action}' requires path."), "{out}");
        }
        let move_no_dst = super::super::dispatch("files", &json!({"action": "move", "path": p})).expect("payload");
        assert_eq!(move_no_dst["code"], "missing_arg", "{move_no_dst}");
        assert_eq!(move_no_dst["error"], "files action='move' requires path and dst.");
        let move_no_path = super::super::dispatch("files", &json!({"action": "move", "dst": p})).expect("payload");
        assert_eq!(move_no_path["error"], "files action='move' requires path and dst.");

        // create/append without content is refused before touching the disk.
        let no_new = super::super::dispatch("files", &json!({"action": "write", "path": p, "mode": "create"}))
            .expect("payload");
        assert_eq!(no_new["error"], "files write mode='create' requires new content.", "{no_new}");
        assert!(!root.join("f.txt").exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn sha256_and_unified_diff_match_known_shapes() {
        // SHA-256 test vectors (FIPS 180-2).
        assert_eq!(
            sha256_hex(""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );

        // Identical texts produce no diff at all (difflib yields nothing).
        assert_eq!(unified_diff("same\n", "same\n", "x.txt"), "");

        // Single-line change with context lines around it.
        let d = unified_diff("l1\nl2\nl3\nl4\nl5\n", "l1\nl2\nL3\nl4\nl5\n", "x.txt");
        assert_eq!(
            d,
            "--- a/x.txt\n+++ b/x.txt\n@@ -1,5 +1,5 @@\n l1\n l2\n-l3\n+L3\n l4\n l5\n"
        );

        // Two changes far apart split into two hunks.
        let long_a: String = (1..=20).map(|i| format!("line {i}\n")).collect();
        let long_b = long_a.replacen("line 2\n", "LINE 2\n", 1).replacen("line 19\n", "LINE 19\n", 1);
        let d2 = unified_diff(&long_a, &long_b, "long.txt");
        assert_eq!(d2.matches("@@ -").count(), 2, "{d2}");
        assert!(d2.contains("-line 2\n+LINE 2\n"), "{d2}");
        assert!(d2.contains("-line 19\n+LINE 19\n"), "{d2}");

        // Timestamp helper: fixed epoch days map to the right calendar date.
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
        let stamp = now_stamp();
        assert_eq!(stamp.len(), 22, "{stamp}");
        assert_eq!(stamp.chars().nth(8), Some('-'));
        assert_eq!(stamp.chars().nth(15), Some('-'));
        assert!(stamp.chars().enumerate().all(|(i, c)| i == 8 || i == 15 || c.is_ascii_digit()), "{stamp}");
    }

    #[test]
    fn write_overwrite_without_content_is_refused_and_preserves_file() {
        let dir = std::env::temp_dir().join(format!("hark_overwrite_guard_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("important.txt");
        let original = "KEEP ME SAFE 123\n";
        std::fs::write(&target, original).unwrap();
        let res = Files
            .call(&json!({
                "action": "write",
                "mode": "overwrite",
                "path": target.to_string_lossy().to_string()
            }))
            .expect("call ok");
        assert_eq!(res["code"], "invalid_arg", "{res}");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), original);
        let _ = std::fs::remove_dir_all(&dir);
    }
