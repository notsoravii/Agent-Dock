use crate::*;
use agentdock_credentials::{MemoryStore, SecretStore};
use agentdock_discovery::{Options, scan};
use agentdock_storage::Store;
use agentdock_testing::{FAKE_KEY, FAKE_KEY_BODY, Sandbox};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;

struct Lab {
    s: Sandbox,
    store: Store,
    secrets: MemoryStore,
}

impl Lab {
    fn new() -> Lab {
        Lab { s: Sandbox::full(Os::current()), store: Store::in_memory().unwrap(), secrets: MemoryStore::default() }
    }
    fn ctx(&self) -> Ctx<'_> {
        Ctx { env: &self.s.env, store: &self.store, secrets: &self.secrets }
    }
    fn scan(&self) -> Inventory {
        scan(&self.s.env, Options { versions: false })
    }
}

fn custom(url: &str) -> ProviderRecord {
    ProviderRecord {
        id: "acme".into(),
        name: "Acme".into(),
        base_url: url.into(),
        env_key: Some("ACME_API_KEY".into()),
        model: None,
    }
}

#[test]
fn descriptions_are_validated() {
    check(&custom("https://llm.acme.example/v1")).unwrap();
    check(&custom("http://localhost:1234/v1")).unwrap();
    for url in [
        "http://acme.example/v1",
        "https://k@acme.example",
        "https://acme.example/?key=1",
        "acme",
        "http://localhost.evil.example",
    ] {
        assert!(check(&custom(url)).is_err(), "{url}");
    }
    let mut p = custom("https://a.example");
    p.env_key = Some(FAKE_KEY.into());
    let error = check(&p).unwrap_err().to_string();
    assert!(error.contains("not the key") && !error.contains(FAKE_KEY_BODY), "{error}");
    p = custom("https://a.example");
    p.id = "../x".into();
    assert!(check(&p).is_err());
}

#[test]
fn connect_then_disconnect_restores_the_file() {
    let lab = Lab::new();
    let groq = lookup(&lab.ctx(), "groq").unwrap();
    let path = lab.s.home(".codex/config.toml");
    let before = lab.s.read(&path);
    let codex = find("codex").unwrap();
    let plan = plan_connect(&lab.ctx(), &lab.scan(), &groq, None, &[codex], Scope::Global).unwrap();
    assert!(plan.warnings[0].contains("$GROQ_API_KEY"));
    plan.apply(&lab.ctx()).unwrap();
    assert_eq!(users(&lab.scan(), "groq"), ["codex"]);

    let again = plan_connect(&lab.ctx(), &lab.scan(), &groq, None, &[codex], Scope::Global).unwrap();
    assert!(again.is_empty() && again.notes[0].contains("already has"));

    plan_disconnect(&lab.ctx(), &lab.scan(), "groq", codex).unwrap().apply(&lab.ctx()).unwrap();
    assert!(users(&lab.scan(), "groq").is_empty());
    assert_eq!(lab.s.read(&path).trim_end(), before.trim_end());
}

#[test]
fn compatibility_is_judged_per_agent() {
    let lab = Lab::new();
    let table = compatibility(&lab.s.env, &lookup(&lab.ctx(), "deepseek").unwrap());
    let of = |id: &str| table.iter().find(|(a, _)| *a == id).unwrap().1.clone();
    assert!(of("opencode").is_ok());
    assert!(of("codex").unwrap_err().contains("Responses"));
    assert!(of("cursor").is_err());
}

#[test]
fn environment_providers_cannot_be_disconnected_by_editing() {
    let mut lab = Lab::new();
    lab.s = lab.s.var("GROQ_API_KEY", FAKE_KEY);
    let error = plan_disconnect(&lab.ctx(), &lab.scan(), "groq", find("aider").unwrap()).err().unwrap().to_string();
    assert!(error.contains("unset the variable"), "{error}");
}

fn serve(status: &'static str, body: &'static str) -> (String, std::thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let handle = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let head: Vec<String> = BufReader::new(stream.try_clone().unwrap())
            .lines()
            .map(Result::unwrap)
            .take_while(|l| !l.is_empty())
            .collect();
        write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        head.join("\n")
    });
    (url, handle)
}

#[test]
fn a_test_sends_the_registered_key_to_the_registered_host_only() {
    let lab = Lab::new();
    let (url, server) = serve("200 OK", r#"{"data":[{"id":"m1"},{"id":"m2"}]}"#);
    lab.store.put_provider(&custom(&url)).unwrap();
    lab.secrets.set(&provider_account("acme"), FAKE_KEY).unwrap();
    let trial = plan_test(&lab.ctx(), &lab.scan(), "acme", None).unwrap();
    assert_eq!((trial.url.as_str(), trial.key_source.as_str()), (format!("{url}/models").as_str(), "memory"));
    let report = test(&trial, Duration::from_secs(10));
    assert!(report.ok && report.models == ["m1", "m2"], "{report:?}");
    assert!(server.join().unwrap().contains(&format!("Bearer {FAKE_KEY}")));
    assert_eq!(stored_env(&lab.ctx()).unwrap(), [("ACME_API_KEY".to_string(), FAKE_KEY.to_string())]);
}

#[test]
fn rejected_keys_are_reported_without_showing_them() {
    let lab = Lab::new();
    let (url, server) = serve("401 Unauthorized", r#"{"error":"bad"}"#);
    lab.store.put_provider(&custom(&url)).unwrap();
    lab.secrets.set(&provider_account("acme"), FAKE_KEY).unwrap();
    let report = test(&plan_test(&lab.ctx(), &lab.scan(), "acme", None).unwrap(), Duration::from_secs(10));
    server.join().unwrap();
    assert!(!report.ok && report.detail.contains("rejected"));
    assert!(!format!("{report:?}").contains(FAKE_KEY_BODY));
}

#[test]
fn agent_tests_use_that_agents_own_key() {
    let lab = Lab::new();
    let inv = lab.scan();
    let trial = plan_test(&lab.ctx(), &inv, "anthropic", Some("claude")).unwrap();
    assert_eq!(
        (trial.url.as_str(), trial.key_source.as_str()),
        ("https://api.anthropic.com/v1/models", "plaintext in file")
    );
    assert!(
        plan_test(&lab.ctx(), &inv, "openrouter", Some("cline"))
            .err()
            .unwrap()
            .to_string()
            .contains("keeps this credential itself")
    );
    // Codex refers to a variable that is not set.
    assert!(
        plan_test(&lab.ctx(), &inv, "openrouter", Some("codex"))
            .err()
            .unwrap()
            .to_string()
            .contains("OPENROUTER_API_KEY")
    );
    assert!(plan_test(&lab.ctx(), &inv, "openrouter", Some("gemini")).is_err());
}

#[test]
fn a_goose_provider_file_is_not_overwritten_and_is_tested_at_the_right_address() {
    let mut lab = Lab::new();
    lab.s = lab.s.var("ACME_API_KEY", FAKE_KEY);
    let goose = find("goose").unwrap();
    let p = custom("https://llm.acme.example/v1");
    let connect = || plan_connect(&lab.ctx(), &lab.scan(), &p, Some("m"), &[goose], Scope::Global);
    connect().unwrap().apply(&lab.ctx()).unwrap();
    assert!(connect().err().unwrap().to_string().contains("already"));
    let trial = plan_test(&lab.ctx(), &lab.scan(), "custom_acme", Some("goose")).unwrap();
    assert_eq!(trial.url, "https://llm.acme.example/v1/models");
}

/// Aider ignores the provider's own variable; naming both would send the user
/// to the wrong one.
#[test]
fn only_the_variable_an_agent_reads_is_asked_for() {
    let lab = Lab::new();
    lab.secrets.set(&provider_account("acme"), FAKE_KEY).unwrap();
    let ask = |p: &ProviderRecord, agent: &str| {
        let plan = plan_connect(&lab.ctx(), &lab.scan(), p, Some("m"), &[find(agent).unwrap()], Scope::Global).unwrap();
        plan.warnings.join("; ")
    };
    let acme = custom("https://llm.acme.example/v1");
    let aider = ask(&acme, "aider");
    assert!(
        aider.contains("$OPENAI_API_KEY") && !aider.contains(acme.env_key.as_ref().unwrap()) && !aider.contains("exec"),
        "{aider}"
    );
    assert!(ask(&lookup(&lab.ctx(), "nvidia").unwrap(), "aider").contains("$NVIDIA_NIM_API_KEY"));
    let opencode = ask(&acme, "opencode");
    assert!(opencode.contains(acme.env_key.as_ref().unwrap()) && opencode.contains("agentdock exec"), "{opencode}");
}
