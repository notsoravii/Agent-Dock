use crate::shape::{Dialect, Remote};
use crate::*;
use serde_json::json;

pub struct Continue;

const DIALECT: Dialect = Dialect { agent: "continue", syntax: EnvSyntax::Secrets, remote: Remote::TypedKebab };

fn dir(env: &Env) -> PathBuf {
    env.dir_var("CONTINUE_GLOBAL_DIR", env.home.join(".continue"))
}

/// Continue's `provider:` values that differ from the catalogue ids.
fn native_id(id: &str) -> &str {
    if id == "openai-compatible" { "openai" } else { id }
}

/// A new Continue file must identify itself before anything else.
fn header(file: &Value, name: &str) -> Vec<Edit> {
    let fields = [("name", name), ("version", "0.0.1"), ("schema", "v1")];
    fields.into_iter().filter(|(k, _)| file.get(k).is_none()).map(|(k, v)| Edit::set(&[k], v)).collect()
}

impl Adapter for Continue {
    fn id(&self) -> &'static str {
        "continue"
    }
    fn name(&self) -> &'static str {
        "Continue"
    }
    fn aliases(&self) -> &'static [&'static str] {
        &["cn", "continue.dev"]
    }
    fn capabilities(&self) -> Capabilities {
        Capabilities {
            detection: Cap::FULL,
            version: Cap::partial("only when the `cn` command is on PATH"),
            skills: Cap::FULL,
            mcp: Cap::partial("config.yaml and .continue/mcpServers; Hub assistants are not listed"),
            providers: Cap::partial("config.yaml models; the older config.json is not read"),
            credentials: Cap::FULL,
        }
    }
    fn binaries(&self) -> &'static [&'static str] {
        &["cn"]
    }
    fn install_locations(&self, env: &Env) -> Vec<(String, PathBuf)> {
        vscode_extension(env, "continue.continue-")
    }
    fn files(&self, env: &Env) -> Vec<Target> {
        let mut out = vec![];
        // Secrets resolve from the workspace first, then the global file.
        out.extend(in_project(env, &[".env", ".continue/.env"], FileRole::Dotenv));
        out.push(Target { path: dir(env).join(".env"), scope: Scope::Global, role: FileRole::Dotenv });
        out.push(global(dir(env).join("config.yaml")));
        if let Some(root) = &env.project {
            let blocks = std::fs::read_dir(join(root, ".continue/mcpServers")).into_iter().flatten().flatten();
            let mut blocks: Vec<PathBuf> =
                blocks.map(|e| e.path()).filter(|p| agentdock_config::Format::of(p).is_some()).collect();
            blocks.sort();
            out.extend(blocks.into_iter().map(|path| Target { path, scope: Scope::Project, role: FileRole::Config }));
        }
        out
    }
    fn skill_dirs(&self, env: &Env) -> Vec<SkillDir> {
        skill_dirs(env, vec![dir(env).join("skills")], &[".continue/skills", ".claude/skills"])
    }

    fn mcp_servers(&self, _: &Env, file: &Loaded) -> Vec<McpServer> {
        // JSON blocks use the common map form; YAML uses a list with names.
        let mut out = DIALECT.read_map(file, &["mcpServers"]);
        for (i, node) in file.value.get("mcpServers").and_then(Value::as_array).into_iter().flatten().enumerate() {
            let (Some(name), Some((transport, enabled, extras))) = (text(node, "name"), DIALECT.read(node)) else {
                continue;
            };
            out.push(McpServer {
                name,
                agent: "continue",
                scope: file.scope,
                file: file.path.clone(),
                pointer: vec!["mcpServers".into(), i.to_string()],
                transport,
                enabled,
                extras,
            });
        }
        out
    }
    fn mcp_file(&self, env: &Env, scope: Scope) -> Option<PathBuf> {
        match scope {
            Scope::Global => Some(dir(env).join("config.yaml")),
            Scope::Project => Some(join(env.project.as_ref()?, ".continue/mcpServers/agentdock.yaml")),
        }
    }
    fn mcp_add(&self, _: &Env, file: &Value, name: &str, server: &Transport) -> Result<Vec<Edit>> {
        let mut entry = serde_json::Map::from_iter([("name".to_string(), json!(name))]);
        if let Value::Object(fields) = DIALECT.write(server)? {
            entry.extend(fields);
        }
        let mut edits = header(file, "Local Config");
        let same = |n: &Value| text(n, "name").as_deref() == Some(name);
        match file.get("mcpServers").and_then(Value::as_array).and_then(|l| l.iter().position(same)) {
            Some(i) => edits.push(Edit::set(&["mcpServers", &i.to_string()], entry)),
            None => edits.push(Edit::push(&["mcpServers"], entry)),
        }
        Ok(edits)
    }

    fn providers(&self, _: &Env, files: &[Loaded]) -> Vec<ProviderRef> {
        let mut out = vec![];
        for file in files.iter().filter(|f| f.role == FileRole::Config) {
            for (i, node) in file.value.get("models").and_then(Value::as_array).into_iter().flatten().enumerate() {
                let Some(id) = text(node, "provider") else { continue };
                let base_url = text(node, "apiBase");
                let kind = catalog::identify(&id, base_url.as_deref());
                out.push(ProviderRef {
                    credential: match text(node, "apiKey") {
                        Some(key) => CredSource::from_val(&Val::parse(&key, EnvSyntax::Secrets), "apiKey"),
                        None if kind == "ollama" || id == "ollama" => CredSource::NotNeeded,
                        None => CredSource::Unknown,
                    },
                    id,
                    kind,
                    agent: "continue",
                    scope: file.scope,
                    file: file.path.clone(),
                    pointer: vec!["models".into(), i.to_string()],
                    base_url,
                    models: text(node, "model").into_iter().collect(),
                    active: false,
                });
            }
        }
        out
    }
    fn provider_add(&self, env: &Env, scope: Scope, spec: &ProviderSpec) -> Result<FileEdit> {
        if scope == Scope::Project {
            bail!("connect providers to Continue globally; project blocks are not supported");
        }
        let Some(model) = &spec.model else { bail!("Continue configures models, not providers; pass --model") };
        let path = dir(env).join("config.yaml");
        let known = catalog::by_url(&spec.base_url);
        let mut entry = serde_json::Map::from_iter([
            ("name".to_string(), json!(format!("{} {model}", spec.name))),
            ("provider".to_string(), json!(known.map_or("openai", |p| native_id(p.id)))),
            ("model".to_string(), json!(model)),
        ]);
        if known.is_none() {
            entry.insert("apiBase".into(), json!(spec.base_url));
        }
        let mut notes = vec![];
        if let Some(var) = &spec.env_key {
            entry.insert("apiKey".into(), crate::shape::reference(var, EnvSyntax::Secrets));
            notes.push(format!("Continue's editor extensions read ${var} from ~/.continue/.env, not from your shell."));
        }
        let mut edits = header(&load(&path).value, "Local Config");
        edits.push(Edit::push(&["models"], entry));
        Ok(FileEdit { notes, ..FileEdit::new(path, edits) })
    }
    fn provider_remove(&self, _: &Env, provider: &ProviderRef) -> Result<FileEdit> {
        Ok(FileEdit::new(provider.file.clone(), vec![Edit::Remove { path: provider.pointer.clone() }]))
    }
}
