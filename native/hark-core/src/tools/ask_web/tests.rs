use super::*;
use std::net::{IpAddr, Ipv4Addr};

    use crate::tools::Tool;

    #[test]
    fn missing_query_and_url_returns_missing_arg_payload() {
        let out = AskWeb.call(&json!({})).unwrap();
        assert_eq!(out["error"], "query or url is required.");
        assert_eq!(out["code"], "missing_arg");

        let blank = AskWeb.call(&json!({"query": "   ", "url": "  "})).unwrap();
        assert_eq!(blank["code"], "missing_arg");

        let nulls = AskWeb.call(&json!({"query": null, "url": null})).unwrap();
        assert_eq!(nulls["code"], "missing_arg");
    }

    const SAMPLE_LITE_HTML: &str = r#"<html><body>
<a rel="nofollow" href="/l/?uddg=https%3A%2F%2Fexample.com%2Fa%3Fx%3D1%26y%3D2&amp;rut=x" class='result-link'><b>First</b> &amp; best</a>
<table><tr><td class='result-snippet'>  Snippet <b>one</b> &mdash; here  </td></tr></table>
<a rel="nofollow" href="https://second.example/page" class='result-link'>Second</a>
<td class='result-snippet'>Two &amp; more</td>
<a href="https://no-snippet.example/" class='result-link'>Third</a>
<td class='result-snippet'>   </td>
<a class='result-link' href="https://wrong-order.example/">Wrong order</a>
<td class='result-snippet'>Should not appear</td>
</body></html>"#;

    #[test]
    fn query_only_search_builds_snippet_answer_without_llm() {
        // The exact listing Python builds before its (unavailable) LLM call.
        let hits = parse_search_html(SAMPLE_LITE_HTML, SEARCH_LIMIT);
        let out = shape_search_result(&hits);
        let expected = concat!(
            "- First  & best: Snippet  one  — here (https://example.com/a?x=1&y=2)\n",
            "- Second: Two & more (https://second.example/page)"
        );
        assert_eq!(out["answer"], expected);
        assert_eq!(
            out["sources"],
            json!(["https://example.com/a?x=1&y=2", "https://second.example/page"])
        );
        assert_eq!(out["model"], "");
        assert_eq!(out["via"], "search");
        assert!(out.get("error").is_none(), "{out}");
    }

    #[test]
    fn parse_search_html_matches_python_lite_regexes() {
        assert_eq!(
            parse_search_html(SAMPLE_LITE_HTML, SEARCH_LIMIT),
            vec![
                SearchHit {
                    title: "First  & best".to_string(),
                    url: "https://example.com/a?x=1&y=2".to_string(),
                    snippet: "Snippet  one  — here".to_string(),
                },
                SearchHit {
                    title: "Second".to_string(),
                    url: "https://second.example/page".to_string(),
                    snippet: "Two & more".to_string(),
                },
            ]
        );
        assert!(parse_search_html("<html>no results here</html>", SEARCH_LIMIT).is_empty());
    }

    #[test]
    fn parse_search_html_honours_limit_and_snippet_cap() {
        let mut html = String::new();
        for i in 0..8 {
            html.push_str("<a href=\"");
            html.push_str(&format!("https://example.com/{i}"));
            html.push_str("\" class='result-link'>Title ");
            html.push_str(&i.to_string());
            html.push_str("</a>\n<td class='result-snippet'>");
            html.push_str(&"x".repeat(SNIPPET_MAX_CHARS + 50));
            html.push_str("</td>\n");
        }
        let hits = parse_search_html(&html, SEARCH_LIMIT);
        assert_eq!(hits.len(), SEARCH_LIMIT);
        assert_eq!(hits[0].url, "https://example.com/0");
        assert_eq!(hits[0].snippet.chars().count(), SNIPPET_MAX_CHARS);
        assert_eq!(hits[5].url, "https://example.com/5");
        assert_eq!(parse_search_html(&html, 2).len(), 2);
    }

    #[test]
    fn percent_encode_query_matches_python_quote() {
        assert_eq!(percent_encode_query("weather in Bangkok"), "weather%20in%20Bangkok");
        assert_eq!(percent_encode_query("a/b?c=1&d"), "a/b%3Fc%3D1%26d");
        assert_eq!(percent_encode_query("~._-AZ09"), "~._-AZ09");
        assert_eq!(
            percent_encode_query("กรุงเทพ"),
            "%E0%B8%81%E0%B8%A3%E0%B8%B8%E0%B8%87%E0%B9%80%E0%B8%97%E0%B8%9E"
        );
    }

    #[test]
    fn percent_decode_component_matches_python_unquote() {
        assert_eq!(
            percent_decode_component("https%3A%2F%2Fexample.com%2Fa%3Fx%3D1%26y%3D2"),
            "https://example.com/a?x=1&y=2"
        );
        assert_eq!(percent_decode_component("%e0%b8%81"), "ก");
        assert_eq!(percent_decode_component("a+b%2Bc%ZZ%"), "a+b+c%ZZ%");
        assert_eq!(percent_decode_component("%FF"), "\u{FFFD}");
    }

    #[test]
    fn plain_fragment_matches_python_plain() {
        assert_eq!(plain_fragment("  <b>First</b> &amp; best  "), "First  & best");
        assert_eq!(plain_fragment("a &lt;b&gt; c"), "a <b> c");
        assert_eq!(plain_fragment("<> x"), "<> x");
        assert_eq!(plain_fragment("a<!-- c -->b"), "a b");
    }

    #[test]
    fn shape_search_result_caps_sources_and_reports_no_results() {
        let hits: Vec<SearchHit> = (0..5)
            .map(|i| SearchHit {
                title: format!("T{i}"),
                url: format!("https://example.com/{i}"),
                snippet: format!("S{i}"),
            })
            .collect();
        let out = shape_search_result(&hits);
        assert_eq!(
            out["sources"],
            json!(["https://example.com/0", "https://example.com/1", "https://example.com/2"])
        );
        assert_eq!(out["answer"].as_str().unwrap().lines().count(), 5);
        assert_eq!(
            shape_search_result(&[]),
            json!({"error": "Web lookup failed: no results"})
        );
    }

    #[test]
    fn query_caps_and_payload_follow_python() {
        let long = "x".repeat(900);
        let mut padded = String::from("  ");
        padded.push_str(&long);
        padded.push_str("  ");
        assert_eq!(
            query_arg(&json!({"query": padded})).chars().count(),
            QUERY_MAX_CHARS
        );
        assert!(query_arg(&json!({"query": null})).is_empty());
        let thai = query_arg(&json!({"query": "ก".repeat(400)}));
        assert_eq!(thai.chars().count(), 400);
        assert_eq!(
            cap_chars(&thai, SEARCH_QUERY_MAX_CHARS).chars().count(),
            SEARCH_QUERY_MAX_CHARS
        );
        let url = format!(
            "{}{}",
            SEARCH_ENDPOINT,
            percent_encode_query(&cap_chars(&thai, SEARCH_QUERY_MAX_CHARS))
        );
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join("tmp");
        let payload = search_payload(&dir, &url);
        assert_eq!(payload["url"], url);
        assert_eq!(payload["method"], "Post");
        assert_eq!(payload["user_agent"], SEARCH_USER_AGENT);
        assert_eq!(
            payload["body_file"].as_str().unwrap(),
            dir.join("search-body.bin").to_string_lossy().as_ref()
        );
        // The query lives only in args.json, never in the PowerShell script.
        assert!(!FETCH_PS.contains("duckduckgo"), "{FETCH_PS}");
        assert!(FETCH_PS.contains("Get-Content -Raw -Encoding UTF8 $ArgFile"));
    }

    #[test]
    fn normalize_http_url_matches_python_rules() {
        assert_eq!(
            normalize_http_url("example.com/notes").unwrap(),
            "https://example.com/notes"
        );
        assert_eq!(
            normalize_http_url("  https://example.com/a?b=1  ").unwrap(),
            "https://example.com/a?b=1"
        );
        assert_eq!(
            normalize_http_url("http://example.com:8080/x").unwrap(),
            "http://example.com:8080/x"
        );
        assert!(normalize_http_url("").unwrap_err().contains("open needs an http(s) url."));
        assert!(normalize_http_url("   ").unwrap_err().contains("open needs an http(s) url."));
        assert!(normalize_http_url("example.com\nx").is_err());
        assert!(normalize_http_url("localhost").is_err());
        assert!(normalize_http_url("not a url").is_err());
        assert!(normalize_http_url("http://").is_err());
        assert!(normalize_http_url("https:///path").is_err());
        let js = normalize_http_url("javascript:alert(1)").unwrap_err();
        assert!(js.contains("scheme 'javascript:' is not allowed"), "{js}");
        let file = normalize_http_url("file:///etc/passwd").unwrap_err();
        assert!(file.contains("scheme 'file:' is not allowed"), "{file}");
        // Python's scheme regex swallows a dotted bare host with a port.
        let dotted = normalize_http_url("example.com:8080").unwrap_err();
        assert!(dotted.contains("scheme 'example.com:' is not allowed"), "{dotted}");
    }

    #[test]
    fn validate_public_fetch_url_blocks_private_and_odd_targets() {
        let cases = [
            ("http://127.0.0.1/x", "cannot access local or private network addresses"),
            ("http://10.0.0.5/", "cannot access local or private network addresses"),
            ("http://172.16.4.4/", "cannot access local or private network addresses"),
            ("http://192.168.1.1/", "cannot access local or private network addresses"),
            ("http://169.254.169.254/latest/meta-data", "cannot access local or private network addresses"),
            ("http://[::1]/", "cannot access local or private network addresses"),
            ("http://[fd00::1]/", "cannot access local or private network addresses"),
            ("http://localhost:80/", "cannot access local or private network hosts"),
            ("http://printer.local/", "cannot access local or private network hosts"),
            ("https://box.internal/", "cannot access local or private network hosts"),
            ("https://example.com:8443/", "only allows standard HTTP/HTTPS ports (80 and 443)"),
            ("http://user:pw@93.184.216.34/", "without embedded credentials"),
            ("https://example.com:abc/", "invalid port"),
            ("ftp://example.com/x", "Only http:// and https:// web URLs are allowed"),
            ("javascript:alert(1)", "Only http:// and https:// web URLs are allowed"),
        ];
        for (raw, want) in cases {
            let err = validate_public_fetch_url(raw).unwrap_err();
            assert!(err.contains(want), "{raw} -> {err}");
        }
        // Public IP literals pass without any DNS lookup.
        assert_eq!(
            validate_public_fetch_url("http://93.184.216.34/notes").unwrap(),
            "http://93.184.216.34/notes"
        );
        assert_eq!(
            validate_public_fetch_url("8.8.8.8").unwrap(),
            "https://8.8.8.8"
        );
    }

    #[test]
    fn ip_global_classification_covers_special_blocks() {
        let global: &[&str] = &["8.8.8.8", "93.184.216.34", "1.1.1.1", "2606:4700:4700::1111"];
        let local: &[&str] = &[
            "0.0.0.0", "10.1.2.3", "100.64.0.1", "127.0.0.1", "169.254.1.1", "172.16.0.1",
            "172.31.255.255", "192.168.0.1", "192.0.2.1", "198.18.0.1", "198.51.100.1",
            "203.0.113.1", "224.0.0.1", "255.255.255.255", "::", "::1", "fc00::1", "fe80::1",
            "ff02::1", "2001:db8::1", "::ffff:127.0.0.1",
        ];
        for s in global {
            let ip: IpAddr = s.parse().unwrap();
            assert!(is_global_ip(ip), "{s} should be global");
        }
        for s in local {
            let ip: IpAddr = s.parse().unwrap();
            assert!(!is_global_ip(ip), "{s} should not be global");
        }
        assert!(is_global_v4(Ipv4Addr::new(172, 32, 0, 1)));
        assert!(is_global_v6("2404:6800:4004:800::200e".parse().unwrap()));
    }

    #[test]
    fn strip_html_extracts_title_and_drops_chrome() {
        let html = r#"<!DOCTYPE html>
<html><head><title>  Release   Notes  </title>
<style>body { color: red; }</style>
<script>var secret = "do not read";</script>
</head>
<body>
<nav>Home | About</nav>
<h1>Version 2.0</h1>
<p>Adds &amp; improves voice mode.</p>
<div>Line&nbsp;two &mdash; &#39;quoted&#39; &#x2014; done</div>
<footer>Copyright</footer>
<ul><li>First</li><li>Second</li></ul>
<!-- hidden comment -->
</body></html>"#;
        let (title, text) = strip_html(html);
        assert_eq!(title, "Release Notes");
        assert!(!text.contains("color: red"), "{text}");
        assert!(!text.contains("do not read"), "{text}");
        assert!(!text.contains("Home | About"), "{text}");
        assert!(!text.contains("Copyright"), "{text}");
        assert!(!text.contains("hidden comment"), "{text}");
        assert!(text.contains("Version 2.0"), "{text}");
        assert!(text.contains("Adds & improves voice mode."), "{text}");
        // Python's `_TextExtractor` appends title data too (skip == 0), so the title
        // is the first line of the text. `&nbsp;` becomes a plain space (Python
        // keeps U+00A0), which reads the same.
        assert!(text.contains("Line two — 'quoted' — done"), "{text}");
        assert!(text.contains("First\nSecond"), "{text}");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "Release Notes");
        assert_eq!(lines[1], "Version 2.0");
        assert!(lines.iter().all(|l| !l.contains("  ")), "{text}");
    }

    #[test]
    fn strip_html_caps_title_and_treats_unterminated_tag_as_text() {
        let long_title = format!("<title>{}</title><p>body</p>", "A".repeat(300));
        let (title, text) = strip_html(&long_title);
        assert_eq!(title.chars().count(), 120);
        // The title cap applies to `title` only; the body keeps the full text.
        assert_eq!(text, format!("{}\nbody", "A".repeat(300)));

        let (_, text) = strip_html("<p>a < b and c</p>");
        assert_eq!(text, "a < b and c");
    }

    #[test]
    fn html_unescape_handles_named_numeric_and_unknown_entities() {
        assert_eq!(
            html_unescape("&amp; &lt;b&gt; &quot;x&quot; &#39;q&#39; &#x2014; &mdash; &nbsp;"),
            "& <b> \"x\" 'q' — —  "
        );
        assert_eq!(html_unescape("&unknown; &; &#;"), "&unknown; &; &#;");
        assert_eq!(html_unescape("plain text"), "plain text");
        assert_eq!(html_unescape("&#8217;"), "\u{2019}");
    }

    #[test]
    fn extract_page_detects_html_and_names_plain_files() {
        let html = "<html><head><title>Notes</title></head><body><p>Hello</p></body></html>";
        // Title data stays in the body, exactly as Python's `_strip_html` returns it.
        let (title, text) = extract_page("https://example.com/notes", "text/html; charset=utf-8", html);
        assert_eq!(title, "Notes");
        assert_eq!(text, "Notes\nHello");

        // No HTML content type, but the body sniffs as HTML.
        let (title, text) = extract_page("https://example.com/notes", "text/plain", html);
        assert_eq!(title, "Notes");
        assert_eq!(text, "Notes\nHello");

        // Plain text keeps its body and takes the final URL's file name.
        let (title, text) = extract_page(
            "https://example.com/docs/notes.txt?raw=1",
            "text/plain",
            "line one\nline two",
        );
        assert_eq!(title, "notes.txt");
        assert_eq!(text, "line one\nline two");

        // No path: the whole URL stands in for the title.
        let (title, _) = extract_page("https://example.com/", "application/json", "{}");
        assert_eq!(title, "https://example.com/");
    }

    #[test]
    fn shape_url_result_uses_title_or_url_and_caps_the_answer() {
        let out = shape_url_result("Release Notes", "https://example.com/notes", "Version 2.0 adds voice mode.");
        assert_eq!(out["answer"], "Version 2.0 adds voice mode.");
        assert_eq!(out["sources"], json!(["Release Notes"]));
        assert_eq!(out["model"], "");
        assert_eq!(out["title"], "Release Notes");
        assert_eq!(out["url"], "https://example.com/notes");
        assert_eq!(out["via"], "fetch");

        let untitled = shape_url_result("", "https://example.com/notes", "body");
        assert_eq!(untitled["sources"], json!(["https://example.com/notes"]));

        let long = "ก".repeat(ANSWER_MAX_CHARS + 500);
        let capped = shape_url_result("T", "https://example.com/", &long);
        assert_eq!(capped["answer"].as_str().unwrap().chars().count(), ANSWER_MAX_CHARS);
    }

    #[test]
    fn url_mode_reports_validation_failures_as_error_payloads_without_network() {
        let bad_scheme = AskWeb.call(&json!({"query": "what", "url": "ftp://example.com/x"})).unwrap();
        let msg = bad_scheme["error"].as_str().unwrap();
        assert!(msg.starts_with("Could not fetch URL: "), "{msg}");
        assert!(msg.contains("Only http:// and https:// web URLs are allowed"), "{msg}");

        let private = AskWeb.call(&json!({"url": "http://127.0.0.1:80/secret"})).unwrap();
        let msg = private["error"].as_str().unwrap();
        assert!(msg.contains("cannot access local or private network addresses"), "{msg}");

        let local = AskWeb.call(&json!({"url": "localhost"})).unwrap();
        let msg = local["error"].as_str().unwrap();
        assert!(msg.contains("Could not fetch URL: Only http:// and https:// web URLs are allowed"), "{msg}");
    }

    #[test]
    fn parse_last_json_line_reads_the_final_line_and_keeps_preamble_noise_out() {
        let v = ps_bridge::parse_last_json_line("WARNING: something\r\n{\"ok\":true,\"status\":200}\r\n").unwrap();
        assert_eq!(v["ok"], true);
        assert_eq!(v["status"], 200);
        assert!(ps_bridge::parse_last_json_line("not json at all").is_err());
    }

    #[test]
    fn with_utf8_preamble_keeps_param_first() {
        let script = "param([string]$ArgFile)\nWrite-Output 'x'\n";
        let out = ps_bridge::with_utf8_preamble(script);
        assert!(out.starts_with("param([string]$ArgFile)\n"), "{out}");
        assert!(out.contains("OutputEncoding"), "{out}");
        assert!(out.trim_end().ends_with("Write-Output 'x'"), "{out}");
        let plain = ps_bridge::with_utf8_preamble("Write-Output 'x'\n");
        assert!(plain.starts_with("[Console]::OutputEncoding"), "{plain}");
    }

    #[test]
    #[ignore = "live network: fetches https://example.com through PowerShell"]
    fn live_fetch_example_com() {
        let out = AskWeb
            .call(&json!({"query": "What is this page?", "url": "https://example.com"}))
            .unwrap();
        assert!(out.get("error").is_none(), "{out}");
        let answer = out["answer"].as_str().unwrap();
        assert!(answer.contains("Example Domain"), "{out}");
        assert_eq!(out["sources"], json!(["Example Domain"]));
        assert_eq!(out["via"], "fetch");
        assert_eq!(out["url"], "https://example.com");
    }

    #[test]
    #[ignore = "live network: DuckDuckGo lite search through PowerShell"]
    fn live_search_returns_snippet_answer() {
        let out = AskWeb
            .call(&json!({"query": "weather in Bangkok"}))
            .unwrap();
        println!("live ask_web search result: {out}");
        if let Some(err) = out.get("error") {
            // DuckDuckGo may answer with an anomaly/challenge page (zero hits);
            // Python reports that as a `Web lookup failed` payload too.
            let err = err.as_str().expect("string error payload");
            assert!(err.starts_with("Web lookup failed"), "{err}");
            assert_ne!(err, "ask_web search: handler not ported yet");
            return;
        }
        assert_eq!(out["via"], "search");
        assert!(out["answer"].as_str().unwrap().starts_with("- "));
        assert_eq!(out["sources"].as_array().unwrap().len(), 3);
    }

    #[test]
    #[ignore = "live network: fetches a missing page through PowerShell"]
    fn live_fetch_reports_http_error() {
        let out = AskWeb
            .call(&json!({"url": "https://example.com/definitely-not-here-404"}))
            .unwrap();
        let msg = out["error"].as_str().expect("error payload");
        assert!(msg.starts_with("Could not fetch URL: "), "{msg}");
    }
