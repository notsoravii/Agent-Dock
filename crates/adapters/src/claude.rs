use crate::shape::{Dialect, Remote};
use crate::*;

pub struct Claude;

const DIALECT: Dialect = Dialect { agent: "claude", syntax: EnvSyntax::Braces, remote: Remote::Typed };

fn config_dir(env: &Env) -> PathBuf {
    env.dir_var("CLAUDE_CONFIG_DIR", env.home.join(".claude"))
}

/// `~/.claude.json`, or inside `CLAUDE_CONFIG_DIR` when that is set.
fn state_file(env: &Env) -> PathBuf {
    env.dir_var("CLAUDE_CONFIG_DIR", env.home.clone()).join(".claude.json")
}

/// Claude Code keys projects by path; separators and (on Windows) case vary.
fn same_path(env: &Env, a: &str, b: &Path) -> bool {
    let norm = |s: &str| s.replace('\\', "/").trim_end_matches('/').to_string();
    let (a, b) = (norm(a), norm(&b.to_string_lossy()));
    if env.os == Os::Windows { a.eq_ignore_ascii_case(&b) } else { a == b }
}

/// Names in a list of switched-off servers.
fn listed(value: &Value, key: &str) -> Vec<String> {
    let names = value.get(key).and_then(Value::as_array).into_iter().flatten();
    names.filter_map(|n| n.as_str().map(String::from)).collect()
}

impl Adapter for Claude {
    fn id(&self) -> &'static str {
        "claude"
    }
    fn name(&self) -> &'static str {
        "Claude Code"
    }
    fn aliases(&self) -> &'static [&'static str] {
        &["claude-code"]
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            detection: Cap::FULL,
            version: Cap::FULL,
            skills: Cap::partial("skills bundled in plugins are not listed"),
            mcp: Cap::partial(
                "user, local and project servers; plugin and claude.ai servers are not listed, and user servers switched off for one project are shown as enabled",
            ),
            providers: Cap::read_only("Claude Code manages its own login; API settings are shown, not written"),
            credentials: Cap::FULL,
        }
    }
    fn binaries(&self) -> &'static [&'static str] {
        &["claude"]
    }
    fn files(&self, env: &Env) -> Vec<Target> {
        let mut out = vec![
            global(state_file(env)),
            global(config_dir(env).join("settings.json")),
            credentials(config_dir(env).join(".credentials.json")),
        ];
        out.extend(in_project(
            env,
            &[".mcp.json", ".claude/settings.json", ".claude/settings.local.json"],
            FileRole::Config,
        ));
        out
    }
    fn skill_dirs(&self, env: &Env) -> Vec<SkillDir> {
        skill_dirs(env, vec![config_dir(env).join("skills")], &[".claude/skills"])
    }
    fn follows_skill_links(&self) -> bool {
        true
    }

    fn mcp_servers(&self, env: &Env, file: &Loaded) -> Vec<McpServer> {
        let mut out = DIALECT.read_map(file, &["mcpServers"]);
        // "Local" scope: private to one project, kept in the global file.
        if let (true, Some(project)) = (file.path == state_file(env), &env.project) {
            let projects = file.value.get("projects").and_then(Value::as_object);
            for key in projects.into_iter().flatten().map(|(k, _)| k).filter(|k| same_path(env, k, project)) {
                let mut local = DIALECT.read_map(file, &["projects", key, "mcpServers"]);
                let off = file
                    .value
                    .get("projects")
                    .and_then(|p| p.get(key))
                    .map_or(vec![], |p| listed(p, "disabledMcpServers"));
                for server in &mut local {
                    server.scope = Scope::Project;
                    server.enabled &= !off.contains(&server.name);
                }
                out.extend(local);
            }
        }
        if file.path.ends_with(".mcp.json") {
            // Any settings file can reject a project server.
            let settings = self
                .files(env)
                .into_iter()
                .filter(|t| t.path.file_name().is_some_and(|n| n.to_string_lossy().starts_with("settings")));
            let off: Vec<String> =
                settings.flat_map(|t| listed(&load(&t.path).value, "disabledMcpjsonServers")).collect();
            out.iter_mut().for_each(|s| s.enabled &= !off.contains(&s.name));
        }
        out
    }
    fn mcp_file(&self, env: &Env, scope: Scope) -> Option<PathBuf> {
        match scope {
            Scope::Global => Some(state_file(env)),
            Scope::Project => Some(env.project.as_ref()?.join(".mcp.json")),
        }
    }
    fn mcp_add(&self, _: &Env, _: &Value, name: &str, server: &Transport) -> Result<Vec<Edit>> {
        DIALECT.add(&["mcpServers"], name, server)
    }

    fn providers(&self, env: &Env, files: &[Loaded]) -> Vec<ProviderRef> {
        let mut out = vec![];
        let entry = |file: &Path, scope, pointer: &[&str], base: Option<String>, model: Option<String>, credential| {
            ProviderRef {
                id: "anthropic".into(),
                kind: catalog::identify("anthropic", base.as_deref()),
                agent: "claude",
                scope,
                file: file.into(),
                pointer: pointer.iter().map(|s| s.to_string()).collect(),
                base_url: base,
                models: model.into_iter().collect(),
                credential,
                active: true,
            }
        };
        for file in
            files.iter().filter(|f| f.path.file_name().is_some_and(|n| n.to_string_lossy().starts_with("settings")))
        {
            let vars = file.value.get("env").cloned().unwrap_or_default();
            let model = text(&file.value, "model").or_else(|| text(&vars, "ANTHROPIC_MODEL"));
            let base = text(&vars, "ANTHROPIC_BASE_URL");
            let key =
                ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"].into_iter().find_map(|k| Some((k, text(&vars, k)?)));
            if let Some((field, secret)) = key {
                let credential = CredSource::Literal { field: field.into(), secret };
                out.push(entry(&file.path, file.scope, &["env", field], base, model, credential));
            } else if file.value.get("apiKeyHelper").is_some() {
                out.push(entry(
                    &file.path,
                    file.scope,
                    &["apiKeyHelper"],
                    base,
                    model,
                    CredSource::AgentManaged("apiKeyHelper command"),
                ));
            } else if base.is_some() {
                out.push(entry(
                    &file.path,
                    file.scope,
                    &["env", "ANTHROPIC_BASE_URL"],
                    base,
                    model,
                    CredSource::Env("ANTHROPIC_API_KEY".into()),
                ));
            }
        }
        if out.is_empty() {
            if let Some(var) = ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"].into_iter().find(|v| env.var(v).is_some())
            {
                let base = env.var("ANTHROPIC_BASE_URL").map(String::from);
                out.push(entry(Path::new(ENVIRONMENT), Scope::Global, &[], base, None, CredSource::Env(var.into())));
            } else if let Some(file) = files.iter().find(|f| {
                f.status == FileStatus::Ok && (f.role == FileRole::Credentials || f.value.get("oauthAccount").is_some())
            }) {
                out.push(entry(
                    &file.path,
                    Scope::Global,
                    &[],
                    None,
                    None,
                    CredSource::AgentManaged("Claude Code login"),
                ));
            }
        }
        out
    }
}
