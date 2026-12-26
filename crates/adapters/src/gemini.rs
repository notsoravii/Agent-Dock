use crate::shape::{Dialect, Remote};
use crate::*;

pub struct Gemini;

const DIALECT: Dialect = Dialect { agent: "gemini", syntax: EnvSyntax::Shell, remote: Remote::HttpUrl };

fn dir(env: &Env) -> PathBuf {
    env.dir_var("GEMINI_CLI_HOME", env.home.clone()).join(".gemini")
}

impl Adapter for Gemini {
    fn id(&self) -> &'static str {
        "gemini"
    }
    fn name(&self) -> &'static str {
        "Gemini CLI"
    }
    fn aliases(&self) -> &'static [&'static str] {
        &["gemini-cli"]
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            detection: Cap::FULL,
            version: Cap::FULL,
            skills: Cap::partial("skills bundled in extensions are not listed"),
            mcp: Cap::partial("settings.json only; servers from extensions are not listed"),
            providers: Cap::read_only(
                "Gemini CLI only talks to Google and reads its key from the environment or its login",
            ),
            credentials: Cap::FULL,
        }
    }
    fn binaries(&self) -> &'static [&'static str] {
        &["gemini"]
    }
    fn files(&self, env: &Env) -> Vec<Target> {
        let mut dotenv = in_project(env, &[".gemini/.env", ".env"], FileRole::Dotenv);
        for path in [dir(env).join(".env"), env.home.join(".env")] {
            dotenv.push(Target { path, scope: Scope::Global, role: FileRole::Dotenv });
        }
        // Gemini loads the first one it finds and ignores the rest.
        let mut out: Vec<Target> = dotenv.into_iter().find(|t| t.path.is_file()).into_iter().collect();
        out.push(global(dir(env).join("settings.json")));
        out.push(credentials(dir(env).join("oauth_creds.json")));
        out.extend(in_project(env, &[".gemini/settings.json"], FileRole::Config));
        out
    }
    fn skill_dirs(&self, env: &Env) -> Vec<SkillDir> {
        let globals = vec![dir(env).join("skills"), env.home.join(".agents").join("skills")];
        skill_dirs(env, globals, &[".gemini/skills", ".agents/skills"])
    }
    fn follows_skill_links(&self) -> bool {
        true
    }
    fn mcp_servers(&self, _: &Env, file: &Loaded) -> Vec<McpServer> {
        if file.role != FileRole::Config {
            return vec![];
        }
        let mut out = DIALECT.read_map(file, &["mcpServers"]);
        let excluded = agentdock_config::get(&file.value, &["mcp".into(), "excluded".into()]);
        let excluded: Vec<&str> =
            excluded.and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
        for server in &mut out {
            server.enabled &= !excluded.contains(&server.name.as_str());
        }
        out
    }
    fn mcp_file(&self, env: &Env, scope: Scope) -> Option<PathBuf> {
        match scope {
            Scope::Global => Some(dir(env).join("settings.json")),
            Scope::Project => Some(join(env.project.as_ref()?, ".gemini/settings.json")),
        }
    }
    fn mcp_add(&self, _: &Env, _: &Value, name: &str, server: &Transport) -> Result<Vec<Edit>> {
        DIALECT.add(&["mcpServers"], name, server)
    }

    fn providers(&self, env: &Env, files: &[Loaded]) -> Vec<ProviderRef> {
        let model = files.iter().find_map(|f| f.value.get("model").and_then(|m| text(m, "name")));
        let entry = |file: &Path, pointer: Vec<String>, credential| ProviderRef {
            id: "gemini".into(),
            kind: "gemini".into(),
            agent: "gemini",
            scope: Scope::Global,
            file: file.into(),
            pointer,
            base_url: None,
            models: model.clone().into_iter().collect(),
            credential,
            active: true,
        };
        for var in ["GEMINI_API_KEY", "GOOGLE_API_KEY"] {
            if env.var(var).is_some() {
                return vec![entry(Path::new(ENVIRONMENT), vec![], CredSource::Env(var.into()))];
            }
            let holder =
                files.iter().find(|f| f.role == FileRole::Dotenv && text(&f.value, var).is_some_and(|v| !v.is_empty()));
            if let Some(file) = holder {
                return vec![entry(&file.path, vec![var.into()], CredSource::Env(var.into()))];
            }
        }
        let login = files.iter().find(|f| f.role == FileRole::Credentials && f.status == FileStatus::Ok);
        login.map(|f| entry(&f.path, vec![], CredSource::AgentManaged("Google login"))).into_iter().collect()
    }
}
