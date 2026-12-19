use super::*;
use std::net::TcpListener;
use std::sync::atomic::AtomicUsize;
use std::sync::Arc;

fn read_http_request(stream: &mut TcpStream) -> String {
    let mut buf: Vec<u8> = Vec::new();
    let mut b = [0u8; 1];
    loop {
        match stream.read(&mut b) {
            Ok(0) => break,
            Ok(_) => {
                buf.push(b[0]);
                if buf.ends_with(b"\r\n\r\n") {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

fn read_client_frame(stream: &mut TcpStream) -> (u8, Vec<u8>) {
    let mut h = [0u8; 2];
    stream.read_exact(&mut h).expect("frame header");
    let opcode = h[0] & 0x0F;
    let masked = h[1] & 0x80 != 0;
    let mut len = (h[1] & 0x7F) as usize;
    if len == 126 {
        let mut b = [0u8; 2];
        stream.read_exact(&mut b).expect("len16");
        len = u16::from_be_bytes(b) as usize;
    } else if len == 127 {
        let mut b = [0u8; 8];
        stream.read_exact(&mut b).expect("len64");
        len = u64::from_be_bytes(b) as usize;
    }
    let mut mask = [0u8; 4];
    if masked {
        stream.read_exact(&mut mask).expect("mask");
    }
    let mut payload = vec![0u8; len];
    stream.read_exact(&mut payload).expect("payload");
    if masked {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= mask[i % 4];
        }
    }
    (opcode, payload)
}

fn write_server_frame(stream: &mut TcpStream, fin: bool, opcode: u8, payload: &[u8]) {
    let mut frame: Vec<u8> = Vec::new();
    frame.push((if fin { 0x80 } else { 0 }) | (opcode & 0x0F));
    let len = payload.len();
    if len < 126 {
        frame.push(len as u8);
    } else if len <= 0xFFFF {
        frame.push(126);
        frame.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        frame.push(127);
        frame.extend_from_slice(&(len as u64).to_be_bytes());
    }
    frame.extend_from_slice(payload);
    stream.write_all(&frame).expect("server frame");
}

// --- argument helpers ---

#[test]
fn int_arg_matches_python_rules() {
    assert_eq!(int_arg(Some(&json!(7))), Some(7));
    assert_eq!(int_arg(Some(&json!(-3))), Some(-3));
    assert_eq!(int_arg(Some(&json!(2.0))), Some(2));
    assert_eq!(int_arg(Some(&json!(2.5))), None);
    assert_eq!(int_arg(Some(&json!(" 42 "))), Some(42));
    assert_eq!(int_arg(Some(&json!("+5"))), Some(5));
    assert_eq!(int_arg(Some(&json!("1.0"))), None);
    assert_eq!(int_arg(Some(&json!(""))), None);
    assert_eq!(int_arg(Some(&json!(true))), None);
    assert_eq!(int_arg(Some(&Value::Null)), None);
    assert_eq!(int_arg(None), None);
    assert_eq!(int_arg_error("limit")["code"], "invalid_arg");
    assert_eq!(
        int_arg_error("ref")["error"],
        "ref must be the integer ref number from the latest snapshot."
    );
    assert_eq!(
        optional_int(&json!({}), "limit", 4000, "limit"),
        Ok(4000)
    );
    assert_eq!(
        optional_int(&json!({"limit": ""}), "limit", 4000, "limit"),
        Ok(4000)
    );
    assert_eq!(
        optional_int(&json!({"limit": "x"}), "limit", 4000, "limit")
            .unwrap_err()["error"],
        "limit must be a whole number, for example 4000."
    );
}

// --- URL validation ---

#[test]
fn normalize_http_url_accepts_and_rejects_like_python() {
    assert_eq!(
        normalize_http_url("example.com"),
        (Some("https://example.com".to_string()), None)
    );
    assert_eq!(
        normalize_http_url("  sub.domain.co.th/path?q=1 "),
        (Some("https://sub.domain.co.th/path?q=1".to_string()), None)
    );
    assert_eq!(
        normalize_http_url("https://example.com/a"),
        (Some("https://example.com/a".to_string()), None)
    );
    assert_eq!(
        normalize_http_url("http://example.com"),
        (Some("http://example.com".to_string()), None)
    );
    let (u, e) = normalize_http_url("javascript:alert(1)");
    assert!(u.is_none());
    assert_eq!(
        e.unwrap(),
        "open needs an http(s) url (scheme 'javascript:' is not allowed)."
    );
    let (u, e) = normalize_http_url("file:///C:/secret.txt");
    assert!(u.is_none());
    assert!(e.unwrap().contains("scheme 'file:' is not allowed"));
    let (u, e) = normalize_http_url("http:///path");
    assert!(u.is_none());
    assert_eq!(e.unwrap(), "open needs an http(s) url.");
    let (u, e) = normalize_http_url("not a domain");
    assert!(u.is_none());
    assert_eq!(e.unwrap(), "open needs an http(s) url.");
    let (u, e) = normalize_http_url("example.com\r\nX-Injected: 1");
    assert!(u.is_none());
    assert_eq!(e.unwrap(), "open needs an http(s) url.");
    let (u, _) = normalize_http_url("");
    assert!(u.is_none());
    // no dot -> not a bare domain, same as Python
    let (u, _) = normalize_http_url("localhost:3000");
    assert!(u.is_none());
}

#[test]
fn open_instead_messages() {
    assert!(open_instead("").starts_with("browser open needs url=<http(s) url or bare domain>."));
    assert!(open_instead("file:///C:/x").starts_with("browser cannot open local paths."));
    assert!(open_instead("C:\\Users\\x.txt").starts_with("browser cannot open local paths."));
    assert!(open_instead("\\\\server\\share").starts_with("browser cannot open local paths."));
    assert!(open_instead("/home/x").starts_with("browser cannot open local paths."));
    assert!(open_instead("nonsense")
        .starts_with("Pass a full http(s) url or a bare domain (example.com)."));
}

#[test]
fn new_tab_endpoint_builds_put_url() {
    let base = "http://127.0.0.1:9222/";
    assert_eq!(new_tab_endpoint(base, ""), "http://127.0.0.1:9222/json/new");
    assert_eq!(
        new_tab_endpoint(base, "https://example.com/a b?x=1&y=2#frag"),
        "http://127.0.0.1:9222/json/new?https://example.com/a%20b?x=1&y=2%23frag"
    );
    assert_eq!(encode_new_tab_query("a b#c"), "a%20b%23c");
}

#[test]
fn percent_encode_matches_quote_and_quote_plus() {
    assert_eq!(percent_encode("a b/c?d=1", false, true), "a%20b/c%3Fd%3D1");
    assert_eq!(percent_encode("a b/c", true, false), "a+b%2Fc");
    assert_eq!(percent_encode("ไทย", false, true), "%E0%B9%84%E0%B8%97%E0%B8%A2");
    assert_eq!(
        media_search_url(false, "lo-fi beats"),
        "https://www.youtube.com/results?search_query=lo-fi+beats"
    );
    assert_eq!(
        media_search_url(true, "jazz/rock"),
        "https://open.spotify.com/search/jazz/rock"
    );
}

// --- tabs shaping ---

fn sample_targets() -> Vec<Value> {
    json!([
        {"id": "A", "type": "page", "url": "https://example.com/", "title": "Example"},
        {"id": "B", "type": "page", "url": "https://docs.rs/serde", "title": "Serde Docs"},
        {"id": "C", "type": "page", "url": "https://youtube.com/watch?v=1", "title": "Example Video"},
        {"id": "S", "type": "service_worker", "url": "https://example.com/sw.js", "title": "sw"},
    ])
    .as_array()
    .unwrap()
    .clone()
}

#[test]
fn page_targets_filters_and_tabs_shape() {
    let all = sample_targets();
    let pages = page_targets(&all);
    assert_eq!(pages.len(), 3);
    let rows = tab_rows(&pages);
    assert_eq!(rows[0]["id"], "A");
    assert_eq!(rows[1]["title"], "Serde Docs");
    assert_eq!(resolve_active_id(&rows, Some("B")), "B");
    // unknown remembered id falls back to the first page
    assert_eq!(resolve_active_id(&rows, Some("gone")), "A");
    assert_eq!(resolve_active_id(&rows, None), "A");
    assert_eq!(resolve_active_id(&[], Some("A")), "");
}

#[test]
fn resolve_tab_exact_keyword_ambiguous_and_missing() {
    let rows = tab_rows(&page_targets(&sample_targets()));
    match resolve_tab(&rows, "B", false) {
        TabMatch::One(r) => assert_eq!(r["id"], "B"),
        _ => panic!("exact id should match"),
    }
    match resolve_tab(&rows, "serde docs", false) {
        TabMatch::One(r) => assert_eq!(r["id"], "B"),
        _ => panic!("title keyword should match case-insensitively"),
    }
    match resolve_tab(&rows, "EXAMPLE", false) {
        TabMatch::Ambiguous(m) => assert_eq!(m.len(), 2),
        _ => panic!("two matches should be ambiguous"),
    }
    // close_tab resolves on the url only: the title-only hit does not match
    match resolve_tab(&rows, "serde docs", true) {
        TabMatch::None => {}
        _ => panic!("url-only match must ignore titles"),
    }
    match resolve_tab(&rows, "docs.rs", true) {
        TabMatch::One(r) => assert_eq!(r["id"], "B"),
        _ => panic!("url substring should match"),
    }
    match resolve_tab(&rows, "nope", false) {
        TabMatch::None => {}
        _ => panic!("missing target"),
    }
}

// --- read / snapshot shaping ---

#[test]
fn clip_read_text_caps_head_and_tail() {
    let (text, chars, truncated) = clip_read_text("hello world", 4000);
    assert_eq!(text, "hello world");
    assert_eq!(chars, 11);
    assert!(!truncated);

    let raw = "a".repeat(1000);
    let (clipped, chars, truncated) = clip_read_text(&raw, 200);
    assert_eq!(chars, 1000);
    assert!(truncated);
    assert!(clipped.contains("\n\u{2026}[828 chars omitted]\u{2026}\n"), "{clipped:?}");
    let head = clipped.split('\n').next().unwrap();
    assert_eq!(head.chars().count(), 114);
    let tail = clipped.rsplit('\n').next().unwrap();
    assert_eq!(tail.chars().count(), 58);

    // limit 0 falls back to 4000 (Python `limit or 4000`)
    let raw = "b".repeat(5000);
    let (_, chars, truncated) = clip_read_text(&raw, 0);
    assert_eq!(chars, 5000);
    assert!(truncated);
    // limit above 16000 is capped at 16000
    let raw = "c".repeat(20000);
    let (clipped, _, truncated) = clip_read_text(&raw, 99999);
    assert!(truncated);
    assert!(clipped.contains("[4028 chars omitted]"), "{clipped:?}");
    // small limits clamp to 200, never below
    let raw = "d".repeat(500);
    let (clipped, _, truncated) = clip_read_text(&raw, 5);
    assert!(truncated);
    assert!(clipped.contains("[328 chars omitted]"), "{clipped:?}");
    // char (not byte) counting for Thai text
    let (text, chars, truncated) = clip_read_text("สวัสดี", 4000);
    assert_eq!(text, "สวัสดี");
    assert_eq!(chars, 6);
    assert!(!truncated);
}

#[test]
fn shape_snapshot_rows_renumbers_and_truncates() {
    let long_name = "x".repeat(200);
    let raw = json!([
        {"ref": 0, "tag": "a", "name": "Home"},
        {"ref": 1, "tag": "input", "name": "Agree", "type": "checkbox", "checked": true},
        {"ref": 2, "tag": "input", "name": long_name, "type": "file", "accept": "image/*", "multiple": true},
        {"ref": 3, "tag": "button", "name": "Third"},
        "junk",
    ]);
    let rows = shape_snapshot_rows(&raw, 80);
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0]["ref"], 0);
    assert_eq!(rows[0]["name"], "Home");
    assert!(rows[0].get("type").is_none());
    assert_eq!(rows[1]["type"], "checkbox");
    assert_eq!(rows[1]["checked"], true);
    assert_eq!(rows[2]["name"].as_str().unwrap().chars().count(), 120);
    assert_eq!(rows[2]["type"], "file");
    assert_eq!(rows[2]["accept"], "image/*");
    assert_eq!(rows[2]["multiple"], true);
    assert_eq!(rows[3]["ref"], 3);
    // maxRows caps the list
    let capped = shape_snapshot_rows(&raw, 2);
    assert_eq!(capped.len(), 2);
    // non-array input yields nothing
    assert!(shape_snapshot_rows(&json!({"error": "x"}), 10).is_empty());
}

#[test]
fn snapshot_expr_is_a_called_arrow_with_args() {
    let expr = snapshot_expr(5);
    assert!(expr.starts_with("(({selector, maxRows, startRef}) => {"), "{expr}");
    assert!(expr.contains(r#"{"selector":"a, button, input"#), "{expr}");
    assert!(expr.contains(r#""maxRows":5"#), "{expr}");
    assert!(expr.contains(r#""startRef":0"#), "{expr}");
    assert!(expr.ends_with("})"));
}

// --- media helpers ---

#[test]
fn parse_seek_delta_forms() {
    assert_eq!(parse_seek_delta("").unwrap(), ("delta".to_string(), 0.0));
    assert_eq!(parse_seek_delta("+30").unwrap(), ("delta".to_string(), 30.0));
    assert_eq!(parse_seek_delta("-15s").unwrap(), ("delta".to_string(), -15.0));
    assert_eq!(parse_seek_delta("120").unwrap(), ("abs".to_string(), 120.0));
    assert_eq!(parse_seek_delta("2:15").unwrap(), ("abs".to_string(), 135.0));
    assert_eq!(parse_seek_delta("1:00:30").unwrap(), ("abs".to_string(), 3630.0));
    assert!(parse_seek_delta("abc").is_err());
    assert!(parse_seek_delta("1:2:3:4").is_err());
    assert_eq!(
        parse_seek_delta("abc").unwrap_err(),
        "seek must be a time such as '+30', '-15', '120', or '2:15'."
    );
}

#[test]
fn media_host_matching() {
    let yt = media_domains("youtube").unwrap();
    assert!(host_matches("https://www.youtube.com/watch?v=1", yt));
    assert!(host_matches("https://youtube.com/", yt));
    assert!(host_matches("https://youtu.be/abc", yt));
    assert!(!host_matches("https://notyoutube.com/", yt));
    assert!(!host_matches("", yt));
    assert!(host_matches("https://open.spotify.com/track/1", media_domains("spotify").unwrap()));
    assert!(!host_matches("https://open.spotify.com/track/1", yt));
    assert!(media_domains("auto").unwrap().contains(&"open.spotify.com"));
    assert!(media_domains("vimeo").is_none());
    assert_eq!(url_host("https://user@Example.COM.:443/x"), "example.com");
}

// --- dispatch validation (no browser touched) ---

#[test]
fn dispatch_validates_like_python_before_any_browser_call() {
    let out = Browser.call(&json!({"action": "explode"})).unwrap();
    assert!(out["error"]
        .as_str()
        .unwrap()
        .starts_with("browser action must be open, read, scroll"));

    for action in ["click", "fill", "type", "select", "check", "hover", "upload"] {
        let out = Browser.call(&json!({"action": action})).unwrap();
        assert_eq!(
            out["error"],
            format!("browser {action} requires ref from the latest snapshot."),
            "{action}"
        );
        assert_eq!(out["code"], "invalid_arg");
        let out = Browser.call(&json!({"action": action, "ref": "abc"})).unwrap();
        assert_eq!(out["code"], "invalid_arg", "{action}");
        assert_eq!(
            out["error"], "ref must be the integer ref number from the latest snapshot.",
            "{action}"
        );
    }
    let out = Browser.call(&json!({"action": "drag", "ref": 1})).unwrap();
    assert_eq!(
        out["error"],
        "target_ref is required: the drop-target ref number from the last snapshot."
    );
    let out = Browser.call(&json!({"action": "drag", "ref": 1, "target_ref": "z"})).unwrap();
    assert_eq!(out["code"], "invalid_arg");
    assert_eq!(
        out["error"],
        "target_ref must be the integer ref number from the latest snapshot."
    );
    let out = Browser.call(&json!({"action": "drag", "target_ref": 2})).unwrap();
    assert_eq!(
        out["error"],
        "browser drag requires ref from the latest snapshot."
    );
    let out = Browser.call(&json!({"action": "drag", "ref": "x", "target_ref": 2})).unwrap();
    assert_eq!(out["code"], "invalid_arg");
    // Python validates ref before key for press (differential harness caught this).
    assert_eq!(
        Browser.call(&json!({"action": "press"})).unwrap()["error"],
        "browser press requires ref from the latest snapshot."
    );
    let out = Browser.call(&json!({"action": "press", "key": "Enter", "ref": "x"})).unwrap();
    assert_eq!(out["code"], "invalid_arg");
    assert_eq!(
        out["error"],
        "ref must be the integer ref number from the latest snapshot."
    );
}

#[test]
fn dispatch_rejects_bad_urls_and_numbers_without_touching_the_browser() {
    let out = Browser.call(&json!({"action": "open", "url": "javascript:alert(1)"})).unwrap();
    let err = out["error"].as_str().unwrap();
    assert!(err.contains("(scheme 'javascript:' is not allowed)."), "{err}");
    assert!(err.contains("Pass a full http(s) url or a bare domain"), "{err}");

    let out = Browser.call(&json!({"action": "open", "url": "file:///C:/x"})).unwrap();
    assert!(out["error"]
        .as_str()
        .unwrap()
        .contains("browser cannot open local paths."));

    let out = Browser.call(&json!({"action": "open"})).unwrap();
    assert!(out["error"]
        .as_str()
        .unwrap()
        .starts_with("open needs an http(s) url. browser open needs url="));

    let out = Browser.call(&json!({"action": "new_tab", "url": "not a url"})).unwrap();
    assert!(out["error"]
        .as_str()
        .unwrap()
        .contains("Pass a full http(s) url or a bare domain"));

    let out = Browser.call(&json!({"action": "read", "limit": "abc"})).unwrap();
    assert_eq!(out["error"], "limit must be a whole number, for example 4000.");
    let out = Browser.call(&json!({"action": "scroll", "amount": "abc"})).unwrap();
    assert_eq!(out["error"], "amount must be a whole number, for example 600.");
    let out = Browser.call(&json!({"action": "snapshot", "limit": 1.5})).unwrap();
    assert_eq!(out["error"], "limit must be a whole number, for example 4000.");
}

#[test]
fn media_action_alias_and_validation() {
    let out = Browser.call(&json!({"action": "media_action", "media_action": "bogus"})).unwrap();
    assert_eq!(out["code"], "invalid_arg");
    let err = out["error"].as_str().unwrap();
    assert!(err.starts_with("media_action must be one of: list_tracks, mute, next"), "{err}");
    assert!(err.contains("volume_up."), "{err}");

    // bad seek fails before any CDP call
    let out = Browser.call(&json!({"action": "media_tab", "media_action": "seek", "seek": "abc"})).unwrap();
    assert_eq!(out["code"], "invalid_arg");
    assert!(out["error"].as_str().unwrap().starts_with("seek must be a time"));

    // bad index fails before any CDP call
    let out = Browser.call(&json!({"action": "media_tab", "media_action": "pick_track", "index": "two"})).unwrap();
    assert_eq!(out["code"], "invalid_arg");
    assert_eq!(out["error"], "index must be a whole number, for example 1.");
}

// --- WebSocket client against a local mock CDP server ---

#[test]
fn ws_url_parsing_and_base64() {
    let u = parse_ws_url("ws://127.0.0.1:9222/devtools/page/ABC").unwrap();
    assert_eq!(u.host, "127.0.0.1");
    assert_eq!(u.port, 9222);
    assert_eq!(u.path, "/devtools/page/ABC");
    let u = parse_ws_url("ws://example.test").unwrap();
    assert_eq!(u.port, 80);
    assert_eq!(u.path, "/");
    assert!(parse_ws_url("wss://example.test/x").is_err());
    assert!(parse_ws_url("http://example.test/x").is_err());
    assert_eq!(base64_encode(b"hello"), "aGVsbG8=");
    assert_eq!(base64_encode(&[0, 1, 2]), "AAEC");
    assert_eq!(base64_encode(&[0xFF]), "/w==");
    assert_eq!(base64_encode(&pseudo_random_bytes(16)).len(), 24);
    assert_eq!(ws_from_http("http://127.0.0.1:9222/").as_deref(), Some("ws://127.0.0.1:9222"));
    assert!(ws_from_http("ftp://x").is_none());
}

#[test]
fn ws_cdp_eval_round_trip_handles_ping_events_and_fragments() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let req = read_http_request(&mut stream);
        assert!(req.starts_with("GET /devtools/page/T1 HTTP/1.1"), "{req}");
        assert!(req.contains("Sec-WebSocket-Key: "), "{req}");
        assert!(req.contains("Sec-WebSocket-Version: 13"), "{req}");
        stream
            .write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: dummy\r\n\r\n")
            .unwrap();
        let (opcode, payload) = read_client_frame(&mut stream);
        assert_eq!(opcode, 1, "client must send a masked text frame");
        let msg: Value = serde_json::from_slice(&payload).unwrap();
        assert_eq!(msg["method"], "Runtime.evaluate");
        assert_eq!(msg["params"]["expression"], "6*7");
        assert_eq!(msg["params"]["returnByValue"], true);
        let id = msg["id"].as_i64().unwrap();
        // a ping the client must answer, an unrelated event it must skip, then a
        // fragmented response it must reassemble
        write_server_frame(&mut stream, true, 0x9, b"hi");
        write_server_frame(
            &mut stream,
            true,
            0x1,
            br#"{"method":"Runtime.executionContextCreated","params":{}}"#,
        );
        let body = format!(
            r#"{{"id":{},"result":{{"result":{{"type":"number","value":42}}}}}}"#,
            id
        );
        let (a, b) = body.split_at(body.len() / 2);
        write_server_frame(&mut stream, false, 0x1, a.as_bytes());
        write_server_frame(&mut stream, true, 0x0, b.as_bytes());
        let (op2, p2) = read_client_frame(&mut stream);
        assert_eq!(op2, 0xA, "client must answer the ping with a pong");
        assert_eq!(p2, b"hi");
    });
    let url = parse_ws_url(&format!("ws://127.0.0.1:{port}/devtools/page/T1")).unwrap();
    let ws = WsConn::connect(&url, Duration::from_secs(3)).expect("connect");
    let mut cdp = Cdp::new(ws);
    let v = cdp.eval("6*7").expect("eval");
    assert_eq!(v.as_i64(), Some(42));
    handle.join().unwrap();
}

#[test]
fn ws_cdp_eval_surfaces_exception_details() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let _ = read_http_request(&mut stream);
        stream
            .write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n")
            .unwrap();
        let (_, payload) = read_client_frame(&mut stream);
        let msg: Value = serde_json::from_slice(&payload).unwrap();
        let id = msg["id"].as_i64().unwrap();
        let body = format!(
            r#"{{"id":{},"result":{{"result":{{"type":"object","subtype":"error"}},"exceptionDetails":{{"text":"Uncaught","exception":{{"description":"ReferenceError: nope is not defined"}}}}}}}}"#,
            id
        );
        write_server_frame(&mut stream, true, 0x1, body.as_bytes());
    });
    let url = parse_ws_url(&format!("ws://127.0.0.1:{port}/devtools/page/T1")).unwrap();
    let ws = WsConn::connect(&url, Duration::from_secs(3)).expect("connect");
    let mut cdp = Cdp::new(ws);
    let err = cdp.eval("nope").expect_err("exception");
    assert!(err.contains("page script error: ReferenceError: nope is not defined"), "{err}");
    handle.join().unwrap();
}

#[test]
fn ws_eval_times_out_when_server_never_answers() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let _ = read_http_request(&mut stream);
        stream
            .write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n")
            .unwrap();
        let _ = read_client_frame(&mut stream);
        std::thread::sleep(Duration::from_millis(700));
    });
    let url = parse_ws_url(&format!("ws://127.0.0.1:{port}/devtools/page/T1")).unwrap();
    let ws = WsConn::connect(&url, Duration::from_millis(250)).expect("connect");
    let mut cdp = Cdp::new(ws);
    let err = cdp.eval("1+1").expect_err("timeout");
    assert!(err.contains("websocket read"), "{err}");
    let _ = handle.join();
}

// --- ref-based input: pure helpers ---

fn test_state_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn ref_elem(tag: &str, etype: &str, role: &str) -> RefElement {
    RefElement {
        tag: tag.to_string(),
        etype: etype.to_string(),
        role: role.to_string(),
        read_only: false,
        disabled: false,
        content_editable: false,
        x: 0.0,
        y: 0.0,
        width: 10.0,
        height: 10.0,
        visible: true,
        checked: None,
    }
}

#[test]
fn result_contract_shapes_match_python() {
    let c = completed_result("click", 3, "cdp", Some(true), false, json!({"dispatched": true}));
    assert_eq!(c["status"], "clicked");
    assert_eq!(c["driver"], "cdp");
    assert_eq!(c["ref"], 3);
    assert_eq!(c["outcome"], "command_completed_unverified");
    assert_eq!(c["dispatch_state"], "dispatched");
    assert_eq!(c["retry_safe"], false);
    assert_eq!(c["retryable"], false);
    assert_eq!(c["recovery_action"], "snapshot_and_inspect");
    assert!(c["recovery_hint"]
        .as_str()
        .unwrap()
        .starts_with("The command completed but the page-level effect is not confirmed."));
    assert_eq!(c["verification"]["command_completed"], true);
    assert_eq!(c["verification"]["reported_ok"], true);
    assert_eq!(c["verification"]["effect_confirmed"], false);
    assert_eq!(c["verification"]["verification_level"], "command_acknowledged");
    assert_eq!(c["verification"]["dispatched"], true);

    let c2 = completed_result("fill", 1, "cdp", Some(true), true, json!({"ok": true}));
    assert_eq!(c2["status"], "filled", "Python contract: non-click status is filled");
    assert_eq!(c2["outcome"], "effect_confirmed");
    assert_eq!(c2["recovery_action"], "none");
    assert!(c2.get("recovery_hint").is_none());
    assert_eq!(c2["verification"]["verification_level"], "effect_confirmed");
    assert_eq!(c2["verification"]["effect_confirmed"], true);

    let r = rejected_result("click", "Snapshot is stale; take a new snapshot before acting.", 2);
    assert_eq!(
        r["error"],
        "browser click failed: BrowserActionRejected: Snapshot is stale; take a new snapshot before acting."
    );
    assert_eq!(r["code"], "browser_action_rejected_before_dispatch");
    assert_eq!(r["action"], "click");
    assert_eq!(r["outcome"], "rejected_before_dispatch");
    assert_eq!(r["dispatch_state"], "not_dispatched");
    assert_eq!(r["action_dispatched"], false);
    assert_eq!(r["retry_safe"], false);
    assert_eq!(r["retryable"], false);
    assert_eq!(r["recovery_action"], "snapshot_and_inspect");
    assert!(r["recovery_hint"]
        .as_str()
        .unwrap()
        .starts_with("No input was dispatched."));
    assert_eq!(r["verification"]["verification_level"], "validation_rejected");
    assert_eq!(r["verification"]["command_completed"], false);
    assert_eq!(r["verification"]["reported_ok"], Value::Null);
    assert_eq!(r["driver"], "cdp");
    assert_eq!(r["ref"], 2);

    let u = unknown_result("click", "websocket read: timed out", 4);
    assert_eq!(
        u["error"],
        "browser click failed: BrowserActionOutcomeUnknown: click outcome unknown: websocket read: timed out"
    );
    assert_eq!(u["code"], "browser_action_outcome_unknown");
    assert_eq!(u["action"], "click");
    assert_eq!(u["outcome"], "unknown");
    assert_eq!(u["dispatch_state"], "unknown");
    assert_eq!(u["recovery_action"], "snapshot_and_inspect");
    assert_eq!(u["verification"]["verification_level"], "unknown");
    assert_eq!(u["driver"], "cdp");
    assert_eq!(u["ref"], 4);

    let mut res = json!({"status": "pressed"});
    res = consumed(res);
    assert_eq!(res["snapshot_consumed"], true);
}

#[test]
fn key_specs_parse_named_chords_and_chars() {
    let enter = parse_key_spec("Enter").unwrap();
    assert_eq!(enter.key, "Enter");
    assert_eq!(enter.code, "Enter");
    assert_eq!(enter.vk, 13);
    assert_eq!(enter.text.as_deref(), Some("\r"));
    assert_eq!(enter.modifiers, 0);

    let chord = parse_key_spec("Control+a").unwrap();
    assert_eq!(chord.key, "a");
    assert_eq!(chord.code, "KeyA");
    assert_eq!(chord.vk, 65);
    assert_eq!(chord.modifiers, 2);
    assert!(chord.text.is_none(), "ctrl suppresses text");

    let shifted = parse_key_spec("Shift+Tab").unwrap();
    assert_eq!(shifted.key, "Tab");
    assert_eq!(shifted.code, "Tab");
    assert_eq!(shifted.modifiers, 8);

    let upper = parse_key_spec("Shift+b").unwrap();
    assert_eq!(upper.key, "B");
    assert_eq!(upper.text.as_deref(), Some("B"));
    assert_eq!(upper.modifiers, 8);

    let plain = parse_key_spec("x").unwrap();
    assert_eq!(plain.key, "x");
    assert_eq!(plain.text.as_deref(), Some("x"));
    assert_eq!(plain.modifiers, 0);

    assert_eq!(parse_key_spec("ArrowDown").unwrap().vk, 40);
    assert_eq!(parse_key_spec("Escape").unwrap().vk, 27);
    assert_eq!(parse_key_spec("F5").unwrap().vk, 116);
    assert_eq!(parse_key_spec(" ").unwrap().code, "Space");
    assert_eq!(parse_key_spec("+").unwrap().key, "+");
    let ctrl_plus = parse_key_spec("Control++").unwrap();
    assert_eq!(ctrl_plus.key, "+");
    assert_eq!(ctrl_plus.modifiers, 2);
    assert!(parse_key_spec("NotAKey").is_err());
    assert!(parse_key_spec("Bogus+a").is_err());
    assert!(parse_key_spec("").is_err());

    assert_eq!(
        parse_key_sequence(" Control+a , Enter ,, "),
        vec!["Control+a".to_string(), "Enter".to_string()]
    );
    assert!(parse_key_sequence("").is_empty());
}

#[test]
fn fill_type_and_check_validation_messages_match_python() {
    // fill
    assert_eq!(
        fill_rejection(&ref_elem("select", "select-one", "")).unwrap(),
        "ref points to a <select>; fill cannot set dropdowns — use browser action='select' with ref and text=<option label or value>."
    );
    let mut disabled = ref_elem("input", "text", "");
    disabled.disabled = true;
    assert_eq!(
        fill_rejection(&disabled).unwrap(),
        "ref points to a disabled element; it cannot be filled."
    );
    let mut ro = ref_elem("input", "text", "");
    ro.read_only = true;
    assert_eq!(
        fill_rejection(&ro).unwrap(),
        "ref points to a readonly element; it cannot be filled."
    );
    assert_eq!(
        fill_rejection(&ref_elem("input", "checkbox", "")).unwrap(),
        "ref points to a checkbox; fill cannot set it — use browser action='check' with ref and text='true' or 'false' (or click only to toggle)."
    );
    assert_eq!(
        fill_rejection(&ref_elem("input", "file", "")).unwrap(),
        "ref points to a file; fill cannot set it — use browser action='upload' with ref and text=<local file path; comma-separate paths for multiple>."
    );
    assert_eq!(
        fill_rejection(&ref_elem("div", "", "switch")).unwrap(),
        "ref points to a switch; fill cannot set it — use browser action='check' with ref and text='true' or 'false' (or click only to toggle)."
    );
    assert_eq!(
        fill_rejection(&ref_elem("input", "password", "")).unwrap(),
        "ref points to a password field; browser fill refuses to type secrets. Ask the user to type it, or use press on visible fields only."
    );
    assert!(fill_rejection(&ref_elem("input", "text", "")).is_none());
    assert!(fill_rejection(&ref_elem("textarea", "", "")).is_none());

    // type
    assert_eq!(
        type_rejection(&ref_elem("button", "", "")).unwrap(),
        "ref does not point to a text entry (input, textarea, or contenteditable). Use fill to set a value, click to activate, or press with ref for keys."
    );
    assert_eq!(
        type_rejection(&ref_elem("input", "file", "")).unwrap(),
        "ref points to a file; type cannot set it — use browser action='upload' with ref and text=<local file path>."
    );
    assert_eq!(
        type_rejection(&ref_elem("input", "radio", "")).unwrap(),
        "ref points to a radio; type cannot set it — use browser action='check' with ref and text='true' or 'false'."
    );
    assert_eq!(
        type_rejection(&disabled).unwrap(),
        "ref points to a disabled element; it cannot be typed into."
    );
    assert_eq!(
        type_rejection(&ro).unwrap(),
        "ref points to a readonly element; it cannot be typed into."
    );
    assert_eq!(
        type_rejection(&ref_elem("input", "password", "")).unwrap(),
        "ref points to a password field; browser type refuses to type secrets. Ask the user to type it, or use press on visible fields only."
    );
    assert!(type_rejection(&ref_elem("input", "text", "")).is_none());
    let mut ce = ref_elem("div", "", "");
    ce.content_editable = true;
    assert!(type_rejection(&ce).is_none());

    // check state + kind
    assert_eq!(check_state_arg("true"), Some(true));
    assert_eq!(check_state_arg(" YES "), Some(true));
    assert_eq!(check_state_arg("on"), Some(true));
    assert_eq!(check_state_arg("false"), Some(false));
    assert_eq!(check_state_arg("0"), Some(false));
    assert_eq!(check_state_arg("unchecked"), Some(false));
    assert_eq!(check_state_arg("maybe"), None);
    assert_eq!(effective_check_kind(&ref_elem("input", "checkbox", "")), "checkbox");
    assert_eq!(effective_check_kind(&ref_elem("input", "radio", "")), "radio");
    assert_eq!(effective_check_kind(&ref_elem("div", "", "switch")), "switch");
    assert_eq!(effective_check_kind(&ref_elem("input", "text", "checkbox")), "checkbox");
    assert_eq!(effective_check_kind(&ref_elem("input", "text", "")), "");
    assert_eq!(effective_check_kind(&ref_elem("button", "", "")), "");
}

#[test]
fn select_option_matching_and_upload_paths() {
    let options = parse_select_options(&json!([
        {"value": "th", "label": "Thailand", "disabled": false},
        {"value": "jp", "label": "Japan", "disabled": false},
        {"value": "jp2", "label": "japan", "disabled": false},
        {"value": "old", "label": "Retired", "disabled": true}
    ]));
    assert_eq!(options.len(), 4);
    assert_eq!(choose_option(&options, "th").unwrap().label, "Thailand");
    assert_eq!(choose_option(&options, "Thailand").unwrap().value, "th");
    // case-insensitive label matches two distinct values -> ambiguous
    let err = choose_option(&options, "JAPAN").unwrap_err();
    assert_eq!(
        err,
        "option 'JAPAN' is ambiguous (more than one value matches). Available: Thailand=th, Japan=jp, japan=jp2, Retired=old. Use an exact option value."
    );
    // exact label resolves the tie
    assert_eq!(choose_option(&options, "Japan").unwrap().value, "jp");
    assert_eq!(
        choose_option(&options, "Narnia").unwrap_err(),
        "no option matching 'Narnia'. Available: Thailand=th, Japan=jp, japan=jp2, Retired=old."
    );
    assert_eq!(
        choose_option(&options, "old").unwrap_err(),
        "option 'Retired' is disabled and cannot be selected."
    );
    assert!(parse_select_options(&json!({"nope": 1})).is_empty());
    assert!(parse_select_options(&json!([1, "x"])).is_empty());

    assert_eq!(
        parse_upload_paths(Some(&json!(" C:/a.txt , D:/b.txt ,, "))),
        vec!["C:/a.txt".to_string(), "D:/b.txt".to_string()]
    );
    assert_eq!(
        parse_upload_paths(Some(&json!(["C:/a.txt", "", " D:/b.txt "]))),
        vec!["C:/a.txt".to_string(), "D:/b.txt".to_string()]
    );
    assert!(parse_upload_paths(Some(&Value::Null)).is_empty());
    assert!(parse_upload_paths(None).is_empty());
    assert!(parse_upload_paths(Some(&json!("  ,  "))).is_empty());

    assert!(is_abs_path("C:/x/a.txt"));
    assert!(is_abs_path("C:\\x\\a.txt"));
    assert!(is_abs_path("/home/a.txt"));
    assert!(is_abs_path("\\\\server\\share\\a.txt"));
    assert!(!is_abs_path("a.txt"));
    assert!(!is_abs_path("sub/a.txt"));
    assert!(!is_abs_path("C:a.txt"));
    assert_eq!(parse_upload_kind(&json!("input|file||multi|image/*")), (true, "image/*".to_string()));
    assert_eq!(parse_upload_kind(&json!("input|file||")), (false, String::new()));
    assert_eq!(parse_upload_kind(&Value::Null), (false, String::new()));
}

#[test]
fn probe_expr_and_element_parsing() {
    let expr = elem_probe_expr(3);
    assert!(expr.starts_with("(() => { /*hark:probe:3*/"), "{expr}");
    assert!(expr.contains(r#"document.querySelector("[data-hark-ref=\"3\"]")"#), "{expr}");
    assert!(expr.contains("getBoundingClientRect"), "{expr}");
    assert!(focus_expr(1).contains("/*hark:focus:1*/"));
    assert!(focus_select_expr(1).contains("/*hark:focus-select:1*/"));
    assert!(value_expr(1).contains("/*hark:value:1*/"));
    assert!(options_expr(1).contains("/*hark:options:1*/"));
    assert!(set_select_value_expr(1, "jp").contains("/*hark:set-value:1*/"));
    assert!(set_select_value_expr(1, "jp").contains("\"jp\""));
    assert!(upload_kind_expr(1).contains("/*hark:upload-kind:1*/"));
    assert!(files_expr(1).contains("/*hark:files:1*/"));

    assert!(ref_element_from_probe(&json!({"found": false})).is_none());
    assert!(ref_element_from_probe(&json!({"found": true, "connected": false})).is_none());
    let e = ref_element_from_probe(&json!({
        "found": true, "connected": true, "tag": "input", "type": "checkbox", "role": "",
        "readOnly": false, "disabled": false, "contentEditable": false,
        "x": 5.0, "y": 6.0, "width": 10.0, "height": 4.0, "visible": true, "checked": true
    }))
    .unwrap();
    assert_eq!(e.tag, "input");
    assert_eq!(e.etype, "checkbox");
    assert_eq!(e.x, 5.0);
    assert_eq!(e.y, 6.0);
    assert_eq!(e.width, 10.0);
    assert_eq!(e.checked, Some(true));
}

// --- ref-based input: local mock CDP server ---

fn try_read_client_frame(stream: &mut TcpStream) -> Option<(u8, Vec<u8>)> {
    let mut h = [0u8; 2];
    stream.read_exact(&mut h).ok()?;
    let opcode = h[0] & 0x0F;
    let masked = h[1] & 0x80 != 0;
    let mut len = (h[1] & 0x7F) as usize;
    if len == 126 {
        let mut b = [0u8; 2];
        stream.read_exact(&mut b).ok()?;
        len = u16::from_be_bytes(b) as usize;
    } else if len == 127 {
        let mut b = [0u8; 8];
        stream.read_exact(&mut b).ok()?;
        len = u64::from_be_bytes(b) as usize;
    }
    let mut mask = [0u8; 4];
    if masked {
        stream.read_exact(&mut mask).ok()?;
    }
    let mut payload = vec![0u8; len];
    stream.read_exact(&mut payload).ok()?;
    if masked {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= mask[i % 4];
        }
    }
    Some((opcode, payload))
}

type MockCalls = Arc<Mutex<Vec<Value>>>;

/// One-connection CDP mock: the handler returns the `result` object for each request
/// (or `{"__cdp_error": "message"}` to answer with a CDP error).
fn spawn_mock_cdp<F>(handler: F) -> (String, MockCalls, std::thread::JoinHandle<()>)
where
    F: Fn(&Value) -> Value + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    let calls: MockCalls = Arc::new(Mutex::new(Vec::new()));
    let calls_thread = calls.clone();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let _ = read_http_request(&mut stream);
        stream
            .write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n")
            .expect("handshake reply");
        while let Some((opcode, payload)) = try_read_client_frame(&mut stream) {
            if opcode == 0x8 {
                break;
            }
            if opcode != 0x1 {
                continue;
            }
            let Ok(msg) = serde_json::from_slice::<Value>(&payload) else {
                continue;
            };
            let id = msg.get("id").cloned().unwrap_or(Value::Null);
            calls_thread.lock().unwrap().push(msg.clone());
            let result = handler(&msg);
            let resp = match result.get("__cdp_error").and_then(|v| v.as_str()) {
                Some(err) => json!({"id": id, "error": {"message": err}}),
                None => json!({"id": id, "result": result}),
            };
            let text = serde_json::to_string(&resp).expect("encode reply");
            write_server_frame(&mut stream, true, 0x1, text.as_bytes());
        }
    });
    (format!("ws://127.0.0.1:{port}/devtools/page/T1"), calls, handle)
}

fn connect_mock(url: &str) -> Cdp {
    let parsed = parse_ws_url(url).expect("ws url");
    let ws = WsConn::connect(&parsed, Duration::from_secs(3)).expect("connect");
    Cdp::new(ws)
}

fn eval_value(v: Value) -> Value {
    json!({"result": {"type": "object", "value": v}})
}

fn page_info_reply(url: &str, title: &str) -> Value {
    eval_value(json!({"url": url, "title": title}))
}

fn probe_reply(fields: Value) -> Value {
    eval_value(fields)
}

fn base_probe(tag: &str, etype: &str) -> Value {
    json!({
        "found": true, "connected": true, "tag": tag, "type": etype, "role": "",
        "readOnly": false, "disabled": false, "contentEditable": false,
        "x": 50.0, "y": 40.0, "width": 20.0, "height": 20.0, "visible": true,
        "checked": null
    })
}

fn method_of(m: &Value) -> &str {
    m["method"].as_str().unwrap_or("")
}

fn expr_of(m: &Value) -> &str {
    m["params"]["expression"].as_str().unwrap_or("")
}

fn count_method(calls: &MockCalls, method: &str) -> usize {
    calls
        .lock()
        .unwrap()
        .iter()
        .filter(|m| method_of(m) == method)
        .count()
}

#[test]
fn click_over_mock_cdp_dispatches_mouse_and_returns_contract() {
    let _guard = test_state_lock();
    clear_snapshot();
    let (url, calls, handle) = spawn_mock_cdp(|msg| match method_of(msg) {
        "Runtime.evaluate" => {
            let expr = expr_of(msg);
            if expr.contains("location.href") {
                page_info_reply("https://example.com/", "Example")
            } else if expr.contains("/*hark:probe:0*/") {
                probe_reply(base_probe("button", ""))
            } else {
                eval_value(Value::Null)
            }
        }
        _ => json!({}),
    });
    set_snapshot("https://example.com/".to_string(), vec!["Go".to_string()]);
    let mut cdp = connect_mock(&url);
    let out = click_cdp(&mut cdp, 0).expect("click");
    drop(cdp);
    handle.join().unwrap();

    assert_eq!(out["status"], "clicked");
    assert_eq!(out["driver"], "cdp");
    assert_eq!(out["ref"], 0);
    assert_eq!(out["outcome"], "command_completed_unverified");
    assert_eq!(out["dispatch_state"], "dispatched");
    assert_eq!(out["retry_safe"], false);
    assert_eq!(out["recovery_action"], "snapshot_and_inspect");
    assert_eq!(out["verification"]["command_completed"], true);
    assert_eq!(out["verification"]["reported_ok"], true);
    assert_eq!(out["verification"]["effect_confirmed"], false);
    assert_eq!(out["verification"]["verification_level"], "command_acknowledged");
    assert_eq!(out["verification"]["dispatched"], true);
    assert_eq!(out["verification"]["url_changed"], false);
    assert_eq!(out["verification"]["title_changed"], false);
    assert_eq!(out["verification"]["target_visible"], true);
    assert_eq!(out["verification"]["observable_change"], false);
    assert_eq!(out["url"], "https://example.com/");
    assert_eq!(out["snapshot_consumed"], true);
    assert!(lock_state().snapshot_url.is_none(), "click consumes the snapshot");

    let recorded = calls.lock().unwrap();
    let mouse: Vec<&Value> = recorded
        .iter()
        .filter(|m| method_of(m) == "Input.dispatchMouseEvent")
        .collect();
    assert_eq!(mouse.len(), 3);
    assert_eq!(mouse[0]["params"]["type"], "mouseMoved");
    assert_eq!(mouse[0]["params"]["x"], 50.0);
    assert_eq!(mouse[0]["params"]["y"], 40.0);
    assert_eq!(mouse[1]["params"]["type"], "mousePressed");
    assert_eq!(mouse[1]["params"]["button"], "left");
    assert_eq!(mouse[1]["params"]["buttons"], 1);
    assert_eq!(mouse[1]["params"]["clickCount"], 1);
    assert_eq!(mouse[1]["params"]["x"], 50.0);
    assert_eq!(mouse[2]["params"]["type"], "mouseReleased");
    assert_eq!(mouse[2]["params"]["buttons"], 0);
}

#[test]
fn click_rejects_stale_snapshot_and_unknown_ref_without_dispatch() {
    let _guard = test_state_lock();
    clear_snapshot();
    let (url, calls, handle) = spawn_mock_cdp(|msg| match method_of(msg) {
        "Runtime.evaluate" => {
            let expr = expr_of(msg);
            if expr.contains("location.href") {
                page_info_reply("https://example.com/", "Example")
            } else if expr.contains("/*hark:probe:") {
                probe_reply(base_probe("button", ""))
            } else {
                eval_value(Value::Null)
            }
        }
        _ => json!({}),
    });
    let mut cdp = connect_mock(&url);

    // no snapshot at all -> stale rejection
    let out = click_cdp(&mut cdp, 0).expect("rejected");
    assert_eq!(out["code"], "browser_action_rejected_before_dispatch");
    assert_eq!(out["outcome"], "rejected_before_dispatch");
    assert_eq!(out["dispatch_state"], "not_dispatched");
    assert_eq!(out["action_dispatched"], false);
    assert_eq!(out["verification"]["verification_level"], "validation_rejected");
    assert_eq!(out["ref"], 0);
    assert_eq!(
        out["error"],
        "browser click failed: BrowserActionRejected: Snapshot is stale; take a new snapshot before acting."
    );

    // snapshot exists but the ref index is unknown
    set_snapshot("https://example.com/".to_string(), vec!["Go".to_string()]);
    let out = click_cdp(&mut cdp, 5).expect("rejected");
    assert_eq!(
        out["error"],
        "browser click failed: BrowserActionRejected: Unknown or stale ref; take a new snapshot and use one of its refs."
    );
    assert!(lock_state().snapshot_url.is_some(), "unknown ref keeps the snapshot");

    // snapshot url differs from the page url -> stale, snapshot cleared
    set_snapshot("https://other.test/".to_string(), vec!["Go".to_string()]);
    let out = click_cdp(&mut cdp, 0).expect("rejected");
    assert_eq!(
        out["error"],
        "browser click failed: BrowserActionRejected: Snapshot is stale; take a new snapshot before acting."
    );
    assert!(lock_state().snapshot_url.is_none());
    drop(cdp);
    handle.join().unwrap();
    assert_eq!(count_method(&calls, "Input.dispatchMouseEvent"), 0);

    // element missing from the page -> stale ref, that ref is dropped
    let (url2, calls2, handle2) = spawn_mock_cdp(|msg| match method_of(msg) {
        "Runtime.evaluate" => {
            let expr = expr_of(msg);
            if expr.contains("location.href") {
                page_info_reply("https://example.com/", "Example")
            } else if expr.contains("/*hark:probe:") {
                eval_value(json!({"found": false}))
            } else {
                eval_value(Value::Null)
            }
        }
        _ => json!({}),
    });
    set_snapshot("https://example.com/".to_string(), vec!["Go".to_string(), "Next".to_string()]);
    let mut cdp2 = connect_mock(&url2);
    let out = click_cdp(&mut cdp2, 0).expect("rejected");
    assert_eq!(
        out["error"],
        "browser click failed: BrowserActionRejected: Ref is stale: its element was replaced in the page; take a new snapshot."
    );
    assert_eq!(lock_state().snapshot_live, vec![false, true]);
    drop(cdp2);
    handle2.join().unwrap();
    assert_eq!(count_method(&calls2, "Input.dispatchMouseEvent"), 0);
}

#[test]
fn click_reports_outcome_unknown_when_dispatch_fails() {
    let _guard = test_state_lock();
    clear_snapshot();
    let (url, calls, handle) = spawn_mock_cdp(|msg| match method_of(msg) {
        "Runtime.evaluate" => {
            let expr = expr_of(msg);
            if expr.contains("location.href") {
                page_info_reply("https://example.com/", "Example")
            } else if expr.contains("/*hark:probe:0*/") {
                probe_reply(base_probe("button", ""))
            } else {
                eval_value(Value::Null)
            }
        }
        "Input.dispatchMouseEvent" => {
            if msg["params"]["type"] == "mousePressed" {
                json!({"__cdp_error": "cannot dispatch"})
            } else {
                json!({})
            }
        }
        _ => json!({}),
    });
    set_snapshot("https://example.com/".to_string(), vec!["Go".to_string()]);
    let mut cdp = connect_mock(&url);
    let out = click_cdp(&mut cdp, 0).expect("unknown");
    drop(cdp);
    handle.join().unwrap();
    assert_eq!(out["code"], "browser_action_outcome_unknown");
    assert_eq!(out["outcome"], "unknown");
    assert_eq!(out["ref"], 0);
    assert_eq!(
        out["error"],
        "browser click failed: BrowserActionOutcomeUnknown: click outcome unknown: CDP Input.dispatchMouseEvent failed: cannot dispatch"
    );
    assert!(lock_state().snapshot_url.is_none());
    assert!(count_method(&calls, "Input.dispatchMouseEvent") >= 1);
}

#[test]
fn fill_over_mock_cdp_inserts_text_and_confirms_value() {
    let _guard = test_state_lock();
    clear_snapshot();
    let (url, calls, handle) = spawn_mock_cdp(|msg| match method_of(msg) {
        "Runtime.evaluate" => {
            let expr = expr_of(msg);
            if expr.contains("location.href") {
                page_info_reply("https://example.com/form", "Form")
            } else if expr.contains("/*hark:probe:0*/") {
                probe_reply(base_probe("input", "text"))
            } else if expr.contains("/*hark:focus-select:0*/") {
                eval_value(json!(true))
            } else if expr.contains("/*hark:value:0*/") {
                json!({"result": {"type": "string", "value": "hello world"}})
            } else {
                eval_value(Value::Null)
            }
        }
        "Input.insertText" => json!({}),
        _ => json!({}),
    });
    set_snapshot("https://example.com/form".to_string(), vec!["Name".to_string()]);
    let mut cdp = connect_mock(&url);
    let out = fill_cdp(&mut cdp, 0, "hello world").expect("fill");
    drop(cdp);
    handle.join().unwrap();

    assert_eq!(out["status"], "filled");
    assert_eq!(out["driver"], "cdp");
    assert_eq!(out["ref"], 0);
    assert_eq!(out["outcome"], "effect_confirmed");
    assert_eq!(out["recovery_action"], "none");
    assert!(out.get("recovery_hint").is_none());
    assert_eq!(out["verification"]["ok"], true);
    assert_eq!(out["verification"]["value"], "hello world");
    assert_eq!(out["verification"]["value_observed"], true);
    assert_eq!(out["verification"]["effect_confirmed"], true);
    assert_eq!(out["verification"]["verification_level"], "effect_confirmed");
    assert!(out.get("snapshot_consumed").is_none(), "no navigation happened");
    assert_eq!(lock_state().snapshot_url.as_deref(), Some("https://example.com/form"));
    assert_eq!(lock_state().snapshot_live, vec![false], "fill drops only its own ref");

    let recorded = calls.lock().unwrap();
    let insert: Vec<&Value> = recorded
        .iter()
        .filter(|m| method_of(m) == "Input.insertText")
        .collect();
    assert_eq!(insert.len(), 1);
    assert_eq!(insert[0]["params"]["text"], "hello world");
    assert!(recorded
        .iter()
        .any(|m| method_of(m) == "Runtime.evaluate" && expr_of(m).contains("/*hark:focus-select:0*/")));
    assert!(recorded
        .iter()
        .any(|m| method_of(m) == "Runtime.evaluate" && expr_of(m).contains("/*hark:value:0*/")));
}

#[test]
fn fill_empty_text_clears_with_backspace_and_rejects_before_dispatch() {
    let _guard = test_state_lock();
    clear_snapshot();
    let (url, calls, handle) = spawn_mock_cdp(|msg| match method_of(msg) {
        "Runtime.evaluate" => {
            let expr = expr_of(msg);
            if expr.contains("location.href") {
                page_info_reply("https://example.com/", "T")
            } else if expr.contains("/*hark:probe:0*/") {
                probe_reply(base_probe("input", "text"))
            } else if expr.contains("/*hark:focus-select:0*/") {
                eval_value(json!(true))
            } else if expr.contains("/*hark:value:0*/") {
                json!({"result": {"type": "string", "value": ""}})
            } else {
                eval_value(Value::Null)
            }
        }
        _ => json!({}),
    });
    set_snapshot("https://example.com/".to_string(), vec!["Name".to_string()]);
    let mut cdp = connect_mock(&url);
    let out = fill_cdp(&mut cdp, 0, "").expect("fill");
    assert_eq!(out["outcome"], "effect_confirmed");
    assert_eq!(out["verification"]["value"], "");
    assert_eq!(count_method(&calls, "Input.insertText"), 0);
    let recorded = calls.lock().unwrap();
    let keys: Vec<&Value> = recorded
        .iter()
        .filter(|m| method_of(m) == "Input.dispatchKeyEvent")
        .collect();
    assert_eq!(keys.len(), 2);
    assert_eq!(keys[0]["params"]["key"], "Backspace");
    assert_eq!(keys[0]["params"]["type"], "keyDown");
    assert_eq!(keys[1]["params"]["type"], "keyUp");
    drop(recorded);
    drop(cdp);
    handle.join().unwrap();

    // a <select> ref is rejected before any focus/insert
    let (url2, calls2, handle2) = spawn_mock_cdp(|msg| match method_of(msg) {
        "Runtime.evaluate" => {
            let expr = expr_of(msg);
            if expr.contains("location.href") {
                page_info_reply("https://example.com/", "T")
            } else if expr.contains("/*hark:probe:0*/") {
                probe_reply(base_probe("select", "select-one"))
            } else {
                eval_value(Value::Null)
            }
        }
        _ => json!({}),
    });
    set_snapshot("https://example.com/".to_string(), vec!["Country".to_string()]);
    let mut cdp2 = connect_mock(&url2);
    let out = fill_cdp(&mut cdp2, 0, "x").expect("rejected");
    assert_eq!(out["code"], "browser_action_rejected_before_dispatch");
    assert_eq!(
        out["error"],
        "browser fill failed: BrowserActionRejected: ref points to a <select>; fill cannot set dropdowns — use browser action='select' with ref and text=<option label or value>."
    );
    assert_eq!(lock_state().snapshot_live, vec![true], "rejection keeps the ref live");
    drop(cdp2);
    handle2.join().unwrap();
    assert_eq!(count_method(&calls2, "Input.insertText"), 0);
    assert_eq!(count_method(&calls2, "Input.dispatchKeyEvent"), 0);
}

#[test]
fn type_over_mock_cdp_fires_key_events_and_confirms() {
    let _guard = test_state_lock();
    clear_snapshot();
    let (url, calls, handle) = spawn_mock_cdp(|msg| match method_of(msg) {
        "Runtime.evaluate" => {
            let expr = expr_of(msg);
            if expr.contains("location.href") {
                page_info_reply("https://example.com/", "T")
            } else if expr.contains("/*hark:probe:0*/") {
                probe_reply(base_probe("textarea", "textarea"))
            } else if expr.contains("/*hark:focus:0*/") {
                eval_value(json!(true))
            } else if expr.contains("/*hark:value:0*/") {
                json!({"result": {"type": "string", "value": "ab"}})
            } else {
                eval_value(Value::Null)
            }
        }
        "Input.dispatchKeyEvent" => json!({}),
        _ => json!({}),
    });
    set_snapshot("https://example.com/".to_string(), vec!["Notes".to_string()]);
    let mut cdp = connect_mock(&url);
    let out = type_cdp(&mut cdp, 0, "ab").expect("type");
    drop(cdp);
    handle.join().unwrap();

    assert_eq!(out["status"], "filled");
    assert_eq!(out["outcome"], "effect_confirmed");
    assert_eq!(out["verification"]["ok"], true);
    assert_eq!(out["verification"]["typed"], "ab");
    assert_eq!(out["verification"]["value"], "ab");
    assert_eq!(out["verification"]["value_observed"], true);
    assert!(out.get("snapshot_consumed").is_none());
    assert_eq!(lock_state().snapshot_live, vec![false]);
    let recorded = calls.lock().unwrap();
    let keys: Vec<&Value> = recorded
        .iter()
        .filter(|m| method_of(m) == "Input.dispatchKeyEvent")
        .collect();
    assert_eq!(keys.len(), 4, "keyDown+keyUp per character");
    assert_eq!(keys[0]["params"]["type"], "keyDown");
    assert_eq!(keys[0]["params"]["key"], "a");
    assert_eq!(keys[0]["params"]["text"], "a");
    assert_eq!(keys[0]["params"]["code"], "KeyA");
    assert_eq!(keys[1]["params"]["type"], "keyUp");
    assert!(keys[1]["params"].get("text").is_none());
    assert_eq!(keys[2]["params"]["key"], "b");
    assert_eq!(keys[2]["params"]["text"], "b");
    assert_eq!(keys[3]["params"]["type"], "keyUp");
}

#[test]
fn type_rejects_non_text_targets_before_dispatch() {
    let _guard = test_state_lock();
    clear_snapshot();
    let (url, calls, handle) = spawn_mock_cdp(|msg| match method_of(msg) {
        "Runtime.evaluate" => {
            let expr = expr_of(msg);
            if expr.contains("location.href") {
                page_info_reply("https://example.com/", "T")
            } else if expr.contains("/*hark:probe:0*/") {
                probe_reply(base_probe("input", "checkbox"))
            } else {
                eval_value(Value::Null)
            }
        }
        _ => json!({}),
    });
    set_snapshot("https://example.com/".to_string(), vec!["Agree".to_string()]);
    let mut cdp = connect_mock(&url);
    let out = type_cdp(&mut cdp, 0, "hi").expect("rejected");
    drop(cdp);
    handle.join().unwrap();
    assert_eq!(out["code"], "browser_action_rejected_before_dispatch");
    assert_eq!(
        out["error"],
        "browser type failed: BrowserActionRejected: ref points to a checkbox; type cannot set it — use browser action='check' with ref and text='true' or 'false'."
    );
    assert_eq!(count_method(&calls, "Input.dispatchKeyEvent"), 0);
    assert_eq!(lock_state().snapshot_live, vec![true]);
}

#[test]
fn press_sequence_sends_key_events_and_marks_snapshot_consumed() {
    let _guard = test_state_lock();
    clear_snapshot();
    let (url, calls, handle) = spawn_mock_cdp(|msg| match method_of(msg) {
        "Runtime.evaluate" => {
            if expr_of(msg).contains("location.href") {
                page_info_reply("https://example.com/", "T")
            } else {
                eval_value(Value::Null)
            }
        }
        _ => json!({}),
    });
    set_snapshot("https://example.com/".to_string(), vec!["x".to_string()]);
    let mut cdp = connect_mock(&url);
    let out = press_cdp(&mut cdp, "Control+a, Enter", None).expect("press");
    drop(cdp);
    handle.join().unwrap();

    assert_eq!(out["status"], "pressed");
    assert_eq!(out["key"], "Control+a, Enter");
    assert_eq!(out["keys"], json!(["Control+a", "Enter"]));
    assert_eq!(out["url"], "https://example.com/");
    assert_eq!(out["snapshot_consumed"], true);
    assert!(lock_state().snapshot_url.is_none());
    let recorded = calls.lock().unwrap();
    let keys: Vec<&Value> = recorded
        .iter()
        .filter(|m| method_of(m) == "Input.dispatchKeyEvent")
        .collect();
    assert_eq!(keys.len(), 4);
    assert_eq!(keys[0]["params"]["type"], "keyDown");
    assert_eq!(keys[0]["params"]["key"], "a");
    assert_eq!(keys[0]["params"]["code"], "KeyA");
    assert_eq!(keys[0]["params"]["modifiers"], 2);
    assert!(keys[0]["params"].get("text").is_none(), "ctrl suppresses text");
    assert_eq!(keys[1]["params"]["type"], "keyUp");
    assert_eq!(keys[1]["params"]["modifiers"], 2);
    assert_eq!(keys[2]["params"]["key"], "Enter");
    assert_eq!(keys[2]["params"]["text"], "\r");
    assert_eq!(keys[2]["params"]["windowsVirtualKeyCode"], 13);
    assert_eq!(keys[3]["params"]["type"], "keyUp");
}

#[test]
fn press_with_ref_focuses_then_returns_completed_result() {
    let _guard = test_state_lock();
    clear_snapshot();
    let (url, calls, handle) = spawn_mock_cdp(|msg| match method_of(msg) {
        "Runtime.evaluate" => {
            let expr = expr_of(msg);
            if expr.contains("location.href") {
                page_info_reply("https://example.com/", "T")
            } else if expr.contains("/*hark:probe:0*/") {
                probe_reply(base_probe("input", "text"))
            } else if expr.contains("/*hark:focus:0*/") {
                eval_value(json!(true))
            } else {
                eval_value(Value::Null)
            }
        }
        "Input.dispatchKeyEvent" => json!({}),
        _ => json!({}),
    });
    set_snapshot("https://example.com/".to_string(), vec!["Search".to_string()]);
    let mut cdp = connect_mock(&url);
    let out = press_cdp(&mut cdp, "Enter", Some(0)).expect("press");
    drop(cdp);
    handle.join().unwrap();

    assert_eq!(out["status"], "filled", "Python contract: non-click completed status");
    assert_eq!(out["outcome"], "command_completed_unverified");
    assert_eq!(out["ref"], 0);
    assert_eq!(out["verification"]["dispatched"], true);
    assert_eq!(out["verification"]["key"], "Enter");
    assert_eq!(out["verification"]["keys"], json!(["Enter"]));
    assert_eq!(out["verification"]["url_changed"], false);
    assert_eq!(out["url"], "https://example.com/");
    assert_eq!(out["snapshot_consumed"], true);
    assert!(lock_state().snapshot_url.is_none());
    let recorded = calls.lock().unwrap();
    let focus_pos = recorded
        .iter()
        .position(|m| method_of(m) == "Runtime.evaluate" && expr_of(m).contains("/*hark:focus:0*/"))
        .expect("focus eval");
    let key_pos = recorded
        .iter()
        .position(|m| method_of(m) == "Input.dispatchKeyEvent")
        .expect("key event");
    assert!(focus_pos < key_pos, "focus happens before the key events");
    drop(recorded);
    assert_eq!(count_method(&calls, "Input.dispatchKeyEvent"), 2);
}

#[test]
fn select_over_mock_cdp_sets_option_value_and_confirms() {
    let _guard = test_state_lock();
    clear_snapshot();
    let (url, calls, handle) = spawn_mock_cdp(|msg| match method_of(msg) {
        "Runtime.evaluate" => {
            let expr = expr_of(msg);
            if expr.contains("location.href") {
                page_info_reply("https://example.com/", "T")
            } else if expr.contains("/*hark:probe:0*/") {
                probe_reply(base_probe("select", "select-one"))
            } else if expr.contains("/*hark:options:0*/") {
                eval_value(json!([
                    {"value": "th", "label": "Thailand", "disabled": false},
                    {"value": "jp", "label": "Japan", "disabled": false}
                ]))
            } else if expr.contains("/*hark:set-value:0*/") {
                eval_value(json!(true))
            } else if expr.contains("/*hark:value:0*/") {
                json!({"result": {"type": "string", "value": "jp"}})
            } else {
                eval_value(Value::Null)
            }
        }
        _ => json!({}),
    });
    set_snapshot("https://example.com/".to_string(), vec!["Country".to_string()]);
    let mut cdp = connect_mock(&url);
    let out = select_cdp(&mut cdp, 0, " japan ").expect("select");
    drop(cdp);
    handle.join().unwrap();

    assert_eq!(out["status"], "filled");
    assert_eq!(out["outcome"], "effect_confirmed");
    assert_eq!(out["verification"]["ok"], true);
    assert_eq!(out["verification"]["value"], "jp");
    assert_eq!(out["verification"]["label"], "Japan");
    assert_eq!(out["verification"]["requested"], "japan");
    assert_eq!(out["verification"]["value_observed"], true);
    assert!(out.get("snapshot_consumed").is_none());
    assert_eq!(lock_state().snapshot_live, vec![false]);
    let recorded = calls.lock().unwrap();
    let setv = recorded
        .iter()
        .find(|m| method_of(m) == "Runtime.evaluate" && expr_of(m).contains("/*hark:set-value:0*/"))
        .expect("set-value eval");
    assert!(expr_of(setv).contains("\"jp\""), "{}", expr_of(setv));
}

#[test]
fn select_rejects_empty_text_unknown_option_and_non_select() {
    let _guard = test_state_lock();
    clear_snapshot();
    let (url, calls, handle) = spawn_mock_cdp(|msg| match method_of(msg) {
        "Runtime.evaluate" => {
            let expr = expr_of(msg);
            if expr.contains("location.href") {
                page_info_reply("https://example.com/", "T")
            } else if expr.contains("/*hark:probe:0*/") {
                probe_reply(base_probe("select", "select-one"))
            } else if expr.contains("/*hark:options:0*/") {
                eval_value(json!([
                    {"value": "th", "label": "Thailand", "disabled": false},
                    {"value": "jp", "label": "Japan", "disabled": false}
                ]))
            } else {
                eval_value(Value::Null)
            }
        }
        _ => json!({}),
    });
    set_snapshot("https://example.com/".to_string(), vec!["Country".to_string()]);
    let mut cdp = connect_mock(&url);

    let out = select_cdp(&mut cdp, 0, "   ").expect("rejected");
    assert_eq!(
        out["error"],
        "browser select failed: BrowserActionRejected: text is required: the option label or value shown in the snapshot."
    );
    let out = select_cdp(&mut cdp, 0, "Narnia").expect("rejected");
    assert_eq!(
        out["error"],
        "browser select failed: BrowserActionRejected: no option matching 'Narnia'. Available: Thailand=th, Japan=jp."
    );
    assert_eq!(lock_state().snapshot_live, vec![true]);
    drop(cdp);
    handle.join().unwrap();
    assert_eq!(
        count_method(&calls, "Runtime.evaluate"),
        3,
        "empty text made no CDP call; the unknown-option probe made three evals"
    );

    // options list empty -> not a native select
    let (url2, calls2, handle2) = spawn_mock_cdp(|msg| match method_of(msg) {
        "Runtime.evaluate" => {
            let expr = expr_of(msg);
            if expr.contains("location.href") {
                page_info_reply("https://example.com/", "T")
            } else if expr.contains("/*hark:probe:0*/") {
                probe_reply(base_probe("div", ""))
            } else if expr.contains("/*hark:options:0*/") {
                eval_value(json!([]))
            } else {
                eval_value(Value::Null)
            }
        }
        _ => json!({}),
    });
    set_snapshot("https://example.com/".to_string(), vec!["Custom".to_string()]);
    let mut cdp2 = connect_mock(&url2);
    let out = select_cdp(&mut cdp2, 0, "x").expect("rejected");
    assert_eq!(
        out["error"],
        "browser select failed: BrowserActionRejected: ref does not point to a native <select> with options. Use fill for text inputs or click for checkboxes, radios, and custom dropdowns."
    );
    drop(cdp2);
    handle2.join().unwrap();
    assert_eq!(count_method(&calls2, "Input.dispatchMouseEvent"), 0);
}

#[test]
fn check_over_mock_cdp_clicks_only_when_state_differs() {
    let _guard = test_state_lock();
    clear_snapshot();
    let checked_state = Arc::new(AtomicUsize::new(0));
    let checked_handler = checked_state.clone();
    let (url, calls, handle) = spawn_mock_cdp(move |msg| match method_of(msg) {
        "Runtime.evaluate" => {
            let expr = expr_of(msg);
            if expr.contains("location.href") {
                page_info_reply("https://example.com/", "T")
            } else if expr.contains("/*hark:probe:0*/") {
                let mut probe = base_probe("input", "checkbox");
                probe["checked"] = json!(checked_handler.load(Ordering::SeqCst) > 0);
                probe_reply(probe)
            } else {
                eval_value(Value::Null)
            }
        }
        "Input.dispatchMouseEvent" => {
            if msg["params"]["type"] == "mouseReleased" {
                checked_handler.store(1, Ordering::SeqCst);
            }
            json!({})
        }
        _ => json!({}),
    });
    set_snapshot("https://example.com/".to_string(), vec!["Agree".to_string()]);
    let mut cdp = connect_mock(&url);
    let out = check_cdp(&mut cdp, 0, "true").expect("check");
    drop(cdp);
    handle.join().unwrap();

    assert_eq!(out["status"], "filled");
    assert_eq!(out["outcome"], "effect_confirmed");
    assert_eq!(out["verification"]["ok"], true);
    assert_eq!(out["verification"]["checked"], true);
    assert_eq!(out["verification"]["type"], "checkbox");
    assert_eq!(out["verification"]["requested"], true);
    assert_eq!(out["verification"]["value_observed"], true);
    assert!(out.get("snapshot_consumed").is_none());
    assert_eq!(lock_state().snapshot_live, vec![false]);
    assert_eq!(count_method(&calls, "Input.dispatchMouseEvent"), 3);

    // already checked + wanted true -> no click dispatched
    clear_snapshot();
    let (url2, calls2, handle2) = spawn_mock_cdp(|msg| match method_of(msg) {
        "Runtime.evaluate" => {
            let expr = expr_of(msg);
            if expr.contains("location.href") {
                page_info_reply("https://example.com/", "T")
            } else if expr.contains("/*hark:probe:0*/") {
                let mut probe = base_probe("input", "checkbox");
                probe["checked"] = json!(true);
                probe_reply(probe)
            } else {
                eval_value(Value::Null)
            }
        }
        _ => json!({}),
    });
    set_snapshot("https://example.com/".to_string(), vec!["Agree".to_string()]);
    let mut cdp2 = connect_mock(&url2);
    let out = check_cdp(&mut cdp2, 0, "checked").expect("check");
    drop(cdp2);
    handle2.join().unwrap();
    assert_eq!(out["outcome"], "effect_confirmed");
    assert_eq!(out["verification"]["checked"], true);
    assert_eq!(count_method(&calls2, "Input.dispatchMouseEvent"), 0);

    // invalid text / radio uncheck / disabled are rejected
    let (url3, calls3, handle3) = spawn_mock_cdp(|msg| match method_of(msg) {
        "Runtime.evaluate" => {
            let expr = expr_of(msg);
            if expr.contains("location.href") {
                page_info_reply("https://example.com/", "T")
            } else if expr.contains("/*hark:probe:0*/") {
                probe_reply(base_probe("input", "radio"))
            } else {
                eval_value(Value::Null)
            }
        }
        _ => json!({}),
    });
    set_snapshot("https://example.com/".to_string(), vec!["One".to_string()]);
    let mut cdp3 = connect_mock(&url3);
    let out = check_cdp(&mut cdp3, 0, "maybe").expect("rejected");
    assert_eq!(
        out["error"],
        "browser check failed: BrowserActionRejected: text must be 'true' or 'false' (the desired checked state)."
    );
    let out = check_cdp(&mut cdp3, 0, "false").expect("rejected");
    assert_eq!(
        out["error"],
        "browser check failed: BrowserActionRejected: a radio cannot be unchecked directly; check another radio in the same group instead."
    );
    drop(cdp3);
    handle3.join().unwrap();
    assert_eq!(count_method(&calls3, "Input.dispatchMouseEvent"), 0);
}

#[test]
fn hover_over_mock_cdp_moves_mouse_and_keeps_snapshot() {
    let _guard = test_state_lock();
    clear_snapshot();
    let (url, calls, handle) = spawn_mock_cdp(|msg| match method_of(msg) {
        "Runtime.evaluate" => {
            let expr = expr_of(msg);
            if expr.contains("location.href") {
                page_info_reply("https://example.com/", "T")
            } else if expr.contains("/*hark:probe:0*/") {
                probe_reply(base_probe("button", ""))
            } else {
                eval_value(Value::Null)
            }
        }
        "Input.dispatchMouseEvent" => json!({}),
        _ => json!({}),
    });
    set_snapshot("https://example.com/".to_string(), vec!["Menu".to_string()]);
    let mut cdp = connect_mock(&url);
    let out = hover_cdp(&mut cdp, 0).expect("hover");
    drop(cdp);
    handle.join().unwrap();

    assert_eq!(out["status"], "filled");
    assert_eq!(out["outcome"], "command_completed_unverified");
    assert_eq!(out["ref"], 0);
    assert_eq!(out["verification"]["dispatched"], true);
    assert_eq!(out["verification"]["target_visible"], true);
    assert_eq!(out["verification"]["observable_change"], false);
    assert_eq!(out["url"], "https://example.com/");
    assert!(out.get("snapshot_consumed").is_none(), "hover is a reveal, not a mutation");
    assert_eq!(lock_state().snapshot_url.as_deref(), Some("https://example.com/"));
    assert_eq!(lock_state().snapshot_live, vec![true]);
    let recorded = calls.lock().unwrap();
    let mouse: Vec<&Value> = recorded
        .iter()
        .filter(|m| method_of(m) == "Input.dispatchMouseEvent")
        .collect();
    assert_eq!(mouse.len(), 1);
    assert_eq!(mouse[0]["params"]["type"], "mouseMoved");
    assert_eq!(mouse[0]["params"]["x"], 50.0);
    assert_eq!(mouse[0]["params"]["y"], 40.0);
}

#[test]
fn drag_over_mock_cdp_presses_moves_and_releases() {
    let _guard = test_state_lock();
    clear_snapshot();
    let (url, calls, handle) = spawn_mock_cdp(|msg| match method_of(msg) {
        "Runtime.evaluate" => {
            let expr = expr_of(msg);
            if expr.contains("location.href") {
                page_info_reply("https://example.com/", "T")
            } else if expr.contains("/*hark:probe:0*/") {
                let mut p = base_probe("div", "");
                p["x"] = json!(10.0);
                p["y"] = json!(20.0);
                probe_reply(p)
            } else if expr.contains("/*hark:probe:1*/") {
                let mut p = base_probe("div", "");
                p["x"] = json!(110.0);
                p["y"] = json!(20.0);
                probe_reply(p)
            } else {
                eval_value(Value::Null)
            }
        }
        "Input.dispatchMouseEvent" => json!({}),
        _ => json!({}),
    });
    set_snapshot("https://example.com/".to_string(), vec!["Card".to_string(), "Drop".to_string()]);
    let mut cdp = connect_mock(&url);
    let out = drag_cdp(&mut cdp, 0, 1).expect("drag");
    drop(cdp);
    handle.join().unwrap();

    assert_eq!(out["status"], "filled");
    assert_eq!(out["outcome"], "command_completed_unverified");
    assert_eq!(out["ref"], 0);
    assert_eq!(out["verification"]["dispatched"], true);
    assert_eq!(out["verification"]["target_ref"], 1);
    assert_eq!(out["verification"]["url_changed"], false);
    assert_eq!(out["verification"]["observable_change"], false);
    assert_eq!(out["url"], "https://example.com/");
    assert_eq!(out["snapshot_consumed"], true);
    assert!(lock_state().snapshot_url.is_none());
    let recorded = calls.lock().unwrap();
    let mouse: Vec<&Value> = recorded
        .iter()
        .filter(|m| method_of(m) == "Input.dispatchMouseEvent")
        .collect();
    // move to src, press, 12 move steps, release
    assert_eq!(mouse.len(), 15);
    assert_eq!(mouse[0]["params"]["type"], "mouseMoved");
    assert_eq!(mouse[0]["params"]["buttons"], 0);
    assert_eq!(mouse[1]["params"]["type"], "mousePressed");
    assert_eq!(mouse[1]["params"]["x"], 10.0);
    assert_eq!(mouse[1]["params"]["y"], 20.0);
    for step in &mouse[2..14] {
        assert_eq!(step["params"]["type"], "mouseMoved");
        assert_eq!(step["params"]["buttons"], 1);
    }
    assert_eq!(mouse[13]["params"]["x"], 110.0);
    assert_eq!(mouse[14]["params"]["type"], "mouseReleased");
    assert_eq!(mouse[14]["params"]["x"], 110.0);
    assert_eq!(mouse[14]["params"]["y"], 20.0);
    drop(recorded);

    // same ref for source and target -> rejected before any dispatch
    let (url2, calls2, handle2) = spawn_mock_cdp(|msg| match method_of(msg) {
        "Runtime.evaluate" => {
            let expr = expr_of(msg);
            if expr.contains("location.href") {
                page_info_reply("https://example.com/", "T")
            } else if expr.contains("/*hark:probe:0*/") {
                probe_reply(base_probe("div", ""))
            } else {
                eval_value(Value::Null)
            }
        }
        _ => json!({}),
    });
    set_snapshot("https://example.com/".to_string(), vec!["Card".to_string()]);
    let mut cdp2 = connect_mock(&url2);
    let out = drag_cdp(&mut cdp2, 0, 0).expect("rejected");
    assert_eq!(out["code"], "browser_action_rejected_before_dispatch");
    assert_eq!(
        out["error"],
        "browser drag failed: BrowserActionRejected: source and target refs are the same element."
    );
    assert_eq!(lock_state().snapshot_live, vec![true]);
    drop(cdp2);
    handle2.join().unwrap();
    assert_eq!(count_method(&calls2, "Input.dispatchMouseEvent"), 0);
}

#[test]
fn upload_over_mock_cdp_sets_files_and_confirms() {
    let _guard = test_state_lock();
    clear_snapshot();
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("target")
        .join("tmp")
        .join(unique_scratch_name());
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let file = dir.join("report.txt");
    std::fs::write(&file, b"hi").expect("write file");
    let file_str = file.to_string_lossy().to_string();

    let (url, calls, handle) = spawn_mock_cdp(|msg| match method_of(msg) {
        "Runtime.evaluate" => {
            let expr = expr_of(msg);
            if expr.contains("location.href") {
                page_info_reply("https://example.com/", "T")
            } else if expr.contains("/*hark:probe:0*/") {
                let mut p = base_probe("input", "file");
                p["visible"] = json!(false);
                p["width"] = json!(0.0);
                p["height"] = json!(0.0);
                probe_reply(p)
            } else if expr.contains("/*hark:upload-kind:0*/") {
                json!({"result": {"type": "string", "value": "input|file||multi|image/*"}})
            } else if expr.contains("/*hark:files:0*/") {
                eval_value(json!(["report.txt"]))
            } else {
                eval_value(Value::Null)
            }
        }
        "DOM.getDocument" => json!({"root": {"nodeId": 1}}),
        "DOM.querySelector" => json!({"nodeId": 7}),
        "DOM.setFileInputFiles" => json!({}),
        _ => json!({}),
    });
    set_snapshot("https://example.com/".to_string(), vec!["Attach".to_string()]);
    let mut cdp = connect_mock(&url);
    let out = upload_cdp(&mut cdp, 0, Some(&json!(file_str))).expect("upload");
    drop(cdp);
    handle.join().unwrap();

    assert_eq!(out["status"], "filled");
    assert_eq!(out["outcome"], "effect_confirmed");
    assert_eq!(out["verification"]["ok"], true);
    assert_eq!(out["verification"]["files"], json!(["report.txt"]));
    assert_eq!(out["verification"]["requested"], json!(["report.txt"]));
    assert_eq!(out["verification"]["accept"], "image/*");
    assert_eq!(out["verification"]["multiple"], true);
    assert_eq!(out["verification"]["value_observed"], true);
    assert!(out.get("snapshot_consumed").is_none());
    assert_eq!(lock_state().snapshot_live, vec![false]);
    let recorded = calls.lock().unwrap();
    let setf = recorded
        .iter()
        .find(|m| method_of(m) == "DOM.setFileInputFiles")
        .expect("setFileInputFiles");
    assert_eq!(setf["params"]["files"], json!([file_str]));
    assert_eq!(setf["params"]["nodeId"], 7);
    let q = recorded
        .iter()
        .find(|m| method_of(m) == "DOM.querySelector")
        .expect("querySelector");
    assert_eq!(q["params"]["selector"], "[data-hark-ref=\"0\"]");
    assert_eq!(q["params"]["nodeId"], 1);
    drop(recorded);
    let _ = std::fs::remove_dir_all(&dir);

    // non-absolute path, missing file and a non-file ref are rejected before dispatch
    let (url2, calls2, handle2) = spawn_mock_cdp(|msg| match method_of(msg) {
        "Runtime.evaluate" => {
            let expr = expr_of(msg);
            if expr.contains("location.href") {
                page_info_reply("https://example.com/", "T")
            } else if expr.contains("/*hark:probe:0*/") {
                probe_reply(base_probe("input", "file"))
            } else if expr.contains("/*hark:upload-kind:0*/") {
                json!({"result": {"type": "string", "value": "input|file||"}})
            } else {
                eval_value(Value::Null)
            }
        }
        _ => json!({}),
    });
    set_snapshot("https://example.com/".to_string(), vec!["Attach".to_string()]);
    let mut cdp2 = connect_mock(&url2);
    let out = upload_cdp(&mut cdp2, 0, Some(&json!("relative/a.txt"))).expect("rejected");
    assert_eq!(
        out["error"],
        "browser upload failed: BrowserActionRejected: file path must be absolute: 'relative/a.txt'. Resolve it first (for example with files action='list')."
    );
    let missing = dir.join("missing.txt").to_string_lossy().to_string();
    let out = upload_cdp(&mut cdp2, 0, Some(&json!(missing))).expect("rejected");
    assert_eq!(
        out["error"],
        format!(
            "browser upload failed: BrowserActionRejected: file path does not exist or is not a file: {missing}."
        )
    );
    let out = upload_cdp(&mut cdp2, 0, Some(&json!(""))).expect("rejected");
    assert_eq!(
        out["error"],
        "browser upload failed: BrowserActionRejected: text is required: a local file path (comma-separate paths, or pass a list, for multiple files)."
    );
    let out = upload_cdp(&mut cdp2, 0, Some(&json!("C:/a.txt, C:/b.txt"))).expect("rejected");
    assert_eq!(
        out["error"],
        "browser upload failed: BrowserActionRejected: this file input accepts a single file, but 2 paths were given. Pass one path or use a multiple file input."
    );
    assert_eq!(lock_state().snapshot_live, vec![true]);
    drop(cdp2);
    handle2.join().unwrap();
    assert_eq!(count_method(&calls2, "DOM.setFileInputFiles"), 0);
}

#[test]
fn close_detaches_local_session_without_touching_the_browser() {
    let _guard = test_state_lock();
    set_snapshot("https://example.com/".to_string(), vec!["Go".to_string()]);
    set_active(Some("A".to_string()));
    let out = Browser.call(&json!({"action": "close"})).unwrap();
    assert_eq!(out["status"], "closed");
    assert_eq!(out["driver"], "cdp");
    assert!(lock_state().snapshot_url.is_none());
    assert!(lock_state().snapshot_live.is_empty());
    assert!(current_active().is_none());
}

// --- PowerShell HTTP bridge against a local mock /json/list ---

#[cfg(windows)]
#[test]
fn http_bridge_lists_page_targets_from_local_server() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let req = read_http_request(&mut stream);
        assert!(req.starts_with("GET /json/list HTTP/1.1"), "{req}");
        let body = r#"[{"id":"A","type":"page","url":"https://example.com","title":"Example","webSocketDebuggerUrl":"ws://127.0.0.1:1/devtools/page/A"},{"id":"S","type":"service_worker","url":"https://example.com/sw.js","title":"sw"}]"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(resp.as_bytes()).unwrap();
        let _ = stream.flush();
        std::thread::sleep(Duration::from_millis(100));
    });
    let base = format!("http://127.0.0.1:{port}");
    let targets = list_targets(&base).expect("list targets");
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0]["id"], "A");
    let rows = tab_rows(&targets);
    assert_eq!(rows[0]["url"], "https://example.com");
    assert_eq!(rows[0]["title"], "Example");
    assert_eq!(resolve_active_id(&rows, None), "A");
    handle.join().unwrap();
}

#[cfg(windows)]
#[test]
fn http_bridge_put_new_tab_and_error_path() {
    // PUT /json/new?<url> (Chrome requires PUT for /json/new)
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let req = read_http_request(&mut stream);
        assert!(
            req.starts_with("PUT /json/new?https://example.com/a%20b HTTP/1.1"),
            "{req}"
        );
        let body = r#"{"id":"NEW1","type":"page","url":"https://example.com/a%20b","title":"New","webSocketDebuggerUrl":"ws://127.0.0.1:1/devtools/page/NEW1"}"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(resp.as_bytes()).unwrap();
        let _ = stream.flush();
        std::thread::sleep(Duration::from_millis(100));
    });
    let base = format!("http://127.0.0.1:{port}");
    let body = http_request("PUT", &new_tab_endpoint(&base, "https://example.com/a b")).expect("put");
    let v: Value = serde_json::from_str(body.trim()).unwrap();
    assert_eq!(v["id"], "NEW1");
    handle.join().unwrap();

    // a non-2xx answer becomes an Err with PowerShell's message, never a fake success
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let _ = read_http_request(&mut stream);
        let resp = "HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\nConnection: close\r\n\r\nnot found";
        stream.write_all(resp.as_bytes()).unwrap();
        let _ = stream.flush();
        std::thread::sleep(Duration::from_millis(100));
    });
    let base = format!("http://127.0.0.1:{port}");
    let err = list_targets(&base).expect_err("404 must be an error");
    assert!(!err.trim().is_empty(), "{err}");
    handle.join().unwrap();
}

// --- live (ignored): needs the user's browser with remote debugging on 9222 ---

#[test]
#[ignore = "needs a Chromium-family browser listening on HARK_BROWSER_CDP_URL"]
fn tabs_live_lists_pages() {
    let out = Browser.call(&json!({"action": "tabs"})).unwrap();
    assert!(out.get("error").is_none(), "{out}");
    assert_eq!(out["status"], "ok");
    assert_eq!(out["driver"], "cdp");
    let tabs = out["tabs"].as_array().expect("tabs");
    assert_eq!(out["count"].as_u64().unwrap() as usize, tabs.len());
}

#[test]
fn ref_arg_accepts_integers_and_at_e_identifiers() {
    assert_eq!(ref_arg(Some(&json!(0))), Some(0));
    assert_eq!(ref_arg(Some(&json!("12"))), Some(12));
    assert_eq!(ref_arg(Some(&json!("@e0"))), Some(0));
    assert_eq!(ref_arg(Some(&json!("@E14"))), Some(14));
    assert_eq!(ref_arg(Some(&json!("e7"))), Some(7));
    assert_eq!(ref_arg(Some(&json!("@e"))), None);
    assert_eq!(ref_arg(Some(&json!("@e-1"))), None);
    assert_eq!(ref_arg(Some(&json!("button"))), None);
}

#[test]
fn parse_ax_tree_rows_extracts_shadow_dom_interactive_nodes_and_dedups() {
    let ax = json!({
        "nodes": [
            {"ignored": true, "role": {"value": "button"}, "name": {"value": "Hidden"}, "backendDOMNodeId": 10},
            {"ignored": false, "role": {"value": "StaticText"}, "name": {"value": "Hello"}, "backendDOMNodeId": 11},
            {"ignored": false, "role": {"value": "button"}, "name": {"value": "Submit"}, "backendDOMNodeId": 12},
            {"ignored": false, "role": {"value": "searchbox"}, "name": {"value": "Search YouTube"}, "backendDOMNodeId": 42},
            {"ignored": false, "role": {"value": "menuitem"}, "name": {"value": "Download"}, "backendDOMNodeId": 99}
        ]
    });
    let existing: std::collections::HashSet<String> = ["submit".to_string()].into_iter().collect();
    let rows = parse_ax_tree_rows(&ax, 3, 10, &existing);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].0["ref"], 3);
    assert_eq!(rows[0].0["eid"], "@e3");
    assert_eq!(rows[0].0["tag"], "searchbox");
    assert_eq!(rows[0].0["name"], "Search YouTube");
    assert_eq!(rows[0].0["source"], "ax");
    assert_eq!(rows[0].1, 42);
    assert_eq!(rows[1].0["ref"], 4);
    assert_eq!(rows[1].0["eid"], "@e4");
    assert_eq!(rows[1].1, 99);
}
