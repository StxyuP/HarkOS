//! Prints whether the three checks pass and exits 0 only when all of them do.
//!
//! Checks: `load_routes`, `load_settings`, `load_catalog` against the fixtures.

fn main() {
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
