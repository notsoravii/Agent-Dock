//! Connecting to an MCP server. This runs the configured command or contacts
//! the configured URL, so callers must have the user's explicit agreement.

use agentdock_core::{Env, Transport, Val, mask, printable};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

#[derive(Debug, Serialize)]
pub struct Report {
    pub ok: bool,
    pub detail: String,
    pub server: Option<String>,
    pub protocol: Option<String>,
    pub tools: Vec<String>,
    pub millis: u64,
}

const PROTOCOL: &str = "2025-06-18";
const MAX_BYTES: u64 = 8 * 1024 * 1024;

/// Perform the MCP handshake and list tools. No tool is ever called.
pub fn test(env: &Env, server: &Transport, limit: Duration) -> Report {
    let start = Instant::now();
    let mut hidden: Vec<String> =
        server.bindings().iter().filter_map(|(_, v)| v.resolve(env).ok()).filter(|v| v.len() >= 4).collect();
    hidden.extend(server.literal_secrets().into_iter().map(|(_, s)| s.to_string()));
    hidden.extend(server.required_env().iter().filter_map(|v| env.var(v)).map(String::from).filter(|v| v.len() >= 4));
    hidden.sort_by_key(|s| std::cmp::Reverse(s.len()));
    let result = match server {
        Transport::Stdio { command, args, cwd, env: vars } => {
            stdio(env, command, args, cwd.as_deref(), vars, start + limit)
        }
        Transport::Http { url, headers } => http(env, url, headers, limit),
        Transport::Sse { url, headers } => sse(env, url, headers, limit),
        Transport::Other(kind) => Err(anyhow!("AgentDock cannot test the `{kind}` transport")),
    };
    // Servers echo what they were given; never let that reach the screen.
    let clean =
        |text: &str| printable(&mask::redact(&hidden.iter().fold(text.to_string(), |t, s| t.replace(s, "••••"))));
    let mut report = result.unwrap_or_else(|e| Report {
        ok: false,
        detail: format!("{e:#}"),
        server: None,
        protocol: None,
        tools: vec![],
        millis: 0,
    });
    report.detail = clean(&report.detail);
    report.server = report.server.as_deref().map(clean);
    report.protocol = report.protocol.as_deref().map(clean);
    report.tools = report.tools.iter().map(|t| clean(t)).collect();
    report.millis = start.elapsed().as_millis() as u64;
    report
}

fn initialize() -> Value {
    json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": PROTOCOL,
        "capabilities": {},
        "clientInfo": {"name": "agentdock", "version": env!("CARGO_PKG_VERSION")},
    }})
}

fn connected(hello: &Value, tools: Option<&Value>) -> Result<Report> {
    if let Some(error) = hello.get("error") {
        bail!("the server refused to initialize: {}", error["message"].as_str().unwrap_or("unknown error"));
    }
    let info = &hello["result"];
    ensure!(info.is_object(), "the server's answer is not MCP");
    let name = info["serverInfo"]["name"].as_str().unwrap_or("unnamed");
    let version = info["serverInfo"]["version"].as_str().unwrap_or("");
    let tools: Vec<String> = tools
        .and_then(|t| t["result"]["tools"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|t| t["name"].as_str().map(String::from))
        .collect();
    Ok(Report {
        ok: true,
        detail: format!("connected, {} tool(s)", tools.len()),
        server: Some(format!("{name} {version}").trim().into()),
        protocol: info["protocolVersion"].as_str().map(String::from),
        tools,
        millis: 0,
    })
}

// ---- stdio ----

fn stdio(
    env: &Env,
    command: &Val,
    args: &[Val],
    cwd: Option<&str>,
    vars: &[(String, Val)],
    deadline: Instant,
) -> Result<Report> {
    let program = command.resolve(env)?;
    let path = env.find_binary(&program).with_context(|| format!("the command `{program}` was not found"))?;
    let mut cmd = Command::new(path);
    cmd.env_clear().envs(env.public_vars());
    for arg in args {
        cmd.arg(arg.resolve(env)?);
    }
    for (key, val) in vars {
        cmd.env(key, val.resolve(env)?);
    }
    if let Some(dir) = cwd.map(std::path::Path::new).or(env.project.as_deref()) {
        cmd.current_dir(dir);
    }
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("the server could not be started")?;
    let mut session = Session::new(child)?;
    let result = session.handshake(deadline);
    let errors = session.stop();
    result.map_err(|e| if errors.is_empty() { e } else { anyhow!("{e:#}; it said: {errors}") })
}

struct Session {
    child: Child,
    lines: Receiver<String>,
    errors: Receiver<String>,
}

impl Session {
    fn new(mut child: Child) -> Result<Session> {
        let out = child.stdout.take().context("no stdout")?;
        let err = child.stderr.take().context("no stderr")?;
        Ok(Session { child, lines: pump(out), errors: pump(err) })
    }

    fn send(&mut self, message: &Value) -> Result<()> {
        let stdin = self.child.stdin.as_mut().context("no stdin")?;
        writeln!(stdin, "{message}").and_then(|()| stdin.flush()).context("the server stopped listening")
    }

    fn wait_for(&mut self, id: i64, deadline: Instant) -> Result<Value> {
        loop {
            match self.lines.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                // Anything else on stdout is a notification or stray logging.
                Ok(line) => {
                    if let Ok(value) = serde_json::from_str::<Value>(&line)
                        && value["id"] == id
                        && value.get("method").is_none()
                    {
                        return Ok(value);
                    }
                }
                Err(RecvTimeoutError::Timeout) => bail!("the server started but did not answer in time"),
                Err(RecvTimeoutError::Disconnected) => bail!("the server exited before answering"),
            }
        }
    }

    fn handshake(&mut self, deadline: Instant) -> Result<Report> {
        // A server that dies at once makes the write fail; its exit is the
        // better explanation, so read before complaining.
        let sent = self.send(&initialize());
        let hello = self.wait_for(1, deadline)?;
        sent?;
        self.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))?;
        let mut tools = None;
        if hello["result"]["capabilities"].get("tools").is_some() {
            self.send(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}))?;
            tools = Some(self.wait_for(2, deadline)?);
        }
        connected(&hello, tools.as_ref())
    }

    /// Close politely, then end the whole process tree. Returns the last lines
    /// of stderr.
    fn stop(mut self) -> String {
        drop(self.child.stdin.take());
        let polite = Instant::now() + Duration::from_millis(1500);
        while Instant::now() < polite && matches!(self.child.try_wait(), Ok(None)) {
            std::thread::sleep(Duration::from_millis(20));
        }
        if matches!(self.child.try_wait(), Ok(None)) {
            // Not yet reaped, so the id still belongs to the process we started.
            let id = self.child.id();
            #[cfg(windows)]
            let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &id.to_string()]).output();
            #[cfg(unix)]
            let _ = Command::new("kill").args(["-KILL", "--", &format!("-{id}")]).output();
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        let mut lines: Vec<String> = vec![];
        while let Ok(line) = self.errors.recv_timeout(Duration::from_millis(100)) {
            lines.push(line);
        }
        let tail = lines.iter().rev().filter(|l| !l.trim().is_empty()).take(3).map(|l| l.trim()).collect::<Vec<_>>();
        tail.into_iter().rev().collect::<Vec<_>>().join(" | ").chars().take(400).collect()
    }
}

fn pump(from: impl Read + Send + 'static) -> Receiver<String> {
    let (send, receive) = channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(from.take(MAX_BYTES));
        let mut line = vec![];
        while matches!(reader.read_until(b'\n', &mut line), Ok(n) if n > 0) {
            if send.send(String::from_utf8_lossy(&line).into_owned()).is_err() {
                break;
            }
            line.clear();
        }
    });
    receive
}

// ---- remote ----

struct Remote<'a> {
    agent: ureq::Agent,
    url: String,
    headers: Vec<(&'a str, String)>,
    session: Option<String>,
}

impl<'a> Remote<'a> {
    fn new(env: &Env, url: &Val, headers: &'a [(String, Val)], limit: Duration) -> Result<Remote<'a>> {
        let open = headers.is_empty() && url.env_names().next().is_none();
        let url = url.resolve(env)?;
        let open = open && mask::redact_url(&url) == url;
        let host = agentdock_adapters::catalog::host(&url).context("the URL is not valid")?;
        ensure!(
            url.starts_with("https://") || crate::is_local(&host) || open,
            "refusing to send credentials over unencrypted http"
        );
        // Redirects are not followed: headers may hold credentials meant for
        // this host only.
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(limit))
            .http_status_as_error(false)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .user_agent(concat!("agentdock/", env!("CARGO_PKG_VERSION")))
            .build()
            .into();
        let headers = headers.iter().map(|(k, v)| Ok((k.as_str(), v.resolve(env)?))).collect::<Result<_>>()?;
        Ok(Remote { agent, url, headers, session: None })
    }

    fn post(&mut self, message: &Value) -> Result<Option<Value>> {
        let mut request = self.agent.post(&self.url).header("Accept", "application/json, text/event-stream");
        for (key, value) in &self.headers {
            request = request.header(*key, value);
        }
        if let Some(id) = &self.session {
            request = request.header("Mcp-Session-Id", id).header("MCP-Protocol-Version", PROTOCOL);
        }
        let response = request.send_json(message).context("the server could not be reached")?;
        explain(response.status().as_u16(), response.headers().get("location").and_then(|v| v.to_str().ok()))?;
        if let Some(id) = response.headers().get("mcp-session-id").and_then(|v| v.to_str().ok()) {
            self.session = Some(id.into());
        }
        let stream = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|t| t.starts_with("text/event-stream"));
        let wanted = &message["id"];
        let reader = BufReader::new(response.into_body().into_reader().take(MAX_BYTES));
        if wanted.is_null() {
            return Ok(None);
        }
        if !stream {
            return Ok(Some(serde_json::from_reader(reader).context("the server's answer is not MCP")?));
        }
        for line in reader.lines() {
            if let Some(value) = line?.strip_prefix("data:").and_then(|d| serde_json::from_str::<Value>(d.trim()).ok())
                && value["id"] == *wanted
            {
                return Ok(Some(value));
            }
        }
        bail!("the server closed the stream without answering")
    }
}

/// Turn an HTTP status into something a person can act on.
fn explain(status: u16, location: Option<&str>) -> Result<()> {
    match status {
        200..=299 => Ok(()),
        300..=399 => bail!("the server redirects to {}", location.map_or("another address".into(), mask::redact_url)),
        401 | 403 => {
            bail!("reachable, but it requires authorization (HTTP {status}); sign in from the agent or add credentials")
        }
        404 | 405 => bail!("reachable, but there is no MCP endpoint at this URL (HTTP {status})"),
        _ => bail!("the server answered with HTTP {status}"),
    }
}

fn http(env: &Env, url: &Val, headers: &[(String, Val)], limit: Duration) -> Result<Report> {
    let mut remote = Remote::new(env, url, headers, limit)?;
    let hello = remote.post(&initialize())?.context("no answer")?;
    if hello.get("error").is_some() {
        return connected(&hello, None);
    }
    remote.post(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))?;
    let mut tools = None;
    if hello["result"]["capabilities"].get("tools").is_some() {
        tools = remote.post(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}))?;
    }
    connected(&hello, tools.as_ref())
}

/// The older two-channel transport. Only the event stream is opened; that
/// proves the server is there without completing a handshake.
fn sse(env: &Env, url: &Val, headers: &[(String, Val)], limit: Duration) -> Result<Report> {
    let remote = Remote::new(env, url, headers, limit)?;
    let mut request = remote.agent.get(&remote.url).header("Accept", "text/event-stream");
    for (key, value) in &remote.headers {
        request = request.header(*key, value);
    }
    let response = request.call().context("the server could not be reached")?;
    explain(response.status().as_u16(), response.headers().get("location").and_then(|v| v.to_str().ok()))?;
    let reader = BufReader::new(response.into_body().into_reader().take(64 * 1024));
    for line in reader.lines() {
        if line?.trim_end() == "event: endpoint" {
            return Ok(Report {
                ok: true,
                detail: "the event stream opened (legacy SSE; tools were not listed)".into(),
                server: None,
                protocol: None,
                tools: vec![],
                millis: 0,
            });
        }
    }
    bail!("the server did not announce an MCP endpoint")
}
