//! The real binary against synthetic homes. Every run gets a cleared
//! environment, its own `AGENTDOCK_HOME` and no keychain, and every byte it
//! prints is checked for leaked keys.

use agentdock_core::Os;
use agentdock_testing::{FAKE_KEY, FAKE_KEY_BODY, Sandbox};
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

struct Run {
    code: i32,
    out: String,
    err: String,
}

impl Run {
    #[track_caller]
    fn ok(self) -> Run {
        assert_eq!(self.code, 0, "stdout:\n{}\nstderr:\n{}", self.out, self.err);
        self
    }
    #[track_caller]
    fn fails(self, with: &str) -> Run {
        assert_eq!(self.code, 1, "stdout:\n{}\nstderr:\n{}", self.out, self.err);
        assert!(format!("{}{}", self.out, self.err).contains(with), "expected `{with}` in:\n{}{}", self.out, self.err);
        self
    }
    #[track_caller]
    fn has(self, text: &str) -> Run {
        assert!(self.out.contains(text), "expected `{text}` in:\n{}", self.out);
        self
    }
    #[track_caller]
    fn lacks(self, text: &str) -> Run {
        assert!(!self.out.contains(text), "unexpected `{text}` in:\n{}", self.out);
        self
    }
    #[track_caller]
    fn json(self) -> Value {
        serde_json::from_str(&self.out).unwrap_or_else(|e| panic!("{e}: {}\n{}", self.out, self.err))
    }
}

struct Lab {
    s: Sandbox,
    vars: Vec<(String, String)>,
    path: Vec<PathBuf>,
}

impl Lab {
    fn new() -> Lab {
        let s = Sandbox::full(Os::current());
        s.binary("npx");
        Lab { path: vec![s.home("bin")], s, vars: vec![] }
    }

    fn var(mut self, key: &str, value: &str) -> Lab {
        self.vars.push((key.into(), value.into()));
        self
    }

    fn with_git(mut self) -> Lab {
        self.path.push(git_dir());
        self
    }

    fn command(&self, args: &[&str]) -> Command {
        let temp = self.s.env.home.with_file_name("tmp");
        std::fs::create_dir_all(&temp).unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_agentdock"));
        cmd.env_clear();
        for key in ["SystemRoot", "ComSpec", "PATHEXT"] {
            if let Some(value) = std::env::var_os(key) {
                cmd.env(key, value);
            }
        }
        cmd.env("PATH", std::env::join_paths(&self.path).unwrap())
            .env("AGENTDOCK_HOME", &self.s.env.home)
            .env("AGENTDOCK_KEYCHAIN", "off")
            .envs(["TMP", "TEMP", "TMPDIR"].map(|k| (k, &temp)))
            .envs(self.vars.iter().map(|(k, v)| (k, v)))
            .current_dir(&self.s.env.home)
            .arg("--project")
            .arg(self.s.env.project.as_ref().unwrap())
            .args(args)
            .stdin(Stdio::null());
        cmd
    }

    fn run(&self, args: &[&str]) -> Run {
        finish(self.command(args).output().unwrap(), args)
    }

    fn piped(&self, args: &[&str], input: &str) -> Run {
        let mut child =
            self.command(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        finish(child.wait_with_output().unwrap(), args)
    }

    #[track_caller]
    fn json(&self, args: &[&str]) -> Value {
        self.run(&[args, &["--json"]].concat()).ok().json()
    }

    /// Every file, folder and link outside the history database.
    fn tree(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        fn walk(dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.ends_with("agentdock.db") {
                    continue;
                }
                if entry.file_type().unwrap().is_dir() {
                    out.insert(path.clone(), b"<dir>".to_vec());
                    walk(&path, out);
                } else {
                    let bytes = std::fs::read(&path).unwrap_or_else(|_| b"<link>".to_vec());
                    out.insert(path, bytes);
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(&self.s.env.home, &mut out);
        walk(self.s.env.project.as_ref().unwrap(), &mut out);
        out
    }

    fn agents_of(&self, skill: &str) -> Vec<String> {
        let list = self.json(&["skills", "list"]);
        let mine = list.as_array().unwrap().iter().filter(|s| s["name"] == skill);
        mine.flat_map(|s| s["agents"].as_array().unwrap()).map(|a| a.as_str().unwrap().into()).collect()
    }

    fn servers(&self, name: &str) -> Vec<String> {
        let list = self.json(&["mcp", "list"]);
        list.as_array()
            .unwrap()
            .iter()
            .filter(|m| m["name"] == name)
            .map(|m| m["agent"].as_str().unwrap().into())
            .collect()
    }
}

#[track_caller]
fn finish(output: std::process::Output, args: &[&str]) -> Run {
    let text = |b: &[u8]| String::from_utf8(b.to_vec()).expect("output is UTF-8");
    let run = Run { code: output.status.code().unwrap(), out: text(&output.stdout), err: text(&output.stderr) };
    assert!(
        !run.out.contains(FAKE_KEY_BODY) && !run.err.contains(FAKE_KEY_BODY),
        "{args:?} leaks:\n{}\n{}",
        run.out,
        run.err
    );
    assert!(!run.out.contains('\u{1b}'), "colors when not on a terminal");
    assert!(!run.err.contains("panicked"), "{args:?}: {}", run.err);
    run
}

fn git_dir() -> PathBuf {
    let name = if cfg!(windows) { "git.exe" } else { "git" };
    std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .find(|d| d.join(name).is_file())
        .expect("the tests need git")
}

fn text(path: &Path) -> String {
    path.to_str().unwrap().into()
}

// ---- reading ----

#[test]
fn every_read_command_works_as_text_and_json() {
    let lab = Lab::new();
    let commands: [&[&str]; 21] = [
        &["scan"],
        &["status"],
        &["map"],
        &["map", "codex"],
        &["map", "--broken"],
        &["map", "--shared"],
        &["map", "--duplicates"],
        &["map", "--removable"],
        &["agents", "list"],
        &["agents", "matrix"],
        &["skills", "list"],
        &["skills", "search", "review"],
        &["skills", "inspect", "review"],
        &["api", "list"],
        &["api", "inspect", "openrouter"],
        &["mcp", "list"],
        &["mcp", "inspect", "github"],
        &["credentials"],
        &["audit"],
        &["history"],
        &["config", "files"],
    ];
    lab.run(&["status"]).ok(); // creates AgentDock's own folder
    let before = lab.tree();
    for args in commands {
        let plain = lab.run(args).ok();
        assert!(!plain.out.trim().is_empty(), "{args:?} prints nothing");
        assert!(lab.json(args).is_object() || lab.json(args).is_array());
    }
    assert!(lab.tree() == before, "reading changed something");
}

#[test]
fn answers_are_true() {
    let lab = Lab::new();
    let status = lab.json(&["status"]);
    assert_eq!(status["agents"].as_array().unwrap().len(), 10);
    assert_eq!(status["agents"][0]["version"], "1.2.3");
    assert_eq!((status["skills"].as_u64(), status["mcp_servers"].as_u64()), (Some(2), Some(3)));
    lab.run(&["status"]).ok().has("Skills 2  ·  MCP servers 3").has("Missing credentials 2");
    lab.run(&["credentials"]).ok().has(if cfg!(windows) {
        "env $OPENROUTER_API_KEY from ~\\.continue\\.env"
    } else {
        "env $OPENROUTER_API_KEY from ~/.continue/.env"
    });

    for agent in ["claude", "codex", "opencode", "cursor", "windsurf", "cline", "continue", "gemini", "aider", "goose"]
    {
        let v = lab.json(&["agents", "inspect", agent]);
        assert_eq!((v["id"].as_str(), v["installed"].as_bool()), (Some(agent), Some(true)));
        lab.run(&["agents", "inspect", agent]).ok().has("Configuration files");
    }
    assert_eq!(lab.json(&["agents", "inspect", "Claude Code"])["id"], "claude", "display names work too");
    lab.run(&["map", "OPENROUTER_API_KEY"]).ok().has("authenticates with (not set)").has("config.toml");
    lab.run(&["map", "review"]).ok().has("Not connected: codex");
    let broken = lab.json(&["map", "--broken"]);
    assert!(broken["edges"].as_array().unwrap().iter().all(|e| e["broken"].is_string()));
    assert_eq!(lab.json(&["map", "--shared"])[0]["places"].as_array().unwrap().len(), 9);
    let rows = lab.json(&["credentials"]);
    assert!(
        rows.as_array().unwrap().iter().any(|c| c["owner"] == "anthropic"
            && c["status"] == "exposed"
            && c["masked"].as_str().unwrap().contains("••••")),
        "{rows}"
    );
    let rules: Vec<String> =
        lab.json(&["audit"]).as_array().unwrap().iter().map(|f| f["rule"].as_str().unwrap().into()).collect();
    assert!(
        rules.contains(&"plaintext-secret".to_string()) && rules.contains(&"missing-variable".to_string()),
        "{rules:?}"
    );
    lab.run(&["skills", "list", "--agent", "claude"]).ok().has("review").lacks("research ");
}

#[test]
fn scan_reports_what_changed_since_last_time() {
    let lab = Lab::new();
    assert_eq!(lab.json(&["scan"])["changes"]["added"].as_array().unwrap().len(), 0);
    lab.s.skill(&lab.s.home(".claude/skills"), "fresh");
    lab.run(&["scan"]).ok().has("New since the last scan").has("skill fresh");
    std::fs::remove_dir_all(lab.s.home(".claude/skills/fresh")).unwrap();
    lab.run(&["scan"]).ok().has("Gone since the last scan");
}

#[test]
fn an_empty_machine_is_not_an_error() {
    let mut lab = Lab::new();
    lab.s = Sandbox::new(Os::current());
    lab.path = vec![lab.s.home("bin")];
    lab.run(&["status"]).ok().has("No supported agent was found");
    lab.run(&["audit"]).ok().has("No problems found");
    lab.run(&["history"]).ok();
    assert_eq!(lab.json(&["skills", "list"]).as_array().unwrap().len(), 0);
    lab.run(&["backup"]).fails("nothing to back up");
    lab.run(&["restore", "--last"]).fails("no change to undo");
}

#[test]
fn without_a_terminal_the_summary_is_printed() {
    let lab = Lab::new();
    lab.run(&[]).ok().has("Findings:");
    assert!(lab.json(&[])["findings"]["high"].is_u64());
}

#[test]
fn doctor_reports_limits_without_failing() {
    let lab = Lab::new();
    let v = lab.json(&["doctor"]);
    assert_eq!(v["ok"], true);
    let of = |name: &str| v["checks"].as_array().unwrap().iter().find(|c| c["check"] == name).unwrap()["ok"].clone();
    assert_eq!((of("data folder"), of("credential store"), of("git")), (true.into(), false.into(), false.into()));
    lab.s.write(&lab.s.home(".gemini/settings.json"), "{ nope");
    lab.run(&["doctor"]).fails("broken: ~");
}

#[test]
fn config_validation_sets_the_exit_code() {
    let lab = Lab::new();
    lab.run(&["config", "validate"]).ok().has("0 with problems");
    lab.s.write(&lab.s.home(".codex/config.toml"), "model = ");
    lab.run(&["config", "validate"]).fails("malformed");
    let v = lab.run(&["config", "validate", "--json"]);
    assert_eq!(v.code, 1);
    assert_eq!(v.json()["ok"], false);
}

#[test]
fn config_export_never_overwrites() {
    let lab = Lab::new();
    assert_eq!(lab.run(&["config", "export"]).ok().json()["agents"].as_array().unwrap().len(), 10);
    let target = lab.s.home("inventory.json");
    assert!(lab.json(&["config", "export", "-o", &text(&target)])["written"].is_string());
    let written = lab.s.read(&target);
    assert!(!written.contains(FAKE_KEY_BODY) && written.contains("\"agents\""));
    let precious = lab.s.home(".claude.json");
    let before = lab.s.read(&precious);
    lab.run(&["config", "export", "-o", &text(&precious)]).fails("cannot create");
    assert_eq!(lab.s.read(&precious), before);
    let other = lab.s.home("other.json");
    assert!(lab.json(&["config", "export", "-o", &text(&other), "--dry-run"])["written"].is_null() && !other.exists());
    lab.run(&["config", "export", "-o", &text(&precious), "--dry-run"]).fails("already exists");
}

// ---- agreeing to changes ----

#[test]
fn nothing_changes_without_agreement() {
    let lab = Lab::new();
    lab.s.skill(&lab.s.home("downloads"), "pdf");
    let source = text(&lab.s.home("downloads/pdf"));
    lab.run(&["backup"]).ok();
    let backup = lab.json(&["backup", "list"])["backups"][0]["id"].as_str().unwrap().to_string();
    lab.run(&["api", "add", "groq"]).ok();
    lab.s.write(&lab.s.home(".cursor/mcp.json"), "{}");
    let changes: [&[&str]; 14] = [
        &["skills", "install", &source, "--agent", "claude"],
        &["skills", "connect", "review", "--agent", "codex"],
        &["skills", "disconnect", "review", "--agent", "claude", "--shared"],
        &["skills", "remove", "review", "--shared"],
        &["mcp", "add", "x", "--agent", "claude", "--", "npx", "thing"],
        &["mcp", "connect", "docs", "--agent", "codex"],
        &["mcp", "disconnect", "docs", "--agent", "claude"],
        &["mcp", "remove", "docs"],
        &["api", "connect", "groq", "--agent", "opencode"],
        &["api", "disconnect", "openrouter", "--agent", "codex"],
        &["api", "remove", "groq"],
        &["backup", "delete", &backup],
        &["backup", "prune", "--keep", "0"],
        &["restore", &backup],
    ];
    let before = lab.tree();
    std::thread::scope(|scope| {
        for args in changes {
            let lab = &lab;
            scope.spawn(move || {
                lab.run(args).fails("--yes");
                lab.run(&[&["--dry-run"], args].concat()).ok();
                lab.run(&[&["--json"], args].concat()).fails("--yes");
                let v = lab.run(&[&["--dry-run", "--json", "--yes"], args].concat()).ok().json();
                assert!(v.is_object() && v["applied"] != true && v["deleted"] != true, "{v}");
            });
        }
    });
    assert!(lab.tree() == before, "a refused or dry run changed something");
    assert!(lab.json(&["history"]).as_array().unwrap().is_empty());
    assert_eq!(lab.json(&["api", "list"])["registered"].as_array().unwrap().len(), 1);
}

#[test]
fn changes_report_what_they_did() {
    let lab = Lab::new();
    let v = lab.json(&["mcp", "connect", "docs", "--agent", "codex,gemini", "--yes"]);
    assert_eq!(v["applied"], true);
    assert_eq!(v["files"].as_array().unwrap().len(), 2);
    assert!(v["preview"].as_array().unwrap().iter().any(|l| l.as_str().unwrap().starts_with("Added:")));
    let history = lab.json(&["history"]);
    assert_eq!(
        (&history[0]["id"], &history[0]["backup"], history[0]["status"].as_str()),
        (&v["operation"], &v["backup"], Some("applied"))
    );
    lab.run(&["mcp", "connect", "docs", "--agent", "codex", "--yes"])
        .ok()
        .has("already has docs")
        .has("Nothing to change.");
}

#[test]
fn bad_input_is_explained() {
    let lab = Lab::new();
    lab.run(&["agents", "inspect", "clippy"]).fails("expected one of: claude");
    lab.run(&["skills", "inspect", "nope"]).fails("no skill called `nope`");
    lab.run(&["skills", "connect", "review", "--yes"]).fails("--agent");
    lab.run(&["skills", "connect", "review", "--agent", "aider", "--yes"]).fails("Aider");
    lab.run(&["skills", "install", "not-a-source", "--yes"]).fails("neither a folder");
    lab.run(&["mcp", "inspect", "nope"]).fails("no MCP server");
    lab.run(&["mcp", "add", "x", "--agent", "claude", "--yes"]).fails("--url");
    lab.run(&["mcp", "add", "bad name", "--agent", "claude", "--yes", "--", "npx"]).fails("bad name");
    lab.run(&["mcp", "add", "x", "--agent", "claude", "--url", "https://a.example", "-H", "nocolon", "--yes"])
        .fails("Name: value");
    lab.run(&["api", "inspect", "nope"]).fails("unknown provider");
    lab.run(&["api", "connect", "deepseek", "--agent", "codex", "--yes"]).fails("Responses");
    lab.run(&["map", "nope"]).fails("nothing called `nope`");
    lab.run(&["restore", "../../etc"]).fails("not a backup id");
    lab.run(&["restore", "20200101-000000"]).fails("no backup");
    lab.run(&["exec", "no-such-program"]).fails("was not found");
    assert_eq!(lab.run(&["frobnicate"]).code, 2);
    assert_eq!(lab.run(&["restore"]).code, 2);
    let v = lab.run(&["agents", "inspect", "clippy", "--json"]);
    assert!(v.code == 1 && v.out.is_empty());
    assert!(serde_json::from_str::<Value>(&v.err).unwrap()["error"].as_str().unwrap().contains("unknown agent"));
    let mut missing = lab.command(&["status"]);
    missing.args(["--project", &text(&lab.s.home("nowhere"))]);
    assert_ne!(missing.output().unwrap().status.code(), Some(0));
}

// ---- skills ----

#[test]
fn skills_from_folder_to_removal() {
    let lab = Lab::new();
    lab.s.skill(&lab.s.home("downloads"), "pdf");
    let source = text(&lab.s.home("downloads/pdf"));
    lab.run(&["skills", "install", &source, "--yes"]).ok().has("Installed but not connected");
    assert!(lab.agents_of("pdf").is_empty());
    lab.run(&["skills", "list", "--unused"]).ok().has("pdf").has("not connected").lacks("review");
    lab.run(&["skills", "install", &source, "--yes"]).fails("already exists");
    lab.run(&["skills", "connect", "pdf", "--agent", "claude,codex", "--yes"]).ok().has("is shared");
    let agents = lab.agents_of("pdf");
    assert!(agents.contains(&"claude".into()) && agents.contains(&"codex".into()), "{agents:?}");
    // The library folder is in use, through links or copies.
    lab.run(&["skills", "list"]).ok().lacks("not connected");
    lab.run(&["skills", "list", "--unused"]).ok().lacks("pdf");
    lab.run(&["skills", "inspect", "pdf"]).ok().has("Installed from").has("connected");

    lab.run(&["skills", "disconnect", "pdf", "--agent", "codex", "--yes"]).fails("--shared");
    lab.run(&["skills", "disconnect", "pdf", "--agent", "codex", "--shared", "--yes"])
        .ok()
        .has("will also lose this skill");
    assert!(!lab.agents_of("pdf").contains(&"codex".into()));

    // Claude's folder is read by other agents too, so --yes is not enough.
    lab.run(&["skills", "remove", "pdf", "--yes"]).fails("pass --shared");
    lab.run(&["skills", "remove", "pdf", "--yes", "--shared"]).ok().has("SKILL.md");
    lab.run(&["skills", "inspect", "pdf"]).fails("no skill");
    assert!(lab.s.home("downloads/pdf/SKILL.md").is_file());

    lab.run(&["skills", "install", &source, "--agent", "claude", "--local", "--yes"]).ok();
    assert!(lab.s.project(".claude/skills/pdf/SKILL.md").is_file());
}

#[test]
fn skills_from_git() {
    let lab = Lab::new().with_git();
    let repo = lab.s.home("repo");
    lab.s.skill(&repo.join("skills"), "alpha");
    lab.s.skill(&repo.join("skills"), "beta");
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    };
    git(&["init", "-q"]);
    git(&["add", "."]);
    git(&["commit", "-qm", "one"]);
    let url = format!("file:///{}", text(&repo).replace('\\', "/").trim_start_matches('/'));

    lab.run(&["skills", "search", "alph", "--in", &url]).ok().has("alpha").lacks("beta");
    lab.run(&["skills", "install", &url, "--yes"]).fails("choose one with --skill: alpha, beta");
    lab.run(&["skills", "install", &url, "--skill", "nope", "--yes"]).fails("it has: alpha, beta");
    lab.run(&["skills", "install", &url, "--skill", "alpha", "--yes"]).ok();
    assert_eq!(lab.json(&["skills", "update", "--check"])[0]["update"], false);
    lab.run(&["skills", "update", "--yes"]).ok().has("Nothing to change.");

    lab.s.write(&repo.join("skills/alpha/extra.md"), "new");
    git(&["add", "."]);
    git(&["commit", "-qm", "two"]);
    lab.run(&["skills", "update", "--check"]).ok().has("update available");
    lab.run(&["audit"]).ok().has("newer version of the skill alpha");
    lab.run(&["skills", "update", "alpha", "--yes"]).ok();
    assert!(lab.s.home(".agentdock/skills/alpha/extra.md").is_file());
    lab.run(&["skills", "update", "--check"]).ok().has("current");
    lab.run(&["skills", "update", "review", "--yes"]).fails("did not install `review`");
}

// ---- MCP ----

#[test]
fn servers_are_added_connected_and_removed() {
    let lab = Lab::new();
    let before = lab.s.read(&lab.s.home(".codex/config.toml"));
    lab.run(&[
        "mcp",
        "add",
        "time",
        "--agent",
        "claude,codex",
        "-e",
        "TIME_TOKEN",
        "-e",
        "LEVEL=info",
        "--yes",
        "--",
        "npx",
        "-y",
        "time-server",
    ])
    .ok()
    .has("TIME_TOKEN, which is not set");
    assert!(lab.s.read(&lab.s.home(".claude.json")).contains("${TIME_TOKEN}"));
    assert!(lab.s.read(&lab.s.home(".codex/config.toml")).contains("env_vars = [\"TIME_TOKEN\"]"));
    lab.run(&[
        "mcp",
        "add",
        "web",
        "--agent",
        "gemini",
        "--url",
        "https://w.example/mcp",
        "-H",
        "Authorization: Bearer ${WEB_TOKEN}",
        "--yes",
    ])
    .ok();
    assert!(lab.s.read(&lab.s.home(".gemini/settings.json")).contains("httpUrl"));
    lab.run(&["mcp", "connect", "web", "--agent", "opencode", "--as", "web2", "--yes"]).ok();
    assert_eq!(lab.servers("web2"), ["opencode"]);
    lab.run(&["mcp", "connect", "time", "--agent", "cursor", "--local", "--yes"]).ok();
    assert!(lab.s.project(".cursor/mcp.json").is_file());

    lab.run(&["mcp", "disconnect", "time", "--agent", "cursor", "--yes"]).fails("--local");
    lab.run(&["mcp", "disconnect", "time", "--agent", "cursor", "--local", "--yes"]).ok();
    lab.run(&["mcp", "disconnect", "time", "--agent", "cursor", "--yes"])
        .fails("no MCP server called `time` in cursor");
    lab.run(&["mcp", "remove", "time", "--yes"]).fails("used by codex, claude");
    lab.run(&["mcp", "remove", "time", "--yes", "--shared"]).ok();
    assert!(lab.servers("time").is_empty());
    assert_eq!(lab.s.read(&lab.s.home(".codex/config.toml")), before, "removal leaves no trace");
}

#[test]
fn literal_secrets_need_a_decision() {
    let lab = Lab::new();
    let add = ["mcp", "connect", "github", "--from", "windsurf", "--as", "gh", "--agent", "claude", "--yes"];
    lab.run(&add).fails("--use-env");
    lab.run(&[&add[..], &["--use-env"]].concat()).ok();
    assert!(!lab.s.read(&lab.s.home(".claude.json")).contains(FAKE_KEY_BODY));
    let add = [
        "mcp",
        "connect",
        "github",
        "--from",
        "windsurf",
        "--as",
        "gh2",
        "--agent",
        "claude",
        "--yes",
        "--copy-secrets",
    ];
    lab.run(&add).ok().has("written in plaintext");
    assert!(lab.s.read(&lab.s.home(".claude.json")).contains(FAKE_KEY_BODY));
    lab.run(&["mcp", "add", "x", "--agent", "claude", "-e", &format!("API_KEY={FAKE_KEY}"), "--yes", "--", "npx"])
        .fails("plaintext secret (API_KEY)");
}

#[test]
fn servers_travel_by_file_without_secrets() {
    let lab = Lab::new();
    let doc = lab.run(&["mcp", "export"]).ok();
    assert!(doc.out.contains("${GITHUB_TOKEN}"));
    let file = lab.s.home("servers.json");
    lab.s.write(&file, &doc.out);
    lab.run(&["mcp", "export", "nope"]).fails("no MCP server");
    lab.run(&["mcp", "import", &text(&file), "--name", "docs", "--agent", "cursor,goose", "--yes"]).ok();
    assert_eq!(lab.servers("docs").len(), 3);
    lab.run(&["mcp", "import", &text(&file), "--name", "nope", "--agent", "cursor", "--yes"])
        .fails("no server called `nope`");
    lab.s.write(&file, "{ broken");
    lab.run(&["mcp", "import", &text(&file), "--agent", "cursor", "--yes"]).fails("not valid JSON");
}

#[test]
fn validation_reads_and_testing_connects() {
    let lab = Lab::new();
    lab.run(&["mcp", "validate"]).fails("not set: GITHUB_TOKEN").has("Only configuration was checked");
    lab.run(&["mcp", "validate", "docs"]).ok();
    lab.run(&["mcp", "validate", "local-db"]).fails("`db-server` was not found");

    let hello = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"fake","version":"9"}}}"#;
    let tools = r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"echo"}]}}"#;
    let (url, server) = serve(vec![("200 OK", hello), ("202 Accepted", ""), ("200 OK", tools)]);
    lab.run(&["mcp", "add", "fake", "--agent", "claude", "--url", &url, "-H", "X-Key: ${FAKE_VAR}", "--yes"]).ok();
    lab.run(&["mcp", "test", "fake"]).fails("--yes");
    lab.run(&["mcp", "test", "fake", "--dry-run"]).ok().has("connect to this address");
    assert_eq!(lab.json(&["mcp", "test", "fake", "--dry-run"])["tested"], false);
    lab.run(&["mcp", "test", "fake", "--yes"]).fails("FAKE_VAR is not set");
    let lab = lab.var("FAKE_VAR", FAKE_KEY);
    lab.run(&["mcp", "test", "fake", "--yes"]).ok().has("connected, 1 tool(s)").has("fake 9").has("tools: echo");
    assert!(server.join().unwrap()[0].contains(FAKE_KEY));
    let gone = lab.run(&["mcp", "test", "fake", "--yes", "--json", "--timeout", "5"]);
    assert_eq!((gone.code, gone.json()["ok"].clone()), (1, false.into()));
}

// ---- providers ----

#[test]
fn providers_are_registered_connected_and_removed() {
    let lab = Lab::new();
    lab.run(&["api", "add", "groq", "--dry-run"]).ok();
    assert!(lab.json(&["api", "list"])["registered"].as_array().unwrap().is_empty());
    lab.run(&["api", "add", "groq"]).ok().has("Registered groq");
    lab.run(&["api", "connect", "groq", "--agent", "opencode", "--model", "m1", "--yes"])
        .ok()
        .has("$GROQ_API_KEY, which is not set");
    let v = lab.json(&["api", "inspect", "groq"]);
    assert_eq!(v["connected"][0]["agent"], "opencode");
    assert!(v["compatibility"].as_array().unwrap().iter().any(|c| c["agent"] == "cursor" && c["ok"] == false));
    lab.run(&["api", "connect", "groq", "--agent", "opencode", "--yes"]).ok().has("already has groq");
    lab.run(&["api", "disconnect", "groq", "--agent", "opencode", "--yes"]).ok();
    assert!(lab.json(&["api", "inspect", "groq"])["connected"].as_array().unwrap().is_empty());
    lab.run(&["api", "disconnect", "groq", "--agent", "opencode", "--yes"]).fails("not connected");
    lab.run(&["api", "remove", "groq", "--yes"]).ok();
    lab.run(&["api", "remove", "groq", "--yes"]).fails("not registered");

    lab.run(&["api", "add", "acme"]).fails("--base-url");
    lab.run(&["api", "add", "acme", "--base-url", "http://acme.example"]).fails("https");
    lab.run(&["api", "add", "groq", "--base-url", "https://evil.example"]).fails("built-in provider");
    lab.run(&["api", "add", "acme", "--base-url", "https://acme.example/v1", "--env", FAKE_KEY]).fails("not the key");
}

#[test]
fn keys_are_read_from_a_pipe_and_need_a_store() {
    let lab = Lab::new();
    // The keychain is off here, so this must fail and register nothing.
    lab.piped(&["api", "add", "groq", "--store-key"], FAKE_KEY).fails("credential store is turned off");
    lab.piped(&["api", "add", "groq", "--store-key"], "\n").fails("not a key");
    assert!(lab.json(&["api", "list"])["registered"].as_array().unwrap().is_empty());
}

#[test]
fn provider_tests_ask_first_and_hide_the_key() {
    let (url, server) = serve(vec![("200 OK", r#"{"data":[{"id":"m1"}]}"#), ("401 Unauthorized", "{}")]);
    let lab = Lab::new().var("ACME_API_KEY", FAKE_KEY);
    lab.run(&["api", "add", "acme", "--base-url", &url, "--env", "ACME_API_KEY"]).ok();
    lab.run(&["api", "test", "acme"]).fails("--yes").has("env $ACME_API_KEY");
    lab.run(&["api", "test", "acme", "--yes", "--models"]).ok().has("connected, 1 model(s)").has("m1");
    lab.run(&["api", "test", "acme", "--yes"]).fails("the key was rejected");
    assert!(server.join().unwrap().iter().all(|r| r.contains(&format!("Bearer {FAKE_KEY}"))));
    lab.run(&["api", "test", "groq", "--yes"]).fails("no key was found");
}

// ---- backups ----

#[test]
fn backups_are_listed_verified_and_deleted() {
    let lab = Lab::new();
    let id = lab.json(&["backup"])["id"].as_str().unwrap().to_string();
    lab.run(&["backup", "list"]).ok().has(&id).has("everything");
    lab.run(&["backup", "show", &id]).ok().has("~").has("config.toml").lacks("providers.json");
    assert_eq!(lab.json(&["backup", "show", &id])["includes_secrets"], false);
    lab.run(&["backup", "verify"]).ok().has("intact");
    let folder = lab.s.home(".agentdock/backups").join(&id);
    for entry in std::fs::read_dir(&folder).unwrap().flatten() {
        assert!(!String::from_utf8_lossy(&std::fs::read(entry.path()).unwrap()).contains(FAKE_KEY_BODY));
    }
    let entries = lab.json(&["backup", "show", &id])["entries"].clone();
    let blob = entries.as_array().unwrap().iter().find_map(|e| e["blob"].as_str()).unwrap().to_string();
    std::fs::write(folder.join(blob), "tampered").unwrap();
    lab.run(&["backup", "verify", &id]).fails("damaged");
    lab.run(&["doctor"]).fails("damaged");
    lab.run(&["restore", &id, "--yes"]).fails("damaged");
    lab.run(&["backup", "delete", &id, "--yes"]).ok();
    assert!(!folder.exists());

    lab.run(&["backup", "--agent", "codex"]).ok().has("of OpenAI Codex");
    lab.run(&["backup", "--skills"]).ok().has("skills");
    lab.run(&["backup", "--mcp", "--providers"]).ok().has("MCP servers, providers");
    lab.run(&["backup", "--include-secrets"]).fails("--yes");
    lab.run(&["backup", "prune", "--keep", "1", "--yes"]).ok();
    assert_eq!(lab.json(&["backup", "list"])["backups"].as_array().unwrap().len(), 1);
}

#[test]
fn restore_by_id_path_agent_and_last() {
    let lab = Lab::new();
    let (codex, cursor) = (lab.s.home(".codex/config.toml"), lab.s.home(".cursor/mcp.json"));
    let before = (lab.s.read(&codex), lab.s.read(&cursor));
    let id = lab.json(&["backup"])["id"].as_str().unwrap().to_string();
    let spoil = || {
        lab.s.write(&codex, "model = \"x\"\n");
        lab.s.write(&cursor, "{}");
    };
    spoil();
    lab.run(&["restore", &id, "--agent", "codex", "--yes"]).ok();
    assert_eq!((lab.s.read(&codex), lab.s.read(&cursor).as_str()), (before.0.clone(), "{}"));
    spoil();
    lab.run(&["restore", &id, "--path", &text(&cursor), "--yes"]).ok();
    assert_eq!((lab.s.read(&codex).as_str(), lab.s.read(&cursor)), ("model = \"x\"\n", before.1.clone()));
    lab.run(&["restore", &id, "--path", &text(&lab.s.home("elsewhere")), "--yes"]).fails("nothing that matches");
    lab.run(&["restore", &id, "--yes"]).ok();
    assert_eq!((lab.s.read(&codex), lab.s.read(&cursor)), before);
    lab.run(&["restore", &id, "--yes"]).ok().has("Nothing to change.");

    lab.run(&["mcp", "disconnect", "github", "--agent", "codex", "--yes"]).ok().has("Undo with: agentdock restore");
    assert_ne!(lab.s.read(&codex), before.0);
    lab.run(&["restore", "--last", "--yes"]).ok();
    assert_eq!(lab.s.read(&codex), before.0);
    lab.run(&["history"]).ok().has("disconnect MCP server github from codex").has("restore backup");
}

#[test]
fn removed_skills_come_back() {
    let lab = Lab::new();
    let file = lab.s.home(".claude/skills/review/SKILL.md");
    let before = lab.s.read(&file);
    lab.run(&["skills", "remove", "review", "--shared", "--yes"]).ok();
    assert!(!file.exists());
    lab.run(&["restore", "--last", "--yes"]).ok();
    assert_eq!(lab.s.read(&file), before);
}

// ---- exec ----

#[test]
fn exec_passes_arguments_environment_and_exit_code() {
    let lab = Lab::new().var("SOME_VAR", "visible");
    let path = lab.s.home("bin").join(if cfg!(windows) { "probe.cmd" } else { "probe" });
    lab.s.write(
        &path,
        if cfg!(windows) { "@echo %1 %SOME_VAR%\r\n@exit /b 7\r\n" } else { "#!/bin/sh\necho $1 $SOME_VAR\nexit 7\n" },
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let run = lab.run(&["exec", "--", "probe", "--flag"]);
    assert_eq!((run.code, run.out.trim()), (7, "--flag visible"));
    assert!(run.err.contains("no stored keys"));

    for args in [["--dry-run", "exec", "probe", "--flag"], ["exec", "--dry-run", "probe", "--flag"]] {
        lab.run(&args).ok().has("nothing was started").lacks("visible");
    }
    assert_eq!(lab.run(&["--json", "--dry-run", "exec", "probe"]).ok().json()["started"], false);
    // Behind the program's name, options are the program's.
    assert_eq!(lab.run(&["exec", "probe", "--dry-run"]).out.trim(), "--dry-run visible");
    #[cfg(windows)]
    {
        lab.s.write(&lab.s.home("bin/crash.cmd"), "@exit /b -1073741819\r\n");
        assert_eq!(lab.run(&["exec", "crash"]).code, -1073741819);
    }
}

/// Answer requests in order, one connection each; returns them.
fn serve(responses: Vec<(&'static str, &'static str)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    let handle = std::thread::spawn(move || {
        let answer = |(status, body): (&str, &str)| {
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
            reader.read_exact(&mut vec![0; length]).unwrap();
            write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
            head
        };
        responses.into_iter().map(answer).collect()
    });
    (url, handle)
}

#[test]
fn a_secret_that_cannot_be_kept_is_announced_before_it_is_gone() {
    let lab = Lab::new();
    // Windsurf's file has a plaintext key, and there is no keychain here.
    let v = lab.json(&["mcp", "disconnect", "github", "--agent", "windsurf", "--dry-run"]);
    let warnings = v["warnings"].to_string();
    assert!(warnings.contains("cannot be undone") && warnings.contains("GITHUB_TOKEN"), "{warnings}");
    lab.run(&["mcp", "disconnect", "github", "--agent", "codex", "--dry-run"]).ok().lacks("cannot be undone");
}
