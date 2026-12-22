//! MCP (Model Context Protocol) client, ported from the Electron app's mcp.js: programs the user
//! adds on the Tools page (a file-system or database server, for example) give the model extra
//! tools. Each server is a local program spoken to over stdin/stdout with JSON-RPC 2.0 (MCP stdio
//! transport), started hidden. Every call is confirmed by the user in the chat before it runs.

use crate::App;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use tauri::State;

const PROTOCOL: &str = "2025-06-18";
const MAX_TOOLS: usize = 64;
const MAX_TEXT: usize = 60_000;

pub struct Server {
    pub cfg: Value,
    child: Mutex<Child>,
    stdin: Mutex<ChildStdin>,
    pending: Mutex<HashMap<u64, Sender<Result<Value, String>>>>,
    next: Mutex<u64>,
    pub tools: Mutex<Vec<Value>>,
    pub ready: Mutex<bool>,
    pub error: Mutex<Option<String>>,
    log: Arc<Mutex<String>>,
}

fn servers() -> &'static Mutex<HashMap<String, Arc<Server>>> {
    static S: OnceLock<Mutex<HashMap<String, Arc<Server>>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

/// npx, npm, uvx… are .cmd files on Windows and need the command shell; real programs run directly.
pub fn needs_shell(command: &str) -> bool {
    let l = command.to_ascii_lowercase();
    !(l.ends_with(".exe") || l.ends_with(".com")) && !command.contains(['\\', '/'])
}

/// One command-shell line, every argument quoted when needed (cmd /s /c "…").
pub fn shell_line(command: &str, args: &[String]) -> String {
    let q = |a: &str| if a.is_empty() || a.contains([' ', '\t', '"', '&', '|', '<', '>', '^', '(', ')', '%', '!']) { format!("\"{}\"", a.replace('"', "\\\"")) } else { a.to_string() };
    std::iter::once(command).chain(args.iter().map(String::as_str)).map(q).collect::<Vec<_>>().join(" ")
}

fn launch(cfg: &Value) -> std::io::Result<Child> {
    let command = cfg["command"].as_str().unwrap_or("");
    let args: Vec<String> = cfg["args"].as_array().into_iter().flatten().filter_map(|a| a.as_str().map(String::from)).collect();
    let mut cmd = if needs_shell(command) {
        let mut c = crate::util::hidden(std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".into()));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.raw_arg(format!("/d /s /c \"{}\"", shell_line(command, &args)));
        }
        c
    } else {
        let mut c = crate::util::hidden(command);
        c.args(&args);
        c
    };
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()
}

impl Server {
    fn send(&self, msg: &Value) -> Result<(), String> {
        let mut w = self.stdin.lock().unwrap();
        writeln!(w, "{msg}").and_then(|_| w.flush()).map_err(|e| format!("mcp-failed: {e}"))
    }

    pub fn request(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, String> {
        let id = {
            let mut n = self.next.lock().unwrap();
            *n += 1;
            *n
        };
        let (tx, rx) = channel();
        self.pending.lock().unwrap().insert(id, tx);
        if let Err(e) = self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})) {
            self.pending.lock().unwrap().remove(&id);
            return Err(e);
        }
        let r = rx.recv_timeout(timeout).unwrap_or_else(|_| Err(format!("mcp-failed: {method}: no answer")));
        self.pending.lock().unwrap().remove(&id);
        r
    }

    fn on_line(&self, line: &str) {
        let Ok(msg) = serde_json::from_str::<Value>(line.trim()) else { return };
        let id = msg["id"].as_u64();
        if msg["method"].is_string() {
            // Requests from the server (sampling, roots…) are not offered.
            if !msg["id"].is_null() {
                let _ = self.send(&json!({"jsonrpc": "2.0", "id": msg["id"], "error": {"code": -32601, "message": "not supported"}}));
            }
            return;
        }
        if let Some(tx) = id.and_then(|i| self.pending.lock().unwrap().remove(&i)) {
            let _ = tx.send(if msg["error"].is_object() { Err(format!("mcp-failed: {}", msg["error"]["message"].as_str().unwrap_or("error"))) } else { Ok(msg["result"].clone()) });
        }
    }

    fn summary(&self) -> Value {
        let ready = *self.ready.lock().unwrap();
        let tools: Vec<Value> = self.tools.lock().unwrap().iter().map(|t| json!({"name": t["name"], "description": t["description"]})).collect();
        json!({"id": self.cfg["id"], "name": self.cfg["name"], "ready": ready, "error": if ready { Value::Null } else { json!(self.error.lock().unwrap().clone()) }, "tools": tools})
    }

    fn stop(&self) {
        *self.ready.lock().unwrap() = false;
        let mut c = self.child.lock().unwrap();
        crate::util::kill_child(&mut c);
    }
}

/// Starts one server: initialize → initialized → tools/list.
pub fn start(cfg: &Value, version: &str) -> Value {
    let id = cfg["id"].as_str().unwrap_or("").to_string();
    stop_one(&id);
    let mut child = match launch(cfg) {
        Ok(c) => c,
        Err(e) => return json!({"id": id, "name": cfg["name"], "ready": false, "error": format!("mcp-start-failed: {e}"), "tools": []}),
    };
    let (stdin, stdout, stderr) = (child.stdin.take().unwrap(), child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let s = Arc::new(Server { cfg: cfg.clone(), child: Mutex::new(child), stdin: Mutex::new(stdin), pending: Mutex::default(), next: Mutex::new(0), tools: Mutex::default(), ready: Mutex::new(false), error: Mutex::new(None), log: Arc::default() });
    let log = s.log.clone();
    std::thread::spawn(move || {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let mut l = log.lock().unwrap();
            l.push_str(&line);
            l.push('\n');
            if l.len() > 4000 {
                let cut = l.len() - 4000;
                let cut = (cut..l.len()).find(|i| l.is_char_boundary(*i)).unwrap_or(0);
                l.drain(..cut);
            }
        }
    });
    let reader = s.clone();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            reader.on_line(&line);
        }
        // The program ended: wake every waiting call.
        *reader.ready.lock().unwrap() = false;
        let last = reader.log.lock().unwrap().trim().lines().last().unwrap_or("").to_string();
        let mut e = reader.error.lock().unwrap();
        if e.is_none() {
            *e = Some(format!("mcp-exited{}", if last.is_empty() { String::new() } else { format!(": {last}") }));
        }
        let why = e.clone().unwrap_or_default();
        for (_, tx) in reader.pending.lock().unwrap().drain() {
            let _ = tx.send(Err(why.clone()));
        }
    });
    servers().lock().unwrap().insert(id, s.clone());
    let init = s.request("initialize", json!({"protocolVersion": PROTOCOL, "capabilities": {}, "clientInfo": {"name": "Nakhla AI", "version": version}}), Duration::from_secs(60)).and_then(|_| {
        s.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))?;
        s.request("tools/list", json!({}), Duration::from_secs(30))
    });
    match init {
        Ok(res) => {
            let tools: Vec<Value> = res["tools"].as_array().into_iter().flatten().take(MAX_TOOLS).map(|t| {
                let schema = if t["inputSchema"].is_object() { t["inputSchema"].clone() } else { json!({"type": "object", "properties": {}}) };
                json!({"name": t["name"].as_str().unwrap_or(""), "description": t["description"].as_str().unwrap_or("").chars().take(1000).collect::<String>(), "inputSchema": schema})
            }).collect();
            *s.tools.lock().unwrap() = tools;
            *s.ready.lock().unwrap() = true;
        }
        Err(e) => {
            let mut er = s.error.lock().unwrap();
            if er.is_none() {
                *er = Some(e);
            }
        }
    }
    s.summary()
}

/// Starts every enabled server that is not running (and stops removed ones); returns their state.
pub fn ensure(list: &[Value], version: &str) -> Vec<Value> {
    let enabled: Vec<&Value> = list.iter().filter(|c| c["enabled"] == true).collect();
    let ids: Vec<String> = servers().lock().unwrap().keys().cloned().collect();
    for id in ids {
        if !enabled.iter().any(|c| c["id"] == json!(id)) {
            stop_one(&id);
        }
    }
    let todo: Vec<Value> = enabled.iter().filter(|c| !servers().lock().unwrap().get(c["id"].as_str().unwrap_or("")).is_some_and(|s| *s.ready.lock().unwrap())).map(|c| (*c).clone()).collect();
    let handles: Vec<_> = todo.into_iter().map(|c| {
        let v = version.to_string();
        std::thread::spawn(move || start(&c, &v))
    }).collect();
    for h in handles {
        let _ = h.join();
    }
    enabled.iter().map(|c| servers().lock().unwrap().get(c["id"].as_str().unwrap_or("")).map(|s| s.summary()).unwrap_or_else(|| json!({"id": c["id"], "name": c["name"], "ready": false, "error": "not started", "tools": []}))).collect()
}

/// The running servers' tools in the chat's OpenAI tool format. Names: mcp_<n>_<tool>, at most
/// 64 characters (the server's place n keeps them unique).
pub fn chat_tools(list: &[Value]) -> Vec<Value> {
    let mut out = vec![];
    for (n, c) in list.iter().filter(|c| c["enabled"] == true).enumerate() {
        let Some(s) = servers().lock().unwrap().get(c["id"].as_str().unwrap_or("")).cloned() else { continue };
        if !*s.ready.lock().unwrap() {
            continue;
        }
        let server_name = c["name"].as_str().unwrap_or("");
        for t in s.tools.lock().unwrap().iter() {
            let tool = t["name"].as_str().unwrap_or("");
            let name: String = format!("mcp_{n}_{tool}").chars().map(|ch| if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' { ch } else { '_' }).take(64).collect();
            let desc: String = format!("[{server_name}] {}", t["description"].as_str().unwrap_or("")).chars().take(1024).collect();
            out.push(json!({"server": c["id"], "serverName": server_name, "tool": tool, "spec": {"type": "function", "function": {"name": name, "description": desc, "parameters": t["inputSchema"]}}}));
        }
    }
    out
}

/// The text of a tools/call result (text parts, embedded text resources, others named).
pub fn result_text(res: &Value) -> String {
    let parts: Vec<String> = res["content"].as_array().into_iter().flatten().map(|c| match c["type"].as_str().unwrap_or("") {
        "text" => c["text"].as_str().unwrap_or("").to_string(),
        "resource" if c["resource"]["text"].is_string() => c["resource"]["text"].as_str().unwrap_or("").to_string(),
        other => format!("[{other}]"),
    }).collect();
    parts.join("\n").chars().take(MAX_TEXT).collect()
}

pub fn call(server: &str, tool: &str, args: Value) -> Result<Value, String> {
    let s = servers().lock().unwrap().get(server).cloned().filter(|s| *s.ready.lock().unwrap()).ok_or("mcp-not-running")?;
    let res = s.request("tools/call", json!({"name": tool, "arguments": if args.is_object() { args } else { json!({}) }}), Duration::from_secs(120))?;
    Ok(json!({"text": result_text(&res), "isError": res["isError"] == true}))
}

pub fn stop_one(id: &str) {
    if let Some(s) = servers().lock().unwrap().remove(id) {
        s.stop();
    }
}

pub fn stop_all() {
    let all: Vec<Arc<Server>> = servers().lock().unwrap().drain().map(|(_, s)| s).collect();
    for s in all {
        s.stop();
    }
}

// ---------- commands ----------

type S<'a> = State<'a, Arc<App>>;

#[tauri::command]
pub async fn mcp_ensure(app: tauri::AppHandle, st: S<'_>) -> Result<Vec<Value>, String> {
    let list = st.settings().mcp_servers;
    let v = app.package_info().version.to_string();
    tauri::async_runtime::spawn_blocking(move || ensure(&list, &v)).await.map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn mcp_tools(st: S) -> Vec<Value> {
    chat_tools(&st.settings().mcp_servers)
}

#[tauri::command]
pub async fn mcp_call(server: String, tool: String, args: Value) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || call(&server, &tool, args)).await.map_err(|e| e.to_string())?
}

#[tauri::command(async)]
pub fn mcp_stop(id: Option<String>) {
    match id {
        Some(i) => stop_one(&i),
        None => stop_all(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_rules_and_quoting() {
        assert!(needs_shell("npx") && needs_shell("uvx") && needs_shell("node"));
        assert!(!needs_shell("server.exe") && !needs_shell(r"C:\tools\server.cmd"));
        assert_eq!(shell_line("npx", &["-y".into(), "@x/server".into(), r"C:\My Files".into()]), r#"npx -y @x/server "C:\My Files""#);
        assert_eq!(shell_line("a", &["x&y".into()]), r#"a "x&y""#);
    }

    #[test]
    fn result_text_joins_parts() {
        let r = json!({"content": [{"type": "text", "text": "سطر"}, {"type": "image", "data": "…"}, {"type": "resource", "resource": {"text": "r"}}]});
        assert_eq!(result_text(&r), "سطر\n[image]\nr");
    }

    /// A tiny MCP server written as a PowerShell script (always on Windows): answers initialize,
    /// tools/list and tools/call (echo).
    #[test]
    #[cfg(windows)]
    fn talks_to_a_stdio_server() {
        let dir = std::env::temp_dir().join(format!("nakhla-mcp-{}", crate::util::random_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("echo.ps1");
        std::fs::write(&script, r#"
$in = [Console]::In
while ($null -ne ($line = $in.ReadLine())) {
  $m = $line | ConvertFrom-Json
  if ($null -eq $m.id) { continue }
  switch ($m.method) {
    'initialize' { $r = @{ protocolVersion = '2025-06-18'; capabilities = @{ tools = @{} }; serverInfo = @{ name = 'echo'; version = '1' } } }
    'tools/list' { $r = @{ tools = @(@{ name = 'echo'; description = 'Says it back'; inputSchema = @{ type = 'object'; properties = @{ text = @{ type = 'string' } } } }) } }
    'tools/call' { $r = @{ content = @(@{ type = 'text'; text = 'echo: ' + $m.params.arguments.text }) } }
    default { $r = @{} }
  }
  [Console]::Out.WriteLine((@{ jsonrpc = '2.0'; id = $m.id; result = $r } | ConvertTo-Json -Depth 10 -Compress))
  [Console]::Out.Flush()
}
"#).unwrap();
        let cfg = json!({"id": "t1", "name": "Echo", "command": "powershell.exe", "args": ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", script], "enabled": true});
        let st = ensure(&[cfg.clone()], "test");
        assert_eq!(st[0]["ready"], true, "{st:?}");
        let tools = chat_tools(&[cfg]);
        assert_eq!(tools[0]["spec"]["function"]["name"], "mcp_0_echo");
        let r = call("t1", "echo", json!({"text": "hello"})).unwrap();
        assert_eq!(r["text"], "echo: hello");
        stop_one("t1");
        assert!(call("t1", "echo", json!({})).is_err());
        let bad = ensure(&[json!({"id": "t2", "name": "Bad", "command": "no-such-program-xyz.exe", "args": [], "enabled": true})], "test");
        assert_eq!(bad[0]["ready"], false);
        let _ = std::fs::remove_dir_all(dir);
    }
}
