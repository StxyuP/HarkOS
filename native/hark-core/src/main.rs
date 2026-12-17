//! Prints whether the three checks pass and exits 0 only when all of them do.
//!
//! Checks: `load_routes`, `load_settings`, `load_catalog` against the fixtures.

fn main() {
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
