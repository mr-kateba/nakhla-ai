//! The host pages of VS Code's own webviews (Markdown preview, Continue's chat), served on
//! 127.0.0.1 from the installed editor.
//!
//! The web workbench loads each webview from `https://<hash>.vscode-cdn.net/insider/<commit>/…/pre/`
//! (VSCodium's product.json). WebView2 lets the app answer the page requests but not the service
//! worker's own script, so that script came from Microsoft's CDN, from a newer build than the rest:
//! it could not read the editor's replies and Continue's panel stayed blank (and needed the
//! internet). Here the editor's page gets `webviewEndpoint = http://{{uuid}}.localhost:<port>/pre/`
//! (studio.rs): every webview keeps its own origin (`<hash>.localhost`, still a secure context),
//! and all its files, the service worker too, come from this server, matching the editor.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

const PRE: &str = "/pre/";

static PORT: OnceLock<Option<u16>> = OnceLock::new();

/// The endpoint for the workbench's `webviewEndpoint` option (starts the server once).
pub fn endpoint(data: &Path) -> Option<String> {
    let data = data.to_path_buf();
    let port = (*PORT.get_or_init(move || start(data)))?;
    Some(format!("http://{{{{uuid}}}}.localhost:{port}{PRE}"))
}

fn start(data: PathBuf) -> Option<u16> {
    // The same port as last time (the webviews' origins, and their storage, stay the same).
    let l = TcpListener::bind(("127.0.0.1", crate::util::sticky_port(&crate::vscode::root(&data).join("webhost-port")))).or_else(|_| TcpListener::bind("127.0.0.1:0")).ok()?;
    let port = l.local_addr().ok()?.port();
    std::thread::Builder::new()
        .name("webview-host".into())
        .spawn(move || {
            for s in l.incoming().flatten() {
                let data = data.clone();
                let _ = std::thread::Builder::new().name("webview-host-req".into()).spawn(move || serve(s, &data, port));
            }
        })
        .ok()?;
    Some(port)
}

fn serve(mut s: TcpStream, data: &Path, port: u16) {
    let _ = s.set_read_timeout(Some(Duration::from_secs(10)));
    let mut r = BufReader::new(match s.try_clone() {
        Ok(c) => c,
        Err(_) => return,
    });
    let mut line = String::new();
    if r.read_line(&mut line).is_err() {
        return;
    }
    let mut host = String::new();
    loop {
        let mut h = String::new();
        match r.read_line(&mut h) {
            Ok(0) | Err(_) => break,
            Ok(_) if h.trim().is_empty() => break,
            Ok(_) => {
                if let Some((k, v)) = h.split_once(':') {
                    if k.trim().eq_ignore_ascii_case("host") {
                        host = v.trim().to_ascii_lowercase();
                    }
                }
            }
        }
    }
    let mut parts = line.split_whitespace();
    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let found = if (method == "GET" || method == "HEAD") && host_ok(&host, port) { file(data, target) } else { None };
    let head = |status: &str, kind: &str, len: usize| {
        format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {len}\r\nService-Worker-Allowed: /\r\nCache-Control: no-cache\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n")
    };
    let _ = match found {
        Some((kind, body)) => s.write_all(head("200 OK", kind, body.len()).as_bytes()).and_then(|_| if method == "HEAD" { Ok(()) } else { s.write_all(&body) }),
        None => s.write_all(head("404 Not Found", "text/plain", 9).as_bytes()).and_then(|_| s.write_all(b"Not found")),
    };
}

/// Only `<hash>.localhost:<port>` (and 127.0.0.1 / localhost): another name pointed at 127.0.0.1
/// (DNS rebinding) is refused.
pub fn host_ok(host: &str, port: u16) -> bool {
    let Some(name) = host.strip_suffix(&format!(":{port}")) else { return false };
    name == "127.0.0.1" || name == "localhost" || name.strip_suffix(".localhost").is_some_and(|h| !h.is_empty() && h.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.'))
}

/// The app's own script in every webview host page (same origin as the webview's content).
/// Continue (the AI extension) is set up by the app with the local model: its own first-run card
/// asking for OpenAI / Anthropic / Gemini keys is marked done in its storage.
const INIT_JS: &str = r#"try {
  if (localStorage.getItem('onboardingStatus') === null) localStorage.setItem('onboardingStatus', JSON.stringify('Completed'));
  if (localStorage.getItem('hasDismissedOnboardingCard') === null) localStorage.setItem('hasDismissedOnboardingCard', 'true');
} catch (_) {}
"#;
const INIT_NAME: &str = "nakhla-init.js";

/// (content type, bytes) of `/pre/<file>` from the installed editor (index.html loads INIT_JS first).
fn file(data: &Path, target: &str) -> Option<(&'static str, Vec<u8>)> {
    let (name, kind) = name_of(target)?;
    if name == INIT_NAME {
        return Some((kind, INIT_JS.as_bytes().to_vec()));
    }
    let dir = crate::vscode::installed_root(data)?;
    let body = std::fs::read(dir.join("out/vs/workbench/contrib/webview/browser/pre").join(name)).ok()?;
    Some((kind, if name == "index.html" { with_init(&body) } else { body }))
}

/// index.html with `<script src="nakhla-init.js">` first in its head (its CSP allows 'self' scripts).
pub fn with_init(html: &[u8]) -> Vec<u8> {
    let s = String::from_utf8_lossy(html);
    match s.find("<head>") {
        Some(i) => format!("{}<script src=\"{INIT_NAME}\"></script>{}", &s[..i + 6], &s[i + 6..]).into_bytes(),
        None => html.to_vec(),
    }
}

/// (file name, content type) asked for by `/pre/<file>` (query ignored); only plain names.
pub fn name_of(target: &str) -> Option<(&str, &'static str)> {
    let path = target.split(['?', '#']).next()?;
    let name = path.strip_prefix(PRE)?;
    if name.is_empty() || name.starts_with('.') || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_') {
        return None;
    }
    let kind = if name.ends_with(".html") {
        "text/html; charset=utf-8"
    } else if name.ends_with(".js") {
        "text/javascript; charset=utf-8"
    } else {
        return None;
    };
    Some((name, kind))
}

/// Loaded into the VS Code server's node (`--require`): its pages allow frames only from
/// `https://*.vscode-cdn.net`; the webview host pages now come from `http://<hash>.localhost:<port>`.
/// Changes only that CSP header; no file of the installed editor is touched.
pub const SERVER_PRELOAD: &str = r#"// Nakhla AI: lets VS Code's page frame its webviews from the app's local host server.
const http = require('http');
const FROM = "frame-src 'self'";
const fix = (v) => (typeof v === 'string' && v.includes(FROM) && !v.includes('.localhost:') ? v.replace(FROM, `${FROM} http://*.localhost:*`) : v);
const fixHeaders = (h) => {
  if (h && typeof h === 'object' && !Array.isArray(h)) for (const k of Object.keys(h)) if (k.toLowerCase() === 'content-security-policy') h[k] = fix(h[k]);
  return h;
};
const writeHead = http.ServerResponse.prototype.writeHead;
http.ServerResponse.prototype.writeHead = function (status, ...rest) {
  for (let i = 0; i < rest.length; i++) if (rest[i] && typeof rest[i] === 'object') fixHeaders(rest[i]);
  return writeHead.call(this, status, ...rest);
};
const setHeader = http.ServerResponse.prototype.setHeader;
http.ServerResponse.prototype.setHeader = function (name, value) {
  return setHeader.call(this, name, String(name).toLowerCase() === 'content-security-policy' ? fix(value) : value);
};
"#;

/// Script for the editor's page: adds `webviewEndpoint` to the workbench's settings before
/// workbench.js reads them (the `<meta>` is in the head; the module script runs after parsing).
pub fn init_script(origin: &str, endpoint: &str) -> String {
    let (o, e) = (serde_json::to_string(origin).unwrap_or_default(), serde_json::to_string(endpoint).unwrap_or_default());
    format!(
        r#"(() => {{
  if (location.origin !== {o}) return;
  const fix = (m) => {{ try {{ const c = JSON.parse(m.getAttribute('data-settings')); if (!c.webviewEndpoint) {{ c.webviewEndpoint = {e}; m.setAttribute('data-settings', JSON.stringify(c)); }} }} catch (_) {{}} }};
  const look = () => {{ const m = document.getElementById('vscode-workbench-web-configuration'); if (m && m.hasAttribute('data-settings')) {{ fix(m); return true; }} return false; }};
  if (look()) return;
  const obs = new MutationObserver(() => {{ if (look()) obs.disconnect(); }});
  obs.observe(document, {{ childList: true, subtree: true }});
}})();"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts() {
        assert!(host_ok("0abc123.localhost:4100", 4100));
        assert!(host_ok("127.0.0.1:4100", 4100));
        assert!(!host_ok("0abc.localhost:4101", 4100));
        assert!(!host_ok("evil.example:4100", 4100));
        assert!(!host_ok(".localhost:4100", 4100));
        assert!(!host_ok("", 4100));
    }

    #[test]
    fn files() {
        assert_eq!(name_of("/pre/index.html?id=1&parentId=2"), Some(("index.html", "text/html; charset=utf-8")));
        assert_eq!(name_of("/pre/service-worker.js?v=6&remoteAuthority=x"), Some(("service-worker.js", "text/javascript; charset=utf-8")));
        assert!(name_of("/pre/..%2Fx.js").is_none());
        assert!(name_of("/pre/../product.json").is_none());
        assert!(name_of("/pre/.hidden.js").is_none());
        assert!(name_of("/pre/style.css").is_none());
        assert!(name_of("/other/index.html").is_none());
        let h = String::from_utf8(with_init(b"<html><head><meta charset=x></head></html>")).unwrap();
        assert_eq!(h, "<html><head><script src=\"nakhla-init.js\"></script><meta charset=x></head></html>");
        assert_eq!(name_of("/pre/nakhla-init.js"), Some(("nakhla-init.js", "text/javascript; charset=utf-8")));
        let s = init_script("http://127.0.0.1:5000", "http://{{uuid}}.localhost:6000/pre/");
        assert!(s.contains(r#""http://{{uuid}}.localhost:6000/pre/""#) && s.contains(r#"location.origin !== "http://127.0.0.1:5000""#));
    }
}
