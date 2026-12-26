//! Everything AgentDock knows about individual agents lives in this crate. The
//! rest of the program talks to the [`Adapter`] trait and never asks "is this
//! Codex?".
//!
//! Paths and schemas come from each agent's own documentation or source; the
//! references are in `docs/agents.md`.

mod aider;
pub mod catalog;
mod claude;
mod cline;
mod codex;
mod continue_dev;
mod cursor;
mod gemini;
mod goose;
mod opencode;
pub mod shape;
mod windsurf;

use agentdock_config::{Edit, load};
use agentdock_core::*;
use anyhow::{Result, bail};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub use shape::write_blockers;

/// A configuration file an adapter reads.
pub struct Target {
    pub path: PathBuf,
    pub scope: Scope,
    pub role: FileRole,
}

/// A parsed file handed back to the adapter that asked for it.
pub struct Loaded {
    pub path: PathBuf,
    pub scope: Scope,
    pub role: FileRole,
    pub status: FileStatus,
    pub value: Value,
}

/// A provider to be written into an agent's configuration. Carries the name of
/// an environment variable, never a key.
#[derive(Clone, Debug)]
pub struct ProviderSpec {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub env_key: Option<String>,
    pub model: Option<String>,
}

/// Edits to one file, plus anything the user should know before agreeing.
pub struct FileEdit {
    pub path: PathBuf,
    pub edits: Vec<Edit>,
    pub notes: Vec<String>,
    /// Remove the whole file instead (one file per provider, as in Goose).
    pub delete: bool,
}

impl FileEdit {
    fn new(path: PathBuf, edits: Vec<Edit>) -> Self {
        FileEdit { path, edits, notes: vec![], delete: false }
    }
}

pub trait Adapter: Sync {
    fn id(&self) -> &'static str;
    fn name(&self) -> &'static str;
    fn aliases(&self) -> &'static [&'static str] {
        &[]
    }
    fn capabilities(&self) -> Capabilities;

    /// Executable names to look for on PATH.
    fn binaries(&self) -> &'static [&'static str];
    /// Applications and editor extensions, as (description, path).
    fn install_locations(&self, _env: &Env) -> Vec<(String, PathBuf)> {
        vec![]
    }

    fn files(&self, env: &Env) -> Vec<Target>;
    fn skill_dirs(&self, env: &Env) -> Vec<SkillDir>;
    /// Whether the agent is documented to follow links to skill folders. When
    /// it is not, skills are copied.
    fn follows_skill_links(&self) -> bool {
        false
    }

    fn mcp_servers(&self, _env: &Env, _file: &Loaded) -> Vec<McpServer> {
        vec![]
    }
    /// The file `mcp connect` writes for this scope.
    fn mcp_file(&self, _env: &Env, _scope: Scope) -> Option<PathBuf> {
        None
    }
    fn mcp_add(&self, _env: &Env, _file: &Value, _name: &str, _server: &Transport) -> Result<Vec<Edit>> {
        bail!("{} does not support MCP servers", self.name())
    }
    fn mcp_remove(&self, _file: &Value, server: &McpServer) -> Result<Vec<Edit>> {
        Ok(vec![Edit::Remove { path: server.pointer.clone() }])
    }

    fn providers(&self, _env: &Env, _files: &[Loaded]) -> Vec<ProviderRef> {
        vec![]
    }
    fn provider_add(&self, _env: &Env, _scope: Scope, _spec: &ProviderSpec) -> Result<FileEdit> {
        bail!("{}", self.capabilities().providers.note)
    }
    fn provider_remove(&self, _env: &Env, _provider: &ProviderRef) -> Result<FileEdit> {
        bail!("{}", self.capabilities().providers.note)
    }
    /// The variable this agent will read the provider's key from.
    fn provider_key(&self, spec: &ProviderSpec) -> Option<String> {
        spec.env_key.clone()
    }
}

static ALL: [&dyn Adapter; 10] = [
    &claude::Claude,
    &codex::Codex,
    &opencode::OpenCode,
    &cursor::Cursor,
    &windsurf::Windsurf,
    &cline::Cline,
    &continue_dev::Continue,
    &gemini::Gemini,
    &aider::Aider,
    &goose::Goose,
];

pub fn all() -> &'static [&'static dyn Adapter] {
    &ALL
}

/// Look an agent up by id, alias or display name.
pub fn find(name: &str) -> Result<&'static dyn Adapter> {
    let hit = ALL.iter().find(|a| {
        a.id().eq_ignore_ascii_case(name)
            || a.name().eq_ignore_ascii_case(name)
            || a.aliases().iter().any(|x| x.eq_ignore_ascii_case(name))
    });
    match hit {
        Some(adapter) => Ok(*adapter),
        None => {
            let known: Vec<&str> = ALL.iter().map(|a| a.id()).collect();
            bail!("unknown agent `{name}`; expected one of: {}", known.join(", "))
        }
    }
}

/// Read everything one agent has on this machine. Runs no agent code.
pub fn inspect(adapter: &dyn Adapter, env: &Env) -> Agent {
    let mut seen: Vec<PathBuf> = vec![];
    let loaded: Vec<Loaded> = adapter
        .files(env)
        .into_iter()
        .filter(|t| !seen.contains(&t.path) && (seen.push(t.path.clone()), true).1)
        .map(|t| {
            let doc = load(&t.path);
            Loaded { path: t.path, scope: t.scope, role: t.role, status: doc.status, value: doc.value }
        })
        .collect();

    let mut evidence = vec![];
    let binary = adapter.binaries().iter().find_map(|b| env.find_binary(b));
    if let Some(path) = &binary {
        evidence.push(format!("executable {}", env_show(env, path)));
    }
    let mut installed = binary.is_some();
    for (what, path) in adapter.install_locations(env) {
        if path.exists() {
            installed = true;
            evidence.push(format!("{what} {}", env_show(env, &path)));
        }
    }
    for file in loaded.iter().filter(|f| f.status != FileStatus::Missing && f.scope == Scope::Global) {
        evidence.push(format!("configuration {}", env_show(env, &file.path)));
    }

    let mut dotenv: Vec<DotenvVar> = vec![];
    for file in loaded.iter().filter(|f| f.role == FileRole::Dotenv) {
        let vars = file.value.as_object().into_iter().flatten();
        dotenv.extend(vars.filter_map(|(name, value)| {
            Some(DotenvVar { name: name.clone(), value: value.as_str()?.into(), file: file.path.clone() })
        }));
    }

    Agent {
        dotenv,
        id: adapter.id(),
        name: adapter.name(),
        installed,
        evidence,
        version: None,
        capabilities: adapter.capabilities(),
        skill_dirs: adapter.skill_dirs(env),
        mcp: loaded.iter().filter(|f| f.status == FileStatus::Ok).flat_map(|f| adapter.mcp_servers(env, f)).collect(),
        providers: adapter.providers(env, &loaded),
        files: loaded
            .into_iter()
            .map(|f| ConfigFile { path: f.path, agent: adapter.id(), scope: f.scope, role: f.role, status: f.status })
            .collect(),
        binary,
    }
}

fn env_show(env: &Env, path: &Path) -> String {
    tilde(path, &env.home)
}

// ---- helpers shared by the adapters ----

fn global(path: PathBuf) -> Target {
    Target { path, scope: Scope::Global, role: FileRole::Config }
}

fn credentials(path: PathBuf) -> Target {
    Target { path, scope: Scope::Global, role: FileRole::Credentials }
}

fn in_project(env: &Env, relative: &[&str], role: FileRole) -> Vec<Target> {
    env.project
        .iter()
        .flat_map(|root| relative.iter().map(|r| Target { path: join(root, r), scope: Scope::Project, role }))
        .collect()
}

/// Join a `/`-separated relative path using native separators.
fn join(base: &Path, relative: &str) -> PathBuf {
    relative.split('/').fold(base.to_path_buf(), |p, seg| p.join(seg))
}

/// Skill directories, global then project. The first of each is where
/// AgentDock installs for this agent.
fn skill_dirs(env: &Env, globals: Vec<PathBuf>, project: &[&str]) -> Vec<SkillDir> {
    let dir = |i: usize, path, scope| SkillDir { path, scope, preferred: i == 0 };
    let mut out: Vec<SkillDir> = globals.into_iter().enumerate().map(|(i, p)| dir(i, p, Scope::Global)).collect();
    if let Some(root) = &env.project {
        out.extend(project.iter().enumerate().map(|(i, r)| dir(i, join(root, r), Scope::Project)));
    }
    out
}

/// Editor extensions are folders named `publisher.name-1.2.3`.
fn vscode_extension(env: &Env, prefix: &str) -> Vec<(String, PathBuf)> {
    [".vscode", ".vscode-insiders", ".cursor", ".windsurf"]
        .iter()
        .filter_map(|editor| std::fs::read_dir(env.home.join(editor).join("extensions")).ok())
        .flat_map(|dir| dir.flatten())
        .filter(|e| e.file_name().to_string_lossy().to_lowercase().starts_with(prefix))
        .map(|e| ("editor extension".to_string(), e.path()))
        .collect()
}

fn text(value: &Value, key: &str) -> Option<String> {
    value.get(key)?.as_str().map(String::from)
}

#[cfg(test)]
mod tests;
