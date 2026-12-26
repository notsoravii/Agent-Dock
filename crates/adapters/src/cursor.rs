use crate::shape::{Dialect, Remote};
use crate::*;

pub struct Cursor;

const DIALECT: Dialect = Dialect { agent: "cursor", syntax: EnvSyntax::DollarEnv, remote: Remote::Url };

impl Adapter for Cursor {
    fn id(&self) -> &'static str {
        "cursor"
    }
    fn name(&self) -> &'static str {
        "Cursor"
    }
    fn aliases(&self) -> &'static [&'static str] {
        &["cursor-agent"]
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            detection: Cap::FULL,
            version: Cap::FULL,
            skills: Cap::partial("skills in nested sub-directories of a project are not scanned"),
            mcp: Cap::partial("mcp.json only; marketplace plugins are not listed"),
            providers: Cap::none("Cursor keeps API keys and models in its private application database"),
            credentials: Cap::partial("only credentials used by MCP servers"),
        }
    }
    fn binaries(&self) -> &'static [&'static str] {
        &["cursor-agent", "cursor"]
    }
    fn install_locations(&self, env: &Env) -> Vec<(String, PathBuf)> {
        let path = match env.os {
            Os::Windows => env.local_appdata().join("Programs").join("cursor"),
            Os::MacOs => env.system("Applications/Cursor.app"),
            Os::Linux => env.system("usr/share/cursor"),
        };
        vec![("application".into(), path)]
    }
    fn files(&self, env: &Env) -> Vec<Target> {
        let mut out = vec![global(env.home.join(".cursor").join("mcp.json"))];
        out.extend(in_project(env, &[".cursor/mcp.json"], FileRole::Config));
        out
    }
    fn skill_dirs(&self, env: &Env) -> Vec<SkillDir> {
        let globals =
            [".cursor", ".agents", ".claude", ".codex"].iter().map(|d| env.home.join(d).join("skills")).collect();
        skill_dirs(env, globals, &[".cursor/skills", ".agents/skills", ".claude/skills", ".codex/skills"])
    }
    fn mcp_servers(&self, _: &Env, file: &Loaded) -> Vec<McpServer> {
        DIALECT.read_map(file, &["mcpServers"])
    }
    fn mcp_file(&self, env: &Env, scope: Scope) -> Option<PathBuf> {
        let base = if scope == Scope::Global { &env.home } else { env.project.as_ref()? };
        Some(base.join(".cursor").join("mcp.json"))
    }
    fn mcp_add(&self, _: &Env, _: &Value, name: &str, server: &Transport) -> Result<Vec<Edit>> {
        DIALECT.add(&["mcpServers"], name, server)
    }
}
