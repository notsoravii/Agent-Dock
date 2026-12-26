//! Scanning: every adapter, every skill directory, every credential reference,
//! gathered into one [`Inventory`].

use agentdock_core::{Agent, Env, Inventory};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
pub struct Options {
    /// Run `<agent> --version`. This is the only agent code a scan executes;
    /// MCP servers are never started.
    pub versions: bool,
}

pub fn scan(env: &Env, options: Options) -> Inventory {
    let agents: Vec<Agent> = std::thread::scope(|scope| {
        let workers: Vec<_> = agentdock_adapters::all()
            .iter()
            .map(|adapter| {
                scope.spawn(move || {
                    let mut agent = agentdock_adapters::inspect(*adapter, env);
                    if let (true, Some(binary)) = (options.versions, &agent.binary) {
                        agent.version = version(env, binary, Duration::from_secs(6));
                    }
                    agent
                })
            })
            .collect();
        workers.into_iter().filter_map(|w| w.join().ok()).collect()
    });
    let skills = agentdock_skills::discover(env, &agents);
    let mut inventory =
        Inventory { home: env.home.clone(), project: env.project.clone(), agents, skills, ..Default::default() };
    (inventory.credentials, inventory.missing_env) = agentdock_credentials::collect(env, &inventory);
    inventory
}

/// Ask an executable for its version, giving up after `limit`.
fn version(env: &Env, binary: &Path, limit: Duration) -> Option<String> {
    let mut child = Command::new(binary)
        .arg("--version")
        // No agent needs a key to say its version.
        .env_clear()
        .envs(env.public_vars())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    // Read on a separate thread: a grandchild can keep the pipe open long after
    // the process we started is gone.
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = stdout.by_ref().take(16 * 1024).read_to_end(&mut text);
        let _ = send.send(text);
    });
    let start = Instant::now();
    while start.elapsed() < limit {
        if matches!(child.try_wait(), Ok(Some(_)) | Err(_)) {
            let text = receive.recv_timeout(Duration::from_millis(500)).ok()?;
            return find_version(&String::from_utf8_lossy(&text));
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

/// The first `1.2`-like word: `codex-cli 0.98.0`, `v1.2.3`, `2.1.7 (Claude Code)`.
fn find_version(text: &str) -> Option<String> {
    text.split(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | ',' | '/'))
        .map(|w| w.strip_prefix('v').unwrap_or(w))
        .find(|w| {
            w.contains('.')
                && w.starts_with(|c: char| c.is_ascii_digit())
                && w.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
        })
        .map(String::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentdock_core::Os;
    use agentdock_testing::{ALL_OS, FAKE_KEY_BODY, Sandbox};

    #[test]
    fn versions_are_extracted_from_real_world_banners() {
        for (text, expected) in [
            ("codex-cli 0.98.0\n", Some("0.98.0")),
            ("2.1.277 (Claude Code)", Some("2.1.277")),
            ("aider v0.86.1", Some("0.86.1")),
            ("goose/1.9.0-beta.1 linux", Some("1.9.0-beta.1")),
            ("no version here", None),
            ("\x1b[31m1.2", None),
        ] {
            assert_eq!(find_version(text).as_deref(), expected, "{text}");
        }
    }

    #[test]
    fn a_full_scan_links_agents_skills_and_credentials() {
        for os in ALL_OS {
            let s = Sandbox::full(os).var("OPENROUTER_API_KEY", "sk-or-another-key-0000000000");
            let inv = scan(&s.env, Options { versions: false });
            assert_eq!(inv.installed().count(), 10);
            let research = inv.skills.iter().find(|k| k.name == "research").unwrap();
            for agent in ["codex", "opencode", "cursor", "windsurf", "cline", "gemini", "goose"] {
                assert!(research.agents.contains(&agent), "{agent} on {os:?}");
            }
            assert!(!research.agents.contains(&"claude"));
            assert_eq!(inv.missing_env, ["GITHUB_TOKEN"]);
            let text = format!("{inv:?}{}", inv.to_json());
            assert!(!text.contains(FAKE_KEY_BODY));
        }
    }

    #[test]
    fn scanning_changes_nothing() {
        fn listing(dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                if e.path().is_dir() {
                    listing(&e.path(), out)
                } else {
                    out.push((e.path().display().to_string(), std::fs::read(e.path()).unwrap()))
                }
            }
        }
        let s = Sandbox::full(Os::current());
        let (mut before, mut after) = (vec![], vec![]);
        listing(&s.env.home, &mut before);
        scan(&s.env, Options { versions: true });
        listing(&s.env.home, &mut after);
        assert!(before == after);
    }

    #[test]
    fn version_checks_are_not_given_secrets() {
        let s = Sandbox::new(Os::current()).var("SOME_API_KEY", "9.9").var("PLAIN", "1.0");
        let (name, text) = if cfg!(windows) {
            ("codex.cmd", "@echo v%SOME_API_KEY% %PLAIN%\r\n")
        } else {
            ("codex", "#!/bin/sh\necho v$SOME_API_KEY $PLAIN\n")
        };
        s.binary("codex"); // sets the executable bit
        std::fs::write(s.home("bin").join(name), text).unwrap();
        assert_eq!(scan(&s.env, Options { versions: true }).agent("codex").unwrap().version.as_deref(), Some("1.0"));
    }

    #[test]
    fn versions_come_from_the_installed_binary() {
        let s = Sandbox::full(Os::current());
        let inv = scan(&s.env, Options { versions: true });
        assert_eq!(inv.agent("codex").unwrap().version.as_deref(), Some("1.2.3"));
    }
}
