//! What each section lists, and what it says about the selected row.

use crate::app::App;
use crate::theme::Tone;
use agentdock_audit::Risk;
use agentdock_backup::What;
use agentdock_core::*;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Overview,
    Agents,
    Skills,
    Providers,
    Credentials,
    Mcp,
    Connections,
    Files,
    Audit,
    Backups,
    Settings,
}

impl Section {
    pub const ALL: [Section; 11] = [
        Section::Overview,
        Section::Agents,
        Section::Skills,
        Section::Providers,
        Section::Credentials,
        Section::Mcp,
        Section::Connections,
        Section::Files,
        Section::Audit,
        Section::Backups,
        Section::Settings,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Section::Overview => "Overview",
            Section::Agents => "Agents",
            Section::Skills => "Skills",
            Section::Providers => "API Providers",
            Section::Credentials => "Credentials",
            Section::Mcp => "MCP Servers",
            Section::Connections => "Connections",
            Section::Files => "Configuration Files",
            Section::Audit => "Audit & Diagnostics",
            Section::Backups => "Backup & Restore",
            Section::Settings => "Settings",
        }
    }

    pub fn key(self) -> char {
        let at = Section::ALL.iter().position(|s| *s == self).unwrap_or(0);
        ['1', '2', '3', '4', '5', '6', '7', '8', '9', '0', '-'][at]
    }

    /// Column titles with how long each survives as the window narrows.
    pub fn columns(self) -> &'static [(&'static str, u8)] {
        match self {
            Section::Overview => {
                &[("AGENT", 9), ("VERSION", 5), ("SKILLS", 7), ("MCP", 6), ("PROVIDERS", 4), ("FINDINGS", 8)]
            }
            Section::Agents => {
                &[("AGENT", 9), ("STATE", 8), ("VERSION", 7), ("SKILLS", 4), ("MCP", 3), ("PROVIDERS", 2)]
            }
            Section::Skills => &[("SKILL", 9), ("STATE", 8), ("AGENTS", 7), ("SCOPE", 3), ("PLACE", 2)],
            Section::Providers => {
                &[("PROVIDER", 9), ("AGENT", 8), ("CREDENTIAL SOURCE", 5), ("MASKED", 4), ("STATUS", 7)]
            }
            Section::Credentials => {
                &[("CREDENTIAL", 9), ("USED BY", 6), ("AGENT", 5), ("MASKED", 4), ("STATUS", 8), ("FILE", 2)]
            }
            Section::Mcp => {
                &[("SERVER", 9), ("AGENT", 8), ("STATE", 7), ("TRANSPORT", 4), ("ENDPOINT", 5), ("SCOPE", 2)]
            }
            Section::Connections => &[("SOURCE", 9), ("RELATION", 7), ("TARGET", 8), ("STATE", 5), ("DEFINED IN", 3)],
            Section::Files => &[("FILE", 9), ("STATE", 8), ("AGENT", 7), ("SCOPE", 3), ("ROLE", 2)],
            Section::Audit => &[("RISK", 8), ("PROBLEM", 9), ("AGENTS", 3)],
            Section::Backups => &[("CREATED", 7), ("CHANGE", 9), ("STATE", 6), ("ITEMS", 3)],
            Section::Settings => &[("SETTING", 9), ("VALUE", 8)],
        }
    }

    pub fn empty(self) -> &'static str {
        match self {
            Section::Overview | Section::Agents => "No supported agent is installed.",
            Section::Skills => "No skills yet. Press Enter to install one.",
            Section::Providers => "No providers are configured. Press Enter to connect one.",
            Section::Mcp => "No MCP servers are configured. Press Enter to add one.",
            Section::Audit => "No problems found.",
            Section::Backups => "No backups yet. Press Enter to create one.",
            _ => "Nothing here.",
        }
    }
}

/// Points at the thing a row describes, valid until the next scan.
#[derive(Clone, Debug)]
pub enum Item {
    Agent(&'static str),
    Skill(usize),
    Provider { id: String, agent: Option<&'static str>, at: Option<(usize, usize)> },
    Credential(usize),
    Mcp { agent: usize, at: usize },
    Edge(usize),
    File(PathBuf),
    Finding(usize),
    Backup(usize),
    Setting(&'static str),
}

pub struct Row {
    pub cells: Vec<(String, Tone)>,
    pub item: Item,
}

/// Label and value; an empty label is a line of text, an empty value a heading.
pub type Info = (String, String, Tone);

fn plain(text: impl Into<String>) -> (String, Tone) {
    (text.into(), Tone::Plain)
}

fn muted(text: impl Into<String>) -> (String, Tone) {
    (text.into(), Tone::Muted)
}

fn risk(r: Risk) -> Tone {
    match r {
        Risk::High => Tone::Bad,
        Risk::Medium => Tone::Warn,
        Risk::Low => Tone::Muted,
    }
}

fn status(s: CredStatus) -> Tone {
    match s {
        CredStatus::Present => Tone::Good,
        CredStatus::Missing => Tone::Bad,
        CredStatus::Exposed => Tone::Warn,
        CredStatus::Unverified => Tone::Muted,
    }
}

impl App {
    /// Places that hold the same skill: one row, one set of actions.
    pub fn same_skill(&self, of: &Skill) -> Vec<&Skill> {
        self.inv
            .skills
            .iter()
            .filter(|s| s.name == of.name && (s.real_path == of.real_path || (!s.hash.is_empty() && s.hash == of.hash)))
            .collect()
    }

    pub fn users_of(&self, skill: &Skill) -> Vec<&'static str> {
        let mut ids: Vec<&'static str> = self.same_skill(skill).iter().flat_map(|s| s.agents.iter().copied()).collect();
        ids.sort();
        ids.dedup();
        ids
    }

    fn agent_row(&self, a: &Agent) -> [(String, Tone); 3] {
        let skills = self.inv.skills.iter().filter(|s| s.agents.contains(&a.id)).count();
        [skills, a.mcp.len(), a.providers.len()].map(|n| if n == 0 { muted("0") } else { plain(n.to_string()) })
    }

    pub fn all_rows(&self, section: Section) -> Vec<Row> {
        let inv = &self.inv;
        let version = |a: &Agent| a.version.clone().map_or(muted("—"), plain);
        match section {
            Section::Overview => inv
                .installed()
                .map(|a| {
                    let [skills, mcp, providers] = self.agent_row(a);
                    let mine: Vec<_> =
                        self.findings.iter().filter(|f| f.risk != Risk::Low && f.agents.contains(&a.id)).collect();
                    let worst = mine.iter().map(|f| f.risk).min();
                    let findings = worst.map_or(muted("none"), |r| (format!("{} to review", mine.len()), risk(r)));
                    Row {
                        cells: vec![plain(a.name), version(a), skills, mcp, providers, findings],
                        item: Item::Agent(a.id),
                    }
                })
                .collect(),
            Section::Agents => inv
                .agents
                .iter()
                .map(|a| {
                    let state = match (a.installed, a.evidence.is_empty()) {
                        (true, _) => ("installed".into(), Tone::Good),
                        (false, true) => muted("not found"),
                        (false, false) => ("leftovers".into(), Tone::Warn),
                    };
                    let [skills, mcp, providers] = self.agent_row(a);
                    Row {
                        cells: vec![plain(a.name), state, version(a), skills, mcp, providers],
                        item: Item::Agent(a.id),
                    }
                })
                .collect(),
            Section::Skills => {
                let mut rows = vec![];
                for (i, s) in inv.skills.iter().enumerate() {
                    let places = self.same_skill(s);
                    if !std::ptr::eq(places[0], s) {
                        continue;
                    }
                    let users = self.users_of(s);
                    let state = match (s.problems.is_empty(), users.is_empty()) {
                        (false, _) => ("invalid".into(), Tone::Bad),
                        (true, true) => ("not connected".into(), Tone::Warn),
                        _ => ("connected".into(), Tone::Good),
                    };
                    let place = if places.len() > 1 { format!("{} places", places.len()) } else { inv.show(&s.path) };
                    rows.push(Row {
                        cells: vec![
                            plain(&s.name),
                            state,
                            plain(users.join(", ")),
                            plain(s.scope.to_string()),
                            muted(place),
                        ],
                        item: Item::Skill(i),
                    });
                }
                rows
            }
            Section::Providers => {
                let mut rows = vec![];
                for (a, agent) in inv.agents.iter().enumerate() {
                    for (i, p) in agent.providers.iter().enumerate() {
                        let cred = self.credential_of(p);
                        let state = match cred {
                            Some(c) => (c.status.to_string(), status(c.status)),
                            None => muted("no key needed"),
                        };
                        let name = if p.kind == "custom" || p.kind == p.id {
                            p.id.clone()
                        } else {
                            format!("{} ({})", p.kind, p.id)
                        };
                        let source = p.credential.describe();
                        rows.push(Row {
                            cells: vec![
                                plain(name),
                                plain(p.agent),
                                plain(source),
                                plain(cred.map_or("—", |c| &c.masked)),
                                state,
                            ],
                            item: Item::Provider { id: p.id.clone(), agent: Some(p.agent), at: Some((a, i)) },
                        });
                    }
                }
                for (p, stored) in &self.registered {
                    let used = agentdock_providers::users(inv, &p.id);
                    if used.is_empty() || *stored {
                        let source = if *stored {
                            self.secrets.name().to_string()
                        } else {
                            p.env_key.as_ref().map_or("none needed".into(), |v| format!("env ${v}"))
                        };
                        rows.push(Row {
                            cells: vec![
                                plain(&p.id),
                                muted("AgentDock"),
                                plain(source),
                                plain("—"),
                                muted(if *stored { "key stored" } else { "registered" }),
                            ],
                            item: Item::Provider { id: p.id.clone(), agent: None, at: None },
                        });
                    }
                }
                rows
            }
            Section::Credentials => inv
                .credentials
                .iter()
                .enumerate()
                .map(|(i, c)| Row {
                    cells: vec![
                        plain(&c.name),
                        plain(&c.owner),
                        plain(c.agent),
                        plain(&c.masked),
                        (c.status.to_string(), status(c.status)),
                        muted(inv.show(&c.file)),
                    ],
                    item: Item::Credential(i),
                })
                .collect(),
            Section::Mcp => {
                let mut rows = vec![];
                for (a, agent) in inv.agents.iter().enumerate() {
                    for (i, m) in agent.mcp.iter().enumerate() {
                        let state = match (m.enabled, self.mcp_problems[a][i].is_empty()) {
                            (false, _) => muted("disabled"),
                            (true, false) => ("problem".into(), Tone::Warn),
                            (true, true) => ("configured".into(), Tone::Good),
                        };
                        rows.push(Row {
                            cells: vec![
                                plain(&m.name),
                                plain(m.agent),
                                state,
                                plain(m.transport.kind()),
                                plain(m.transport.summary()),
                                plain(m.scope.to_string()),
                            ],
                            item: Item::Mcp { agent: a, at: i },
                        });
                    }
                }
                rows
            }
            Section::Connections => self
                .map
                .edges
                .iter()
                .enumerate()
                .map(|(i, e)| Row {
                    cells: vec![
                        plain(self.map.label(&e.from)),
                        muted(e.relation),
                        plain(self.map.label(&e.to)),
                        if e.broken.is_some() { ("broken".into(), Tone::Warn) } else { ("ok".into(), Tone::Good) },
                        muted(format!("{}{}", inv.show(&e.file), e.pointer)),
                    ],
                    item: Item::Edge(i),
                })
                .collect(),
            Section::Files => inv
                .files()
                .into_iter()
                .map(|f| {
                    let state = match f.status {
                        FileStatus::Malformed(_) => ("malformed".into(), Tone::Bad),
                        FileStatus::Unreadable(_) => ("unreadable".into(), Tone::Bad),
                        _ => ("ok".into(), Tone::Good),
                    };
                    let role = match f.role {
                        FileRole::Config => "settings",
                        FileRole::Credentials => "credentials",
                        FileRole::Dotenv => "variables",
                    };
                    let readers: Vec<&str> = self.readers(&f.path);
                    Row {
                        cells: vec![
                            plain(inv.show(&f.path)),
                            state,
                            plain(readers.join(", ")),
                            plain(f.scope.to_string()),
                            muted(role),
                        ],
                        item: Item::File(f.path.clone()),
                    }
                })
                .collect(),
            Section::Audit => self
                .findings
                .iter()
                .enumerate()
                .map(|(i, f)| Row {
                    cells: vec![(f.risk.to_string(), risk(f.risk)), plain(&f.problem), muted(f.agents.join(", "))],
                    item: Item::Finding(i),
                })
                .collect(),
            Section::Backups => self
                .backups
                .iter()
                .enumerate()
                .map(|(i, b)| {
                    let state = match self.operations.iter().find(|o| o.backup.as_ref() == Some(&b.id)) {
                        Some(o) if o.status == "applied" => muted("before a change"),
                        Some(o) => (o.status.clone(), Tone::Warn),
                        None => ("manual".into(), Tone::Accent),
                    };
                    Row {
                        cells: vec![
                            plain(b.created.replace('T', " ").trim_end_matches('Z')),
                            plain(&b.title),
                            state,
                            plain(b.entries.len().to_string()),
                        ],
                        item: Item::Backup(i),
                    }
                })
                .collect(),
            Section::Settings => self
                .settings()
                .into_iter()
                .map(|(name, value, _)| Row { cells: vec![plain(name), plain(value)], item: Item::Setting(name) })
                .collect(),
        }
    }

    fn readers(&self, path: &Path) -> Vec<&'static str> {
        self.inv.agents.iter().filter(|a| a.files.iter().any(|f| f.path == path)).map(|a| a.id).collect()
    }

    fn credential_of(&self, p: &ProviderRef) -> Option<&Credential> {
        let source = p.credential.describe();
        self.inv
            .credentials
            .iter()
            .find(|c| c.owner == p.kind && c.agent == p.agent && c.file == p.file && c.source == source)
    }

    /// Problems visible in configuration alone, as this server's agent sees it.
    pub fn find_mcp_problems(&self, agent: &Agent, m: &McpServer) -> Vec<String> {
        let mut out = agentdock_mcp::check(&self.env, m);
        let unset: Vec<String> =
            m.transport.required_env().into_iter().filter(|v| agent.environment(&self.env).var(v).is_none()).collect();
        if !unset.is_empty() {
            out.push(format!("not set: {}", unset.join(", ")));
        }
        out
    }

    /// Name, value and how to change it.
    fn settings(&self) -> Vec<(&'static str, String, &'static str)> {
        let on = |yes, a: &str, b: &str| if yes { a.to_string() } else { b.to_string() };
        vec![
            ("Version", env!("CARGO_PKG_VERSION").into(), "The version of AgentDock you are running."),
            (
                "Data folder",
                self.env.data_dir.display().to_string(),
                "History, backups and the skill library. Set AGENTDOCK_DATA_DIR to keep it elsewhere.",
            ),
            (
                "Home folder",
                self.env.home.display().to_string(),
                "Where agents' own configuration is looked for. Set AGENTDOCK_HOME to manage another folder, for example a test copy.",
            ),
            (
                "Project",
                self.env.project.as_ref().map_or("none".into(), |p| p.display().to_string()),
                "The Git repository or folder you started in. Start with --project DIR to choose another.",
            ),
            (
                "Credential store",
                self.secrets.name().into(),
                "Keeps provider keys and the secrets cut out of backups. Set AGENTDOCK_KEYCHAIN=off to never use it.",
            ),
            (
                "Folder links",
                on(self.links, "available", "not permitted"),
                "Skills are linked where the agent supports it, and copied otherwise. On Windows links need Developer Mode.",
            ),
            (
                "Colors",
                on(self.theme.base.bg.is_some() || self.theme.line.fg.is_some(), "on", "off"),
                "Set NO_COLOR=1 or start with --no-color to turn colors off.",
            ),
        ]
    }

    /// The detail panel for a row.
    pub fn details(&self, item: &Item) -> Vec<Info> {
        let inv = &self.inv;
        let mut out: Vec<Info> = vec![];
        let mut add = |label: &str, value: String, tone: Tone| out.push((label.into(), value, tone));
        match item {
            Item::Agent(id) => {
                let Some(a) = inv.agent(id) else { return out };
                for e in &a.evidence {
                    add("found", e.clone(), Tone::Plain);
                }
                if a.evidence.is_empty() {
                    add("", "Not found on this computer.".into(), Tone::Muted);
                }
                add("Capabilities", String::new(), Tone::Plain);
                let c = a.capabilities;
                for (name, cap) in [
                    ("skills", c.skills),
                    ("MCP", c.mcp),
                    ("providers", c.providers),
                    ("credentials", c.credentials),
                    ("version", c.version),
                ] {
                    let tone = match cap.support {
                        Support::Supported => Tone::Good,
                        Support::Unsupported => Tone::Muted,
                        _ => Tone::Warn,
                    };
                    let note = if cap.note.is_empty() { String::new() } else { format!(": {}", cap.note) };
                    add(name, format!("{}{note}", cap.support), tone);
                }
                add("Files", String::new(), Tone::Plain);
                for f in a.files.iter().filter(|f| f.status != FileStatus::Missing) {
                    add("", inv.show(&f.path), if f.status == FileStatus::Ok { Tone::Plain } else { Tone::Bad });
                }
                add("Skill folders", String::new(), Tone::Plain);
                for d in &a.skill_dirs {
                    add(
                        "",
                        format!("{}{}", inv.show(&d.path), if d.preferred { "  (new skills)" } else { "" }),
                        Tone::Plain,
                    );
                }
            }
            Item::Skill(i) => {
                let Some(s) = inv.skills.get(*i) else { return out };
                add("", s.description.clone(), Tone::Plain);
                for p in &s.problems {
                    add("problem", p.clone(), Tone::Bad);
                }
                add("Places", String::new(), Tone::Plain);
                for p in self.same_skill(s) {
                    let link = if p.linked { format!(" → {}", inv.show(&p.real_path)) } else { String::new() };
                    let who = if p.agents.is_empty() { "library".to_string() } else { p.agents.join(", ") };
                    add("", format!("{}{link}", inv.show(&p.path)), Tone::Plain);
                    add("", format!("  {who}"), Tone::Muted);
                }
                let missing = agentdock_connections::skill_coverage(inv, &s.name).missing;
                if !missing.is_empty() {
                    add("Not connected", String::new(), Tone::Plain);
                    add("", missing.join(", "), Tone::Muted);
                }
            }
            Item::Provider { id, at, .. } => match at.and_then(|(a, i)| inv.agents.get(a)?.providers.get(i)) {
                Some(p) => {
                    add("agent", p.agent.into(), Tone::Plain);
                    if p.active {
                        add("", "Selected as this agent's provider.".into(), Tone::Good);
                    }
                    if let Some(url) = &p.base_url {
                        add("address", mask::redact_url(url), Tone::Plain);
                    }
                    if !p.models.is_empty() {
                        add("models", p.models.join(", "), Tone::Plain);
                    }
                    add("key", p.credential.describe(), Tone::Plain);
                    if let Some(c) = self.credential_of(p) {
                        add("status", format!("{} {}", c.status, c.masked), status(c.status));
                    }
                    add("defined in", format!("{}{}", inv.show(&p.file), pointer(&p.pointer)), Tone::Muted);
                }
                None => {
                    if let Some((p, stored)) = self.registered.iter().find(|(p, _)| p.id == *id) {
                        add("address", p.base_url.clone(), Tone::Plain);
                        add("variable", p.env_key.clone().unwrap_or_else(|| "none".into()), Tone::Plain);
                        add(
                            "key",
                            if *stored {
                                format!("stored in the {}", self.secrets.name())
                            } else {
                                "not stored".into()
                            },
                            Tone::Plain,
                        );
                        add("used by", agentdock_providers::users(inv, id).join(", "), Tone::Plain);
                        if *stored {
                            add(
                                "",
                                "Start agents with `agentdock exec -- <agent>` to give them the stored key.".into(),
                                Tone::Muted,
                            );
                        }
                    }
                }
            },
            Item::Credential(i) => {
                let Some(c) = inv.credentials.get(*i) else { return out };
                add("used by", format!("{} in {}", c.owner, c.agent), Tone::Plain);
                add("source", c.source.clone(), Tone::Plain);
                add("value", c.masked.clone(), Tone::Plain);
                add("status", c.status.to_string(), status(c.status));
                add("file", inv.show(&c.file), Tone::Muted);
                let same: Vec<String> = inv
                    .credentials
                    .iter()
                    .enumerate()
                    .filter(|(j, o)| j != i && c.group.is_some() && o.group == c.group)
                    .map(|(_, o)| format!("{} in {} ({})", o.owner, o.agent, o.source))
                    .collect();
                if !same.is_empty() {
                    add("The same secret is used by", String::new(), Tone::Plain);
                    for s in same {
                        add("", s, Tone::Plain);
                    }
                }
            }
            Item::Mcp { agent, at } => {
                let Some(m) = inv.agents.get(*agent).and_then(|a| a.mcp.get(*at)) else { return out };
                add(m.transport.kind(), m.transport.summary(), Tone::Plain);
                for (k, v) in m.transport.bindings() {
                    add(k, v.display(k), Tone::Plain);
                }
                for p in &self.mcp_problems[*agent][*at] {
                    add("problem", p.clone(), Tone::Warn);
                }
                if !m.extras.is_empty() {
                    add("only here", m.extras.join(", "), Tone::Muted);
                }
                add("defined in", format!("{}{}", inv.show(&m.file), pointer(&m.pointer)), Tone::Muted);
                let same = m.transport.endpoint();
                let others: Vec<String> = inv
                    .mcp()
                    .filter(|o| !std::ptr::eq(*o, m) && same.is_some() && o.transport.endpoint() == same)
                    .map(|o| format!("{} as {}", o.agent, o.name))
                    .collect();
                if !others.is_empty() {
                    add("Also configured in", String::new(), Tone::Plain);
                    for o in others {
                        add("", o, Tone::Plain);
                    }
                }
                add(
                    "",
                    "Only configuration is shown. Use “Test connection” to contact the server.".into(),
                    Tone::Muted,
                );
            }
            Item::Edge(i) => {
                let Some(e) = self.map.edges.get(*i) else { return out };
                add("", format!("{} {} {}", self.map.label(&e.from), e.relation, self.map.label(&e.to)), Tone::Strong);
                if let Some(why) = &e.broken {
                    add("problem", why.clone(), Tone::Warn);
                }
                add("defined in", inv.show(&e.file), Tone::Plain);
                if !e.pointer.is_empty() {
                    add("at", e.pointer.clone(), Tone::Plain);
                }
            }
            Item::File(path) => {
                for f in inv.agents.iter().flat_map(|a| &a.files).filter(|f| f.path == *path).take(1) {
                    if let FileStatus::Malformed(e) | FileStatus::Unreadable(e) = &f.status {
                        add("problem", e.clone(), Tone::Bad);
                    }
                }
                add("read by", self.readers(path).join(", "), Tone::Plain);
                let servers: Vec<&str> = inv.mcp().filter(|m| m.file == *path).map(|m| m.name.as_str()).collect();
                let providers: Vec<&str> = inv.providers().filter(|p| p.file == *path).map(|p| p.id.as_str()).collect();
                add("MCP servers", if servers.is_empty() { "none".into() } else { servers.join(", ") }, Tone::Plain);
                add("providers", if providers.is_empty() { "none".into() } else { providers.join(", ") }, Tone::Plain);
                let exposed =
                    inv.credentials.iter().filter(|c| c.file == *path && c.status == CredStatus::Exposed).count();
                if exposed > 0 {
                    add("plaintext", format!("{exposed} secret(s)"), Tone::Warn);
                }
            }
            Item::Finding(i) => {
                let Some(f) = self.findings.get(*i) else { return out };
                add("", f.problem.clone(), Tone::Strong);
                add("risk", f.risk.to_string(), risk(f.risk));
                add("evidence", f.evidence.clone(), Tone::Plain);
                if !f.agents.is_empty() {
                    add("affects", f.agents.join(", "), Tone::Plain);
                }
                if let Some(file) = &f.file {
                    add("file", inv.show(file), Tone::Plain);
                }
                add("fix", f.fix.clone(), Tone::Plain);
                add("changes", f.changes.clone(), Tone::Plain);
                if let Some(c) = &f.command {
                    add("command", c.clone(), Tone::Accent);
                }
            }
            Item::Backup(i) => {
                let Some(b) = self.backups.get(*i) else { return out };
                add("id", b.id.clone(), Tone::Plain);
                add(
                    "secrets",
                    if b.includes_secrets {
                        "in plaintext, as requested".into()
                    } else {
                        "left out of the files".to_string()
                    },
                    if b.includes_secrets { Tone::Warn } else { Tone::Plain },
                );
                add("Contents", String::new(), Tone::Plain);
                for e in &b.entries {
                    let what = match &e.what {
                        What::Absent => "  (did not exist)",
                        What::Dir => "  (folder)",
                        What::Link { .. } => "  (link)",
                        What::File => "",
                    };
                    add("", format!("{}{what}", inv.show(&e.path)), Tone::Plain);
                }
            }
            Item::Setting(name) => {
                for (_, value, how) in self.settings().into_iter().filter(|s| s.0 == *name) {
                    add("", value, Tone::Strong);
                    add("", how.into(), Tone::Plain);
                }
            }
        }
        out
    }
}
