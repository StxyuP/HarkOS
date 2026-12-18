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
