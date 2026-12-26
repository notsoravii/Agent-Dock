//! The connection map: which agent uses which skill, server, provider and
//! credential, and which file says so.
//!
//! Two things are only ever joined by evidence — the same endpoint, the same
//! folder or contents, the same variable — never because they share a name.

use agentdock_core::*;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Project,
    Agent,
    Skill,
    Mcp,
    Provider,
    Model,
    Credential,
    File,
}

#[derive(Clone, Debug, Serialize)]
pub struct Node {
    pub id: String,
    pub kind: Kind,
    pub label: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct Edge {
    pub from: String,
    pub to: String,
    pub relation: &'static str,
    /// The file that establishes the relationship.
    pub file: PathBuf,
    /// Where in that file.
    pub pointer: String,
    /// Why it does not work, if it does not.
    pub broken: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Map {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

impl Map {
    fn node(&mut self, kind: Kind, key: &str, label: &str) -> String {
        let id = format!(
            "{}:{key}",
            serde_json::to_value(kind).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_default()
        );
        if !self.nodes.iter().any(|n| n.id == id) {
            self.nodes.push(Node { id: id.clone(), kind, label: label.into() });
        }
        id
    }

    fn edge(
        &mut self,
        from: &str,
        to: &str,
        relation: &'static str,
        file: &std::path::Path,
        at: &[String],
        broken: Option<String>,
    ) {
        self.edges.push(Edge {
            from: from.into(),
            to: to.into(),
            relation,
            file: file.into(),
            pointer: pointer(at),
            broken,
        });
    }

    pub fn build(inv: &Inventory) -> Map {
        let mut map = Map::default();
        let project = inv.project.as_ref().map(|p| map.node(Kind::Project, &p.display().to_string(), &inv.show(p)));
        for agent in &inv.agents {
            let used = agent.installed || !agent.mcp.is_empty() || !agent.providers.is_empty();
            if !used {
                continue;
            }
            let me = map.node(Kind::Agent, agent.id, agent.name);
            for file in agent.files.iter().filter(|f| f.status != FileStatus::Missing) {
                let id = map.node(Kind::File, &file.path.display().to_string(), &inv.show(&file.path));
                let broken = match &file.status {
                    FileStatus::Malformed(e) | FileStatus::Unreadable(e) => Some(e.clone()),
                    _ => None,
                };
                map.edge(&me, &id, "reads", &file.path, &[], broken);
                if let (Scope::Project, Some(project)) = (file.scope, &project) {
                    map.edge(project, &id, "contains", &file.path, &[], None);
                }
            }
        }
        let servers = groups(inv);
        for group in &servers {
            let id = map.node(Kind::Mcp, &group.key, &group.label);
            for m in &group.members {
                let missing: Vec<&str> = inv
                    .credentials
                    .iter()
                    .filter(|c| {
                        c.status == CredStatus::Missing
                            && c.agent == m.agent
                            && c.file == m.file
                            && c.owner == format!("mcp:{}", m.name)
                    })
                    .map(|c| c.name.as_str())
                    .collect();
                let broken = (!missing.is_empty()).then(|| format!("{} is not set", missing.join(", ")));
                map.edge(
                    &format!("agent:{}", m.agent),
                    &id,
                    if m.enabled { "uses" } else { "has disabled" },
                    &m.file,
                    &m.pointer,
                    broken,
                );
            }
        }
        for p in inv.providers() {
            let key = if p.kind == "custom" {
                p.base_url.as_deref().map_or(p.id.clone(), mask::redact_url)
            } else {
                p.kind.clone()
            };
            let label = if p.kind == "custom" { &p.id } else { &p.kind };
            let id = map.node(Kind::Provider, &key, label);
            let broken = (p.credential == CredSource::Unknown).then(|| "no credential is configured".to_string());
            map.edge(
                &format!("agent:{}", p.agent),
                &id,
                if p.active { "uses by default" } else { "can use" },
                &p.file,
                &p.pointer,
                broken,
            );
            for model in &p.models {
                let model_id = map.node(Kind::Model, &format!("{key}/{model}"), model);
                map.edge(&id, &model_id, "serves", &p.file, &p.pointer, None);
            }
        }
        for c in &inv.credentials {
            if c.name == "—" {
                continue;
            }
            // A variable is one thing wherever it is named; a literal belongs
            // to the file it is written in.
            let id = match c.source.strip_prefix("env $").and_then(|v| v.split(' ').next()) {
                Some(var) => map.node(Kind::Credential, var, &format!("${var}")),
                None => map.node(
                    Kind::Credential,
                    &format!("{}#{}/{}", c.file.display(), c.owner, c.name),
                    &format!("{} ({})", c.name, c.source),
                ),
            };
            let owner = match c.owner.strip_prefix("mcp:") {
                Some(name) => servers
                    .iter()
                    .find(|g| g.members.iter().any(|m| m.name == name && m.agent == c.agent && m.file == c.file))
                    .map(|g| format!("mcp:{}", g.key)),
                None => {
                    inv.providers().find(|p| p.kind == c.owner && p.agent == c.agent && p.file == c.file).map(|p| {
                        if p.kind == "custom" {
                            format!("provider:{}", p.base_url.as_deref().map_or(p.id.clone(), mask::redact_url))
                        } else {
                            format!("provider:{}", p.kind)
                        }
                    })
                }
            };
            if let Some(owner) = owner {
                let broken = (c.status == CredStatus::Missing).then(|| "not set".to_string());
                map.edge(&owner, &id, "authenticates with", &c.file, &[], broken);
            }
        }
        for skill in &inv.skills {
            let id = map.node(Kind::Skill, &skill.real_path.display().to_string(), &skill.name);
            for agent in &skill.agents {
                map.edge(&format!("agent:{agent}"), &id, "loads", &skill.path, &[], skill.problems.first().cloned());
            }
        }
        map
    }

    pub fn label<'a>(&'a self, id: &'a str) -> &'a str {
        self.nodes.iter().find(|n| n.id == id).map_or(id, |n| &n.label)
    }

    pub fn broken(&self) -> impl Iterator<Item = &Edge> {
        self.edges.iter().filter(|e| e.broken.is_some())
    }

    /// Everything within one step of the nodes with this label or id.
    pub fn around<'a>(&'a self, name: &str) -> Vec<&'a Edge> {
        let ids: Vec<&str> = self
            .nodes
            .iter()
            .filter(|n| {
                n.id == name
                    || n.label.split(" / ").any(|l| l.eq_ignore_ascii_case(name))
                    || n.label.trim_start_matches('$') == name
                    || n.id == format!("agent:{name}")
            })
            .map(|n| n.id.as_str())
            .collect();
        self.edges.iter().filter(|e| ids.contains(&e.from.as_str()) || ids.contains(&e.to.as_str())).collect()
    }

    pub fn to_json(&self) -> Value {
        json!({ "nodes": self.nodes, "edges": self.edges })
    }
}

/// The same MCP server wherever it is configured.
pub struct Group<'a> {
    /// Unique: the name, qualified when one name means several servers.
    pub key: String,
    pub label: String,
    pub members: Vec<&'a McpServer>,
}

pub fn groups(inv: &Inventory) -> Vec<Group<'_>> {
    let mut by_endpoint: BTreeMap<String, Vec<&McpServer>> = BTreeMap::new();
    for (i, m) in inv.mcp().enumerate() {
        by_endpoint.entry(m.transport.endpoint().unwrap_or_else(|| format!("\u{0}{i}"))).or_default().push(m);
    }
    let mut out: Vec<Group> = by_endpoint
        .into_values()
        .map(|members| {
            let mut names: Vec<&str> = members.iter().map(|m| m.name.as_str()).collect();
            names.sort();
            names.dedup();
            Group { key: names[0].into(), label: names.join(" / "), members }
        })
        .collect();
    out.sort_by(|a, b| a.key.cmp(&b.key));
    for i in 1..out.len() {
        let same = (0..i).filter(|j| out[*j].label.split(" / ").next() == out[i].label.split(" / ").next()).count();
        if same > 0 {
            out[i].key = format!("{}#{}", out[i].key, same + 1);
        }
    }
    out
}

/// Which agents have a skill, and which installed agents could but do not.
#[derive(Debug, Serialize)]
pub struct Coverage {
    pub name: String,
    pub have: Vec<&'static str>,
    pub missing: Vec<&'static str>,
}

pub fn skill_coverage(inv: &Inventory, name: &str) -> Coverage {
    let has = |id: &str| inv.skills.iter().any(|s| s.name == name && s.agents.contains(&id));
    let able = || inv.installed().filter(|a| a.capabilities.skills.support != Support::Unsupported).map(|a| a.id);
    Coverage {
        name: name.into(),
        have: able().filter(|a| has(a)).collect(),
        missing: able().filter(|a| !has(a)).collect(),
    }
}

/// A resource configured more than once.
#[derive(Debug, Serialize)]
pub struct Duplicate {
    pub kind: Kind,
    pub name: String,
    pub agent: &'static str,
    /// The copies differ, so which one wins matters.
    pub differ: bool,
    pub places: Vec<PathBuf>,
}

/// Things one agent sees twice. The same server in two *agents* is sharing,
/// not duplication.
pub fn duplicates(inv: &Inventory) -> Vec<Duplicate> {
    let mut out = vec![];
    for agent in inv.agents.iter().filter(|a| a.installed) {
        for (i, m) in agent.mcp.iter().enumerate() {
            let twin =
                |o: &&McpServer| o.transport.endpoint().is_some() && o.transport.endpoint() == m.transport.endpoint();
            if agent.mcp[..i].iter().any(|o| twin(&o)) {
                continue;
            }
            let copies: Vec<&McpServer> = agent.mcp[i..].iter().filter(twin).collect();
            if copies.len() > 1 {
                let mut names: Vec<&str> = copies.iter().map(|c| c.name.as_str()).collect();
                names.dedup();
                out.push(Duplicate {
                    kind: Kind::Mcp,
                    name: names.join(" / "),
                    agent: agent.id,
                    differ: false,
                    places: copies.iter().map(|c| c.file.clone()).collect(),
                });
            }
        }
        let mine: Vec<&Skill> = inv.skills.iter().filter(|s| s.agents.contains(&agent.id)).collect();
        for (i, s) in mine.iter().enumerate() {
            // One folder reached through two links is not a duplicate.
            let twin = |o: &&&Skill| o.name == s.name && o.real_path != s.real_path;
            if mine[..i].iter().any(|o| o.name == s.name) {
                continue;
            }
            let copies: Vec<&&Skill> = mine[i..].iter().filter(twin).collect();
            if !copies.is_empty() {
                out.push(Duplicate {
                    kind: Kind::Skill,
                    name: s.name.clone(),
                    agent: agent.id,
                    differ: copies.iter().any(|c| c.hash != s.hash),
                    places: std::iter::once(s.path.clone()).chain(copies.iter().map(|c| c.path.clone())).collect(),
                });
            }
        }
    }
    out
}

/// Whether an agent loads this skill from here, through a link to here, or,
/// for a folder in the library, as a copy of it.
pub fn in_use(inv: &Inventory, skill: &Skill) -> bool {
    let copy = |o: &Skill| o.name == skill.name && !o.hash.is_empty() && o.hash == skill.hash;
    inv.skills.iter().any(|o| !o.agents.is_empty() && (o.real_path == skill.real_path || copy(o)))
}

/// Something nothing depends on.
#[derive(Debug, Serialize)]
pub struct Removable {
    pub kind: Kind,
    pub name: String,
    pub why: String,
    pub path: PathBuf,
}

pub fn removable(inv: &Inventory) -> Vec<Removable> {
    let mut out: Vec<Removable> = vec![];
    for s in &inv.skills {
        if s.linked && !s.real_path.exists() {
            out.push(Removable {
                kind: Kind::Skill,
                name: s.name.clone(),
                why: "the link leads nowhere".into(),
                path: s.path.clone(),
            });
        } else if !in_use(inv, s) {
            out.push(Removable {
                kind: Kind::Skill,
                name: s.name.clone(),
                why: "no installed agent loads it".into(),
                path: s.path.clone(),
            });
        }
    }
    for m in inv.mcp().filter(|m| !m.enabled) {
        out.push(Removable {
            kind: Kind::Mcp,
            name: m.name.clone(),
            why: format!("disabled in {}", m.agent),
            path: m.file.clone(),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentdock_discovery::{Options, scan};
    use agentdock_testing::{FAKE_KEY_BODY, Sandbox};

    fn scanned(s: &Sandbox) -> Inventory {
        scan(&s.env, Options { versions: false })
    }

    #[test]
    fn every_edge_has_real_ends_and_a_real_file() {
        let s = Sandbox::full(Os::current());
        let map = Map::build(&scanned(&s));
        assert!(map.edges.len() > 40);
        for e in &map.edges {
            for end in [&e.from, &e.to] {
                assert!(map.nodes.iter().any(|n| n.id == *end), "dangling {end}");
            }
            assert!(e.file.exists(), "{e:?}");
        }
        assert!(!map.to_json().to_string().contains(FAKE_KEY_BODY));
    }

    #[test]
    fn servers_are_joined_by_endpoint_not_by_name() {
        let s = Sandbox::full(Os::current());
        s.write(&s.home(".cursor/mcp.json"), r#"{"mcpServers": {"github": {"url": "https://other.example/mcp"}, "gh": {"command": "npx", "args": ["@modelcontextprotocol/server-github"]}}}"#);
        let inv = scanned(&s);
        let groups = groups(&inv);
        let impostor = groups.iter().find(|g| g.members.len() == 1 && g.members[0].agent == "cursor").unwrap();
        assert_eq!(impostor.members[0].transport.kind(), "http");
        let real = groups.iter().find(|g| g.label == "gh / github").unwrap();
        assert_eq!(real.members.len(), 9);
        assert_ne!(impostor.key, real.key);
        // Either name leads to the shared server.
        let map = Map::build(&inv);
        for name in ["gh", "github"] {
            assert!(map.around(name).iter().any(|e| e.from == "agent:codex"), "{name}");
        }
    }

    #[test]
    fn questions_about_credentials_are_answered() {
        let s = Sandbox::full(Os::current());
        let map = Map::build(&scanned(&s));
        let edges = map.around("OPENROUTER_API_KEY");
        assert!(
            edges
                .iter()
                .any(|e| e.from == "provider:openrouter" && e.file.ends_with("config.toml") && e.broken.is_some())
        );
        assert!(map.around("codex").iter().any(|e| e.relation == "uses by default" && e.to == "provider:openrouter"));
        assert!(map.broken().any(|e| e.to == "mcp:github"));
        assert!(map.around("nothing").is_empty());
    }

    #[test]
    fn coverage_duplicates_and_leftovers() {
        let s = Sandbox::full(Os::current());
        s.skill(&s.home(".claude/skills"), "research"); // OpenCode reads both folders
        s.write(&s.home(".claude/skills/review/notes.md"), "x");
        s.skill(&s.home(".agentdock/skills"), "shelved");
        s.skill(&s.home(".agentdock/skills"), "research"); // agents use copies of it
        s.write(&s.project(".cursor/mcp.json"), r#"{"mcpServers": {"gh": {"command": "npx", "args": ["-y", "@modelcontextprotocol/server-github"], "disabled": true}}}"#);
        let inv = scanned(&s);
        let coverage = skill_coverage(&inv, "review");
        assert!(
            coverage.have.contains(&"claude")
                && coverage.missing.contains(&"codex")
                && !coverage.missing.contains(&"aider")
        );
        let dups = duplicates(&inv);
        assert!(
            dups.iter().any(|d| d.kind == Kind::Skill && d.name == "research" && d.agent == "opencode" && !d.differ),
            "{dups:?}"
        );
        assert!(dups.iter().any(|d| d.kind == Kind::Mcp && d.agent == "cursor" && d.places.len() == 2));
        assert!(!dups.iter().any(|d| d.agent == "codex"));
        let spare = removable(&inv);
        assert!(spare.iter().any(|r| r.name == "shelved") && spare.iter().any(|r| r.name == "gh"));
        assert!(!spare.iter().any(|r| r.name == "review" || r.name == "research"), "{spare:?}");
    }
}
