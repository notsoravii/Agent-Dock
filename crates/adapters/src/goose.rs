use crate::*;
use serde_json::{Map, json};

pub struct Goose;

fn dir(env: &Env) -> PathBuf {
    if let Some(root) = env.var("GOOSE_PATH_ROOT") {
        return PathBuf::from(root).join("config");
    }
    match env.os {
        Os::Windows => join(&env.appdata(), "Block/goose/config"),
        _ => env.xdg_config().join("goose"),
    }
}

fn read_server(node: &Value) -> Option<Transport> {
    let mut vars: Vec<(String, Val)> = node
        .get("envs")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| Some((k.clone(), Val::lit(v.as_str()?))))
        .collect();
    let keys = node.get("env_keys").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
    vars.extend(keys.map(|k| (k.to_string(), Val::env(k))));
    let shell = |s: &str| Val::parse(s, EnvSyntax::Shell);
    let headers = || {
        let map = node.get("headers").and_then(Value::as_object).into_iter().flatten();
        map.filter_map(|(k, v)| Some((k.clone(), shell(v.as_str()?)))).collect()
    };
    let uri = || shell(&text(node, "uri").unwrap_or_default());
    match node.get("type")?.as_str()? {
        "stdio" => Some(Transport::Stdio {
            command: Val::lit(text(node, "cmd").unwrap_or_default()),
            args: node
                .get("args")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|a| a.as_str().map(Val::lit))
                .collect(),
            cwd: text(node, "cwd"),
            env: vars,
        }),
        "streamable_http" => Some(Transport::Http { url: uri(), headers: headers() }),
        "sse" => Some(Transport::Sse { url: uri(), headers: headers() }),
        // builtin, platform, frontend, inline_python: parts of Goose itself.
        _ => None,
    }
}

const KNOWN: &[&str] = &[
    "type",
    "name",
    "enabled",
    "cmd",
    "args",
    "cwd",
    "envs",
    "env_keys",
    "uri",
    "headers",
    "timeout",
    "description",
    "bundled",
];

impl Adapter for Goose {
    fn id(&self) -> &'static str {
        "goose"
    }
    fn name(&self) -> &'static str {
        "Goose"
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            detection: Cap::FULL,
            version: Cap::FULL,
            skills: Cap::partial("skills bundled in plugins are not listed"),
            mcp: Cap::partial(
                "global stdio and streamable HTTP extensions; built-in extensions are not MCP servers to manage",
            ),
            providers: Cap::partial(
                "adds OpenAI-compatible endpoints; built-in providers are set up with `goose configure`",
            ),
            credentials: Cap::partial("keys in Goose's keyring are reported, not verified"),
        }
    }
    fn binaries(&self) -> &'static [&'static str] {
        &["goose"]
    }
    fn files(&self, env: &Env) -> Vec<Target> {
        let mut out = vec![global(dir(env).join("config.yaml")), credentials(dir(env).join("secrets.yaml"))];
        let custom =
            std::fs::read_dir(dir(env).join("custom_providers")).into_iter().flatten().flatten().map(|e| e.path());
        let mut custom: Vec<PathBuf> = custom.filter(|p| p.extension().is_some_and(|e| e == "json")).collect();
        custom.sort();
        out.extend(custom.into_iter().map(global));
        out
    }
    fn skill_dirs(&self, env: &Env) -> Vec<SkillDir> {
        let globals = vec![
            env.home.join(".agents").join("skills"),
            dir(env).join("skills"),
            env.home.join(".claude").join("skills"),
            join(&env.home, ".config/agents/skills"),
        ];
        skill_dirs(env, globals, &[".agents/skills", ".goose/skills", ".claude/skills"])
    }

    fn mcp_servers(&self, _: &Env, file: &Loaded) -> Vec<McpServer> {
        let extensions = file.value.get("extensions").and_then(Value::as_object);
        extensions
            .into_iter()
            .flatten()
            .filter_map(|(key, node)| {
                Some(McpServer {
                    name: key.clone(),
                    agent: "goose",
                    scope: file.scope,
                    file: file.path.clone(),
                    pointer: vec!["extensions".into(), key.clone()],
                    transport: read_server(node)?,
                    enabled: node.get("enabled").and_then(Value::as_bool).unwrap_or(false),
                    extras: node.as_object()?.keys().filter(|k| !KNOWN.contains(&k.as_str())).cloned().collect(),
                })
            })
            .collect()
    }
    fn mcp_file(&self, env: &Env, scope: Scope) -> Option<PathBuf> {
        (scope == Scope::Global).then(|| dir(env).join("config.yaml"))
    }
    fn mcp_add(&self, _: &Env, _: &Value, name: &str, server: &Transport) -> Result<Vec<Edit>> {
        // Goose derives keys by lowercasing and dropping spaces.
        let key: String = name.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_lowercase();
        let mut out = Map::from_iter([("enabled".to_string(), json!(true)), ("name".to_string(), json!(name))]);
        let (mut envs, mut env_keys) = (Map::new(), vec![]);
        match server {
            Transport::Stdio { command, args, cwd, env } => {
                if let Some(cwd) = cwd {
                    out.insert("cwd".into(), cwd.as_str().into());
                }
                let literal = |v: &Val| v.render(EnvSyntax::Literal);
                out.insert("type".into(), "stdio".into());
                out.insert("cmd".into(), literal(command)?.into());
                out.insert("args".into(), args.iter().map(literal).collect::<Result<Vec<_>>>()?.into());
                for (k, v) in env {
                    match v.0.as_slice() {
                        [Seg::Env { name, default: None }] if name == k => env_keys.push(json!(k)),
                        _ if v.as_literal().is_some() => {
                            envs.insert(k.clone(), literal(v)?.into());
                        }
                        _ => bail!(
                            "Goose can only pass a variable under its own name, but {k} is set to {}",
                            v.display(k)
                        ),
                    }
                }
            }
            Transport::Http { url, headers } => {
                out.insert("type".into(), "streamable_http".into());
                out.insert("uri".into(), url.render(EnvSyntax::Shell)?.into());
                let mut map = Map::new();
                for (k, v) in headers {
                    map.insert(k.clone(), v.render(EnvSyntax::Shell)?.into());
                }
                out.insert("headers".into(), map.into());
                env_keys = server.required_env().into_iter().map(Value::from).collect();
            }
            Transport::Sse { .. } => bail!("Goose supports stdio and streamable HTTP servers, not SSE"),
            Transport::Other(kind) => bail!("AgentDock cannot translate a `{kind}` server for Goose"),
        }
        out.insert("envs".into(), envs.into());
        out.insert("env_keys".into(), env_keys.into());
        out.insert("timeout".into(), 300.into());
        Ok(vec![Edit::set(&["extensions", &key], out)])
    }

    fn providers(&self, env: &Env, files: &[Loaded]) -> Vec<ProviderRef> {
        let mut out: Vec<ProviderRef> = vec![];
        let Some(config) = files.iter().find(|f| f.role == FileRole::Config) else { return out };
        let active = text(&config.value, "active_provider").or_else(|| text(&config.value, "GOOSE_PROVIDER"));
        for file in files.iter().filter(|f| f.role == FileRole::Config && f.path != config.path) {
            let Some(id) = text(&file.value, "name") else { continue };
            // Goose stores the full address of the chat endpoint.
            let base_url = text(&file.value, "base_url")
                .map(|u| u.trim_end_matches('/').trim_end_matches("/chat/completions").to_string());
            out.push(ProviderRef {
                kind: catalog::identify(&id, base_url.as_deref()),
                agent: "goose",
                scope: Scope::Global,
                file: file.path.clone(),
                pointer: vec![],
                base_url,
                models: file
                    .value
                    .get("models")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|m| text(m, "name"))
                    .collect(),
                credential: match text(&file.value, "api_key_env") {
                    _ if file.value.get("requires_auth").and_then(Value::as_bool) == Some(false) => {
                        CredSource::NotNeeded
                    }
                    Some(var) if !var.is_empty() => CredSource::Env(var),
                    _ if file.value.get("auth").is_some() => CredSource::AgentManaged("credential command"),
                    _ => CredSource::Unknown,
                },
                active: active.as_deref() == Some(id.as_str()),
                id,
            });
        }
        let built_in = |id: &str, pointer: Vec<String>, model: Option<String>| {
            let kind = catalog::identify(id, None);
            let vars = catalog::by_id(&kind).map_or(&[][..], |p| p.env);
            ProviderRef {
                id: id.into(),
                agent: "goose",
                scope: Scope::Global,
                file: config.path.clone(),
                pointer,
                base_url: None,
                models: model.into_iter().collect(),
                credential: match vars.iter().find(|v| env.var(v).is_some()) {
                    Some(var) => CredSource::Env(var.to_string()),
                    None if kind == "ollama" => CredSource::NotNeeded,
                    None => CredSource::AgentManaged("Goose keyring or secrets.yaml"),
                },
                active: active.as_deref() == Some(id),
                kind,
            }
        };
        for (id, node) in config.value.get("providers").and_then(Value::as_object).into_iter().flatten() {
            if !out.iter().any(|p| p.id == *id) {
                out.push(built_in(id, vec!["providers".into(), id.clone()], text(node, "model")));
            }
        }
        if let Some(id) = active.as_deref().filter(|id| !out.iter().any(|p| p.id == *id)) {
            let field =
                if config.value.get("active_provider").is_some() { "active_provider" } else { "GOOSE_PROVIDER" };
            out.push(built_in(id, vec![field.into()], text(&config.value, "GOOSE_MODEL")));
        }
        out
    }
    fn provider_add(&self, env: &Env, scope: Scope, spec: &ProviderSpec) -> Result<FileEdit> {
        if scope == Scope::Project {
            bail!("Goose has no project-level provider settings");
        }
        if catalog::by_url(&spec.base_url).is_some_and(|p| !p.chat_api) {
            bail!("{} is built into Goose; run `goose configure` to set it up", spec.name);
        }
        let Some(model) = &spec.model else { bail!("a Goose provider file lists its models; pass --model") };
        let id = format!("custom_{}", spec.id.replace('-', "_"));
        let path = dir(env).join("custom_providers").join(format!("{id}.json"));
        if path.exists() {
            bail!("Goose already has {}; remove it first", path.display());
        }
        let fields = [
            ("name", json!(id)),
            ("engine", json!("openai")),
            ("display_name", json!(spec.name)),
            ("description", json!("Added by AgentDock")),
            ("api_key_env", json!(spec.env_key.clone().unwrap_or_default())),
            ("base_url", json!(format!("{}/chat/completions", spec.base_url.trim_end_matches('/')))),
            ("models", json!([{ "name": model, "context_limit": 128000 }])),
            ("supports_streaming", json!(true)),
            ("requires_auth", json!(spec.env_key.is_some())),
        ];
        let mut edit = FileEdit::new(path, fields.into_iter().map(|(k, v)| Edit::set(&[k], v)).collect());
        edit.notes.push(format!("Select it with `goose configure` or GOOSE_PROVIDER={id}. The context limit is set to 128000 tokens; adjust it if the model differs."));
        Ok(edit)
    }
    fn provider_remove(&self, _: &Env, provider: &ProviderRef) -> Result<FileEdit> {
        if !provider.pointer.is_empty() {
            bail!("this provider is built into Goose; run `goose configure` to change it");
        }
        if provider.active {
            bail!("this is Goose's active provider; select another with `goose configure` first");
        }
        Ok(FileEdit { delete: true, ..FileEdit::new(provider.file.clone(), vec![]) })
    }
}
