use crate::shape::{Dialect, Remote};
use crate::*;

/// Windsurf is now documented as Devin Desktop; its configuration moved from
/// `~/.codeium/windsurf` to Devin's directory.
pub struct Windsurf;

const DIALECT: Dialect = Dialect { agent: "windsurf", syntax: EnvSyntax::DollarEnv, remote: Remote::ServerUrl };

fn devin_dir(env: &Env) -> PathBuf {
    match env.os {
        Os::Windows => env.appdata().join("devin"),
        _ => env.xdg_config().join("devin"),
    }
}

fn legacy_file(env: &Env) -> PathBuf {
    join(&env.home, ".codeium/windsurf/mcp_config.json")
}

impl Adapter for Windsurf {
    fn id(&self) -> &'static str {
        "windsurf"
    }
    fn name(&self) -> &'static str {
        "Windsurf"
    }
    fn aliases(&self) -> &'static [&'static str] {
        &["devin", "cascade"]
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            detection: Cap::FULL,
            version: Cap::partial("only when the `windsurf` command is on PATH"),
            skills: Cap::FULL,
            mcp: Cap::partial("mcp_config.json only; servers added from the marketplace UI are not listed"),
            providers: Cap::none("Windsurf manages models and keys through its own account"),
            credentials: Cap::partial("only credentials used by MCP servers"),
        }
    }
    fn binaries(&self) -> &'static [&'static str] {
        &["windsurf"]
    }
    fn install_locations(&self, env: &Env) -> Vec<(String, PathBuf)> {
        let path = match env.os {
            Os::Windows => env.local_appdata().join("Programs").join("Windsurf"),
            Os::MacOs => env.system("Applications/Windsurf.app"),
            Os::Linux => env.system("usr/share/windsurf"),
        };
        vec![("application".into(), path)]
    }
    fn files(&self, env: &Env) -> Vec<Target> {
        let mut out = vec![global(devin_dir(env).join("mcp_config.json")), global(legacy_file(env))];
        out.extend(in_project(env, &[".devin/mcp_config.json", ".devin/mcp_config.local.json"], FileRole::Config));
        out
    }
    fn skill_dirs(&self, env: &Env) -> Vec<SkillDir> {
        let shared = env.home.join(".agents").join("skills");
        let own = devin_dir(env).join("skills");
        // The docs give `~/.config/devin/skills` without a Windows equivalent,
        // so on Windows install where every platform is documented to look.
        let globals = if env.os == Os::Windows { vec![shared, own] } else { vec![own, shared] };
        skill_dirs(env, globals, &[".devin/skills", ".agents/skills", ".windsurf/skills"])
    }
    fn mcp_servers(&self, _: &Env, file: &Loaded) -> Vec<McpServer> {
        DIALECT.read_map(file, &["mcpServers"])
    }
    fn mcp_file(&self, env: &Env, scope: Scope) -> Option<PathBuf> {
        let current = devin_dir(env).join("mcp_config.json");
        match scope {
            // An installation that predates the move only has the old file.
            Scope::Global if !current.exists() && legacy_file(env).exists() => Some(legacy_file(env)),
            Scope::Global => Some(current),
            Scope::Project => Some(join(env.project.as_ref()?, ".devin/mcp_config.json")),
        }
    }
    fn mcp_add(&self, _: &Env, _: &Value, name: &str, server: &Transport) -> Result<Vec<Edit>> {
        DIALECT.add(&["mcpServers"], name, server)
    }
}
