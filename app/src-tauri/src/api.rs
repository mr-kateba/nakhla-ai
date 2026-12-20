//! Local API for other programs on this computer: an OpenAI-compatible server on
//! 127.0.0.1:<api_port> with a fixed key (`bz-` + 48 hex, as in the Electron app). It passes
//! /v1/* on to whatever engine runs now (llama.cpp, KoboldCpp, Magnitude, Ollama, LM Studio),
//! with the engine's own private key and the running model's name, and streams the answer back.
//! The engines themselves stay on random ports with random keys; a new key or the switch takes
//! effect at once, without restarting the engine.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MAX_HEAD: usize = 64 * 1024;
const MAX_BODY: usize = 64 * 1024 * 1024; // pictures as data URLs can be large

pub struct Request {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

/// Reads one HTTP/1.1 request (Content-Length or chunked body).
pub fn read_request(r: &mut impl BufRead) -> Result<Request, (u16, &'static str)> {
    let mut line = String::new();
    let mut head = 0usize;
    r.read_line(&mut line).map_err(|_| (400, "bad request"))?;
    let mut it = line.split_whitespace();
    let (method, path) = match (it.next(), it.next()) {
        (Some(m), Some(p)) => (m.to_string(), p.to_string()),
        _ => return Err((400, "bad request")),
    };
    let mut headers = vec![];
    loop {
        let mut l = String::new();
        let n = r.read_line(&mut l).map_err(|_| (400, "bad request"))?;
        head += n;
        if n == 0 || head > MAX_HEAD {
            return Err((400, "bad request"));
        }
        let l = l.trim_end();
        if l.is_empty() {
            break;
        }
        if let Some((k, v)) = l.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    let mut req = Request { method, path, headers, body: vec![] };
    if req.header("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked")) {
        loop {
            let mut l = String::new();
            r.read_line(&mut l).map_err(|_| (400, "bad request"))?;
            let size = usize::from_str_radix(l.trim().split(';').next().unwrap_or(""), 16).map_err(|_| (400, "bad chunk"))?;
            if size == 0 {
                let mut end = String::new();
                let _ = r.read_line(&mut end);
                break;
            }
            if req.body.len() + size > MAX_BODY {
                return Err((413, "request too large"));
            }
            let start = req.body.len();
            req.body.resize(start + size, 0);
            r.read_exact(&mut req.body[start..]).map_err(|_| (400, "bad chunk"))?;
            let mut crlf = [0u8; 2];
            r.read_exact(&mut crlf).map_err(|_| (400, "bad chunk"))?;
        }
    } else if let Some(n) = req.header("content-length") {
        let n: usize = n.parse().map_err(|_| (400, "bad length"))?;
        if n > MAX_BODY {
            return Err((413, "request too large"));
        }
        req.body.resize(n, 0);
        r.read_exact(&mut req.body).map_err(|_| (400, "short body"))?;
    }
    Ok(req)
}

/// The key check, in constant time for keys of the same length.
pub fn authorized(req: &Request, key: &str) -> bool {
    let got = req.header("authorization").and_then(|v| v.strip_prefix("Bearer ").or_else(|| v.strip_prefix("bearer "))).unwrap_or("").trim();
    !key.is_empty() && got.len() == key.len() && got.bytes().zip(key.bytes()).fold(0u8, |a, (x, y)| a | (x ^ y)) == 0
}

/// The body sent on to the engine: the running model's name, and only fields that engine takes.
pub fn rewrite_body(body: &[u8], engine: &str, model: &str) -> Vec<u8> {
    let Ok(mut v) = serde_json::from_slice::<Value>(body) else { return body.to_vec() };
    let Some(o) = v.as_object_mut() else { return body.to_vec() };
    o.insert("model".into(), json!(model));
    if engine != "llamacpp" && engine != "koboldcpp" {
        // llama.cpp-only fields; the others reject or ignore them.
        let thinking = o.remove("chat_template_kwargs").and_then(|k| k["enable_thinking"].as_bool());
        for k in ["timings_per_token", "reasoning_format", "id_slot", "cache_prompt"] {
            o.remove(k);
        }
        if engine == "magnitude" && thinking == Some(false) {
            o.insert("reasoning_effort".into(), json!("none"));
        }
    }
    serde_json::to_vec(&v).unwrap_or_else(|_| body.to_vec())
}

fn reason(code: u16) -> &'static str {
    match code {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        413 => "Payload Too Large",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Status",
    }
}

fn send_json(s: &mut TcpStream, code: u16, v: &Value) {
    let body = v.to_string();
    let _ = write!(s, "HTTP/1.1 {code} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", reason(code), body.len());
}

fn error(s: &mut TcpStream, code: u16, msg: &str) {
    send_json(s, code, &json!({"error": {"message": msg, "type": "nakhla_error", "code": code}}));
}

/// What the server needs from the app, kept small so tests can stand in for it.
pub trait Upstream: Send + Sync + 'static {
    fn key(&self) -> String;
    fn connection(&self) -> Option<crate::engines::Connection>;
}

impl Upstream for crate::App {
    fn key(&self) -> String {
        let s = self.settings();
        if s.api_enabled { s.api_key } else { String::new() }
    }
    fn connection(&self) -> Option<crate::engines::Connection> {
        self.engines.connection()
    }
}

fn handle(mut s: TcpStream, up: &dyn Upstream) {
    let _ = s.set_read_timeout(Some(Duration::from_secs(30)));
    let Ok(rd) = s.try_clone() else { return };
    let req = match read_request(&mut BufReader::new(rd)) {
        Ok(r) => r,
        Err((c, m)) => return error(&mut s, c, m),
    };
    let path = req.path.split('?').next().unwrap_or("").to_string();
    if req.method == "GET" && (path == "/health" || path == "/") {
        return send_json(&mut s, 200, &json!({"status": "ok", "name": "Nakhla AI"}));
    }
    if !authorized(&req, &up.key()) {
        return error(&mut s, 401, "Invalid API key");
    }
    let Some(rest) = path.strip_prefix("/v1/") else { return error(&mut s, 404, "not found") };
    let Some(c) = up.connection() else { return error(&mut s, 503, "The model is not running. Start it in Nakhla AI.") };
    if req.method == "GET" && rest == "models" {
        return send_json(&mut s, 200, &json!({"object": "list", "data": [{"id": c.model, "object": "model", "owned_by": "nakhla-ai"}]}));
    }
    let url = format!("{}/{rest}", c.base.trim_end_matches('/'));
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(5)).timeout_read(Duration::from_secs(900)).build();
    let mut r = agent.request(&req.method, &url).set("Content-Type", "application/json");
    if let Some(k) = &c.key {
        r = r.set("Authorization", &format!("Bearer {k}"));
    }
    let res = if req.body.is_empty() { r.call() } else { r.send_bytes(&rewrite_body(&req.body, &c.engine, &c.model)) };
    let res = match res {
        Ok(x) => x,
        Err(ureq::Error::Status(_, x)) => x,
        Err(e) => return error(&mut s, 502, &format!("{}: {e}", c.engine)),
    };
    let code = res.status();
    let ctype = res.header("content-type").unwrap_or("application/json").to_string();
    let _ = s.set_nodelay(true);
    // The answer ends when the connection closes, so a stream goes out piece by piece as it comes.
    if write!(s, "HTTP/1.1 {code} {}\r\nContent-Type: {ctype}\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n", reason(code)).is_err() {
        return;
    }
    let mut rd = res.into_reader();
    let mut buf = [0u8; 8192];
    loop {
        match rd.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                // The program went away: dropping the reader closes the engine's request too.
                if s.write_all(&buf[..n]).and_then(|_| s.flush()).is_err() {
                    break;
                }
            }
        }
    }
}

#[derive(Default)]
pub struct ApiServer {
    run: Mutex<Option<(u16, Arc<AtomicBool>)>>,
}

impl ApiServer {
    pub fn port(&self) -> Option<u16> {
        self.run.lock().unwrap().as_ref().map(|(p, _)| *p)
    }

    /// Listens on 127.0.0.1:port (only this computer). Keeps a server already on that port.
    pub fn start(&self, port: u16, up: Arc<dyn Upstream>) -> Result<u16, String> {
        let mut run = self.run.lock().unwrap();
        if let Some((p, _)) = run.as_ref() {
            if *p == port {
                return Ok(port);
            }
        }
        if let Some((p, stop)) = run.take() {
            stop_listener(p, &stop);
        }
        let l = TcpListener::bind(("127.0.0.1", port)).map_err(|_| "api-port-busy".to_string())?;
        let port = l.local_addr().map(|a| a.port()).unwrap_or(port);
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        std::thread::spawn(move || {
            for conn in l.incoming() {
                if stop2.load(Ordering::Relaxed) {
                    break;
                }
                if let Ok(s) = conn {
                    let up = up.clone();
                    std::thread::spawn(move || handle(s, up.as_ref()));
                }
            }
        });
        *run = Some((port, stop));
        Ok(port)
    }

    pub fn stop(&self) {
        if let Some((p, stop)) = self.run.lock().unwrap().take() {
            stop_listener(p, &stop);
        }
    }
}

fn stop_listener(port: u16, stop: &AtomicBool) {
    stop.store(true, Ordering::Relaxed);
    // Wakes the blocking accept so the thread sees the flag and drops the socket.
    let _ = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_millis(500));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engines::Connection;

    #[test]
    fn reads_requests() {
        let raw = b"POST /v1/chat/completions HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer bz-1\r\nContent-Length: 4\r\n\r\nabcd";
        let r = read_request(&mut &raw[..]).unwrap();
        assert_eq!((r.method.as_str(), r.path.as_str(), r.body.as_slice()), ("POST", "/v1/chat/completions", &b"abcd"[..]));
        assert_eq!(r.header("AUTHORIZATION"), Some("Bearer bz-1"));
        let chunked = b"POST /v1/x HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n";
        assert_eq!(read_request(&mut &chunked[..]).unwrap().body, b"abcde");
        assert!(read_request(&mut &b"\r\n"[..]).is_err());
    }

    #[test]
    fn key_and_body() {
        let r = |h: &str| Request { method: "GET".into(), path: "/".into(), headers: vec![("Authorization".into(), h.into())], body: vec![] };
        assert!(authorized(&r("Bearer bz-abc"), "bz-abc"));
        assert!(!authorized(&r("Bearer bz-abd"), "bz-abc"));
        assert!(!authorized(&r("Bearer "), ""), "no key: nobody gets in");
        let b = br#"{"model":"gpt-4o","messages":[],"chat_template_kwargs":{"enable_thinking":false},"id_slot":1}"#;
        let l: Value = serde_json::from_slice(&rewrite_body(b, "llamacpp", "qwen")).unwrap();
        assert_eq!((l["model"].as_str(), l["id_slot"].as_i64()), (Some("qwen"), Some(1)));
        let m: Value = serde_json::from_slice(&rewrite_body(b, "magnitude", "mag")).unwrap();
        assert!(m.get("chat_template_kwargs").is_none() && m.get("id_slot").is_none());
        assert_eq!(m["reasoning_effort"], "none");
        assert_eq!(rewrite_body(b"not json", "ollama", "x"), b"not json");
    }

    /// A fake engine on a free port that answers /v1/chat/completions with a short stream.
    fn fake_engine() -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let mut s = s;
                let req = read_request(&mut BufReader::new(s.try_clone().unwrap())).unwrap();
                let body: Value = serde_json::from_slice(&req.body).unwrap_or_default();
                let ok = req.header("authorization") == Some("Bearer engine-secret");
                let text = format!("data: {{\"model\":\"{}\",\"ok\":{ok}}}\n\ndata: [DONE]\n\n", body["model"].as_str().unwrap_or(""));
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n{text}", text.len());
            }
        });
        port
    }

    struct Fake(u16, Mutex<String>);
    impl Upstream for Fake {
        fn key(&self) -> String {
            self.1.lock().unwrap().clone()
        }
        fn connection(&self) -> Option<Connection> {
            (self.0 > 0).then(|| Connection { engine: "llamacpp".into(), base: format!("http://127.0.0.1:{}/v1", self.0), key: Some("engine-secret".into()), model: "qwen-local".into(), ..Default::default() })
        }
    }

    fn call(port: u16, method: &str, path: &str, key: &str, body: &str) -> (u16, String) {
        let a = ureq::AgentBuilder::new().timeout(Duration::from_secs(10)).build();
        let r = a.request(method, &format!("http://127.0.0.1:{port}{path}")).set("Authorization", &format!("Bearer {key}"));
        let r = if body.is_empty() { r.call() } else { r.send_string(body) };
        match r {
            Ok(x) => (x.status(), x.into_string().unwrap()),
            Err(ureq::Error::Status(c, x)) => (c, x.into_string().unwrap()),
            Err(e) => panic!("{e}"),
        }
    }

    #[test]
    fn passes_requests_to_the_engine() {
        let engine = fake_engine();
        let up = Arc::new(Fake(engine, Mutex::new("bz-test".into())));
        let srv = ApiServer::default();
        let port = srv.start(0, up.clone()).unwrap();
        assert_eq!(call(port, "GET", "/health", "", "").0, 200);
        assert_eq!(call(port, "POST", "/v1/chat/completions", "wrong", "{}").0, 401);
        let (c, models) = call(port, "GET", "/v1/models", "bz-test", "");
        assert!(c == 200 && models.contains("qwen-local"));
        let (c, out) = call(port, "POST", "/v1/chat/completions", "bz-test", r#"{"model":"anything","stream":true,"messages":[{"role":"user","content":"hi"}]}"#);
        assert_eq!(c, 200);
        assert!(out.contains(r#""model":"qwen-local","ok":true"#) && out.contains("[DONE]"), "{out}");
        // A new key works at once and the old one stops.
        *up.1.lock().unwrap() = "bz-new".into();
        assert_eq!(call(port, "GET", "/v1/models", "bz-test", "").0, 401);
        assert_eq!(call(port, "GET", "/v1/models", "bz-new", "").0, 200);
        srv.stop();
        std::thread::sleep(Duration::from_millis(200));
        assert!(TcpListener::bind(("127.0.0.1", port)).is_ok(), "port free after stop");
        // No engine: a clear 503.
        let none = Arc::new(Fake(0, Mutex::new("k".into())));
        let p2 = srv.start(0, none).unwrap();
        assert_eq!(call(p2, "GET", "/v1/models", "k", "").0, 503);
        srv.stop();
    }
}
