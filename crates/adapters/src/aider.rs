use crate::*;

pub struct Aider;

/// Aider reaches providers through LiteLLM: a model prefix and a fixed
/// variable name per provider.
const ROUTES: &[(&str, &str, &str)] = &[
    ("openai", "openai", "OPENAI_API_KEY"),
    ("anthropic", "anthropic", "ANTHROPIC_API_KEY"),
    ("gemini", "gemini", "GEMINI_API_KEY"),
    ("openrouter", "openrouter", "OPENROUTER_API_KEY"),
    ("deepseek", "deepseek", "DEEPSEEK_API_KEY"),
    ("groq", "groq", "GROQ_API_KEY"),
    ("mistral", "mistral", "MISTRAL_API_KEY"),
    ("nvidia", "nvidia_nim", "NVIDIA_NIM_API_KEY"),
    ("together", "together_ai", "TOGETHERAI_API_KEY"),
    ("fireworks", "fireworks_ai", "FIREWORKS_AI_API_KEY"),
    ("ollama", "ollama_chat", ""),
];

fn route_of(model: &str) -> Option<&'static (&'static str, &'static str, &'static str)> {
    let prefix = model.split_once('/')?.0;
    ROUTES.iter().find(|(_, p, _)| *p == prefix || (*p == "ollama_chat" && prefix == "ollama"))
}

/// Unknown addresses are reached through the OpenAI client.
fn route_to(spec: &ProviderSpec) -> &'static (&'static str, &'static str, &'static str) {
    let known = catalog::by_url(&spec.base_url).and_then(|p| ROUTES.iter().find(|(id, _, _)| *id == p.id));
    known.unwrap_or(&ROUTES[0])
}

/// `api-key: openrouter=…` or a list of such entries.
fn api_keys(value: &Value) -> Vec<(Vec<String>, String, String)> {
    let one = |pointer: Vec<String>, v: &Value| {
        let (provider, key) = v.as_str()?.split_once('=')?;
        Some((pointer, provider.trim().to_string(), key.trim().to_string()))
    };
    match value.get("api-key") {
        Some(Value::Array(items)) => {
            items.iter().enumerate().filter_map(|(i, v)| one(vec!["api-key".into(), i.to_string()], v)).collect()
        }
        Some(v) => one(vec!["api-key".into()], v).into_iter().collect(),
        None => vec![],
    }
}

impl Adapter for Aider {
    fn id(&self) -> &'static str {
        "aider"
    }
    fn name(&self) -> &'static str {
        "Aider"
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            detection: Cap::FULL,
            version: Cap::FULL,
            skills: Cap::none("Aider has no skills mechanism"),
            mcp: Cap::none("Aider is not an MCP client"),
            providers: Cap::partial("selects a model; keys are left in the environment, never written"),
            credentials: Cap::FULL,
        }
    }
    fn binaries(&self) -> &'static [&'static str] {
        &["aider"]
    }
    fn files(&self, env: &Env) -> Vec<Target> {
        let mut out = in_project(env, &[".env"], FileRole::Dotenv);
        out.push(Target { path: env.home.join(".env"), scope: Scope::Global, role: FileRole::Dotenv });
        out.push(global(env.home.join(".aider.conf.yml")));
        out.extend(in_project(env, &[".aider.conf.yml"], FileRole::Config));
        out
    }
    fn skill_dirs(&self, _: &Env) -> Vec<SkillDir> {
        vec![]
    }

    fn providers(&self, env: &Env, files: &[Loaded]) -> Vec<ProviderRef> {
        let mut out: Vec<ProviderRef> = vec![];
        for file in files.iter().filter(|f| f.role == FileRole::Config) {
            let model = text(&file.value, "model");
            let base = text(&file.value, "openai-api-base");
            let route = model.as_deref().and_then(route_of);
            let mut push = |id: &str, pointer: Vec<String>, credential, active: bool| {
                let base_url = base.clone().filter(|_| id == "openai");
                out.push(ProviderRef {
                    id: id.into(),
                    kind: catalog::identify(id, base_url.as_deref()),
                    agent: "aider",
                    scope: file.scope,
                    file: file.path.clone(),
                    pointer,
                    base_url,
                    models: model.clone().filter(|_| active).into_iter().collect(),
                    credential,
                    active,
                });
            };
            let is_active = |id: &str| route.is_some_and(|(r, _, _)| *r == id);
            let mut keyed: Vec<String> = vec![];
            for (field, id) in [("openai-api-key", "openai"), ("anthropic-api-key", "anthropic")] {
                if let Some(secret) = text(&file.value, field) {
                    push(id, vec![field.into()], CredSource::Literal { field: field.into(), secret }, is_active(id));
                    keyed.push(id.into());
                }
            }
            for (pointer, id, secret) in api_keys(&file.value) {
                let active = is_active(&id);
                push(&id, pointer, CredSource::Literal { field: "api-key".into(), secret }, active);
                keyed.push(id);
            }
            if let Some((id, _, var)) = route.filter(|(id, _, _)| !keyed.iter().any(|k| k == id)) {
                let credential = if var.is_empty() { CredSource::NotNeeded } else { CredSource::Env(var.to_string()) };
                push(id, vec!["model".into()], credential, true);
            }
        }
        // Keys Aider will pick up although no configuration file names them.
        for (id, _, var) in ROUTES.iter().filter(|(_, _, var)| !var.is_empty()) {
            if out.iter().any(|p| p.id == *id) {
                continue;
            }
            let dotenv =
                files.iter().find(|f| f.role == FileRole::Dotenv && text(&f.value, var).is_some_and(|v| !v.is_empty()));
            let place = env.var(var).map(|_| (PathBuf::from(ENVIRONMENT), Scope::Global, vec![]));
            let Some((file, scope, pointer)) =
                place.or_else(|| dotenv.map(|f| (f.path.clone(), f.scope, vec![var.to_string()])))
            else {
                continue;
            };
            out.push(ProviderRef {
                id: id.to_string(),
                kind: id.to_string(),
                agent: "aider",
                scope,
                file,
                pointer,
                base_url: None,
                models: vec![],
                credential: CredSource::Env(var.to_string()),
                active: false,
            });
        }
        out
    }
    fn provider_add(&self, env: &Env, scope: Scope, spec: &ProviderSpec) -> Result<FileEdit> {
        let base = match scope {
            Scope::Global => &env.home,
            Scope::Project => env.project.as_ref().ok_or_else(|| anyhow::anyhow!("not inside a project"))?,
        };
        let path = base.join(".aider.conf.yml");
        let Some(model) = &spec.model else { bail!("Aider selects models, not providers; pass --model") };
        let (_, prefix, var) = route_to(spec);
        let mut edit = FileEdit::new(path, vec![Edit::set(&["model"], format!("{prefix}/{model}"))]);
        if catalog::by_url(&spec.base_url).is_none() {
            edit.edits.push(Edit::set(&["openai-api-base"], spec.base_url.as_str()));
        }
        if let Some(own) = spec.env_key.as_ref().filter(|own| !var.is_empty() && own != var) {
            edit.notes.push(format!("Aider reads this provider's key from ${var}, not from ${own}."));
        }
        Ok(edit)
    }
    fn provider_key(&self, spec: &ProviderSpec) -> Option<String> {
        Some(route_to(spec).2).filter(|var| !var.is_empty()).map(String::from)
    }
    fn provider_remove(&self, _: &Env, provider: &ProviderRef) -> Result<FileEdit> {
        if provider.pointer.is_empty()
            || agentdock_config::Format::of(&provider.file) == Some(agentdock_config::Format::Dotenv)
        {
            bail!(
                "Aider only sees this provider because its key is in your environment; unset the variable to remove it"
            );
        }
        let mut edits = vec![Edit::Remove { path: provider.pointer.clone() }];
        if provider.active && provider.pointer != ["model"] {
            edits.push(Edit::remove(&["model"]));
        }
        if provider.base_url.is_some() {
            edits.push(Edit::remove(&["openai-api-base"]));
        }
        Ok(FileEdit::new(provider.file.clone(), edits))
    }
}
