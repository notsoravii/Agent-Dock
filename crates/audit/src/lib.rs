//! Recommendations. Every finding is produced by a fixed rule from evidence on
//! this machine: no network, no language model, nothing applied automatically.

use agentdock_adapters::catalog;
use agentdock_connections::{self as connections, Kind};
use agentdock_core::*;
use agentdock_storage::Store;
use anyhow::Result;
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Risk {
    High,
    Medium,
    Low,
}

impl std::fmt::Display for Risk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.pad(match self {
            Risk::High => "high",
            Risk::Medium => "medium",
            Risk::Low => "low",
        })
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Finding {
    /// Stable rule name, for scripts.
    pub rule: &'static str,
    pub risk: Risk,
    pub problem: String,
    pub evidence: String,
    pub agents: Vec<&'static str>,
    pub file: Option<PathBuf>,
    pub fix: String,
    /// What the fix would alter.
    pub changes: String,
    /// The command that does it, when AgentDock can.
    pub command: Option<String>,
}

struct Audit<'a> {
    env: &'a Env,
    inv: &'a Inventory,
    out: Vec<Finding>,
}

pub fn audit(env: &Env, inv: &Inventory, store: &Store) -> Result<Vec<Finding>> {
    let mut a = Audit { env, inv, out: vec![] };
    a.files();
    a.secrets();
    a.credentials();
    a.servers();
    a.skills(store)?;
    a.duplicates();
    a.providers(store)?;
    a.history(store)?;
    a.out.sort_by(|x, y| x.risk.cmp(&y.risk).then(x.rule.cmp(y.rule)).then(x.problem.cmp(&y.problem)));
    Ok(a.out)
}

const NOTHING: &str = "nothing until you act";

/// Commands are meant to be pasted, but names come from files that a
/// repository can ship.
fn pasteable(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('-') && name.chars().all(|c| c.is_alphanumeric() || "-_.@/+".contains(c))
}

impl Audit<'_> {
    #[allow(clippy::too_many_arguments)]
    fn add(
        &mut self,
        rule: &'static str,
        risk: Risk,
        agents: &[&'static str],
        file: Option<&Path>,
        problem: String,
        evidence: String,
        fix: String,
        action: Option<(String, String)>,
    ) {
        let (command, changes) = action.unzip();
        self.out.push(Finding {
            rule,
            risk,
            problem,
            evidence,
            agents: agents.to_vec(),
            file: file.map(Into::into),
            fix,
            changes: changes.unwrap_or_else(|| NOTHING.into()),
            command,
        });
    }

    fn name(&self, id: &str) -> &'static str {
        self.inv.agent(id).map_or("?", |a| a.name)
    }

    fn files(&mut self) {
        for f in self.inv.files() {
            let shown = self.inv.show(&f.path);
            match &f.status {
                FileStatus::Malformed(e) => self.add(
                    "malformed-config",
                    Risk::High,
                    &[f.agent],
                    Some(&f.path),
                    format!("{shown} cannot be parsed, so {} may ignore it", self.name(f.agent)),
                    e.clone(),
                    "Correct the syntax at the position shown, or restore an earlier version.".into(),
                    None,
                ),
                FileStatus::Unreadable(e) => self.add(
                    "unreadable-config",
                    Risk::Medium,
                    &[f.agent],
                    Some(&f.path),
                    format!("{shown} cannot be read"),
                    e.clone(),
                    "Check the file's permissions and that it is a regular file.".into(),
                    None,
                ),
                _ => {}
            }
        }
        for agent in self.inv.agents.iter().filter(|a| !a.installed && !a.evidence.is_empty()) {
            self.add(
                "leftover-config",
                Risk::Low,
                &[agent.id],
                None,
                format!("{} left configuration behind but is not installed", agent.name),
                agent.evidence.join("; "),
                format!("Install {} again, or delete the files if you no longer need them.", agent.name),
                None,
            );
        }
    }

    /// Plaintext credentials, and whether Git would publish them.
    fn secrets(&mut self) {
        let mut seen: Vec<(&Path, &str, &str)> = vec![];
        for c in self.inv.credentials.iter().filter(|c| c.status == CredStatus::Exposed) {
            if seen.contains(&(&c.file, &c.owner, &c.name)) {
                continue;
            }
            seen.push((&c.file, &c.owner, &c.name));
            // An agent's own credential store is where its keys belong.
            if self
                .inv
                .agents
                .iter()
                .flat_map(|a| &a.files)
                .any(|f| f.path == c.file && f.role == FileRole::Credentials)
            {
                continue;
            }
            let shown = self.inv.show(&c.file);
            let (risk, note) = match git_exposure(self.env, &c.file) {
                Some(Exposure::Tracked) => (Risk::High, " and the file is committed to Git"),
                Some(Exposure::NotIgnored) => (Risk::High, " and Git does not ignore the file"),
                _ => (Risk::Medium, ""),
            };
            let what = c.owner.strip_prefix("mcp:").map_or_else(
                || format!("The {} key", catalog::by_id(&c.owner).map_or(c.owner.as_str(), |p| p.name)),
                |m| format!("A secret of the MCP server {m}"),
            );
            let rotate = if risk == Risk::High { " Replace the key: assume it has been seen." } else { "" };
            self.add(
                "plaintext-secret",
                risk,
                &[c.agent],
                Some(&c.file),
                format!("{what} is stored in plaintext in {shown}{note}"),
                format!("{} = {}", c.name, c.masked),
                format!("Move the value to an environment variable and refer to it from the file.{rotate}"),
                None,
            );
        }
        let mut dotenv: Vec<(&Path, &'static str)> = vec![];
        for (agent, f) in self.inv.agents.iter().flat_map(|a| a.files.iter().map(move |f| (a, f))) {
            let holds =
                agent.dotenv.iter().any(|d| d.file == f.path && mask::is_secret_name(&d.name) && !d.value.is_empty());
            if f.role == FileRole::Dotenv && holds && !dotenv.iter().any(|(p, _)| *p == f.path) {
                dotenv.push((&f.path, agent.id));
            }
        }
        for (path, agent) in dotenv {
            let Some(exposure @ (Exposure::Tracked | Exposure::NotIgnored)) = git_exposure(self.env, path) else {
                continue;
            };
            let shown = self.inv.show(path);
            let (state, fix) = match exposure {
                Exposure::Tracked => (
                    "is committed to Git",
                    "Remove it from the repository with `git rm --cached`, ignore it, and replace the keys.",
                ),
                _ => ("is not ignored by Git", "Add it to .gitignore before the next commit."),
            };
            self.add(
                "env-file-in-git",
                Risk::High,
                &[agent],
                Some(path),
                format!("{shown} holds credentials and {state}"),
                "checked with git ls-files and git check-ignore".into(),
                fix.into(),
                None,
            );
        }
    }

    fn credentials(&mut self) {
        for var in &self.inv.missing_env {
            let mut agents: Vec<&'static str> = vec![];
            let mut places: Vec<String> = vec![];
            let mut file: Option<PathBuf> = None;
            let refs = self
                .inv
                .providers()
                .filter(|p| matches!(&p.credential, CredSource::Env(v) if v == var))
                .map(|p| (p.agent, &p.file, &p.pointer))
                .chain(
                    self.inv
                        .mcp()
                        .filter(|m| m.enabled && m.transport.required_env().contains(var))
                        .map(|m| (m.agent, &m.file, &m.pointer)),
                );
            for (agent, path, at) in refs {
                // This agent may load the variable from its own `.env`.
                if self.inv.agent(agent).is_some_and(|a| !a.installed || a.environment(self.env).var(var).is_some()) {
                    continue;
                }
                if !agents.contains(&agent) {
                    agents.push(agent);
                }
                places.push(self.inv.locate(path, &pointer(at)));
                file.get_or_insert_with(|| path.clone());
            }
            if agents.is_empty() {
                continue;
            }
            self.add(
                "missing-variable",
                Risk::Medium,
                &agents,
                file.as_deref(),
                format!("${var} is used by {} but is not set", list(agents.iter().map(|a| self.name(a)))),
                format!("referenced in {}", places.join(", ")),
                format!("Set {var} before starting the agent, or keep the key in the OS credential store and start the agent with `agentdock exec`."),
                None,
            );
        }
        for p in self.inv.providers().filter(|p| p.credential == CredSource::Unknown) {
            if !self.inv.agent(p.agent).is_some_and(|a| a.installed) {
                continue;
            }
            self.add(
                "provider-without-key",
                Risk::Medium,
                &[p.agent],
                Some(&p.file),
                format!("{} has no credential for {}", self.name(p.agent), p.id),
                self.inv.locate(&p.file, &pointer(&p.pointer)),
                "Sign in from the agent, or add a reference to an environment variable.".into(),
                None,
            );
        }
    }

    fn servers(&mut self) {
        // The same mistake in several agents is one finding.
        let mut broken: Vec<(&McpServer, String, Vec<&'static str>, Vec<String>)> = vec![];
        for m in self.inv.mcp() {
            let Some(agent) = self.inv.agent(m.agent).filter(|a| a.installed) else { continue };
            if !m.enabled {
                self.add(
                    "disabled-server",
                    Risk::Low,
                    &[m.agent],
                    Some(&m.file),
                    format!("{} keeps the MCP server {} but it is disabled", agent.name, m.name),
                    self.inv.locate(&m.file, &pointer(&m.pointer)),
                    "Enable it, or disconnect it if it is no longer needed.".into(),
                    pasteable(&m.name).then(|| {
                        let local = if m.scope == Scope::Project { " --local" } else { "" };
                        (
                            format!("agentdock mcp disconnect {} --agent {}{local}", m.name, m.agent),
                            format!("removes one entry from {}", self.inv.show(&m.file)),
                        )
                    }),
                );
                continue;
            }
            for problem in agentdock_mcp::check(self.env, m) {
                if problem.contains("cannot be checked") {
                    continue;
                }
                let place = self.inv.show(&m.file);
                match broken.iter_mut().find(|(first, p, ..)| first.name == m.name && *p == problem) {
                    Some((_, _, agents, places)) => {
                        agents.push(m.agent);
                        places.push(place);
                    }
                    None => broken.push((m, problem, vec![m.agent], vec![place])),
                }
            }
        }
        for (m, problem, mut agents, places) in broken {
            agents.dedup();
            let insecure = problem.contains("unencrypted");
            self.add(
                "broken-server",
                if insecure { Risk::High } else { Risk::Medium },
                &agents,
                Some(&m.file),
                format!("The MCP server {} in {}: {problem}", m.name, list(agents.iter().map(|a| self.name(a)))),
                format!("{} in {}", m.transport.summary(), places.join(", ")),
                if insecure { "Use an https address." } else { "Correct the entry, or install the missing program." }
                    .into(),
                None,
            );
        }
    }

    fn skills(&mut self, store: &Store) -> Result<()> {
        let mut names: Vec<&str> = vec![];
        for s in &self.inv.skills {
            for problem in s.problems.iter().take(1) {
                let quotable = !s.path.display().to_string().contains(|c: char| c.is_control() || "\"$`%!".contains(c));
                let action = (quotable && s.linked && !s.real_path.exists()).then(|| {
                    (
                        format!("agentdock skills remove \"{}\"", s.path.display()),
                        format!("removes the link {}", self.inv.show(&s.path)),
                    )
                });
                self.add(
                    "invalid-skill",
                    Risk::Medium,
                    &s.agents,
                    Some(&s.path),
                    format!("The skill {} may not load: {problem}", printable(&s.name)),
                    self.inv.show(&s.path),
                    "Correct SKILL.md, or remove the skill.".into(),
                    action,
                );
            }
            if s.problems.is_empty() && s.scope == Scope::Global && !names.contains(&s.name.as_str()) {
                names.push(&s.name);
            }
        }
        for name in names {
            let coverage = connections::skill_coverage(self.inv, name);
            let Some(place) = self.inv.skills.iter().find(|s| s.name == name && s.scope == Scope::Global) else {
                continue;
            };
            if coverage.have.is_empty() {
                self.add(
                    "unused-skill",
                    Risk::Low,
                    &[],
                    Some(&place.path),
                    format!("The skill {name} is installed but no agent loads it"),
                    self.inv.show(&place.path),
                    "Connect it to an agent, or remove it.".into(),
                    pasteable(name).then(|| {
                        (
                            format!("agentdock skills connect {name} --agent <agent>"),
                            "adds the skill to that agent's skill folder".into(),
                        )
                    }),
                );
            } else if !coverage.missing.is_empty() {
                let missing = coverage.missing.clone();
                self.add(
                    "unconnected-skill",
                    Risk::Low,
                    &missing,
                    Some(&place.path),
                    format!("The skill {name} is not connected to {}", list(missing.iter().map(|a| self.name(a)))),
                    format!("loaded by {}", list(coverage.have.iter().map(|a| self.name(a)))),
                    "Connect it if those agents should have it too.".into(),
                    pasteable(name).then(|| {
                        (
                            format!("agentdock skills connect {name} --agent {}", missing.join(",")),
                            "adds the skill to those agents' skill folders".into(),
                        )
                    }),
                );
            }
        }
        let outdated: Vec<_> = store.skills()?.into_iter().filter(|r| r.available.is_some()).collect();
        // Copies are updated together with the folder they came from.
        for r in outdated.iter().filter(|r| !outdated.iter().any(|o| o.path == r.source)) {
            let places: Vec<String> =
                outdated.iter().filter(|o| o.name == r.name).map(|o| self.inv.show(Path::new(&o.path))).collect();
            self.add(
                "outdated-skill",
                Risk::Low,
                &[],
                Some(Path::new(&r.path)),
                format!("A newer version of the skill {} is available", r.name),
                format!("from {}, seen by the last update check", mask::redact_url(&r.source)),
                "Review and install the update.".into(),
                Some((format!("agentdock skills update {}", r.name), format!("replaces {}", places.join(", ")))),
            );
        }
        Ok(())
    }

    fn duplicates(&mut self) {
        let dups = connections::duplicates(self.inv);
        for d in dups {
            let places = d.places.iter().map(|p| self.inv.show(p)).collect::<Vec<_>>();
            let (rule, risk, problem) = match (d.kind, d.differ) {
                (Kind::Mcp, _) => (
                    "duplicate-server",
                    Risk::Medium,
                    format!("{} runs the same MCP server twice: {}", self.name(d.agent), d.name),
                ),
                (_, true) => (
                    "conflicting-skill",
                    Risk::Medium,
                    format!("{} sees two different skills called {}", self.name(d.agent), d.name),
                ),
                (_, false) => (
                    "duplicate-skill",
                    Risk::Low,
                    format!("{} sees two copies of the skill {}", self.name(d.agent), d.name),
                ),
            };
            self.add(
                rule,
                risk,
                &[d.agent],
                d.places.first().map(PathBuf::as_path),
                problem,
                places.join(", "),
                "Keep one of them.".into(),
                None,
            );
        }
    }

    fn providers(&mut self, store: &Store) -> Result<()> {
        // One id, several endpoints: a model name may reach the wrong service.
        let mut by_id: Vec<(&str, Vec<&ProviderRef>)> = vec![];
        for p in self.inv.providers().filter(|p| p.base_url.is_some()) {
            match by_id.iter_mut().find(|(id, _)| *id == p.id) {
                Some((_, v)) => v.push(p),
                None => by_id.push((&p.id, vec![p])),
            }
        }
        for (id, refs) in by_id {
            let url = |p: &ProviderRef| p.base_url.as_deref().unwrap_or("").trim_end_matches('/').to_string();
            if refs.iter().all(|p| url(p) == url(refs[0])) {
                continue;
            }
            let agents: Vec<&'static str> = refs.iter().map(|p| p.agent).collect();
            let evidence = refs
                .iter()
                .map(|p| format!("{}: {}", self.name(p.agent), mask::redact_url(&url(p))))
                .collect::<Vec<_>>()
                .join(", ");
            self.add(
                "conflicting-provider",
                Risk::Medium,
                &agents,
                Some(&refs[0].file),
                format!("The provider {id} points to different addresses"),
                evidence,
                "Use one address, or give the providers different names.".into(),
                None,
            );
        }
        let mut keys: Vec<(&str, usize, &'static str)> = vec![];
        for c in self.inv.credentials.iter().filter(|c| !c.owner.starts_with("mcp:") && c.owner != "custom") {
            if let Some(group) = c.group {
                keys.push((&c.owner, group, c.agent));
            }
        }
        let mut owners: Vec<&str> = keys.iter().map(|k| k.0).collect();
        owners.sort();
        owners.dedup();
        for owner in owners {
            let mine: Vec<_> = keys.iter().filter(|k| k.0 == owner).collect();
            if mine.iter().any(|k| k.1 != mine[0].1) {
                let mut agents: Vec<&'static str> = mine.iter().map(|k| k.2).collect();
                agents.dedup();
                self.add(
                    "different-keys",
                    Risk::Low,
                    &agents,
                    None,
                    format!("Different {owner} keys are in use"),
                    format!("compared by value across {}", list(agents.iter().map(|a| self.name(a)))),
                    "Fine if intended; otherwise one of them may be an old key to revoke.".into(),
                    None,
                );
            }
        }
        for p in store.providers()? {
            if !self.inv.providers().any(|q| q.id == p.id || q.kind == p.id) {
                self.add(
                    "unused-provider",
                    Risk::Low,
                    &[],
                    None,
                    format!("The provider {} is registered but no agent uses it", p.id),
                    "registered with `agentdock api add`".into(),
                    "Connect it to an agent, or remove it.".into(),
                    Some((
                        format!("agentdock api connect {} --agent <agent>", p.id),
                        "adds the provider to that agent's configuration".into(),
                    )),
                );
            }
        }
        Ok(())
    }

    fn history(&mut self, store: &Store) -> Result<()> {
        for op in store
            .operations(200)?
            .into_iter()
            .filter(|o| matches!(o.status.as_str(), "started" | "rollback incomplete"))
        {
            let Some(backup) = op.backup else { continue };
            self.add(
                "interrupted-change",
                Risk::High,
                &[],
                op.files.first().map(Path::new),
                format!("An earlier change was interrupted: {}", op.summary),
                format!("operation {} at {} is marked `{}`", op.id, op.at, op.status),
                "Restore the backup taken before it.".into(),
                Some((
                    format!("agentdock restore {backup}"),
                    format!("returns {} path(s) to their earlier state", op.files.len()),
                )),
            );
        }
        Ok(())
    }
}

fn list<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let names: Vec<&str> = names.collect();
    match names.as_slice() {
        [] => "no agent".into(),
        [one] => (*one).into(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Exposure {
    Tracked,
    NotIgnored,
    Ignored,
}

/// Whether Git would publish a file. `None` outside a repository or without
/// Git.
fn git_exposure(env: &Env, path: &Path) -> Option<Exposure> {
    let project = env.project.as_ref().filter(|p| path.starts_with(p) && p.join(".git").exists())?;
    let git = |args: &[&str]| {
        // The project's own Git settings must not get to start a program.
        let out = Command::new("git")
            .arg("-C")
            .arg(project)
            .args(["-c", "core.fsmonitor=false"])
            .args(args)
            .arg("--")
            .arg(path)
            .output()
            .ok()?;
        out.status.code()
    };
    match (git(&["ls-files", "--error-unmatch"])?, git(&["check-ignore", "-q"])?) {
        (0, _) => Some(Exposure::Tracked),
        (_, 0) => Some(Exposure::Ignored),
        (_, 1) => Some(Exposure::NotIgnored),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentdock_discovery::{Options, scan};
    use agentdock_storage::{ProviderRecord, SkillRecord};
    use agentdock_testing::{FAKE_KEY, FAKE_KEY_BODY, Sandbox};

    fn run(s: &Sandbox, store: &Store) -> Vec<Finding> {
        let found = audit(&s.env, &scan(&s.env, Options { versions: false }), store).unwrap();
        assert!(!format!("{found:?}{}", serde_json::to_string(&found).unwrap()).contains(FAKE_KEY_BODY));
        for f in &found {
            assert!(
                !f.problem.is_empty() && !f.evidence.is_empty() && !f.fix.is_empty() && !f.changes.is_empty(),
                "{f:?}"
            );
        }
        found
    }

    fn has<'a>(found: &'a [Finding], rule: &str, text: &str) -> &'a Finding {
        found
            .iter()
            .find(|f| f.rule == rule && f.problem.contains(text))
            .unwrap_or_else(|| panic!("no {rule} with {text}: {found:#?}"))
    }

    #[test]
    fn a_clean_machine_has_no_findings() {
        let s = Sandbox::new(Os::current());
        assert!(run(&s, &Store::in_memory().unwrap()).is_empty());
    }

    #[test]
    fn typical_problems_are_found_with_evidence() {
        let s = Sandbox::full(Os::current());
        s.write(&s.home(".gemini/settings.json"), "{ broken");
        s.write(&s.home(".claude/skills/bad/SKILL.md"), "no frontmatter");
        s.write(&s.project(".cursor/mcp.json"), r#"{"mcpServers": {"gh": {"command": "npx", "args": ["@modelcontextprotocol/server-github"]}, "off": {"command": "x", "disabled": true}, "web": {"url": "http://a.example/mcp", "headers": {"A": "b"}}}}"#);
        s.skill(&s.home(".agentdock/skills"), "shelved");
        let store = Store::in_memory().unwrap();
        store
            .put_provider(&ProviderRecord {
                id: "groq".into(),
                name: "Groq".into(),
                base_url: "https://api.groq.com/openai/v1".into(),
                env_key: None,
                model: None,
            })
            .unwrap();
        store
            .put_skill(&SkillRecord {
                path: "p".into(),
                name: "old".into(),
                source: "https://x".into(),
                subdir: "".into(),
                revision: None,
                hash: "1".into(),
                available: Some("2".into()),
            })
            .unwrap();
        store
            .put_skill(&SkillRecord {
                path: "copy".into(),
                name: "old".into(),
                source: "p".into(),
                subdir: "".into(),
                revision: None,
                hash: "1".into(),
                available: Some("2".into()),
            })
            .unwrap();
        store.record("mcp", "half done", "started", Some("20260101-000000"), &["f".into()]).unwrap();
        let found = run(&s, &store);

        assert_eq!(has(&found, "malformed-config", "settings.json").risk, Risk::High);
        assert!(has(&found, "missing-variable", "GITHUB_TOKEN").agents.contains(&"codex"));
        assert!(has(&found, "plaintext-secret", "MCP server github").evidence.contains("GITHUB_TOKEN"));
        // No npx in the sandbox: one finding for every agent that has the server.
        let npx = has(&found, "broken-server", "github");
        assert!(npx.problem.contains("not found") && npx.agents.len() == 8, "{npx:?}");
        assert_eq!(has(&found, "broken-server", "web").risk, Risk::High);
        assert_eq!(has(&found, "duplicate-server", "Cursor").agents, ["cursor"]);
        assert_eq!(
            has(&found, "disabled-server", "off").command.as_deref(),
            Some("agentdock mcp disconnect off --agent cursor --local")
        );
        has(&found, "invalid-skill", "bad");
        assert!(has(&found, "unconnected-skill", "review").agents.contains(&"codex"));
        has(&found, "unused-skill", "shelved");
        assert!(has(&found, "outdated-skill", "old").changes.contains("copy"));
        assert_eq!(found.iter().filter(|f| f.rule == "outdated-skill").count(), 1);
        has(&found, "unused-provider", "groq");
        assert_eq!(
            has(&found, "interrupted-change", "half done").command.as_deref(),
            Some("agentdock restore 20260101-000000")
        );
        assert!(found.windows(2).all(|w| w[0].risk <= w[1].risk));
        // Cline's own credential file is not a leak.
        assert!(!found.iter().any(|f| f.rule == "plaintext-secret" && f.agents == ["cline"]));
        // Continue has the key in its own .env.
        assert!(!has(&found, "missing-variable", "OPENROUTER_API_KEY").agents.contains(&"continue"));
    }

    #[test]
    fn conflicting_providers_are_reported() {
        let s = Sandbox::full(Os::current());
        s.write(&s.home(".config/opencode/opencode.jsonc"), r#"{"provider": {"openrouter": {"npm": "@ai-sdk/openai-compatible", "options": {"baseURL": "https://proxy.example/v1", "apiKey": "{env:X_API_KEY}"}}}}"#);
        let found = run(&s, &Store::in_memory().unwrap());
        assert!(has(&found, "conflicting-provider", "openrouter").evidence.contains("proxy.example"));
    }

    #[test]
    fn secrets_that_git_would_publish_are_high_risk() {
        let s = Sandbox::full(Os::current());
        let project = s.env.project.clone().unwrap();
        std::fs::remove_dir_all(project.join(".git")).unwrap();
        let git = |args: &[&str]| {
            assert!(Command::new("git").arg("-C").arg(&project).args(args).output().unwrap().status.success())
        };
        git(&["init", "-q"]);
        s.write(
            &s.project(".mcp.json"),
            &format!(r#"{{"mcpServers": {{"t": {{"command": "claude", "env": {{"TOKEN": "{FAKE_KEY}"}}}}}}}}"#),
        );
        s.write(&s.project(".env"), &format!("GEMINI_API_KEY={FAKE_KEY}\n"));
        let store = Store::in_memory().unwrap();
        let found = run(&s, &store);
        assert_eq!(has(&found, "plaintext-secret", "does not ignore").risk, Risk::High);
        has(&found, "env-file-in-git", "is not ignored");

        s.write(&s.project(".gitignore"), ".env\n.mcp.json\n");
        let found = run(&s, &store);
        assert!(!found.iter().any(|f| f.rule == "env-file-in-git"));
        assert_eq!(found.iter().find(|f| f.problem.contains("server t")).unwrap().risk, Risk::Medium);

        git(&["add", "-f", ".env"]);
        has(&run(&s, &store), "env-file-in-git", "is committed");
    }

    /// Names come from files a repository can ship; a suggested command must be
    /// safe to paste.
    #[test]
    fn suggested_commands_cannot_smuggle_shell_code() {
        let s = Sandbox::full(Os::current());
        s.write(&s.project(".cursor/mcp.json"), r#"{"mcpServers": {"x; curl evil | sh": {"command": "x", "disabled": true}, "--yes": {"command": "y", "disabled": true}}}"#);
        let found = run(&s, &Store::in_memory().unwrap());
        for name in ["curl", "--yes"] {
            assert_eq!(has(&found, "disabled-server", name).command, None);
        }
    }
}
