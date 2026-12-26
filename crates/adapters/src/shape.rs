//! The `{"mcpServers": {"name": {"command", "args", "env"}}}` family. Seven of
//! the ten agents use a dialect of it; [`Dialect`] captures how they differ.

use crate::Loaded;
use agentdock_config::Edit;
use agentdock_core::*;
use anyhow::{Result, bail};
use serde_json::{Map, Value, json};

/// How remote servers are written.
#[derive(Clone, Copy, PartialEq)]
pub enum Remote {
    /// `type: "http" | "sse"` + `url`; the type is mandatory (Claude Code).
    Typed,
    /// `type: "streamableHttp" | "sse"` + `url`; no type means SSE (Cline).
    TypedCamel,
    /// `url` alone; the agent negotiates the transport (Cursor).
    Url,
    /// `serverUrl` (Windsurf).
    ServerUrl,
    /// `httpUrl` for streamable HTTP, `url` for SSE (Gemini CLI).
    HttpUrl,
    /// `type: "streamable-http" | "sse"` + `url` (Continue).
    TypedKebab,
}

#[derive(Clone, Copy)]
pub struct Dialect {
    pub agent: &'static str,
    pub syntax: EnvSyntax,
    pub remote: Remote,
}

/// Fields with a meaning AgentDock carries between agents.
const PORTABLE: &[&str] =
    &["type", "command", "args", "env", "cwd", "url", "serverUrl", "httpUrl", "headers", "disabled", "enabled", "name"];

impl Dialect {
    fn val(&self, node: Option<&Value>) -> Val {
        match node {
            Some(Value::String(s)) => Val::parse(s, self.syntax),
            Some(Value::Null) | None => Val::lit(""),
            Some(other) => Val::lit(other.to_string()),
        }
    }

    fn pairs(&self, node: Option<&Value>) -> Vec<(String, Val)> {
        let Some(Value::Object(map)) = node else { return vec![] };
        map.iter().map(|(k, v)| (k.clone(), self.val(Some(v)))).collect()
    }

    /// Read one server entry. Returns `None` for entries that are not servers.
    pub fn read(&self, node: &Value) -> Option<(Transport, bool, Vec<String>)> {
        let map = node.as_object()?;
        let kind = map.get("type").and_then(Value::as_str);
        let headers = || self.pairs(map.get("headers"));
        let transport = if map.contains_key("command") {
            Transport::Stdio {
                command: self.val(map.get("command")),
                args: map
                    .get("args")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .map(|a| self.val(Some(a)))
                    .collect(),
                cwd: map.get("cwd").and_then(Value::as_str).map(String::from),
                env: self.pairs(map.get("env")),
            }
        } else if let Some(url) = map.get("httpUrl") {
            Transport::Http { url: self.val(Some(url)), headers: headers() }
        } else if let Some(url) = map.get("url").or(map.get("serverUrl")) {
            let url = self.val(Some(url));
            let sse = match (kind, self.remote) {
                (Some("sse"), _) | (None, Remote::TypedCamel | Remote::HttpUrl) => true,
                (Some("http" | "streamableHttp" | "streamable-http" | "remote") | None, _) => false,
                (Some(other), _) => return Some((Transport::Other(other.into()), true, vec![])),
            };
            if sse { Transport::Sse { url, headers: headers() } } else { Transport::Http { url, headers: headers() } }
        } else {
            Transport::Other(kind.unwrap_or("unknown").into())
        };
        let flag = |key: &str| map.get(key).and_then(Value::as_bool);
        let enabled = !flag("disabled").unwrap_or(false) && flag("enabled").unwrap_or(true);
        let extras = map.keys().filter(|k| !PORTABLE.contains(&k.as_str())).cloned().collect();
        Some((transport, enabled, extras))
    }

    /// All servers in the object found at `path`.
    pub fn read_map(&self, file: &Loaded, path: &[&str]) -> Vec<McpServer> {
        let path: Vec<String> = path.iter().map(|s| s.to_string()).collect();
        let Some(Value::Object(map)) = agentdock_config::get(&file.value, &path) else { return vec![] };
        map.iter()
            .filter_map(|(name, node)| {
                let (transport, enabled, extras) = self.read(node)?;
                let mut pointer = path.clone();
                pointer.push(name.clone());
                Some(McpServer {
                    name: name.clone(),
                    agent: self.agent,
                    scope: file.scope,
                    file: file.path.clone(),
                    pointer,
                    transport,
                    enabled,
                    extras,
                })
            })
            .collect()
    }

    fn render_pairs(&self, pairs: &[(String, Val)]) -> Result<Value> {
        let mut map = Map::new();
        for (k, v) in pairs {
            map.insert(k.clone(), v.render(self.syntax)?.into());
        }
        Ok(Value::Object(map))
    }

    /// Write a server entry in this dialect.
    pub fn write(&self, server: &Transport) -> Result<Value> {
        let mut out = Map::new();
        match server {
            Transport::Stdio { command, args, cwd, env } => {
                if matches!(self.remote, Remote::Typed | Remote::Url | Remote::TypedKebab) {
                    out.insert("type".into(), "stdio".into());
                }
                out.insert("command".into(), command.render(self.syntax)?.into());
                let args: Vec<Value> = args.iter().map(|a| Ok(a.render(self.syntax)?.into())).collect::<Result<_>>()?;
                out.insert("args".into(), args.into());
                if let Some(cwd) = cwd {
                    // Not in these agents' documented fields, so it would be ignored.
                    if matches!(self.remote, Remote::Typed | Remote::ServerUrl | Remote::Url) {
                        bail!("this server needs a working directory, which {} cannot configure", self.agent);
                    }
                    out.insert("cwd".into(), cwd.as_str().into());
                }
                if !env.is_empty() {
                    out.insert("env".into(), self.render_pairs(env)?);
                }
            }
            Transport::Http { url, headers } | Transport::Sse { url, headers } => {
                let sse = matches!(server, Transport::Sse { .. });
                let (kind, key) = match self.remote {
                    Remote::Typed => (Some(if sse { "sse" } else { "http" }), "url"),
                    Remote::TypedCamel => (Some(if sse { "sse" } else { "streamableHttp" }), "url"),
                    Remote::TypedKebab => (Some(if sse { "sse" } else { "streamable-http" }), "url"),
                    Remote::Url => (None, "url"),
                    Remote::ServerUrl => (None, "serverUrl"),
                    Remote::HttpUrl => (None, if sse { "url" } else { "httpUrl" }),
                };
                if let Some(kind) = kind {
                    out.insert("type".into(), kind.into());
                }
                out.insert(key.into(), url.render(self.syntax)?.into());
                if !headers.is_empty() {
                    out.insert("headers".into(), self.render_pairs(headers)?);
                }
            }
            Transport::Other(kind) => bail!("AgentDock cannot translate a `{kind}` server for another agent"),
        }
        Ok(Value::Object(out))
    }

    pub fn add(&self, path: &[&str], name: &str, server: &Transport) -> Result<Vec<Edit>> {
        let mut path = path.to_vec();
        path.push(name);
        Ok(vec![Edit::set(&path, self.write(server)?)])
    }
}

/// Reasons a server cannot be copied to another agent without a person
/// deciding: literal secrets would be duplicated into a second file.
pub fn write_blockers(server: &Transport) -> Vec<String> {
    server.literal_secrets().into_iter().map(|(name, _)| name).collect()
}

/// `{"KEY": "${env:KEY}"}`-style object for providers.
pub fn reference(name: &str, syntax: EnvSyntax) -> Value {
    json!(Val::env(name).render(syntax).unwrap_or_default())
}
