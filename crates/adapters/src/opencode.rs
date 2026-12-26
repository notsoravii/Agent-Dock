use crate::*;
use serde_json::{Map, json};

pub struct OpenCode;

const SYNTAX: EnvSyntax = EnvSyntax::BraceEnv;

/// `~/.config/opencode` on every platform, Windows included.
fn config_dir(env: &Env) -> PathBuf {
    env.dir_var("OPENCODE_CONFIG_DIR", env.xdg_config().join("opencode"))
}

/// The file to write: whichever exists, else the documented default name.
fn main_file(dir: &Path) -> PathBuf {
    ["opencode.jsonc", "opencode.json"]
        .iter()
        .map(|n| dir.join(n))
        .find(|p| p.exists())
        .unwrap_or_else(|| dir.join("opencode.json"))
}

/// V2 keeps reading V1's layout, while V1 cannot read V2's. So V2 keys are only
/// written into files that already use them.
fn is_v2(file: &Value) -> bool {
    file.get("providers").is_some() || v2_servers(file).is_some()
}

/// `mcp.servers`, unless that is a V1 server that happens to be called "servers".
fn v2_servers(file: &Value) -> Option<&Map<String, Value>> {
    let servers = file.get("mcp")?.get("servers")?.as_object()?;
    (!servers.get("type").is_some_and(Value::is_string)).then_some(servers)
}

fn pairs(node: Option<&Value>) -> Vec<(String, Val)> {
    let map = node.and_then(Value::as_object).into_iter().flatten();
    map.filter_map(|(k, v)| Some((k.clone(), Val::parse(v.as_str()?, SYNTAX)))).collect()
}

fn read_server(node: &Value) -> Transport {
    match node.get("type").and_then(Value::as_str) {
        Some("local") => {
            let mut words = node
                .get("command")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|w| w.as_str())
                .map(|w| Val::parse(w, SYNTAX));
            Transport::Stdio {
                command: words.next().unwrap_or_default(),
                args: words.collect(),
                cwd: text(node, "cwd"),
                env: pairs(node.get("environment")),
            }
        }
        Some("remote") => Transport::Http {
            url: Val::parse(&text(node, "url").unwrap_or_default(), SYNTAX),
            headers: pairs(node.get("headers")),
        },
        other => Transport::Other(other.unwrap_or("unknown").into()),
    }
}

/// Ids OpenCode's own model catalogue uses.
fn native_id(id: &str) -> Option<&str> {
    Some(match catalog::by_id(id)?.id {
        "gemini" => "google",
        "together" => "togetherai",
        "fireworks" => "fireworks-ai",
        "ollama" => return None,
        same => same,
    })
}

const KNOWN: &[&str] = &["type", "command", "cwd", "environment", "url", "headers", "enabled", "disabled"];

impl Adapter for OpenCode {
    fn id(&self) -> &'static str {
        "opencode"
    }
    fn name(&self) -> &'static str {
        "OpenCode"
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            detection: Cap::FULL,
            version: Cap::FULL,
            skills: Cap::partial("extra folders and HTTP catalogs from the `skills` setting are not scanned"),
            mcp: Cap::FULL,
            providers: Cap::FULL,
            credentials: Cap::FULL,
        }
    }
    fn binaries(&self) -> &'static [&'static str] {
        &["opencode"]
    }
    fn files(&self, env: &Env) -> Vec<Target> {
        let dir = config_dir(env);
        let mut out = vec![global(dir.join("opencode.json")), global(dir.join("opencode.jsonc"))];
        out.extend(env.var("OPENCODE_CONFIG").map(|p| global(p.into())));
        out.push(credentials(env.xdg_data().join("opencode").join("auth.json")));
        let project = ["opencode.json", "opencode.jsonc", ".opencode/opencode.json", ".opencode/opencode.jsonc"];
        out.extend(in_project(env, &project, FileRole::Config));
        out
    }
    fn skill_dirs(&self, env: &Env) -> Vec<SkillDir> {
        let globals = vec![
            config_dir(env).join("skills"),
            env.home.join(".claude").join("skills"),
            env.home.join(".agents").join("skills"),
        ];
        skill_dirs(env, globals, &[".opencode/skills", ".claude/skills", ".agents/skills"])
    }

    fn mcp_servers(&self, _: &Env, file: &Loaded) -> Vec<McpServer> {
        let mut found: Vec<(Vec<String>, &String, &Value)> = vec![];
        let v2 = v2_servers(&file.value);
        for (name, node) in v2.into_iter().flatten() {
            found.push((vec!["mcp".into(), "servers".into(), name.clone()], name, node));
        }
        for (name, node) in file.value.get("mcp").and_then(Value::as_object).into_iter().flatten() {
            // Besides servers, `mcp` holds option objects such as `timeout`.
            if node.get("type").is_some_and(Value::is_string) {
                found.push((vec!["mcp".into(), name.clone()], name, node));
            }
        }
        found
            .into_iter()
            .map(|(pointer, name, node)| {
                let flag = |key: &str| node.get(key).and_then(Value::as_bool);
                McpServer {
                    name: name.clone(),
                    agent: "opencode",
                    scope: file.scope,
                    file: file.path.clone(),
                    pointer,
                    transport: read_server(node),
                    enabled: flag("enabled").unwrap_or(true) && !flag("disabled").unwrap_or(false),
                    extras: node
                        .as_object()
                        .into_iter()
                        .flatten()
                        .map(|(k, _)| k.clone())
                        .filter(|k| !KNOWN.contains(&k.as_str()))
                        .collect(),
                }
            })
            .collect()
    }
    fn mcp_file(&self, env: &Env, scope: Scope) -> Option<PathBuf> {
        match scope {
            Scope::Global => Some(main_file(&config_dir(env))),
            Scope::Project => Some(main_file(env.project.as_ref()?)),
        }
    }
    fn mcp_add(&self, _: &Env, file: &Value, name: &str, server: &Transport) -> Result<Vec<Edit>> {
        let render = |v: &Val| v.render(SYNTAX);
        let object = |pairs: &[(String, Val)]| -> Result<Value> {
            Ok(pairs.iter().map(|(k, v)| Ok((k.clone(), render(v)?.into()))).collect::<Result<Map<_, _>>>()?.into())
        };
        let v2 = is_v2(file);
        let mut out = Map::new();
        match server {
            Transport::Stdio { command, args, cwd, env } => {
                let words = std::iter::once(command).chain(args).map(render).collect::<Result<Vec<_>>>()?;
                out.insert("type".into(), "local".into());
                out.insert("command".into(), words.into());
                if let Some(cwd) = cwd {
                    out.insert("cwd".into(), cwd.as_str().into());
                }
                if !env.is_empty() {
                    out.insert("environment".into(), object(env)?);
                }
            }
            Transport::Http { url, headers } => {
                out.insert("type".into(), "remote".into());
                out.insert("url".into(), render(url)?.into());
                if !headers.is_empty() {
                    out.insert("headers".into(), object(headers)?);
                }
            }
            Transport::Sse { .. } => bail!("OpenCode documents streamable HTTP for remote servers, not SSE"),
            Transport::Other(kind) => bail!("AgentDock cannot translate a `{kind}` server for OpenCode"),
        }
        Ok(vec![if v2 {
            Edit::set(&["mcp", "servers", name], out)
        } else {
            out.insert("enabled".into(), true.into());
            Edit::set(&["mcp", name], out)
        }])
    }

    fn providers(&self, _: &Env, files: &[Loaded]) -> Vec<ProviderRef> {
        let auth = files.iter().find(|f| f.role == FileRole::Credentials);
        let logins: Vec<&String> =
            auth.and_then(|f| f.value.as_object()).into_iter().flatten().map(|(k, _)| k).collect();
        let selected = files.iter().rev().find_map(|f| text(&f.value, "model"));
        let selected = selected.as_deref().and_then(|m| m.split_once('/'));
        let mut out: Vec<ProviderRef> = vec![];
        for file in files.iter().filter(|f| f.role == FileRole::Config) {
            for (section, options) in [("provider", "options"), ("providers", "settings")] {
                for (id, node) in file.value.get(section).and_then(Value::as_object).into_iter().flatten() {
                    let settings = node.get(options).cloned().unwrap_or_default();
                    let base_url = text(&settings, "baseURL");
                    let kind = catalog::identify(id, base_url.as_deref());
                    let env_list = node.get("env").and_then(|e| e.get(0)).and_then(Value::as_str);
                    let credential = if let Some(key) = text(&settings, "apiKey") {
                        CredSource::from_val(&Val::parse(&key, SYNTAX), "apiKey")
                    } else if let Some(var) = env_list {
                        CredSource::Env(var.into())
                    } else if logins.contains(&id) {
                        CredSource::AgentManaged("OpenCode login")
                    } else {
                        match catalog::by_id(&kind) {
                            Some(p) if p.env.is_empty() => CredSource::NotNeeded,
                            Some(p) => CredSource::Env(p.env[0].into()),
                            None => CredSource::Unknown,
                        }
                    };
                    let mut models: Vec<String> = node
                        .get("models")
                        .and_then(Value::as_object)
                        .into_iter()
                        .flatten()
                        .map(|(k, _)| k.clone())
                        .collect();
                    let active = selected.is_some_and(|(p, _)| p == id);
                    if let Some((_, model)) = selected.filter(|(_, m)| active && !models.iter().any(|x| x == m)) {
                        models.push(model.into());
                    }
                    out.push(ProviderRef {
                        id: id.clone(),
                        kind,
                        agent: "opencode",
                        scope: file.scope,
                        file: file.path.clone(),
                        pointer: vec![section.into(), id.clone()],
                        base_url,
                        models,
                        credential,
                        active,
                    });
                }
            }
        }
        if let Some(auth) = auth {
            for id in logins.into_iter().filter(|id| !out.iter().any(|p| p.id == **id)).cloned().collect::<Vec<_>>() {
                let active = selected.is_some_and(|(p, _)| p == id);
                out.push(ProviderRef {
                    kind: catalog::identify(&id, None),
                    agent: "opencode",
                    scope: Scope::Global,
                    file: auth.path.clone(),
                    pointer: vec![id.clone()],
                    base_url: None,
                    models: selected.filter(|_| active).map(|(_, m)| m.to_string()).into_iter().collect(),
                    credential: CredSource::AgentManaged("OpenCode login"),
                    active,
                    id,
                });
            }
        }
        out
    }
    fn provider_add(&self, env: &Env, scope: Scope, spec: &ProviderSpec) -> Result<FileEdit> {
        let path = self.mcp_file(env, scope).ok_or_else(|| anyhow::anyhow!("not inside a project"))?;
        let v2 = is_v2(&load(&path).value);
        let known = catalog::by_url(&spec.base_url);
        // Providers in OpenCode's catalogue only need the key.
        let native = known.and_then(|p| native_id(p.id));
        let id = native.unwrap_or(&spec.id).to_string();
        let mut node = Map::new();
        let mut settings = Map::new();
        if native.is_none() {
            node.insert("name".into(), json!(spec.name));
            settings.insert("baseURL".into(), json!(spec.base_url));
            if !v2 {
                node.insert("npm".into(), "@ai-sdk/openai-compatible".into());
            }
            let Some(model) = &spec.model else {
                bail!("OpenCode needs at least one model for an endpoint outside its catalogue; pass --model")
            };
            node.insert("models".into(), json!({ model: {} }));
        }
        if let Some(var) = &spec.env_key {
            if v2 {
                node.insert("env".into(), json!([var]));
            } else {
                settings.insert("apiKey".into(), json!(Val::env(var.as_str()).render(SYNTAX)?));
            }
        }
        if !settings.is_empty() {
            node.insert(if v2 { "settings" } else { "options" }.into(), settings.into());
        }
        let mut edit = FileEdit::new(path, vec![Edit::set(&[if v2 { "providers" } else { "provider" }, &id], node)]);
        if let Some(model) = &spec.model {
            edit.edits.push(Edit::set(&["model"], format!("{id}/{model}")));
        }
        Ok(edit)
    }
    fn provider_remove(&self, _: &Env, provider: &ProviderRef) -> Result<FileEdit> {
        if provider.pointer.len() < 2 {
            bail!("this login is managed by OpenCode; run `opencode auth logout`");
        }
        let mut edit = FileEdit::new(provider.file.clone(), vec![Edit::Remove { path: provider.pointer.clone() }]);
        let model = text(&load(&provider.file).value, "model");
        if model.is_some_and(|m| m.starts_with(&format!("{}/", provider.id))) {
            edit.edits.push(Edit::remove(&["model"]));
            edit.notes.push("The selected model belongs to this provider and will be cleared.".into());
        }
        Ok(edit)
    }
}
