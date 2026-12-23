//! Prints whether the three checks pass and exits 0 only when all of them do.
//!
//! Checks: `load_routes`, `load_settings`, `load_catalog` against the fixtures.

fn main() {
    hark_core::win32_native::ensure_per_monitor_dpi();

    // The differential-test seam: run one tool handler with JSON args and print
    // the result. Kept tiny so scripts/handler_parity.py can compare Rust and Python.
    if let Some(pos) = std::env::args().position(|a| a == "--call") {
        let mut rest = std::env::args().skip(pos + 1);
        let name = rest.next().expect("usage: hark-core --call <tool> '<json args>'");
        let raw = rest.collect::<Vec<_>>().join(" ");
        let args: serde_json::Value =
            serde_json::from_str(&raw).expect("--call args must be a JSON object");
        match hark_core::tools::dispatch(&name, &args) {
            Ok(value) => println!("{}", serde_json::to_string(&value).expect("serialize result")),
            Err(err) => {
                eprintln!("{err}");
                std::process::exit(2);
            }
        }
        return;
    }

    if std::env::args().any(|a| a == "--emit-catalog") {
        let cat = hark_core::tools::catalog();
        println!("{}", serde_json::to_string_pretty(&cat).expect("catalog json"));
        return;
    }
    if std::env::args().any(|a| a == "--emit-policy") {
        println!("{}", hark_core::tools::policy_text());
        return;
    }
    if std::env::args().any(|a| a == "--mcp" || a == "mcp") {
        if let Err(err) = hark_core::mcp::serve_stdio() {
            eprintln!("harkos-mcp error: {err}");
            std::process::exit(1);
        }
        return;
    }
    if let Some(pos) = std::env::args().position(|a| a == "--bench-tools") {
        let runs: usize = std::env::args()
            .nth(pos + 1)
            .and_then(|s| s.parse::<usize>().ok())
            .unwrap_or(3)
            .clamp(1, 20);
        run_bench_tools(runs);
        return;
    }

    #[cfg(all(windows, feature = "pipe"))]
    if std::env::args().any(|a| a == "--serve") {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        println!("serving on {}", hark_core::pipe::PIPE_NAME);
        rt.block_on(hark_core::pipe::serve()).expect("pipe server");
        return;
    }

    let dir = hark_core::contracts_dir();
    let routes = hark_core::contracts::load_routes(&dir);
    let settings = hark_core::contracts::load_settings(&dir);
    let catalog = hark_core::contracts::load_catalog(&dir);

    let mut ok = true;
    match &routes {
        Ok(r) => println!(
            "routes api={} static={} total={} tools={}",
            r.api_count, r.static_count, r.total_count, r.tool_count
        ),
        Err(e) => {
            ok = false;
            println!("routes ERROR {e}");
        }
    }
    match &settings {
        Ok(s) => println!(
            "settings keys={} writable_all={} enum_groups={}",
            s.keys.len(),
            s.writable_is_all_default_keys,
            s.enum_settings.len()
        ),
        Err(e) => {
            ok = false;
            println!("settings ERROR {e}");
        }
    }
    match &catalog {
        Ok(c) => println!("catalog tools={} routes={}", c.tool_count, c.route_count),
        Err(e) => {
            ok = false;
            println!("catalog ERROR {e}");
        }
    }

    if ok {
        println!("CONTRACTS OK dir={}", dir.display());
    } else {
        println!("CONTRACTS FAILED dir={}", dir.display());
        std::process::exit(1);
    }
}

fn run_bench_tools(runs: usize) {
    let scratch = std::env::temp_dir().join(format!("hark-bench-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    let _ = std::fs::create_dir_all(&scratch);
    std::env::set_var("HARK_HOME", &scratch);

    let catalog_chars = hark_core::tools::catalog_chars();
    let policy_chars = hark_core::tools::policy_text().chars().count();
    let tool_count = hark_core::tools::all().len();

    let cases: Vec<(&str, serde_json::Value)> = vec![
        ("screen", serde_json::json!({"action": "time"})),
        ("screen", serde_json::json!({"action": "window"})),
        ("screen", serde_json::json!({"action": "list_windows"})),
        ("screen", serde_json::json!({"action": "system"})),
        ("look", serde_json::json!({"mode": "desktop"})),
        ("files", serde_json::json!({"action": "read", "path": "Cargo.toml", "limit": 20})),
        ("shell", serde_json::json!({"command": "echo hark-bench", "shell": "cmd"})),
        ("remember", serde_json::json!({"text": "Bench preference: concise Thai replies", "type": "preference"})),
        ("recall_memory", serde_json::json!({"query": "concise Thai replies", "limit": 5})),
        ("dictate", serde_json::json!({"action": "dictionary_list"})),
        ("set_timer", serde_json::json!({"action": "list"})),
        ("self_inspect", serde_json::json!({"action": "status"})),
        ("act", serde_json::json!({"action": "apps"})),
    ];

    let mut rows: Vec<hark_core::metrics::ToolMetric> = Vec::with_capacity(cases.len() * runs);
    for (tool, args) in &cases {
        let action = args
            .get("action")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        for _ in 0..runs {
            let started = std::time::Instant::now();
            let (output, ok) = match hark_core::tools::dispatch(tool, args) {
                Ok(v) => {
                    let is_err = v.get("error").is_some()
                        || v.get("ok").and_then(|b| b.as_bool()) == Some(false)
                        || v.get("refused").and_then(|b| b.as_bool()) == Some(true);
                    (v, !is_err)
                }
                Err(e) => (serde_json::json!({"error": e}), false),
            };
            let duration_ms = started.elapsed().as_millis() as u64;
            let output_chars = serde_json::to_string(&output)
                .map(|s| s.chars().count())
                .unwrap_or(0);
            let error_kind = if ok {
                None
            } else {
                hark_core::metrics::extract_error_kind(&output)
            };
            rows.push(hark_core::metrics::ToolMetric {
                ts: hark_core::now_iso_utc(),
                tool: (*tool).to_string(),
                action: action.clone(),
                source: "bench".to_string(),
                duration_ms,
                ok,
                error_kind,
                output_chars,
                clocks: None,
                verified: output.get("verified").and_then(|v| v.as_bool()),
                via: output.get("via").and_then(|v| v.as_str()).map(|s| hark_core::cap_chars(s, 40)),
                args_keys: None,
            });
        }
    }

    let _ = std::fs::remove_dir_all(&scratch);
    let report = serde_json::json!({
        "schema": {
            "tool_count": tool_count,
            "catalog_chars": catalog_chars,
            "policy_chars": policy_chars,
            "est_prompt_tokens": (catalog_chars + policy_chars) / 4,
        },
        "summary": hark_core::metrics::summarize_rows(&rows),
    });
    println!("{}", serde_json::to_string(&report).expect("bench json"));
}
