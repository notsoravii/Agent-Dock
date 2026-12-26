//! What a scan finds. Every record carries the file it came from, so nothing in
//! the UI is ever an unsupported claim.

use crate::{Val, mask};
use serde::Serialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Global,
    Project,
}

impl std::fmt::Display for Scope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.pad(match self {
            Scope::Global => "global",
            Scope::Project => "project",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Support {
    Supported,
    Partial,
    ReadOnly,
    Unsupported,
}

impl std::fmt::Display for Support {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.pad(match self {
            Support::Supported => "supported",
            Support::Partial => "partial",
            Support::ReadOnly => "read-only",
            Support::Unsupported => "not supported",
        })
    }
}

/// One cell of the capability matrix, with the reason when it is not full.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct Cap {
    pub support: Support,
    pub note: &'static str,
}

impl Cap {
    pub const FULL: Cap = Cap { support: Support::Supported, note: "" };
    pub const fn partial(note: &'static str) -> Cap {
        Cap { support: Support::Partial, note }
    }
    pub const fn read_only(note: &'static str) -> Cap {
        Cap { support: Support::ReadOnly, note }
    }
    pub const fn none(note: &'static str) -> Cap {
        Cap { support: Support::Unsupported, note }
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Capabilities {
    pub detection: Cap,
    pub version: Cap,
    pub skills: Cap,
    pub mcp: Cap,
    pub providers: Cap,
    pub credentials: Cap,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum FileRole {
    /// Settings, MCP servers, providers.
    Config,
    /// A file whose purpose is to hold credentials. Read for masked
    /// inspection, never written and left out of backups by default.
    Credentials,
    /// `KEY=value` file.
    Dotenv,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "state", content = "error")]
pub enum FileStatus {
    Ok,
    Missing,
    Malformed(String),
    Unreadable(String),
}

#[derive(Clone, Debug, Serialize)]
pub struct ConfigFile {
    pub path: PathBuf,
    pub agent: &'static str,
    pub scope: Scope,
    pub role: FileRole,
    pub status: FileStatus,
}

#[derive(Clone, PartialEq, Eq)]
pub enum Transport {
    Stdio {
        command: Val,
        args: Vec<Val>,
        cwd: Option<String>,
        env: Vec<(String, Val)>,
    },
    Http {
        url: Val,
        headers: Vec<(String, Val)>,
    },
    Sse {
        url: Val,
        headers: Vec<(String, Val)>,
    },
    /// Something the agent understands and AgentDock does not (`ws`, `sdk`, …).
    Other(String),
}

// Not derived: a bare `--token hunter2` argument is only recognisable as a
// secret in the context of the whole command line.
impl std::fmt::Debug for Transport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}({})", self.kind(), self.summary())
    }
}

impl Transport {
    pub fn kind(&self) -> &str {
        match self {
            Transport::Stdio { .. } => "stdio",
            Transport::Http { .. } => "http",
            Transport::Sse { .. } => "sse",
            Transport::Other(kind) => kind,
        }
    }

    /// Named values: environment for stdio, headers for remote servers.
    pub fn bindings(&self) -> &[(String, Val)] {
        match self {
            Transport::Stdio { env, .. } => env,
            Transport::Http { headers, .. } | Transport::Sse { headers, .. } => headers,
            Transport::Other(_) => &[],
        }
    }

    fn values(&self) -> Vec<&Val> {
        let mut vals: Vec<&Val> = self.bindings().iter().map(|(_, v)| v).collect();
        match self {
            Transport::Stdio { command, args, .. } => {
                vals.push(command);
                vals.extend(args);
            }
            Transport::Http { url, .. } | Transport::Sse { url, .. } => vals.push(url),
            Transport::Other(_) => {}
        }
        vals
    }

    pub fn required_env(&self) -> Vec<String> {
        let mut names: Vec<String> =
            self.values().into_iter().flat_map(|v| v.required_env().map(String::from)).collect();
        names.sort();
        names.dedup();
        names
    }

    /// Where literal secrets sit, by name. Never the secrets themselves.
    pub fn literal_secrets(&self) -> Vec<(String, &str)> {
        let mut found: Vec<(String, &str)> =
            self.bindings().iter().filter_map(|(k, v)| v.literal_secret(k).map(|s| (k.clone(), s))).collect();
        match self {
            Transport::Stdio { args, .. } => {
                let texts: Vec<String> = args.iter().map(|a| a.as_literal().unwrap_or("$X").into()).collect();
                for (i, secret) in mask::secret_args(&texts).into_iter().enumerate() {
                    if let (true, Some(text)) = (secret, args[i].as_literal()) {
                        found.push((format!("argument {}", i + 1), text));
                    }
                }
            }
            Transport::Http { url, .. } | Transport::Sse { url, .. } => {
                if let Some(text) = url.as_literal().filter(|u| mask::redact_url(u) != *u) {
                    found.push(("url".into(), text));
                }
            }
            Transport::Other(_) => {}
        }
        found
    }

    /// The command line or URL, safe to print.
    pub fn summary(&self) -> String {
        match self {
            Transport::Stdio { command, args, .. } => {
                let args: Vec<String> = args.iter().map(plain).collect();
                let mut line = plain(command);
                for arg in mask::redact_args(&args) {
                    line.push(' ');
                    line.push_str(&arg);
                }
                line
            }
            Transport::Http { url, .. } | Transport::Sse { url, .. } => mask::redact_url(&plain(url)),
            Transport::Other(kind) => format!("({kind} transport)"),
        }
    }

    /// Two servers with the same endpoint are the same integration, whatever
    /// they are called and whatever their credentials.
    pub fn endpoint(&self) -> Option<String> {
        Some(match self {
            Transport::Stdio { command, args, .. } => {
                let command = plain(command);
                let mut base = command.rsplit(['/', '\\']).next().unwrap_or("").to_lowercase();
                for ext in [".exe", ".cmd", ".bat"] {
                    base = base.strip_suffix(ext).unwrap_or(&base).to_string();
                }
                let mut parts = vec![base];
                parts.extend(args.iter().map(plain).filter(|a| a != "-y" && a != "--yes"));
                parts.join("\u{1f}")
            }
            Transport::Http { url, .. } | Transport::Sse { url, .. } => plain(url).trim_end_matches('/').to_string(),
            Transport::Other(_) => return None,
        })
    }
}

/// Text with references by name and *literals intact*: callers must redact.
fn plain(val: &Val) -> String {
    val.0
        .iter()
        .map(|seg| match seg {
            crate::Seg::Lit(text) => text.clone(),
            crate::Seg::Env { name, .. } => format!("${name}"),
        })
        .collect()
}

#[derive(Clone, Debug)]
pub struct McpServer {
    pub name: String,
    pub agent: &'static str,
    pub scope: Scope,
    pub file: PathBuf,
    /// Location inside `file`, as JSON-pointer segments.
    pub pointer: Vec<String>,
    pub transport: Transport,
    pub enabled: bool,
    /// Agent-specific settings (tool filters, timeouts) that will not follow
    /// the server when it is connected elsewhere.
    pub extras: Vec<String>,
}

impl McpServer {
    pub fn to_json(&self) -> Value {
        let bindings: Vec<Value> =
            self.transport.bindings().iter().map(|(k, v)| json!({ "name": k, "value": v.display(k) })).collect();
        json!({
            "name": self.name,
            "agent": self.agent,
            "scope": self.scope,
            "transport": self.transport.kind(),
            "endpoint": self.transport.summary(),
            "bindings": bindings,
            "enabled": self.enabled,
            "file": self.file,
            "pointer": pointer(&self.pointer),
        })
    }
}

/// Stands in for a file path when the source is the process environment.
pub const ENVIRONMENT: &str = "(process environment)";

/// Where a provider's credential comes from.
#[derive(Clone, PartialEq, Eq)]
pub enum CredSource {
    /// Environment variable by name.
    Env(String),
    /// Written in the file itself.
    Literal { field: String, secret: String },
    /// Kept by the agent (OAuth login, its own keychain entry).
    AgentManaged(&'static str),
    /// The provider needs no credential (local models).
    NotNeeded,
    /// Nothing configured.
    Unknown,
}

impl CredSource {
    pub fn from_val(val: &Val, key: &str) -> CredSource {
        match (val.env_names().next(), val.as_literal()) {
            (Some(name), _) => CredSource::Env(name.into()),
            (None, Some("")) | (None, None) => CredSource::Unknown,
            (None, Some(text)) if text.starts_with("{file:") => CredSource::AgentManaged("file reference"),
            (None, Some(text)) => CredSource::Literal { field: key.into(), secret: text.into() },
        }
    }

    pub fn describe(&self) -> String {
        match self {
            CredSource::Env(name) => format!("env ${name}"),
            CredSource::Literal { .. } => "plaintext in file".into(),
            CredSource::AgentManaged(how) => (*how).into(),
            CredSource::NotNeeded => "none needed".into(),
            CredSource::Unknown => "not configured".into(),
        }
    }
}

impl std::fmt::Debug for CredSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.describe())
    }
}

#[derive(Clone)]
pub struct ProviderRef {
    /// The id used in the agent's own configuration.
    pub id: String,
    /// Catalog entry this resolves to, proven by built-in id or endpoint host;
    /// `custom` when neither matches.
    pub kind: String,
    pub agent: &'static str,
    pub scope: Scope,
    pub file: PathBuf,
    pub pointer: Vec<String>,
    pub base_url: Option<String>,
    pub models: Vec<String>,
    pub credential: CredSource,
    /// Selected as the agent's current provider.
    pub active: bool,
}

/// An address can hold a password.
impl std::fmt::Debug for ProviderRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ProviderRef {}", self.to_json())
    }
}

impl ProviderRef {
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "provider": self.kind,
            "agent": self.agent,
            "scope": self.scope,
            "base_url": self.base_url.as_deref().map(mask::redact_url),
            "models": self.models,
            "credential_source": self.credential.describe(),
            "active": self.active,
            "file": self.file,
            "pointer": pointer(&self.pointer),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CredStatus {
    Present,
    Missing,
    /// Present, but stored as plaintext in a configuration file.
    Exposed,
    /// Held by the agent; AgentDock cannot check it.
    Unverified,
}

impl std::fmt::Display for CredStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.pad(match self {
            CredStatus::Present => "present",
            CredStatus::Missing => "missing",
            CredStatus::Exposed => "plaintext",
            CredStatus::Unverified => "unverified",
        })
    }
}

/// A row of the credential table. Built without the secret: only the mask and
/// a comparison group survive.
#[derive(Clone, Debug, Serialize)]
pub struct Credential {
    /// Provider id or `mcp:<server>`.
    pub owner: String,
    pub agent: &'static str,
    pub source: String,
    /// Variable, header or field name.
    pub name: String,
    pub masked: String,
    pub status: CredStatus,
    pub file: PathBuf,
    /// Credentials with the same number hold the same secret.
    pub group: Option<usize>,
}

/// A directory an agent loads skills from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SkillDir {
    pub path: PathBuf,
    pub scope: Scope,
    /// Where AgentDock places skills for this agent.
    pub preferred: bool,
}

/// One skill folder on disk.
#[derive(Clone, Debug, Serialize)]
pub struct Skill {
    /// `name` from the frontmatter, or the folder name when it has none.
    pub name: String,
    pub description: String,
    pub path: PathBuf,
    /// Final target when `path` is a link.
    pub real_path: PathBuf,
    pub linked: bool,
    pub scope: Scope,
    /// Agents that load skills from the directory this one is in.
    pub agents: Vec<&'static str>,
    /// Violations of the Agent Skills format. The skill may not load.
    pub problems: Vec<String>,
    /// SHA-256 of the folder's contents, for spotting copies.
    pub hash: String,
}

#[derive(Clone, Debug)]
pub struct Agent {
    pub id: &'static str,
    pub name: &'static str,
    pub installed: bool,
    /// Why we believe it is (or was) installed.
    pub evidence: Vec<String>,
    pub binary: Option<PathBuf>,
    pub version: Option<String>,
    pub capabilities: Capabilities,
    pub files: Vec<ConfigFile>,
    pub skill_dirs: Vec<SkillDir>,
    pub mcp: Vec<McpServer>,
    pub providers: Vec<ProviderRef>,
    /// Variables this agent loads from `.env` files, nearest file first.
    pub dotenv: Vec<DotenvVar>,
}

/// One `KEY=value` line an agent loads. The value never leaves memory.
#[derive(Clone)]
pub struct DotenvVar {
    pub name: String,
    pub value: String,
    pub file: PathBuf,
}

impl std::fmt::Debug for DotenvVar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} from {}", self.name, self.file.display())
    }
}

impl Agent {
    /// The environment as this agent sees it: the process environment wins,
    /// then the `.env` files it loads, nearest first.
    pub fn environment(&self, env: &crate::Env) -> crate::Env {
        self.dotenv.iter().fold(env.clone(), |env, d| match env.var(&d.name) {
            Some(_) => env,
            None => env.with_var(&d.name, &d.value),
        })
    }

    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "installed": self.installed,
            "evidence": self.evidence,
            "binary": self.binary,
            "version": self.version,
            "capabilities": self.capabilities,
            "config_files": self.files,
            "skill_dirs": self.skill_dirs,
            "mcp_servers": self.mcp.iter().map(McpServer::to_json).collect::<Vec<_>>(),
            "providers": self.providers.iter().map(ProviderRef::to_json).collect::<Vec<_>>(),
        })
    }
}

/// Everything one scan learned.
#[derive(Clone, Debug, Default)]
pub struct Inventory {
    pub home: PathBuf,
    pub project: Option<PathBuf>,
    pub agents: Vec<Agent>,
    pub skills: Vec<Skill>,
    pub credentials: Vec<Credential>,
    /// Environment variables that configuration refers to but are not set.
    pub missing_env: Vec<String>,
}

impl Inventory {
    pub fn installed(&self) -> impl Iterator<Item = &Agent> {
        self.agents.iter().filter(|a| a.installed)
    }

    pub fn agent(&self, id: &str) -> Option<&Agent> {
        self.agents.iter().find(|a| a.id == id)
    }

    pub fn mcp(&self) -> impl Iterator<Item = &McpServer> {
        self.agents.iter().flat_map(|a| &a.mcp)
    }

    pub fn providers(&self) -> impl Iterator<Item = &ProviderRef> {
        self.agents.iter().flat_map(|a| &a.providers)
    }

    /// Configuration files that exist, each listed once even when two agents
    /// read it.
    pub fn files(&self) -> Vec<&ConfigFile> {
        let mut seen = std::collections::HashSet::new();
        self.agents
            .iter()
            .flat_map(|a| &a.files)
            .filter(|f| f.status != FileStatus::Missing && seen.insert(&f.path))
            .collect()
    }

    pub fn show(&self, path: &Path) -> String {
        if path == Path::new(ENVIRONMENT) {
            return ENVIRONMENT.into();
        }
        crate::tilde(path, &self.home)
    }

    /// A place inside a file: `~/.codex/config.toml#/mcp_servers/github`.
    pub fn locate(&self, path: &Path, pointer: &str) -> String {
        format!("{}{}{pointer}", self.show(path), if pointer.is_empty() { "" } else { "#" })
    }

    pub fn to_json(&self) -> Value {
        json!({
            "home": self.home,
            "project": self.project,
            "agents": self.agents.iter().map(Agent::to_json).collect::<Vec<_>>(),
            "skills": self.skills,
            "credentials": self.credentials,
            "missing_env": self.missing_env,
        })
    }
}

/// RFC 6901 text form of a location inside a file.
pub fn pointer(segments: &[String]) -> String {
    segments.iter().map(|s| format!("/{}", s.replace('~', "~0").replace('/', "~1"))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stdio(args: &[&str]) -> Transport {
        Transport::Stdio {
            command: Val::lit("C:\\node\\npx.cmd"),
            args: args.iter().map(|a| Val::lit(*a)).collect(),
            cwd: None,
            env: vec![("API_KEY".into(), Val::lit("plain-secret-value-1234"))],
        }
    }

    #[test]
    fn endpoint_ignores_launcher_noise() {
        let unix = Transport::Stdio { command: Val::lit("npx"), args: vec![Val::lit("pkg")], cwd: None, env: vec![] };
        assert_eq!(stdio(&["-y", "pkg"]).endpoint(), unix.endpoint());
        assert_ne!(stdio(&["other"]).endpoint(), unix.endpoint());
    }

    #[test]
    fn json_output_never_contains_secrets() {
        let server = McpServer {
            name: "x".into(),
            agent: "claude",
            scope: Scope::Global,
            file: "f".into(),
            pointer: vec!["mcpServers".into(), "a/b".into()],
            transport: stdio(&["--token", "topsecret"]),
            enabled: true,
            extras: vec![],
        };
        let text = server.to_json().to_string() + &format!("{server:?}");
        assert!(!text.contains("plain-secret") && !text.contains("topsecret\""), "{text}");
        assert!(text.contains("/mcpServers/a~1b"));
        assert_eq!(server.transport.literal_secrets().len(), 2);
    }
}
