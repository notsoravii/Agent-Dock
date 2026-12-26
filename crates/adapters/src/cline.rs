use crate::shape::{Dialect, Remote};
use crate::*;

pub struct Cline;

const DIALECT: Dialect = Dialect { agent: "cline", syntax: EnvSyntax::DollarEnv, remote: Remote::TypedCamel };

fn dir(env: &Env) -> PathBuf {
    env.dir_var("CLINE_DIR", env.home.join(".cline"))
}

fn settings(env: &Env) -> PathBuf {
    env.dir_var("CLINE_DATA_DIR", dir(env).join("data")).join("settings")
}

fn mcp_settings(env: &Env) -> PathBuf {
    env.dir_var("CLINE_MCP_SETTINGS_PATH", settings(env).join("cline_mcp_settings.json"))
}

impl Adapter for Cline {
    fn id(&self) -> &'static str {
        "cline"
    }
    fn name(&self) -> &'static str {
        "Cline"
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            detection: Cap::FULL,
            version: Cap::partial("only when the `cline` command is on PATH"),
            skills: Cap::FULL,
            mcp: Cap::partial("global servers only; Cline has no project-level MCP file"),
            providers: Cap::read_only("Cline stores providers together with their keys in providers.json"),
            credentials: Cap::FULL,
        }
    }
    fn binaries(&self) -> &'static [&'static str] {
        &["cline"]
    }
    fn install_locations(&self, env: &Env) -> Vec<(String, PathBuf)> {
        vscode_extension(env, "saoudrizwan.claude-dev-")
    }
    fn files(&self, env: &Env) -> Vec<Target> {
        let mut out = vec![global(mcp_settings(env)), credentials(settings(env).join("providers.json"))];
        // Older extensions kept the file in VS Code's storage. Current ones
        // import it once and then ignore it, so it only counts on its own.
        if !mcp_settings(env).exists() {
            out.push(global(join(
                &env.vscode_user(),
                "globalStorage/saoudrizwan.claude-dev/settings/cline_mcp_settings.json",
            )));
        }
        out
    }
    fn skill_dirs(&self, env: &Env) -> Vec<SkillDir> {
        let globals = vec![dir(env).join("skills"), env.home.join(".agents").join("skills")];
        skill_dirs(env, globals, &[".cline/skills", ".clinerules/skills", ".claude/skills", ".agents/skills"])
    }
    fn mcp_servers(&self, _: &Env, file: &Loaded) -> Vec<McpServer> {
        DIALECT.read_map(file, &["mcpServers"])
    }
    fn mcp_file(&self, env: &Env, scope: Scope) -> Option<PathBuf> {
        (scope == Scope::Global).then(|| mcp_settings(env))
    }
    fn mcp_add(&self, _: &Env, _: &Value, name: &str, server: &Transport) -> Result<Vec<Edit>> {
        DIALECT.add(&["mcpServers"], name, server)
    }
    fn providers(&self, _: &Env, files: &[Loaded]) -> Vec<ProviderRef> {
        let Some(file) = files.iter().find(|f| f.role == FileRole::Credentials) else { return vec![] };
        let last = text(&file.value, "lastUsedProvider");
        file.value
            .get("providers")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .map(|(id, node)| {
                let settings = node.get("settings").cloned().unwrap_or_default();
                let base_url = text(&settings, "baseUrl");
                let kind = catalog::identify(id, base_url.as_deref());
                let has_key = settings.get("apiKey").is_some() || settings.get("auth").is_some();
                ProviderRef {
                    id: id.clone(),
                    agent: "cline",
                    scope: Scope::Global,
                    file: file.path.clone(),
                    pointer: vec!["providers".into(), id.clone()],
                    base_url,
                    models: text(&settings, "model").into_iter().collect(),
                    credential: if has_key {
                        CredSource::AgentManaged("Cline providers.json")
                    } else if kind == "ollama" {
                        CredSource::NotNeeded
                    } else {
                        CredSource::Unknown
                    },
                    kind,
                    active: last.as_deref() == Some(id),
                }
            })
            .collect()
    }
}
