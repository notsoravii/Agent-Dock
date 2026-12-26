use crate::probe::test;
use crate::*;
use agentdock_backup::Ctx;
use agentdock_credentials::MemoryStore;
use agentdock_discovery::{Options, scan};
use agentdock_storage::Store;
use agentdock_testing::{FAKE_KEY, FAKE_KEY_BODY, Sandbox};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::time::Duration;

fn scanned(s: &Sandbox) -> Inventory {
    scan(&s.env, Options { versions: false })
}

fn agents(ids: &[&str]) -> Vec<&'static dyn Adapter> {
    ids.iter().map(|i| find(i).unwrap()).collect()
}

fn apply(s: &Sandbox, plan: Plan) {
    let (store, secrets) = (Store::in_memory().unwrap(), MemoryStore::default());
    plan.apply(&Ctx { env: &s.env, store: &store, secrets: &secrets }).unwrap();
}

#[test]
fn connect_translates_references_between_agents() {
    let s = Sandbox::full(Os::current());
    let inv = scanned(&s);
    // `docs` only exists in Claude; `local-db` only in Claude's project scope.
    let docs = pick(&inv, "docs", None).unwrap();
    let plan = plan_add(
        &s.env,
        &inv,
        "docs",
        &docs.transport,
        &agents(&["codex", "gemini", "goose", "continue"]),
        Scope::Global,
        Secrets::Refuse,
    )
    .unwrap();
    assert_eq!(plan.changes.len(), 4);
    apply(&s, plan);
    assert_eq!(scanned(&s).mcp().filter(|m| m.name == "docs" && m.transport.kind() == "http").count(), 5);

    let github = pick(&inv, "github", Some("claude")).unwrap();
    let project =
        plan_add(&s.env, &inv, "gh2", &github.transport, &agents(&["cursor"]), Scope::Project, Secrets::Refuse)
            .unwrap();
    assert!(project.warnings.iter().any(|w| w.contains("already runs this server as `github`")));
    assert!(project.warnings.iter().any(|w| w.contains("GITHUB_TOKEN")));
    apply(&s, project);
    assert!(s.read(&s.project(".cursor/mcp.json")).contains("${env:GITHUB_TOKEN}"));
}

#[test]
fn literal_secrets_are_never_copied_silently() {
    let s = Sandbox::full(Os::current());
    let inv = scanned(&s);
    let leaky = pick(&inv, "github", Some("windsurf")).unwrap();
    let plan = |secrets| plan_add(&s.env, &inv, "copy", &leaky.transport, &agents(&["claude"]), Scope::Global, secrets);
    let error = plan(Secrets::Refuse).err().unwrap().to_string();
    assert!(error.contains("GITHUB_TOKEN") && !error.contains(FAKE_KEY_BODY), "{error}");
    let preview = |p: &Plan| format!("{:?}", p.preview(&s.env.home));
    assert!(!preview(&plan(Secrets::Copy).unwrap()).contains(FAKE_KEY_BODY));
    apply(&s, plan(Secrets::Reference).unwrap());
    let text = s.read(&s.home(".claude.json"));
    assert!(!text.contains(FAKE_KEY_BODY) && text.contains("${GITHUB_TOKEN}"));
    // Picking prefers a definition that has no literal secret.
    assert!(write_blockers(&pick(&inv, "github", None).unwrap().transport).is_empty());
}

#[test]
fn conflicts_and_unsupported_agents_are_refused() {
    let s = Sandbox::full(Os::current());
    let inv = scanned(&s);
    let other = Transport::Http { url: Val::lit("https://x.example"), headers: vec![] };
    let add = |name: &str, agent: &str| {
        plan_add(&s.env, &inv, name, &other, &agents(&[agent]), Scope::Global, Secrets::Refuse)
            .map(|p| p.is_empty())
            .map_err(|e| e.to_string())
    };
    assert!(add("github", "claude").unwrap_err().contains("different server"));
    assert!(add("x", "aider").unwrap_err().contains("Aider"));
    assert!(add("bad name", "claude").unwrap_err().contains("--as"));
    s.write(&s.home(".cursor/mcp.json"), "{ nope");
    assert!(
        plan_add(&s.env, &scanned(&s), "x", &other, &agents(&["cursor"]), Scope::Global, Secrets::Refuse)
            .err()
            .unwrap()
            .to_string()
            .contains("must be fixed")
    );
}

#[test]
fn removing_everywhere_leaves_nothing_else_changed() {
    let s = Sandbox::full(Os::current());
    let (plan, who) = plan_remove(&scanned(&s), "github", None, None).unwrap();
    assert_eq!(who.len(), 9);
    apply(&s, plan);
    let inv = scanned(&s);
    assert_eq!(inv.mcp().filter(|m| m.name == "github").count(), 0);
    assert!(inv.mcp().any(|m| m.name == "docs"));
    assert!(s.read(&s.home(".codex/config.toml")).starts_with("# Codex\nmodel ="));
    assert!(s.read(&s.home(".config/opencode/opencode.jsonc")).contains("// daily driver"));

    let (plan, _) = plan_remove(&inv, "docs", Some("claude"), None).unwrap();
    assert!(plan.notes[0].contains("last place"));
    assert!(plan_remove(&inv, "docs", Some("codex"), None).is_err());
}

#[test]
fn export_and_import_round_trip_without_secrets() {
    let s = Sandbox::full(Os::current());
    s.write(&s.home(".gemini/settings.json"), &format!(r#"{{"mcpServers": {{"remote": {{"httpUrl": "https://r.example/mcp", "headers": {{"Authorization": "Bearer {FAKE_KEY}"}}}}}}}}"#));
    let text = serde_json::to_string_pretty(&export(&scanned(&s), &[]).unwrap()).unwrap();
    assert!(!text.contains(FAKE_KEY_BODY) && text.contains("Bearer ${REMOTE_AUTHORIZATION}"), "{text}");
    let back = import(&text).unwrap();
    assert!(back.iter().any(|(n, t)| n == "docs" && t.kind() == "http"));
    assert!(back.iter().any(|(n, t)| n == "github" && t.required_env() == ["GITHUB_TOKEN"]));
    let code = import(r#"{"servers": {"a": {"command": "x", "env": {"T": "${env:T}"}}}}"#).unwrap();
    assert_eq!(code[0].1.required_env(), ["T"]);
    for bad in ["{", "[]", "{}", r#"{"mcpServers": {"a": {}}}"#] {
        assert!(import(bad).is_err(), "{bad}");
    }
}

#[test]
fn static_checks_find_common_mistakes() {
    let s = Sandbox::full(Os::current());
    let check = |transport| {
        crate::check(
            &s.env,
            &McpServer {
                name: "x".into(),
                agent: "claude",
                scope: Scope::Global,
                file: "f".into(),
                pointer: vec![],
                transport,
                enabled: true,
                extras: vec![],
            },
        )
        .join("; ")
    };
    let run = |c: &str| check(Transport::Stdio { command: Val::lit(c), args: vec![], cwd: None, env: vec![] });
    let url = |u: &str| check(Transport::Http { url: Val::lit(u), headers: vec![("A".into(), Val::env("T"))] });
    assert_eq!(run("codex"), "");
    assert!(run("npx -y thing").contains("belong in `args`"));
    assert!(run("missing-tool").contains("not found"));
    assert!(run("").contains("empty"));
    assert_eq!(url("https://a.example/mcp") + &url("http://localhost:3000/mcp"), "");
    assert!(url("http://a.example/mcp").contains("unencrypted"));
    assert!(url("a.example").contains("not a valid"));
    assert!(!is_local("localhost.evil.example") && is_local("[::1]:80") && is_local("127.0.0.1:9"));
}

/// Answers HTTP requests with the given responses, one connection each, and
/// returns the raw requests.
fn serve(responses: Vec<String>) -> (String, std::thread::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let handle = std::thread::spawn(move || {
        responses
            .into_iter()
            .map(|response| {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let (mut head, mut length) = (String::new(), 0);
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if let Some(n) = line.to_lowercase().strip_prefix("content-length:") {
                        length = n.trim().parse().unwrap();
                    }
                    if line.trim().is_empty() {
                        break;
                    }
                    head += &line;
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                stream.write_all(response.as_bytes()).unwrap();
                head + &String::from_utf8(body).unwrap()
            })
            .collect()
    });
    (url, handle)
}

fn reply(status: &str, headers: &str, body: &str) -> String {
    format!("HTTP/1.1 {status}\r\nConnection: close\r\nContent-Length: {}\r\n{headers}\r\n{body}", body.len())
}

const HELLO: &str = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"fake","version":"9"}}}"#;
const TOOLS: &str = r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"echo"},{"name":"add"}]}}"#;

#[test]
fn http_servers_are_tested_with_a_real_handshake() {
    let env = Env::new(Os::current(), "/nowhere").with_var("T", FAKE_KEY);
    let (url, server) = serve(vec![
        reply("200 OK", "Content-Type: application/json\r\nMcp-Session-Id: s1\r\n", HELLO),
        reply("202 Accepted", "", ""),
        reply("200 OK", "Content-Type: text/event-stream\r\n", &format!("event: message\ndata: {TOOLS}\n\n")),
    ]);
    let headers = vec![("Authorization".into(), Val::parse("Bearer ${T}", EnvSyntax::Braces))];
    let report = test(&env, &Transport::Http { url: Val::lit(url), headers }, Duration::from_secs(10));
    assert!(report.ok, "{report:?}");
    assert_eq!(
        (report.server.as_deref(), report.tools.as_slice()),
        (Some("fake 9"), &["echo".to_string(), "add".into()][..])
    );
    let requests = server.join().unwrap();
    assert!(requests[0].contains(FAKE_KEY) && requests[2].to_lowercase().contains("mcp-session-id: s1"));
}

#[test]
fn http_failures_are_explained_and_scrubbed() {
    let env = Env::new(Os::current(), "/nowhere");
    let try_it = |response: String| {
        let (url, server) = serve(vec![response]);
        let headers = vec![("X-Key".into(), Val::lit("hunter2-value"))];
        let report = test(&env, &Transport::Http { url: Val::lit(url), headers }, Duration::from_secs(10));
        server.join().unwrap();
        assert!(!report.ok && !report.detail.contains("hunter2"), "{report:?}");
        report.detail
    };
    assert!(try_it(reply("401 Unauthorized", "", "")).contains("requires authorization"));
    // A redirect would hand the header to another host.
    assert!(
        try_it(reply("302 Found", "Location: https://evil.example/\r\n", ""))
            .contains("redirects to https://evil.example")
    );
    assert!(
        try_it(reply(
            "200 OK",
            "Content-Type: application/json\r\n",
            r#"{"id":1,"error":{"message":"bad hunter2-value"}}"#
        ))
        .contains("bad ••••")
    );
    assert!(try_it(reply("200 OK", "Content-Type: application/json\r\n", "<html>")).contains("not MCP"));
    let insecure =
        Transport::Http { url: Val::lit("http://a.example/mcp"), headers: vec![("K".into(), Val::lit("v"))] };
    assert!(test(&env, &insecure, Duration::from_secs(5)).detail.contains("unencrypted"));
}

// `set /p` may swallow several lines at once, so the batch server does not wait
// for each message; it lingers instead of exiting while the client writes.
const PAUSE: &str = "%SystemRoot%\\System32\\ping.exe -n 2 127.0.0.1 >nul";

/// A stdio server written in the platform's own shell.
fn script(s: &Sandbox, name: &str, batch: &str, sh: &str) -> Transport {
    let path = s.home("bin").join(if cfg!(windows) { format!("{name}.cmd") } else { name.into() });
    s.write(&path, &if cfg!(windows) { format!("@echo off\r\n{batch}\r\n") } else { format!("#!/bin/sh\n{sh}\n") });
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    Transport::Stdio {
        command: Val::lit(name),
        args: vec![],
        cwd: None,
        env: vec![("T".into(), Val::lit("hunter2-value"))],
    }
}

fn machine() -> Sandbox {
    let mut s = Sandbox::new(Os::current()).var("OTHER_API_KEY", FAKE_KEY);
    for var in ["SystemRoot", "ComSpec", "PATHEXT"] {
        if let Ok(value) = std::env::var(var) {
            s = s.var(var, &value);
        }
    }
    s
}

#[test]
fn stdio_servers_are_tested_with_a_real_handshake() {
    let s = machine();
    let batch = format!("set /p a=\r\necho starting\r\necho {HELLO}\r\nset /p b=\r\necho {TOOLS}\r\n{PAUSE}");
    let sh = format!("read a; echo starting; echo '{HELLO}'; read b; read c; echo '{TOOLS}'");
    let report = test(&s.env, &script(&s, "good", &batch, &sh), Duration::from_secs(20));
    assert!(report.ok && report.tools == ["echo", "add"], "{report:?}");
}

#[test]
fn stdio_failures_are_explained_and_scrubbed() {
    let s = machine();
    let dies = script(
        &s,
        "dies",
        "echo token %T% other [%OTHER_API_KEY%] 1>&2\r\nexit /b 1",
        "echo \"token $T other [$OTHER_API_KEY]\" >&2; exit 1",
    );
    let report = test(&s.env, &dies, Duration::from_secs(20));
    assert!(!report.ok && report.detail.contains("token •••• other []"), "{report:?}");

    let hangs = script(&s, "hangs", &format!(":loop\r\n{PAUSE}\r\ngoto loop"), "while :; do sleep 1; done");
    let start = std::time::Instant::now();
    let report = test(&s.env, &hangs, Duration::from_secs(1));
    assert!(report.detail.contains("did not answer in time") || report.detail.contains("not found"), "{report:?}");
    assert!(start.elapsed() < Duration::from_secs(10), "the process tree is ended");

    let missing = Transport::Stdio { command: Val::lit("nope"), args: vec![], cwd: None, env: vec![] };
    assert!(test(&s.env, &missing, Duration::from_secs(1)).detail.contains("not found"));
    let unset = Transport::Stdio { command: Val::lit("good"), args: vec![Val::env("UNSET_X")], cwd: None, env: vec![] };
    s.binary("good");
    assert!(test(&s.env, &unset, Duration::from_secs(1)).detail.contains("UNSET_X is not set"));
}

#[test]
fn entries_that_are_not_servers_are_never_overwritten() {
    let s = Sandbox::full(Os::current());
    let inv = scanned(&s);
    let server = Transport::Http { url: Val::lit("https://x.example/mcp"), headers: vec![] };
    // `developer` is Goose's own extension; `GitHub` becomes the key `github`.
    for name in ["developer", "GitHub"] {
        let plan = plan_add(&s.env, &inv, name, &server, &agents(&["goose"]), Scope::Global, Secrets::Refuse);
        assert!(plan.err().unwrap().to_string().contains("already has"), "{name}");
    }
}

#[test]
fn a_secret_in_the_address_is_not_sent_unencrypted() {
    let env = Env::new(Os::current(), "/nowhere").with_var("T", FAKE_KEY);
    for url in ["http://a.example/mcp?api_key=hunter2", "http://a.example/${T}/mcp"] {
        let server = Transport::Http { url: Val::parse(url, EnvSyntax::Braces), headers: vec![] };
        let report = test(&env, &server, Duration::from_secs(5));
        assert!(report.detail.contains("unencrypted"), "{report:?}");
    }
}

/// Goose lowercases names, so these two would overwrite each other.
#[test]
fn servers_of_one_plan_do_not_replace_each_other() {
    let s = Sandbox::full(Os::current());
    let inv = scanned(&s);
    let docs = pick(&inv, "docs", None).unwrap().transport.clone();
    let mut plan = Plan::new("mcp", "import");
    let mut add = |name: &str, agent: &str| {
        plan_add_to(&mut plan, &s.env, &inv, name, &docs, &agents(&[agent]), Scope::Global, Secrets::Refuse)
            .map_err(|e| e.to_string())
    };
    for agent in ["continue", "codex", "goose"] {
        add("New", agent).unwrap();
    }
    add("other", "continue").unwrap();
    add("new", "codex").unwrap();
    assert!(add("new", "goose").unwrap_err().contains("already has an entry"));
}

#[test]
fn disconnecting_touches_one_place_and_names_the_other() {
    let s = Sandbox::full(Os::current());
    s.write(&s.project(".cursor/mcp.json"), r#"{"mcpServers": {"github": {"command": "npx"}}}"#);
    let remove = |scope| {
        plan_remove(&scanned(&s), "github", Some("cursor"), Some(scope)).map(|(p, _)| p).map_err(|e| e.to_string())
    };
    let plan = remove(Scope::Global).unwrap();
    assert!(plan.changes.len() == 1 && plan.notes.iter().any(|n| n.contains("keeps the one in")), "{:?}", plan.notes);
    apply(&s, plan);
    assert!(remove(Scope::Global).err().unwrap().contains("--local"));
    apply(&s, remove(Scope::Project).unwrap());
    assert!(!scanned(&s).mcp().any(|m| m.name == "github" && m.agent == "cursor"));
}
