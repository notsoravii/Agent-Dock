use super::*;
use agentdock_config::{Format, apply};
use agentdock_testing::{ALL_OS, FAKE_KEY_BODY, Sandbox};

/// Apply an adapter's edits the way the real program does.
fn write(s: &Sandbox, path: &Path, edits: &[Edit]) {
    let before = std::fs::read_to_string(path).unwrap_or_default();
    let after =
        apply(&before, Format::of(path).unwrap(), edits).unwrap_or_else(|e| panic!("{}: {e:#}", path.display()));
    s.write(path, &after);
}

fn stdio() -> Transport {
    Transport::Stdio {
        command: Val::lit("uvx"),
        args: vec![Val::lit("mcp-server-time"), Val::lit("--tz"), Val::lit("Asia/Kolkata")],
        cwd: None,
        env: vec![("LEVEL".into(), Val::lit("info")), ("TIME_TOKEN".into(), Val::env("TIME_TOKEN"))],
    }
}

fn http() -> Transport {
    Transport::Http {
        url: Val::lit("https://time.example.com/mcp"),
        headers: vec![(
            "Authorization".into(),
            Val(vec![Seg::Lit("Bearer ".into()), Seg::Env { name: "TIME_TOKEN".into(), default: None }]),
        )],
    }
}

fn sorted(mut t: Transport) -> Transport {
    if let Transport::Stdio { env, .. } = &mut t {
        env.sort_by(|a, b| a.0.cmp(&b.0));
    }
    t
}

#[test]
fn every_agent_is_found_and_read_on_every_os() {
    for os in ALL_OS {
        let s = Sandbox::full(os);
        for adapter in all() {
            let agent = inspect(*adapter, &s.env);
            assert!(agent.installed, "{} on {os:?}", agent.name);
            assert!(!agent.evidence.is_empty());
            for file in &agent.files {
                assert!(matches!(file.status, FileStatus::Ok | FileStatus::Missing), "{file:?}");
            }
            if agent.capabilities.mcp.support == Support::Unsupported {
                assert!(agent.mcp.is_empty());
            } else {
                let gh =
                    agent.mcp.iter().find(|m| m.name == "github").unwrap_or_else(|| panic!("{} on {os:?}", agent.name));
                assert_eq!(gh.transport.endpoint(), Some("npx\u{1f}@modelcontextprotocol/server-github".into()));
            }
            assert!(!format!("{agent:?}{}", agent.to_json()).contains(FAKE_KEY_BODY), "{} leaks", agent.name);
        }
    }
}

#[test]
fn nothing_is_reported_on_an_empty_machine() {
    for os in ALL_OS {
        let s = Sandbox::new(os);
        for adapter in all() {
            let agent = inspect(*adapter, &s.env);
            assert!(
                !agent.installed && agent.evidence.is_empty() && agent.mcp.is_empty() && agent.providers.is_empty(),
                "{agent:?}"
            );
        }
    }
}

/// The core promise of `mcp connect`: what we write is what the agent (as
/// modelled by our reader, built from its documentation) reads back.
#[test]
fn servers_survive_a_round_trip_through_every_agent() {
    for os in ALL_OS {
        let s = Sandbox::full(os);
        for adapter in all().iter().filter(|a| a.capabilities().mcp.support != Support::Unsupported) {
            for scope in [Scope::Global, Scope::Project] {
                for server in [stdio(), http()] {
                    let Some(path) = adapter.mcp_file(&s.env, scope) else { continue };
                    let before = inspect(*adapter, &s.env).mcp.len();
                    let edits = adapter.mcp_add(&s.env, &load(&path).value, "time", &server).unwrap();
                    write(&s, &path, &edits);
                    let agent = inspect(*adapter, &s.env);
                    assert_eq!(agent.mcp.len(), before + 1, "{} {scope}", adapter.id());
                    let found = agent.mcp.iter().find(|m| m.name == "time").unwrap();
                    assert_eq!(
                        sorted(found.transport.clone()),
                        sorted(server),
                        "{} {scope}\n{}",
                        adapter.id(),
                        s.read(&path)
                    );
                    assert!(found.enabled && found.scope == scope && found.extras.is_empty(), "{found:?}");

                    let edits = adapter.mcp_remove(&load(&path).value, found).unwrap();
                    write(&s, &path, &edits);
                    assert_eq!(inspect(*adapter, &s.env).mcp.len(), before, "{}", adapter.id());
                }
            }
        }
    }
}

#[test]
fn capability_matrix_matches_behaviour() {
    let s = Sandbox::full(Os::Linux);
    let spec = ProviderSpec {
        id: "acme".into(),
        name: "Acme".into(),
        base_url: "https://llm.acme.example/v1".into(),
        env_key: Some("ACME_API_KEY".into()),
        model: Some("m1".into()),
    };
    for adapter in all() {
        let caps = adapter.capabilities();
        for cap in [caps.detection, caps.version, caps.skills, caps.mcp, caps.providers, caps.credentials] {
            assert_eq!(
                cap.support == Support::Supported,
                cap.note.is_empty(),
                "{}: every limitation needs a reason",
                adapter.id()
            );
            let refused = matches!(cap.support, Support::Unsupported | Support::ReadOnly);
            assert!(!refused || cap.note.starts_with(adapter.name()), "{}: shown on its own as an error", cap.note);
        }
        let writes_mcp = adapter.mcp_add(&s.env, &Value::Null, "x", &http()).is_ok();
        assert_eq!(writes_mcp, matches!(caps.mcp.support, Support::Supported | Support::Partial), "{}", adapter.id());
        assert_eq!(adapter.mcp_file(&s.env, Scope::Global).is_some(), writes_mcp, "{}", adapter.id());
        assert_eq!(
            !adapter.skill_dirs(&s.env).is_empty(),
            caps.skills.support != Support::Unsupported,
            "{}",
            adapter.id()
        );
        let writes_provider = adapter.provider_add(&s.env, Scope::Global, &spec).is_ok();
        assert_eq!(
            writes_provider,
            matches!(caps.providers.support, Support::Supported | Support::Partial),
            "{}",
            adapter.id()
        );
    }
}

#[test]
fn providers_survive_a_round_trip() {
    for (id, name, url, var) in [
        ("acme", "Acme", "https://llm.acme.example/v1", "ACME_API_KEY"),
        ("groq", "Groq", "https://api.groq.com/openai/v1", "GROQ_API_KEY"),
    ] {
        for agent_id in ["codex", "opencode", "continue", "goose"] {
            let s = Sandbox::full(Os::Linux);
            let adapter = find(agent_id).unwrap();
            let spec = ProviderSpec {
                id: id.into(),
                name: name.into(),
                base_url: url.into(),
                env_key: Some(var.into()),
                model: Some("m1".into()),
            };
            let edit = adapter.provider_add(&s.env, Scope::Global, &spec).unwrap();
            let original = std::fs::read_to_string(&edit.path).ok();
            write(&s, &edit.path, &edit.edits);
            let agent = inspect(adapter, &s.env);
            let kind = catalog::identify("?", Some(url));
            let found = agent
                .providers
                .iter()
                .find(|p| p.models == ["m1"])
                .unwrap_or_else(|| panic!("{agent_id}: {:?}", agent.providers));
            assert_eq!(found.kind, kind, "{agent_id}");
            assert_eq!(found.credential, CredSource::Env(var.into()), "{agent_id}");

            // Goose refuses to drop an active provider; ours is not active there.
            let undo = adapter.provider_remove(&s.env, found).unwrap();
            if undo.delete {
                assert!(original.is_none());
            } else {
                write(&s, &undo.path, &undo.edits);
                let after = inspect(adapter, &s.env);
                assert!(!after.providers.iter().any(|p| p.models == ["m1"]), "{agent_id}");
            }
        }
    }
}

#[test]
fn claude_reads_all_three_scopes() {
    let s = Sandbox::full(Os::Windows);
    s.write(&s.project(".mcp.json"), r#"{"mcpServers": {"team": {"type": "sse", "url": "https://t.example/sse"}}}"#);
    let agent = inspect(find("claude-code").unwrap(), &s.env);
    let seen: Vec<(&str, Scope, &str)> =
        agent.mcp.iter().map(|m| (m.name.as_str(), m.scope, m.transport.kind())).collect();
    assert!(seen.contains(&("docs", Scope::Global, "http")));
    assert!(seen.contains(&("local-db", Scope::Project, "stdio")), "{seen:?}");
    assert!(seen.contains(&("team", Scope::Project, "sse")));
}

#[test]
fn claude_servers_that_are_switched_off_are_not_enabled() {
    let s = Sandbox::full(Os::Linux);
    let project = s.env.project.as_ref().unwrap().to_string_lossy().replace('\\', "/");
    s.write(&s.project(".mcp.json"), r#"{"mcpServers": {"a": {"command": "x"}, "b": {"command": "y"}}}"#);
    s.write(&s.project(".claude/settings.local.json"), r#"{"disabledMcpjsonServers": ["a"]}"#);
    s.write(
        &s.home(".claude.json"),
        &format!(r#"{{"projects": {{"{project}": {{"mcpServers": {{"c": {{"command": "z"}}, "d": {{"command": "w"}}}}, "disabledMcpServers": ["c"]}}}}}}"#),
    );
    let agent = inspect(find("claude").unwrap(), &s.env);
    let on: Vec<&str> = agent.mcp.iter().filter(|m| m.enabled).map(|m| m.name.as_str()).collect();
    assert_eq!((agent.mcp.len(), on), (4, vec!["d", "b"]));
}

#[test]
fn gemini_uses_only_the_first_dotenv_it_finds() {
    let s = Sandbox::full(Os::Linux);
    let gemini = find("gemini").unwrap();
    assert!(inspect(gemini, &s.env).dotenv.iter().any(|d| d.name == "GEMINI_API_KEY"));
    s.write(&s.project(".env"), "UNRELATED=1\n");
    let names: Vec<String> = inspect(gemini, &s.env).dotenv.into_iter().map(|d| d.name).collect();
    assert_eq!(names, ["UNRELATED"], "a project .env hides the one in the home directory");
}

#[test]
fn working_directories_are_kept_or_refused() {
    let s = Sandbox::new(Os::Linux);
    let server = Transport::Stdio { command: Val::lit("x"), args: vec![], cwd: Some("/srv".into()), env: vec![] };
    for adapter in all().iter().filter(|a| a.capabilities().mcp.support != Support::Unsupported) {
        // Dropping it silently would start the server in the wrong place.
        let written = adapter.mcp_add(&s.env, &Value::Null, "t", &server);
        assert_eq!(written.is_err(), ["claude", "cursor", "windsurf"].contains(&adapter.id()), "{}", adapter.id());
        if let Ok(edits) = written {
            let path = adapter.mcp_file(&s.env, Scope::Global).unwrap();
            write(&s, &path, &edits);
            assert_eq!(inspect(*adapter, &s.env).mcp[0].transport, server, "{}", adapter.id());
        }
    }
}

#[test]
fn opencode_follows_the_dialect_already_in_the_file() {
    let s = Sandbox::new(Os::Linux);
    let path = s.home(".config/opencode/opencode.json");
    let adapter = find("opencode").unwrap();
    let edits = |text: &str| {
        s.write(&path, text);
        adapter.mcp_add(&s.env, &load(&path).value, "t", &http()).unwrap()[0].path().join(".")
    };
    assert_eq!(edits(r#"{"mcp": {"servers": {"a": {"type": "local", "command": ["x"]}}}}"#), "mcp.servers.t");
    assert_eq!(edits(r#"{"mcp": {"a": {"type": "local", "command": ["x"]}}}"#), "mcp.t");
    // A V1 server that happens to be named "servers".
    assert_eq!(edits(r#"{"mcp": {"servers": {"type": "local", "command": ["x"]}}}"#), "mcp.t");
    assert_eq!(edits("{}"), "mcp.t");
}

#[test]
fn unsupported_translations_are_refused_with_a_reason() {
    let s = Sandbox::new(Os::Linux);
    let sse = Transport::Sse { url: Val::lit("https://x.example/sse"), headers: vec![] };
    for id in ["codex", "goose", "opencode"] {
        assert!(
            find(id).unwrap().mcp_add(&s.env, &Value::Null, "x", &sse).err().unwrap().to_string().contains("SSE"),
            "{id}"
        );
    }
    let renamed =
        Transport::Stdio { command: Val::lit("x"), args: vec![], cwd: None, env: vec![("A".into(), Val::env("B"))] };
    for id in ["codex", "goose"] {
        assert!(find(id).unwrap().mcp_add(&s.env, &Value::Null, "x", &renamed).is_err(), "{id}");
    }
}

#[test]
fn codex_will_not_be_given_a_provider_it_cannot_use() {
    let s = Sandbox::new(Os::Linux);
    let codex = find("codex").unwrap();
    let mut spec = ProviderSpec {
        id: "deepseek".into(),
        name: "DeepSeek".into(),
        base_url: "https://api.deepseek.com/v1".into(),
        env_key: None,
        model: None,
    };
    assert!(codex.provider_add(&s.env, Scope::Global, &spec).err().unwrap().to_string().contains("Responses"));
    spec.id = "openai".into();
    assert!(codex.provider_add(&s.env, Scope::Global, &spec).is_err(), "built-in ids are reserved");
}

#[test]
fn aider_keys_are_found_wherever_they_hide() {
    let s = Sandbox::new(Os::Linux).var("GROQ_API_KEY", "gsk_abcdefghijklmnopqrst");
    s.write(
        &s.home(".aider.conf.yml"),
        "model: deepseek/deepseek-chat\nopenai-api-key: abc\napi-key:\n  - gemini=def\n",
    );
    let agent = inspect(find("aider").unwrap(), &s.env);
    let by: Vec<(&str, String, bool)> =
        agent.providers.iter().map(|p| (p.kind.as_str(), p.credential.describe(), p.active)).collect();
    assert!(by.contains(&("openai", "plaintext in file".into(), false)), "{by:?}");
    assert!(by.contains(&("gemini", "plaintext in file".into(), false)));
    assert!(by.contains(&("deepseek", "env $DEEPSEEK_API_KEY".into(), true)));
    assert!(by.contains(&("groq", "env $GROQ_API_KEY".into(), false)));
}

#[test]
fn relocated_configuration_is_honoured() {
    let s = Sandbox::new(Os::Linux);
    let custom = s.home("elsewhere");
    s.write(&custom.join("config.toml"), "[mcp_servers.x]\ncommand = \"y\"\n");
    let env = s.env.clone().with_var("CODEX_HOME", &custom.to_string_lossy());
    assert_eq!(inspect(find("codex").unwrap(), &env).mcp.len(), 1);
    assert_eq!(inspect(find("codex").unwrap(), &s.env).mcp.len(), 0);
}

#[test]
fn malformed_files_are_reported_not_hidden() {
    let s = Sandbox::full(Os::Linux);
    s.write(&s.home(".codex/config.toml"), "model = \n");
    let agent = inspect(find("codex").unwrap(), &s.env);
    assert!(agent.files.iter().any(|f| matches!(f.status, FileStatus::Malformed(_))));
}

#[test]
fn unknown_agents_are_rejected_with_the_valid_names() {
    assert!(find("clippy").err().unwrap().to_string().contains("codex"));
}

#[test]
fn addresses_with_credentials_are_not_printed() {
    let s = Sandbox::new(Os::Linux)
        .var("ANTHROPIC_API_KEY", "x")
        .var("ANTHROPIC_BASE_URL", "https://user:hunter2@proxy.example");
    s.binary("claude");
    let agent = inspect(find("claude").unwrap(), &s.env);
    let text = format!("{agent:?}{}", agent.to_json());
    assert!(text.contains("proxy.example") && !text.contains("hunter2"), "{text}");
}
