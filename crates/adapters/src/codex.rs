use crate::*;
use serde_json::{Map, json};

pub struct Codex;

fn home(env: &Env) -> PathBuf {
    env.dir_var("CODEX_HOME", env.home.join(".codex"))
}

/// Ids Codex defines itself and does not allow to be redefined.
const BUILT_IN: &[&str] = &["openai", "ollama", "lmstudio"];

fn strings(value: Option<&Value>) -> Vec<(String, String)> {
    let map = value.and_then(Value::as_object).into_iter().flatten();
    map.filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect()
}

fn read_server(node: &Value) -> Transport {
    if let Some(url) = text(node, "url") {
        let mut headers: Vec<(String, Val)> =
            strings(node.get("http_headers")).into_iter().map(|(k, v)| (k, Val::lit(v))).collect();
        headers.extend(strings(node.get("env_http_headers")).into_iter().map(|(k, var)| (k, Val::env(var))));
        if let Some(var) = text(node, "bearer_token_env_var") {
            headers.push((
                "Authorization".into(),
                Val(vec![Seg::Lit("Bearer ".into()), Seg::Env { name: var, default: None }]),
            ));
        }
        return Transport::Http { url: Val::lit(url), headers };
    }
    let Some(command) = text(node, "command") else { return Transport::Other("unknown".into()) };
    let list = |key: &str| node.get(key).and_then(Value::as_array).cloned().unwrap_or_default();
    let mut vars: Vec<(String, Val)> = strings(node.get("env")).into_iter().map(|(k, v)| (k, Val::lit(v))).collect();
    // Forwarded variables: plain names, or `{ name, source }`.
    vars.extend(list("env_vars").iter().filter_map(|v| {
        let name = v.as_str().map(String::from).or_else(|| text(v, "name"))?;
        Some((name.clone(), Val::env(name)))
    }));
    Transport::Stdio {
        command: Val::lit(command),
        args: list("args").iter().filter_map(|a| a.as_str().map(Val::lit)).collect(),
        cwd: text(node, "cwd"),
        env: vars,
    }
}

fn write_server(server: &Transport) -> Result<Value> {
    let literal = |v: &Val| v.render(EnvSyntax::Literal);
    let mut out = Map::new();
    match server {
        Transport::Stdio { command, args, cwd, env } => {
            out.insert("command".into(), literal(command)?.into());
            out.insert("args".into(), args.iter().map(literal).collect::<Result<Vec<_>>>()?.into());
            if let Some(cwd) = cwd {
                out.insert("cwd".into(), cwd.as_str().into());
            }
            let (mut fixed, mut forwarded) = (Map::new(), vec![]);
            for (key, val) in env {
                match val.0.as_slice() {
                    [Seg::Env { name, default: None }] if name == key => forwarded.push(json!(name)),
                    _ if val.as_literal().is_some() => {
                        fixed.insert(key.clone(), literal(val)?.into());
                    }
                    _ => bail!(
                        "Codex can only forward a variable under its own name, but {key} is set to {}",
                        val.display(key)
                    ),
                }
            }
            if !forwarded.is_empty() {
                out.insert("env_vars".into(), forwarded.into());
            }
            if !fixed.is_empty() {
                out.insert("env".into(), fixed.into());
            }
        }
        Transport::Http { url, headers } => {
            out.insert("url".into(), literal(url)?.into());
            let (mut fixed, mut from_env) = (Map::new(), Map::new());
            for (key, val) in headers {
                match val.0.as_slice() {
                    [Seg::Lit(bearer), Seg::Env { name, default: None }]
                        if bearer == "Bearer " && key.eq_ignore_ascii_case("authorization") =>
                    {
                        out.insert("bearer_token_env_var".into(), name.as_str().into());
                    }
                    [Seg::Env { name, default: None }] => {
                        from_env.insert(key.clone(), name.as_str().into());
                    }
                    _ if val.as_literal().is_some() => {
                        fixed.insert(key.clone(), literal(val)?.into());
                    }
                    _ => bail!("Codex cannot express the header {key}: {}", val.display(key)),
                }
            }
            if !fixed.is_empty() {
                out.insert("http_headers".into(), fixed.into());
            }
            if !from_env.is_empty() {
                out.insert("env_http_headers".into(), from_env.into());
            }
        }
        Transport::Sse { .. } => bail!("Codex supports stdio and streamable HTTP servers, not SSE"),
        Transport::Other(kind) => bail!("AgentDock cannot translate a `{kind}` server for Codex"),
    }
    Ok(out.into())
}

const KNOWN: &[&str] = &[
    "command",
    "args",
    "cwd",
    "env",
    "env_vars",
    "url",
    "http_headers",
    "env_http_headers",
    "bearer_token_env_var",
    "enabled",
];

impl Adapter for Codex {
    fn id(&self) -> &'static str {
        "codex"
    }
    fn name(&self) -> &'static str {
        "OpenAI Codex CLI"
    }
    fn aliases(&self) -> &'static [&'static str] {
        &["codex-cli", "openai-codex"]
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            detection: Cap::FULL,
            version: Cap::FULL,
            skills: Cap::partial(
                "installs to ~/.agents/skills, which other agents also read; bundled skills are not listed",
            ),
            mcp: Cap::partial("stdio and streamable HTTP; Codex has no SSE support; plugin servers are not listed"),
            providers: Cap::partial("user-level config only, and only providers offering the Responses API"),
            credentials: Cap::FULL,
        }
    }
    fn binaries(&self) -> &'static [&'static str] {
        &["codex"]
    }
    fn files(&self, env: &Env) -> Vec<Target> {
        let mut out = vec![global(home(env).join("config.toml")), credentials(home(env).join("auth.json"))];
        out.extend(in_project(env, &[".codex/config.toml"], FileRole::Config));
        out
    }
    fn skill_dirs(&self, env: &Env) -> Vec<SkillDir> {
        let mut globals = vec![env.home.join(".agents").join("skills")];
        if env.os != Os::Windows {
            globals.push(env.system("etc/codex/skills"));
        }
        skill_dirs(env, globals, &[".agents/skills"])
    }
    fn follows_skill_links(&self) -> bool {
        true
    }

    fn mcp_servers(&self, _: &Env, file: &Loaded) -> Vec<McpServer> {
        let servers = file.value.get("mcp_servers").and_then(Value::as_object);
        servers
            .into_iter()
            .flatten()
            .filter(|(_, node)| node.is_object())
            .map(|(name, node)| McpServer {
                name: name.clone(),
                agent: "codex",
                scope: file.scope,
                file: file.path.clone(),
                pointer: vec!["mcp_servers".into(), name.clone()],
                transport: read_server(node),
                enabled: node.get("enabled").and_then(Value::as_bool).unwrap_or(true),
                extras: node
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(k, _)| k.clone())
                    .filter(|k| !KNOWN.contains(&k.as_str()))
                    .collect(),
            })
            .collect()
    }
    fn mcp_file(&self, env: &Env, scope: Scope) -> Option<PathBuf> {
        match scope {
            Scope::Global => Some(home(env).join("config.toml")),
            Scope::Project => Some(join(env.project.as_ref()?, ".codex/config.toml")),
        }
    }
    fn mcp_add(&self, _: &Env, _: &Value, name: &str, server: &Transport) -> Result<Vec<Edit>> {
        Ok(vec![Edit::set(&["mcp_servers", name], write_server(server)?)])
    }

    fn providers(&self, env: &Env, files: &[Loaded]) -> Vec<ProviderRef> {
        let mut out = vec![];
        let Some(config) = files.iter().find(|f| f.scope == Scope::Global && f.role == FileRole::Config) else {
            return out;
        };
        let current = text(&config.value, "model_provider").unwrap_or_else(|| "openai".into());
        let models =
            |id: &str| -> Vec<String> { text(&config.value, "model").filter(|_| id == current).into_iter().collect() };
        for (id, node) in config.value.get("model_providers").and_then(Value::as_object).into_iter().flatten() {
            let base_url = text(node, "base_url");
            let credential = if let Some(var) = text(node, "env_key") {
                CredSource::Env(var)
            } else if let Some(secret) = text(node, "experimental_bearer_token") {
                CredSource::Literal { field: "experimental_bearer_token".into(), secret }
            } else if node.get("auth").is_some() || node.get("gateway_oauth").is_some() {
                CredSource::AgentManaged("credential command")
            } else if node.get("requires_openai_auth").and_then(Value::as_bool) == Some(true) {
                CredSource::AgentManaged("Codex login")
            } else {
                // Codex treats a provider without any key setting as open.
                CredSource::NotNeeded
            };
            out.push(ProviderRef {
                id: id.clone(),
                kind: catalog::identify(id, base_url.as_deref()),
                agent: "codex",
                scope: Scope::Global,
                file: config.path.clone(),
                pointer: vec!["model_providers".into(), id.clone()],
                base_url,
                models: models(id),
                credential,
                active: *id == current,
            });
        }
        // The built-in providers have no section of their own.
        let login = files.iter().find(|f| f.role == FileRole::Credentials && f.status == FileStatus::Ok);
        let built_in = BUILT_IN.contains(&current.as_str()) && !out.iter().any(|p| p.id == current);
        if built_in && (login.is_some() || config.value.get("model_provider").is_some()) {
            let (file, credential) = match login {
                _ if current != "openai" => (config.path.clone(), CredSource::NotNeeded),
                Some(auth) => (auth.path.clone(), CredSource::AgentManaged("Codex login")),
                None => (config.path.clone(), CredSource::AgentManaged("Codex login (OS credential store)")),
            };
            let base_url = text(&config.value, "openai_base_url").filter(|_| current == "openai");
            out.push(ProviderRef {
                kind: catalog::identify(&current, base_url.as_deref()),
                models: models(&current),
                id: current,
                agent: "codex",
                scope: Scope::Global,
                file,
                pointer: vec![],
                base_url,
                credential,
                active: true,
            });
        }
        let _ = env;
        out
    }
    fn provider_add(&self, env: &Env, scope: Scope, spec: &ProviderSpec) -> Result<FileEdit> {
        if scope == Scope::Project {
            bail!("Codex ignores provider settings in project files; connect it globally instead");
        }
        let path = home(env).join("config.toml");
        let select = |id: &str, model: &str| vec![Edit::set(&["model_provider"], id), Edit::set(&["model"], model)];
        if BUILT_IN.contains(&spec.id.as_str()) {
            let Some(model) = &spec.model else {
                bail!("`{}` is built into Codex; pass --model to select it, or run `codex login` for OpenAI", spec.id)
            };
            return Ok(FileEdit::new(path, select(&spec.id, model)));
        }
        let known = catalog::by_url(&spec.base_url);
        if let Some(p) = known.filter(|p| !p.responses_api) {
            bail!("Codex only speaks OpenAI's Responses API, which {} is not known to offer", p.name);
        }
        let mut entry =
            Map::from_iter([("name".to_string(), json!(spec.name)), ("base_url".to_string(), json!(spec.base_url))]);
        if let Some(var) = &spec.env_key {
            entry.insert("env_key".into(), json!(var));
        }
        entry.insert("wire_api".into(), json!("responses"));
        let mut edit = FileEdit::new(path, vec![Edit::set(&["model_providers", &spec.id], entry)]);
        if known.is_none() {
            edit.notes.push(
                "Codex needs this endpoint to offer OpenAI's Responses API; AgentDock cannot tell whether it does."
                    .into(),
            );
        }
        match &spec.model {
            Some(model) => edit.edits.extend(select(&spec.id, model)),
            None => edit
                .notes
                .push(format!("Added but not selected. Use --model, or run `codex -c model_provider={}`.", spec.id)),
        }
        Ok(edit)
    }
    fn provider_remove(&self, _: &Env, provider: &ProviderRef) -> Result<FileEdit> {
        let mut edits = vec![];
        let mut notes = vec![];
        if !provider.pointer.is_empty() {
            edits.push(Edit::Remove { path: provider.pointer.clone() });
        }
        if provider.active && provider.id != "openai" {
            edits.push(Edit::remove(&["model_provider"]));
            if !provider.models.is_empty() {
                edits.push(Edit::remove(&["model"]));
            }
            notes.push("This was the selected provider; Codex will return to its default provider and model.".into());
        }
        if edits.is_empty() {
            bail!("Codex's built-in OpenAI login is managed by Codex; run `codex logout`");
        }
        Ok(FileEdit { notes, ..FileEdit::new(provider.file.clone(), edits) })
    }
}
