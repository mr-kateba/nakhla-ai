//! OpenAI-compatible chat with streaming (server-sent events), the same for every engine.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

#[derive(Debug, PartialEq, Default, Clone)]
pub struct Delta {
    pub content: String,
    pub reasoning: String,
    pub done: bool,
    pub tokens: Option<u64>,
    pub tps: Option<f64>,
    /// Pieces of tool calls (OpenAI `delta.tool_calls`), joined by `index` in `stream`.
    pub tool_calls: Vec<Value>,
}

/// One SSE line: `data: {...}` / `data: [DONE]`. Other lines (comments, blanks) give None.
pub fn parse_line(line: &str) -> Option<Delta> {
    let data = line.trim_end_matches('\r').strip_prefix("data:")?.trim_start();
    if data == "[DONE]" {
        return Some(Delta { done: true, ..Default::default() });
    }
    let v: Value = serde_json::from_str(data).ok()?;
    let d = &v["choices"][0]["delta"];
    let mut out = Delta {
        content: d["content"].as_str().unwrap_or("").into(),
        // llama.cpp: reasoning_content; some servers: reasoning
        reasoning: d["reasoning_content"].as_str().or(d["reasoning"].as_str()).unwrap_or("").into(),
        ..Default::default()
    };
    if let Some(tc) = d["tool_calls"].as_array() {
        out.tool_calls = tc.clone();
    }
    if let Some(t) = v["timings"].as_object() {
        out.tokens = t.get("predicted_n").and_then(|x| x.as_u64());
        out.tps = t.get("predicted_per_second").and_then(|x| x.as_f64());
    }
    if let Some(n) = v["usage"]["completion_tokens"].as_u64() {
        out.tokens = Some(n);
    }
    Some(out)
}

pub struct Request<'a> {
    pub base: &'a str,
    pub key: Option<&'a str>,
    pub model: &'a str,
    pub messages: Vec<Value>,
    pub temperature: Option<f32>,
    pub sampling: Value,
    /// llama.cpp chat templates: think before answering (Qwen3.5, Gemma 4). None = leave out.
    pub thinking: Option<bool>,
}

#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct Stats {
    pub tokens: u64,
    pub tps: f64,
    pub ms: u64,
    pub stopped: bool,
    /// The model asked for tools: [{id, type, function: {name, arguments}}].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<Value>,
}

/// Adds a streamed tool-call piece to the calls so far (name and arguments come in pieces).
pub fn merge_tool_call(calls: &mut Vec<Value>, piece: &Value) {
    let i = piece["index"].as_u64().unwrap_or(0).min(63) as usize;
    while calls.len() <= i {
        calls.push(json!({"id": "", "type": "function", "function": {"name": "", "arguments": ""}}));
    }
    let c = &mut calls[i];
    if let Some(id) = piece["id"].as_str().filter(|s| !s.is_empty()) {
        c["id"] = json!(id);
    }
    for k in ["name", "arguments"] {
        if let Some(s) = piece["function"][k].as_str() {
            let cur = c["function"][k].as_str().unwrap_or("").to_string();
            c["function"][k] = json!(cur + s);
        }
    }
}

/// Streams a reply; `on(delta)` for each piece. Stops early (keeping what came) on `cancel`.
pub fn stream(req: Request, cancel: &AtomicBool, mut on: impl FnMut(&Delta)) -> Result<Stats, String> {
    let mut body = json!({ "model": req.model, "messages": req.messages, "stream": true, "stream_options": {"include_usage": true} });
    if let Some(s) = req.sampling.as_object() {
        for (k, v) in s {
            body[k] = v.clone();
        }
    }
    if let Some(t) = req.temperature {
        body["temperature"] = json!(t);
    }
    if let Some(on) = req.thinking {
        body["chat_template_kwargs"] = json!({ "enable_thinking": on });
    }
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).timeout_read(Duration::from_secs(600)).build();
    let mut r = agent.post(&format!("{}/chat/completions", req.base)).set("Content-Type", "application/json");
    if let Some(k) = req.key {
        r = r.set("Authorization", &format!("Bearer {k}"));
    }
    let resp = r.send_json(body).map_err(|e| match e {
        ureq::Error::Status(code, resp) => format!("http {code}: {}", resp.into_string().unwrap_or_default().chars().take(300).collect::<String>()),
        e => format!("network: {e}"),
    })?;
    let t0 = Instant::now();
    let mut first: Option<Instant> = None;
    let mut stats = Stats::default();
    let mut pieces = 0u64;
    for line in BufReader::new(resp.into_reader()).lines() {
        if cancel.load(Ordering::Relaxed) {
            stats.stopped = true;
            break;
        }
        let line = line.map_err(|e| format!("network: {e}"))?;
        let Some(d) = parse_line(&line) else { continue };
        if d.done {
            break;
        }
        if !d.content.is_empty() || !d.reasoning.is_empty() {
            first.get_or_insert_with(Instant::now);
            pieces += 1;
        }
        if let Some(n) = d.tokens {
            stats.tokens = n;
        }
        if let Some(t) = d.tps {
            stats.tps = t;
        }
        for p in &d.tool_calls {
            merge_tool_call(&mut stats.tool_calls, p);
        }
        on(&d);
    }
    if stats.tokens == 0 {
        stats.tokens = pieces;
    }
    if stats.tps == 0.0 {
        if let Some(f) = first {
            let s = f.elapsed().as_secs_f64();
            if s > 0.05 {
                stats.tps = stats.tokens as f64 / s;
            }
        }
    }
    stats.ms = t0.elapsed().as_millis() as u64;
    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn parses_sse() {
        assert_eq!(parse_line(r#"data: {"choices":[{"delta":{"content":"مرحبا"}}]}"#).unwrap().content, "مرحبا");
        assert_eq!(parse_line(r#"data: {"choices":[{"delta":{"reasoning_content":"hmm"}}]}"#).unwrap().reasoning, "hmm");
        assert!(parse_line("data: [DONE]").unwrap().done);
        assert!(parse_line(": keep-alive").is_none());
        assert!(parse_line("").is_none());
        let t = parse_line(r#"data: {"choices":[],"timings":{"predicted_n":12,"predicted_per_second":80.5}}"#).unwrap();
        assert_eq!((t.tokens, t.tps), (Some(12), Some(80.5)));
    }

    #[test]
    fn joins_tool_call_pieces() {
        let mut calls = vec![];
        for line in [
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","type":"function","function":{"name":"list_","arguments":""}}]}}]}"#,
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"name":"folder","arguments":"{\"path\":"}}]}}]}"#,
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"Desktop\"}"}}]}}]}"#,
        ] {
            for p in parse_line(line).unwrap().tool_calls {
                merge_tool_call(&mut calls, &p);
            }
        }
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0]["id"], "c1");
        assert_eq!(calls[0]["function"]["name"], "list_folder");
        assert_eq!(calls[0]["function"]["arguments"], r#"{"path":"Desktop"}"#);
    }

    #[test]
    fn streams_from_a_fake_server() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/v1", l.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut len = 0usize;
            loop {
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap();
                }
                if line == "\r\n" {
                    break;
                }
            }
            let mut body = vec![0; len];
            std::io::Read::read_exact(&mut r, &mut body).unwrap();
            let v: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(v["stream"], true);
            assert_eq!(v["model"], "m");
            assert_eq!(v["chat_template_kwargs"]["enable_thinking"], false);
            write!(s, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n").unwrap();
            for w in ["أهلاً", " و", "سهلاً"] {
                write!(s, "data: {}\n\n", json!({"choices": [{"delta": {"content": w}}]})).unwrap();
                s.flush().unwrap();
                std::thread::sleep(Duration::from_millis(20));
            }
            write!(s, "data: [DONE]\n\n").unwrap();
        });
        let mut text = String::new();
        let cancel = AtomicBool::new(false);
        let st = stream(Request { base: &base, key: Some("k"), model: "m", messages: vec![json!({"role": "user", "content": "hi"})], temperature: Some(0.2), sampling: Value::Null, thinking: Some(false) }, &cancel, |d| text.push_str(&d.content)).unwrap();
        assert_eq!(text, "أهلاً وسهلاً");
        assert_eq!(st.tokens, 3);
    }
}
