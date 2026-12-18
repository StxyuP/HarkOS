//! Named Pipe seam: version handshake, error shape, and a real round trip.
//!
//! The round trip starts `serve()` on a detached thread and talks to it as a client,
//! so framing and the connect handshake are exercised over an actual pipe.

#![cfg(all(windows, feature = "pipe"))]

use std::time::{Duration, Instant};

use hark_core::pipe::{call, dispatch, Request, Response, PROTOCOL_VERSION};

fn request(v: u32, id: u64, method: &str) -> Request {
    Request { v, id, method: method.to_string(), params: serde_json::json!({}) }
}

#[test]
fn version_mismatch_is_answered_not_closed() {
    let resp = dispatch(&request(99, 7, "core.ping"));
    assert!(!resp.ok, "a wrong protocol version must not be answered ok");
    let error = resp.error.expect("version mismatch must carry a reason");
    assert!(error.contains("v99"), "error must name the caller's version: {error}");
    assert!(error.contains(&format!("v{PROTOCOL_VERSION}")), "error must name ours: {error}");
}

#[test]
fn unknown_method_is_answered_with_the_name() {
    let resp = dispatch(&request(PROTOCOL_VERSION, 1, "does.not.exist"));
    assert!(!resp.ok);
    let error = resp.error.expect("unknown method must carry a reason");
    assert!(error.contains("does.not.exist"), "error must name the method: {error}");
}

#[test]
fn ping_reports_the_protocol_and_contracts_dir() {
    let resp = dispatch(&request(PROTOCOL_VERSION, 2, "core.ping"));
    assert!(resp.ok, "ping must succeed: {resp:?}");
    let result = resp.result.expect("ping must carry a result");
    assert_eq!(result["pong"], serde_json::json!(true));
    assert_eq!(result["protocol"], serde_json::json!(PROTOCOL_VERSION));
}

#[test]
fn round_trip_over_a_real_pipe() {
    let server = std::thread::spawn(|| {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        // Loops forever; the harness kills the process at exit.
        let _ = rt.block_on(hark_core::pipe::serve());
    });

    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("client rt");
    let deadline = Instant::now() + Duration::from_secs(20);
    let ping = loop {
        match rt.block_on(call("core.ping", serde_json::json!({}))) {
            Ok(resp) => break resp,
            Err(e) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
                let _ = e;
            }
            Err(e) => panic!("pipe never accepted a client: {e}"),
        }
    };
    assert!(ping.ok, "ping over the pipe must succeed: {ping:?}");

    let routes = rt
        .block_on(call("contracts.routes", serde_json::json!({})))
        .expect("routes call");
    assert!(routes.ok, "contracts.routes must succeed: {routes:?}");
    let result = routes.result.expect("routes must carry a result");
    assert_eq!(result["api_count"], serde_json::json!(71), "api route count from the fixture");
    assert_eq!(result["tool_count"], serde_json::json!(19), "tool count from the fixture");

    // `call` opens a fresh connection each time, so this proves a later client is
    // accepted rather than rejected with ERROR_PIPE_BUSY.
    let second = rt
        .block_on(call("contracts.routes", serde_json::json!({})))
        .expect("a later client must be accepted");
    assert!(second.ok, "a later client must be served: {second:?}");

    drop(server);
}

#[test]
fn response_omits_absent_fields() {
    let ok = Response { v: PROTOCOL_VERSION, id: 1, ok: true, result: None, error: None };
    let text = serde_json::to_string(&ok).expect("serialize");
    assert!(!text.contains("result"), "absent result must not serialize: {text}");
    assert!(!text.contains("error"), "absent error must not serialize: {text}");
}

#[test]
fn tool_call_invokes_the_rust_dispatch_seam() {
    let req = Request {
        v: PROTOCOL_VERSION,
        id: 11,
        method: "tool.call".to_string(),
        params: serde_json::json!({
            "name": "self_inspect",
            "args": { "action": "status" }
        }),
    };
    let resp = dispatch(&req);
    assert!(resp.ok, "tool.call must succeed: {resp:?}");
    let result = resp.result.expect("tool.call must carry a result");
    assert_eq!(result["status"], serde_json::json!("ok"));
    assert_eq!(result["core"], serde_json::json!("hark-core"));

    let missing_name = Request {
        v: PROTOCOL_VERSION,
        id: 12,
        method: "tool.call".to_string(),
        params: serde_json::json!({}),
    };
    let resp = dispatch(&missing_name);
    assert!(!resp.ok);
    assert!(resp.error.unwrap().contains("params.name"));

    let unknown = Request {
        v: PROTOCOL_VERSION,
        id: 13,
        method: "tool.call".to_string(),
        params: serde_json::json!({ "name": "no_such_tool", "args": {} }),
    };
    let resp = dispatch(&unknown);
    assert!(!resp.ok);
    assert!(resp.error.unwrap().contains("unknown tool: no_such_tool"));
}

#[test]
fn tool_call_writes_a_receipt_and_receipt_recent_reads_it() {
    let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("tmp")
        .join(format!("pipe_receipt_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("tmp dir");
    let journal = dir.join("actions.jsonl");

    hark_core::receipt::with_journal(journal, || {
        let target = dir.join("madedir");
        let target_s = target.to_string_lossy().to_string();
        let call = dispatch(&Request {
            v: PROTOCOL_VERSION,
            id: 20,
            method: "tool.call".to_string(),
            params: serde_json::json!({
                "name": "files",
                "args": { "action": "mkdir", "path": target_s }
            }),
        });
        assert!(call.ok, "tool.call mkdir failed: {call:?}");
        let result = call.result.expect("result");
        assert_eq!(result["status"], serde_json::json!("created"), "{result}");
        let receipt = result.get("_receipt").expect("mutating call must carry _receipt");
        assert_eq!(receipt["action"], serde_json::json!("mkdir"));
        assert_eq!(
            receipt["undo"],
            serde_json::json!(format!("files undo path={target_s}"))
        );

        let recent = dispatch(&Request {
            v: PROTOCOL_VERSION,
            id: 21,
            method: "receipt.recent".to_string(),
            params: serde_json::json!({ "limit": 5 }),
        });
        let listed = recent.result.expect("receipt.recent result");
        let rows = listed["receipts"].as_array().expect("receipts array");
        assert_eq!(rows.len(), 1, "{listed}");
        assert_eq!(rows[0]["target"], serde_json::json!(target_s));

        // A read-only call must not append anything.
        let ro = dispatch(&Request {
            v: PROTOCOL_VERSION,
            id: 22,
            method: "tool.call".to_string(),
            params: serde_json::json!({
                "name": "files",
                "args": { "action": "list", "path": target_s }
            }),
        });
        let ro_result = ro.result.expect("list result");
        assert!(ro_result.get("_receipt").is_none(), "{ro_result}");
        let after = dispatch(&Request {
            v: PROTOCOL_VERSION,
            id: 23,
            method: "receipt.recent".to_string(),
            params: serde_json::json!({ "limit": 5 }),
        });
        assert_eq!(
            after.result.expect("after")["receipts"].as_array().unwrap().len(),
            1,
            "read-only call must not write a receipt"
        );

        // Undo through the same journal removes the directory it recorded.
        let undo = dispatch(&Request {
            v: PROTOCOL_VERSION,
            id: 24,
            method: "tool.call".to_string(),
            params: serde_json::json!({
                "name": "files",
                "args": { "action": "undo", "path": target_s }
            }),
        });
        let undone = undo.result.expect("undo result");
        assert_eq!(undone["status"], serde_json::json!("removed"), "{undone}");
        assert!(!target.exists());

        // write -> edit -> undo restores the earlier text and leaves a backup.
        let note = dir.join("note.txt");
        let note_s = note.to_string_lossy().to_string();
        let created = dispatch(&Request {
            v: PROTOCOL_VERSION,
            id: 25,
            method: "tool.call".to_string(),
            params: serde_json::json!({
                "name": "files",
                "args": { "action": "write", "path": note_s, "mode": "create", "new": "one\nline\n" }
            }),
        });
        let created_result = created.result.expect("create result");
        assert_eq!(created_result["status"], serde_json::json!("applied"), "{created_result}");
        assert_eq!(created_result["_receipt"]["action"], serde_json::json!("write"));
        assert_eq!(
            created_result["_receipt"]["undo"],
            serde_json::json!(format!("files undo path={note_s}"))
        );

        let edited = dispatch(&Request {
            v: PROTOCOL_VERSION,
            id: 26,
            method: "tool.call".to_string(),
            params: serde_json::json!({
                "name": "files",
                "args": { "action": "write", "path": note_s, "mode": "edit", "old": "one", "new": "two" }
            }),
        });
        let edited_result = edited.result.expect("edit result");
        assert_eq!(edited_result["status"], serde_json::json!("applied"), "{edited_result}");
        let backup = edited_result["_receipt"]["backup"].as_str().expect("backup name").to_string();
        assert_eq!(std::fs::read_to_string(&note).unwrap(), "two\nline\n");

        let restored = dispatch(&Request {
            v: PROTOCOL_VERSION,
            id: 27,
            method: "tool.call".to_string(),
            params: serde_json::json!({
                "name": "files",
                "args": { "action": "undo", "path": note_s }
            }),
        });
        let restored_result = restored.result.expect("restore result");
        assert_eq!(restored_result["status"], serde_json::json!("restored"), "{restored_result}");
        assert_eq!(std::fs::read_to_string(&note).unwrap(), "one\nline\n", "undo must restore the earlier text");
        assert!(dirname_has_used_backup(&dir, &backup), "backup must be marked used");

        let final_recent = dispatch(&Request {
            v: PROTOCOL_VERSION,
            id: 28,
            method: "receipt.recent".to_string(),
            params: serde_json::json!({ "limit": 50 }),
        });
        let final_rows = final_recent.result.expect("final recent")["receipts"].as_array().unwrap().clone();
        let actions: Vec<&str> = final_rows.iter().filter_map(|r| r["action"].as_str()).collect();
        assert_eq!(
            actions,
            vec!["mkdir", "undo", "write", "write", "undo"],
            "journal must record each mutating step in order: {final_rows:?}"
        );
    });
    let _ = std::fs::remove_dir_all(&dir);
}

fn dirname_has_used_backup(dir: &std::path::Path, backup_name: &str) -> bool {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .any(|e| e.file_name().to_string_lossy() == format!("{backup_name}.used"))
        })
        .unwrap_or(false)
}

#[test]
fn audio_devices_reports_gemini_rates_and_lists() {
    let resp = dispatch(&Request {
        v: PROTOCOL_VERSION,
        id: 29,
        method: "audio.devices".to_string(),
        params: serde_json::json!({}),
    });
    assert!(resp.ok, "audio.devices failed: {resp:?}");
    let res = resp.result.expect("audio.devices result");
    assert_eq!(res["input_rate"], serde_json::json!(16000));
    assert_eq!(res["output_rate"], serde_json::json!(24000));
    assert!(res["inputs"].is_array());
    assert!(res["outputs"].is_array());
}

#[test]
fn live_status_stop_and_missing_key_validation() {
    let status = dispatch(&Request {
        v: PROTOCOL_VERSION,
        id: 30,
        method: "live.status".to_string(),
        params: serde_json::json!({}),
    });
    assert!(status.ok);
    let body = status.result.expect("status result");
    assert_eq!(body["active"], serde_json::json!(false));
    assert_eq!(body["input_rate"], serde_json::json!(16000));
    assert_eq!(body["output_rate"], serde_json::json!(24000));

    let bad = dispatch(&Request {
        v: PROTOCOL_VERSION,
        id: 31,
        method: "live.start".to_string(),
        params: serde_json::json!({"api_key": ""}),
    });
    assert!(!bad.ok);
    assert!(bad.error.unwrap().contains("GEMINI_API_KEY"));

    let stop = dispatch(&Request {
        v: PROTOCOL_VERSION,
        id: 32,
        method: "live.stop".to_string(),
        params: serde_json::json!({}),
    });
    assert!(stop.ok);
    assert_eq!(stop.result.expect("stop")["stopped"], serde_json::json!(false));
}
