use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs};

// ---------------------------------------------------------------------------
// URL validation (browser.normalize_http_url + reader._resolve_public_fetch_target)
// ---------------------------------------------------------------------------

/// Python `browser.normalize_http_url`: auto-prepend https:// to bare domains;
/// strictly reject non-http(s) schemes.
pub(super) fn normalize_http_url(raw: &str) -> Result<String, String> {
    let text = raw.trim();
    if text.is_empty() || text.chars().any(|c| c == '\r' || c == '\n' || c == '\0') {
        return Err("open needs an http(s) url.".to_string());
    }
    if let Some(scheme) = scheme_of(text) {
        let lower = scheme.to_ascii_lowercase();
        if lower == "http" || lower == "https" {
            match authority_of(text) {
                Some(authority) if !authority.is_empty() => return Ok(text.to_string()),
                _ => return Err("open needs an http(s) url.".to_string()),
            }
        }
        return Err(format!(
            "open needs an http(s) url (scheme '{lower}:' is not allowed)."
        ));
    }
    if is_domain_like(text) && !text.contains(' ') {
        return Ok(format!("https://{text}"));
    }
    Err("open needs an http(s) url.".to_string())
}

/// `^([A-Za-z][A-Za-z0-9+.-]*):` — returns the scheme without the colon.
pub(super) fn scheme_of(text: &str) -> Option<&str> {
    let mut chars = text.char_indices();
    let (_, first) = chars.next()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    for (i, c) in chars {
        if c.is_ascii_alphanumeric() || c == '+' || c == '.' || c == '-' {
            continue;
        }
        if c == ':' {
            return Some(&text[..i]);
        }
        return None;
    }
    None
}

/// The `//host...` authority of a URL, `""` when the `//` is missing/empty.
pub(super) fn authority_of(url: &str) -> Option<&str> {
    let colon = url.find(':')?;
    let rest = url[colon + 1..].strip_prefix("//")?;
    let end = rest
        .find(|c| c == '/' || c == '?' || c == '#')
        .unwrap_or(rest.len());
    Some(&rest[..end])
}

/// `^[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?(?:\.[A-Za-z0-9-]+)+(?:[:/?#].*)?$`
pub(super) fn is_domain_like(text: &str) -> bool {
    let head_end = text
        .find(|c| c == ':' || c == '/' || c == '?' || c == '#')
        .unwrap_or(text.len());
    let labels: Vec<&str> = text[..head_end].split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    for (idx, label) in labels.iter().enumerate() {
        if label.is_empty() {
            return false;
        }
        if !label
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            return false;
        }
        if idx == 0 {
            let bytes = label.as_bytes();
            if bytes.len() > 63 {
                return false;
            }
            if !bytes[0].is_ascii_alphanumeric() || !bytes[bytes.len() - 1].is_ascii_alphanumeric()
            {
                return false;
            }
        }
    }
    true
}

pub(super) struct UrlParts {
    scheme: String,
    host: String,
    port: Option<u32>,
    has_credentials: bool,
}

pub(super) fn parse_url_parts(url: &str) -> Result<UrlParts, String> {
    let no_creds = || "Web fetch requires a public http(s) URL without embedded credentials.".to_string();
    let colon = url.find(':').ok_or_else(no_creds)?;
    let scheme = url[..colon].to_ascii_lowercase();
    let rest = url[colon + 1..].strip_prefix("//").ok_or_else(no_creds)?;
    let end = rest
        .find(|c| c == '/' || c == '?' || c == '#')
        .unwrap_or(rest.len());
    let authority = &rest[..end];
    let (has_credentials, hostport) = match authority.rfind('@') {
        Some(i) => (true, &authority[i + 1..]),
        None => (false, authority),
    };
    let (host_raw, port_raw): (&str, Option<&str>) =
        if let Some(stripped) = hostport.strip_prefix('[') {
            match stripped.find(']') {
                Some(i) => {
                    let host = &stripped[..i];
                    let after = &stripped[i + 1..];
                    if after.is_empty() {
                        (host, None)
                    } else if let Some(p) = after.strip_prefix(':') {
                        (host, Some(p))
                    } else {
                        return Err("Web fetch URL has an invalid host.".to_string());
                    }
                }
                None => return Err("Web fetch URL has an invalid host.".to_string()),
            }
        } else if let Some((h, p)) = hostport.rsplit_once(':') {
            (h, Some(p))
        } else {
            (hostport, None)
        };
    let host = host_raw.trim_end_matches('.').to_ascii_lowercase();
    let port = match port_raw {
        None | Some("") => None,
        Some(p) => match p.parse::<u32>() {
            Ok(n) if n <= 65535 => Some(n),
            _ => return Err("Web fetch URL has an invalid port.".to_string()),
        },
    };
    Ok(UrlParts {
        scheme,
        host,
        port,
        has_credentials,
    })
}

/// Python `reader._resolve_public_fetch_target` validation: http(s) only, no
/// embedded credentials, ports 80/443, no local/private hosts or addresses.
/// Python pins the resolved IP for the socket; `Invoke-WebRequest` cannot, so
/// the DNS check here cannot rule out a rebinding race.
pub(crate) fn validate_public_fetch_url(raw: &str) -> Result<String, String> {
    let url = normalize_http_url(raw)
        .map_err(|err| format!("Only http:// and https:// web URLs are allowed ({err})."))?;
    let parts = parse_url_parts(&url)?;
    if parts.host.is_empty() || parts.has_credentials {
        return Err(
            "Web fetch requires a public http(s) URL without embedded credentials.".to_string(),
        );
    }
    let default_port = if parts.scheme == "https" { 443 } else { 80 };
    let port = parts.port.unwrap_or(default_port);
    if port != 80 && port != 443 {
        return Err("Web fetch only allows standard HTTP/HTTPS ports (80 and 443).".to_string());
    }
    let host = parts.host.as_str();
    if host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal")
        || host.ends_with(".lan")
        || host.ends_with(".home")
    {
        return Err("Web fetch cannot access local or private network hosts.".to_string());
    }
    let ip_host = host.split('%').next().unwrap_or(host);
    if let Ok(ip) = ip_host.parse::<IpAddr>() {
        if !is_global_ip(ip) {
            return Err("Web fetch cannot access local or private network addresses.".to_string());
        }
        return Ok(url);
    }
    let mut addrs: Vec<IpAddr> = Vec::new();
    match (host, port as u16).to_socket_addrs() {
        Ok(iter) => {
            for addr in iter {
                if !addrs.contains(&addr.ip()) {
                    addrs.push(addr.ip());
                }
            }
        }
        Err(_) => {
            return Err(format!(
                "Web fetch could not resolve the public host: {host}"
            ))
        }
    }
    if addrs.is_empty() || addrs.iter().any(|ip| !is_global_ip(*ip)) {
        return Err("Web fetch cannot access local or private network addresses.".to_string());
    }
    Ok(url)
}

pub(super) fn is_global_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_global_v4(v4),
        IpAddr::V6(v6) => is_global_v6(v6),
    }
}

/// Python `IPv4Address.is_global` is false for every special-purpose block.
pub(super) fn is_global_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    let a = o[0];
    if a == 0 || a == 10 || a == 127 || a >= 224 {
        return false; // this-net, private, loopback, multicast/reserved/broadcast
    }
    if a == 100 && (o[1] & 0xc0) == 64 {
        return false; // 100.64.0.0/10 carrier-grade NAT
    }
    if a == 169 && o[1] == 254 {
        return false; // link-local
    }
    if a == 172 && (o[1] & 0xf0) == 16 {
        return false; // 172.16.0.0/12
    }
    if a == 192 && o[1] == 168 {
        return false; // 192.168.0.0/16
    }
    if a == 192 && o[1] == 0 && (o[2] == 0 || o[2] == 2) {
        return false; // 192.0.0.0/24, 192.0.2.0/24
    }
    if a == 198 && (o[1] == 18 || o[1] == 19) {
        return false; // 198.18.0.0/15 benchmarking
    }
    if a == 198 && o[1] == 51 && o[2] == 100 {
        return false; // 198.51.100.0/24 documentation
    }
    if a == 203 && o[1] == 0 && o[2] == 113 {
        return false; // 203.0.113.0/24 documentation
    }
    true
}

pub(super) fn is_global_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_global_v4(v4);
    }
    if ip.is_unspecified() || ip.is_loopback() {
        return false;
    }
    let seg = ip.segments();
    if (seg[0] & 0xfe00) == 0xfc00 {
        return false; // fc00::/7 unique local
    }
    if (seg[0] & 0xffc0) == 0xfe80 || (seg[0] & 0xffc0) == 0xfec0 {
        return false; // fe80::/10 link-local, fec0::/10 site-local
    }
    if (seg[0] & 0xff00) == 0xff00 {
        return false; // ff00::/8 multicast
    }
    if seg[0] == 0x2001 && seg[1] == 0x0db8 {
        return false; // 2001:db8::/32 documentation
    }
    true
}

