//! Web search and page reading for the model's tools, ported from the Electron app's web.js:
//! DuckDuckGo's HTML results (no key), and pages opened only on public hosts (no localhost,
//! LAN, link-local or IPv4-in-IPv6 tricks), redirects re-checked hop by hop.

use serde_json::{json, Value};
use std::net::{IpAddr, ToSocketAddrs};
use std::time::Duration;

const SEARCH_URL: &str = "https://html.duckduckgo.com/html/";
const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Nakhla-AI";
const MAX_PAGE_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_PAGE_CHARS: usize = 6000;

pub fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let Some(end) = tail.as_bytes().iter().take(12).position(|b| *b == b';') else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let name = &tail[1..end];
        let rep = match name {
            "amp" => Some("&".to_string()),
            "lt" => Some("<".into()),
            "gt" => Some(">".into()),
            "quot" => Some("\"".into()),
            "apos" | "#39" | "#x27" => Some("'".into()),
            "nbsp" => Some(" ".into()),
            n if n.starts_with("#x") || n.starts_with("#X") => u32::from_str_radix(&n[2..], 16).ok().and_then(char::from_u32).map(String::from),
            n if n.starts_with('#') => n[1..].parse::<u32>().ok().and_then(char::from_u32).map(String::from),
            _ => None,
        };
        match rep {
            Some(r) => {
                out.push_str(&r);
                rest = &tail[end + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn strip_tags(s: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    decode_entities(&out).split_whitespace().collect::<Vec<_>>().join(" ")
}

fn attr_after<'a>(block: &'a str, marker: &str, attr: &str) -> Option<(&'a str, &'a str)> {
    let i = block.find(marker)?;
    let tag_start = block[..i].rfind('<')?;
    let tag_end = i + block[i..].find('>')?;
    let tag = &block[tag_start..tag_end];
    let a = tag.find(&format!("{attr}=\""))? + attr.len() + 2;
    let val = &tag[a..a + tag[a..].find('"')?];
    let close = block[tag_end..].find("</a>")? + tag_end;
    Some((val, &block[tag_end + 1..close]))
}

/// Organic results of DuckDuckGo's HTML page (ads skipped), at most 6.
pub fn parse_results(html: &str) -> Vec<Value> {
    let mut out = vec![];
    for block in html.split("<div class=\"result results_links").skip(1) {
        let head_end = (0..=block.len().min(200)).rev().find(|i| block.is_char_boundary(*i)).unwrap_or(0);
        if block[..head_end].contains("result--ad") {
            continue;
        }
        let Some((href, title)) = attr_after(block, "class=\"result__a\"", "href") else { continue };
        let mut url = decode_entities(href);
        if let Some(i) = url.find("uddg=") {
            let enc = url[i + 5..].split('&').next().unwrap_or("");
            url = percent_decode(enc);
        }
        if url.starts_with("//") {
            url = format!("https:{url}");
        }
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            continue;
        }
        let snippet = attr_after(block, "class=\"result__snippet\"", "class").map(|(_, s)| strip_tags(s)).unwrap_or_default();
        out.push(json!({"title": strip_tags(title), "url": url, "snippet": snippet}));
        if out.len() >= 6 {
            break;
        }
    }
    out
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn percent_encode(s: &str) -> String {
    s.bytes().map(|c| if c.is_ascii_alphanumeric() || b"-_.~".contains(&c) { (c as char).to_string() } else { format!("%{c:02X}") }).collect()
}

pub fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let [a, b, ..] = v.octets();
            a == 10 || a == 127 || a == 0 || (a == 169 && b == 254) || (a == 172 && (16..=31).contains(&b)) || (a == 192 && b == 168) || (a == 100 && (64..=127).contains(&b)) || a >= 224
        }
        IpAddr::V6(v) => {
            if let Some(v4) = v.to_ipv4_mapped() {
                return is_private(IpAddr::V4(v4));
            }
            let g = v.segments();
            if g[..6].iter().all(|x| *x == 0) {
                return true; // ::, ::1 and IPv4-compatible
            }
            if g[0] == 0x64 && g[1] == 0xff9b {
                return is_private(IpAddr::V4(std::net::Ipv4Addr::new((g[6] >> 8) as u8, g[6] as u8, (g[7] >> 8) as u8, g[7] as u8)));
            }
            (g[0] & 0xfe00) == 0xfc00 || (g[0] & 0xffc0) == 0xfe80 || (g[0] & 0xff00) == 0xff00
        }
    }
}

/// The URL comes from the model: only public http(s) hosts.
pub fn assert_public(url: &str) -> Result<(String, u16), String> {
    let (scheme, rest) = url.split_once("://").ok_or("web-bad-url")?;
    let port_default = match scheme.to_ascii_lowercase().as_str() {
        "http" => 80,
        "https" => 443,
        _ => return Err("web-bad-url".into()),
    };
    let hostport = rest.split(['/', '?', '#']).next().unwrap_or("");
    let hostport = hostport.rsplit('@').next().unwrap_or(hostport);
    let (host, port) = if let Some(h) = hostport.strip_prefix('[') {
        let (h, p) = h.split_once(']').ok_or("web-bad-url")?;
        (h.to_string(), p.trim_start_matches(':').parse().unwrap_or(port_default))
    } else {
        match hostport.rsplit_once(':') {
            Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() => (h.to_string(), p.parse().map_err(|_| "web-bad-url")?),
            _ => (hostport.to_string(), port_default),
        }
    };
    let h = host.to_ascii_lowercase();
    if h.is_empty() || h == "localhost" || h.ends_with(".localhost") || h.ends_with(".local") {
        return Err(format!("web-blocked: {host}"));
    }
    let addrs: Vec<IpAddr> = match h.parse::<IpAddr>() {
        Ok(ip) => vec![ip],
        Err(_) => (h.as_str(), port).to_socket_addrs().map_err(|_| "web-bad-url")?.map(|a| a.ip()).collect(),
    };
    if addrs.is_empty() {
        return Err("web-bad-url".into());
    }
    if addrs.iter().any(|a| is_private(*a)) {
        return Err(format!("web-blocked: {host}"));
    }
    Ok((host, port))
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().user_agent(UA).redirects(0).timeout(Duration::from_secs(12)).build()
}

pub fn search(query: &str) -> Result<Value, String> {
    let q: String = query.trim().chars().take(300).collect();
    if q.is_empty() {
        return Err("web-bad-query".into());
    }
    let base = std::env::var("NAKHLA_AI_SEARCH_URL").unwrap_or_else(|_| SEARCH_URL.into());
    // The form POST (what the page itself sends); the GET form is often answered with a 202 check page.
    let resp = agent().post(&base).set("Accept-Language", "ar,en;q=0.8").send_form(&[("q", q.as_str()), ("kl", "xa-ar")]).map_err(|e| format!("web-search-failed: {e}"))?;
    if resp.status() != 200 {
        return Err(format!("web-search-failed: HTTP {}", resp.status()));
    }
    let html = resp.into_string().map_err(|e| e.to_string())?;
    let _ = percent_encode;
    Ok(json!({"query": q, "results": parse_results(&html)}))
}

pub fn html_to_text(html: &str) -> (String, String) {
    let lower = html.to_ascii_lowercase();
    let title = lower.find("<title").and_then(|i| {
        let s = i + lower[i..].find('>')? + 1;
        let e = s + lower[s..].find("</title>")?;
        Some(strip_tags(&html[s..e]))
    });
    // Drop head, scripts, styles and page chrome; keep line breaks at block ends.
    let mut body = html.to_string();
    for tag in ["head", "script", "style", "noscript", "svg", "nav", "footer", "header", "form", "iframe"] {
        loop {
            let l = body.to_ascii_lowercase();
            let Some(a) = l.find(&format!("<{tag}")) else { break };
            let Some(b) = l[a..].find(&format!("</{tag}>")) else { break };
            body.replace_range(a..a + b + tag.len() + 3, " ");
        }
    }
    let mut marked = String::new();
    let l = body.to_ascii_lowercase();
    let mut last = 0;
    for (i, _) in l.match_indices("</") {
        let name: String = l[i + 2..].chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
        if ["p", "div", "li", "h1", "h2", "h3", "h4", "h5", "h6", "tr", "section", "article"].contains(&name.as_str()) {
            marked.push_str(&body[last..i]);
            marked.push('\n');
            last = i;
        }
    }
    marked.push_str(&body[last..]);
    let text = marked
        .split('\n')
        .map(strip_tags)
        .filter(|l| l.chars().count() > 1)
        .collect::<Vec<_>>()
        .join("\n");
    (title.unwrap_or_default(), text)
}

pub fn open_page(raw: &str) -> Result<Value, String> {
    let mut url = raw.trim().to_string();
    for _ in 0..4 {
        assert_public(&url)?;
        let resp = match agent().get(&url).set("Accept-Language", "ar,en;q=0.8").call() {
            Ok(r) => r,
            Err(ureq::Error::Status(code, r)) if (300..400).contains(&code) => r,
            Err(e) => return Err(format!("web-open-failed: {e}")),
        };
        if (300..400).contains(&resp.status()) {
            let loc = resp.header("location").ok_or("web-open-failed")?.to_string();
            url = if loc.starts_with("http") { loc } else if loc.starts_with('/') { let (s, r) = url.split_once("://").unwrap(); format!("{s}://{}{loc}", r.split('/').next().unwrap()) } else { return Err("web-open-failed".into()) };
            continue;
        }
        let ctype = resp.content_type().to_string();
        if !(ctype.contains("html") || ctype.contains("text/plain")) {
            return Err(format!("web-unsupported: {ctype}"));
        }
        let mut buf = vec![];
        std::io::Read::read_to_end(&mut std::io::Read::take(resp.into_reader(), MAX_PAGE_BYTES as u64), &mut buf).map_err(|e| e.to_string())?;
        let raw = String::from_utf8_lossy(&buf).into_owned();
        let (title, text) = if ctype.contains("html") { html_to_text(&raw) } else { (String::new(), raw) };
        let truncated = text.chars().count() > MAX_PAGE_CHARS;
        return Ok(json!({"url": url, "title": title, "text": text.chars().take(MAX_PAGE_CHARS).collect::<String>(), "truncated": truncated}));
    }
    Err("web-open-failed: too many redirects".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_duckduckgo_results() {
        let html = r#"<div class="result results_links result--ad"><a class="result__a" href="https://ad.example">Ad</a></div>
<div class="result results_links results_links_deep web-result"><h2><a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Far.wikipedia.org%2Fwiki%2F%D8%B7%D8%B1%D8%A7%D8%A8%D9%84%D8%B3&amp;rut=x">طرابلس - <b>ويكيبيديا</b></a></h2>
<a class="result__snippet" href="x">عاصمة <b>ليبيا</b> &amp; أكبر مدنها</a></div>"#;
        let r = parse_results(html);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0]["url"], "https://ar.wikipedia.org/wiki/طرابلس");
        assert_eq!(r[0]["title"], "طرابلس - ويكيبيديا");
        assert_eq!(r[0]["snippet"], "عاصمة ليبيا & أكبر مدنها");
    }
    #[test]
    fn blocks_private_hosts() {
        for u in ["http://localhost:18080/v1", "http://127.0.0.1/", "http://192.168.1.1/", "http://[::1]/", "http://[::ffff:127.0.0.1]/", "http://10.0.0.5:80/", "file:///C:/x", "http://169.254.169.254/latest", "http://printer.local/"] {
            assert!(assert_public(u).is_err(), "{u}");
        }
        assert!(assert_public("https://8.8.8.8/").is_ok());
    }
    #[test]
    #[ignore = "network"]
    fn live_search_and_open() {
        let r = search("طرابلس ليبيا").unwrap();
        let res = r["results"].as_array().unwrap();
        assert!(!res.is_empty(), "{r}");
        let p = open_page(res[0]["url"].as_str().unwrap()).unwrap();
        assert!(p["text"].as_str().unwrap().len() > 100);
        println!("{} | {}", res[0]["title"], p["title"]);
    }
    #[test]
    fn page_text() {
        let (t, x) = html_to_text("<html><head><title>T &amp; U</title><script>evil()</script></head><body><nav>menu</nav><p>Hello <b>world</b></p><div>Second</div></body></html>");
        assert_eq!(t, "T & U");
        assert_eq!(x, "Hello world\nSecond");
    }
}
