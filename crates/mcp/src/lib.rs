//! MCP servers: planning changes, static checks, import/export, and — only
//! when explicitly asked — connecting to one.
//!
//! Everything except [`probe::test`] merely reads configuration.

pub mod probe;

use agentdock_adapters::{
    Adapter, find,
    shape::{Dialect, Remote},
    write_blockers,
};
use agentdock_backup::Plan;
use agentdock_config::{Edit, Format, get, load, parse};
use agentdock_core::*;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::path::Path;

/// What to do when a server definition contains a literal secret.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Secrets {
    Refuse,
    /// Write the secret into the new file as well.
    Copy,
    /// Write an environment variable reference instead.
    Reference,
}

pub fn check_name(name: &str) -> Result<()> {
    let ok =
        (1..=64).contains(&name.len()) && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    ensure!(
        ok,
        "`{}` cannot be used as a server name everywhere; use letters, digits, - and _ (see --as)",
        printable(name)
    );
    Ok(())
}

/// Find the definition to copy. Same name with different contents is
/// ambiguous, and guessing would connect the wrong thing.
pub fn pick<'a>(inv: &'a Inventory, name: &str, from: Option<&str>) -> Result<&'a McpServer> {
    let hits: Vec<&McpServer> = inv.mcp().filter(|m| m.name == name && from.is_none_or(|f| f == m.agent)).collect();
    let Some(first) = hits.iter().find(|m| write_blockers(&m.transport).is_empty()).or(hits.first()) else {
        bail!(
            "there is no MCP server called `{name}`{}; see `agentdock mcp list`",
            from.map_or(String::new(), |f| format!(" in {f}"))
        )
    };
    if let Some(other) = hits.iter().find(|m| m.transport.endpoint() != first.transport.endpoint()) {
        bail!("`{name}` means different things in {} and {}; choose one with --from", first.agent, other.agent);
    }
    Ok(first)
}

/// Write a server into each agent's configuration.
pub fn plan_add(
    env: &Env,
    inv: &Inventory,
    name: &str,
    server: &Transport,
    agents: &[&'static dyn Adapter],
    scope: Scope,
    secrets: Secrets,
) -> Result<Plan> {
    let mut plan = Plan::new("mcp", format!("connect MCP server {name}"));
    plan_add_to(&mut plan, env, inv, name, server, agents, scope, secrets)?;
    Ok(plan)
}

/// [`plan_add`] into an existing plan, so several servers change together.
#[allow(clippy::too_many_arguments)]
pub fn plan_add_to(
    plan: &mut Plan,
    env: &Env,
    inv: &Inventory,
    name: &str,
    server: &Transport,
    agents: &[&'static dyn Adapter],
    scope: Scope,
    secrets: Secrets,
) -> Result<()> {
    check_name(name)?;
    ensure!(!agents.is_empty(), "choose at least one agent with --agent");
    let literal = write_blockers(server);
    let mut server = server.clone();
    if !literal.is_empty() {
        match secrets {
            Secrets::Refuse => bail!(
                "`{name}` contains a plaintext secret ({}). Use --use-env to write an environment variable reference instead, or --copy-secrets to store the secret in the new file too",
                literal.join(", ")
            ),
            Secrets::Copy => {
                plan.warnings.push(format!("the secret ({}) will be written in plaintext", literal.join(", ")))
            }
            Secrets::Reference => {
                let (safe, vars) = without_secrets(name, &server);
                server = safe;
                plan.notes.push(format!("The secret is not copied. Set {} for the new agent(s).", vars.join(", ")));
            }
        }
    }
    for adapter in agents {
        let cap = adapter.capabilities().mcp;
        ensure!(cap.support != Support::Unsupported, "{}", cap.note);
        let agent = inv.agent(adapter.id()).context("agent was not scanned")?;
        if let Some(there) = agent.mcp.iter().find(|m| m.name == name && m.scope == scope) {
            ensure!(
                there.transport.endpoint() == server.endpoint(),
                "{} already has a different server called `{name}`; choose another name with --as",
                adapter.name()
            );
            let state = if there.enabled { "" } else { ", but it is disabled there" };
            plan.notes.push(format!("{} already has {name}{state}", adapter.name()));
            continue;
        }
        if let Some(same) =
            agent.mcp.iter().find(|m| m.transport.endpoint().is_some() && m.transport.endpoint() == server.endpoint())
        {
            plan.warnings.push(format!(
                "{} already runs this server as `{}` ({})",
                adapter.name(),
                same.name,
                same.scope
            ));
        }
        ensure!(scope == Scope::Global || env.project.is_some(), "you are not inside a project");
        let path = adapter
            .mcp_file(env, scope)
            .with_context(|| format!("{} has no {scope} MCP configuration", adapter.name()))?;
        let doc = load(&path);
        if let FileStatus::Malformed(e) | FileStatus::Unreadable(e) = &doc.status {
            bail!("{} must be fixed first: {e}", inv.show(&path));
        }
        // The file as an earlier server of this plan leaves it.
        let pending = plan.text(&path).zip(Format::of(&path)).map(|(text, format)| parse(text, format)).transpose()?;
        let now = pending.as_ref().unwrap_or(&doc.value);
        let edits = adapter.mcp_add(env, now, name, &server)?;
        // Not every entry is a server we list, and agents may normalise names.
        if let Some(taken) = edits.iter().find(|e| matches!(e, Edit::Set { path, .. } if get(now, path).is_some())) {
            bail!(
                "{} already has an entry at {} in {}; choose another name with --as",
                adapter.name(),
                agentdock_core::pointer(taken.path()),
                inv.show(&path)
            );
        }
        plan.edit(&path, &edits)?;

        let sees = agent.environment(env);
        let unset: Vec<String> = server.required_env().into_iter().filter(|v| sees.var(v).is_none()).collect();
        if !unset.is_empty() {
            plan.warnings.push(format!(
                "{} needs {}, which {} not set",
                adapter.name(),
                unset.join(", "),
                if unset.len() == 1 { "is" } else { "are" }
            ));
        }
        if !agent.installed {
            plan.warnings.push(format!("{} does not appear to be installed", adapter.name()));
        }
        let also = other_readers(inv, &path, adapter.id());
        if !also.is_empty() {
            plan.notes.push(format!("{} is also read by {}", inv.show(&path), also.join(", ")));
        }
    }
    Ok(())
}

fn other_readers(inv: &Inventory, path: &Path, except: &str) -> Vec<&'static str> {
    inv.installed().filter(|a| a.id != except && a.files.iter().any(|f| f.path == path)).map(|a| a.name).collect()
}

/// Remove a server from one agent, or from every agent when `agent` is `None`.
/// Returns the agents that lose it.
pub fn plan_remove(
    inv: &Inventory,
    name: &str,
    agent: Option<&str>,
    scope: Option<Scope>,
) -> Result<(Plan, Vec<&'static str>)> {
    let wanted =
        |m: &&McpServer| m.name == name && agent.is_none_or(|a| a == m.agent) && scope.is_none_or(|s| s == m.scope);
    let hits: Vec<&McpServer> = inv.mcp().filter(wanted).collect();
    let place = agent.map_or(String::new(), |a| format!(" in {a}"));
    let other =
        inv.mcp().find(|m| m.name == name && agent.is_none_or(|a| a == m.agent) && scope.is_some_and(|s| s != m.scope));
    let hint = match other.map(|m| m.scope) {
        Some(Scope::Project) => "'s own configuration; the project has one, which --local removes",
        Some(Scope::Global) => "'s project configuration; leave out --local to remove the one in your own",
        None => "",
    };
    ensure!(!hits.is_empty(), "there is no MCP server called `{name}`{place}{hint}");
    let title = match agent {
        Some(a) => format!("disconnect MCP server {name} from {a}"),
        None => format!("remove MCP server {name}"),
    };
    let mut plan = Plan::new("mcp", title);
    let (mut agents, mut done): (Vec<&'static str>, Vec<(&Path, &[String])>) = (vec![], vec![]);
    // Last first: removing a list entry shifts the ones after it.
    for server in hits.iter().rev() {
        if !agents.contains(&server.agent) {
            agents.push(server.agent);
        }
        if done.contains(&(&server.file, &server.pointer)) {
            continue;
        }
        done.push((&server.file, &server.pointer));
        let edits = find(server.agent)?.mcp_remove(&load(&server.file).value, server)?;
        plan.edit(&server.file, &edits)?;
        let also = other_readers(inv, &server.file, server.agent);
        if agent.is_some() && !also.is_empty() {
            plan.warnings.push(format!("{} is also read by {}", inv.show(&server.file), also.join(", ")));
        }
    }
    if let Some(m) = other {
        plan.notes.push(format!("{} keeps the one in {}", find(m.agent)?.name(), inv.show(&m.file)));
    }
    if agent.is_some() && hits.len() == inv.mcp().filter(|m| m.name == name).count() {
        plan.notes.push("This is the last place it is defined; only the backup will remember it.".into());
    }
    Ok((plan, agents))
}

/// Problems visible without starting anything.
pub fn check(env: &Env, server: &McpServer) -> Vec<String> {
    let mut out = vec![];
    match &server.transport {
        Transport::Stdio { command, .. } => match command.as_literal() {
            Some("") => out.push("the command is empty".into()),
            Some(text) if env.find_binary(text).is_none() => {
                out.push(if text.contains(' ') && !text.contains(['/', '\\']) {
                    "the command contains spaces; its arguments belong in `args`".into()
                } else {
                    format!("the command `{}` was not found", printable(text))
                })
            }
            _ => {}
        },
        Transport::Http { url, headers } | Transport::Sse { url, headers } => {
            if let Some(text) = url.as_literal() {
                match agentdock_adapters::catalog::host(text) {
                    Some(host) if text.starts_with("https://") || is_local(&host) => {}
                    Some(_) if text.starts_with("http://") => {
                        if !headers.is_empty() || mask::redact_url(text) != text {
                            out.push("credentials are sent over unencrypted http".into());
                        }
                    }
                    _ => out.push("the URL is not a valid http(s) address".into()),
                }
            }
        }
        Transport::Other(kind) => out.push(format!("the `{kind}` transport cannot be checked by AgentDock")),
    }
    out
}

pub fn is_local(host: &str) -> bool {
    let name = host.strip_prefix("[::1]").map_or_else(|| host.split(':').next().unwrap_or(""), |_| "localhost");
    matches!(name, "localhost" | "127.0.0.1")
}

/// Replace every literal secret by a reference; returns the variable names.
pub fn without_secrets(name: &str, server: &Transport) -> (Transport, Vec<String>) {
    let mut vars: Vec<String> = vec![];
    let mut reference = |hint: &str| {
        let var: String =
            hint.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_uppercase() } else { '_' }).collect();
        if !vars.contains(&var) {
            vars.push(var.clone());
        }
        Val::env(var)
    };
    let literal: Vec<String> = server.literal_secrets().into_iter().map(|(n, _)| n).collect();
    let mut out = server.clone();
    match &mut out {
        Transport::Stdio { args, env, .. } => {
            for (key, val) in env.iter_mut().filter(|(k, _)| literal.contains(k)) {
                *val = reference(key);
            }
            for (i, arg) in
                args.iter_mut().enumerate().filter(|(i, _)| literal.contains(&format!("argument {}", i + 1)))
            {
                // Keep the flag of `--token=secret`.
                let flag = arg
                    .as_literal()
                    .and_then(|t| Some(t.split_once('=').filter(|_| t.starts_with('-'))?.0.to_string()));
                let mut val = reference(&format!("{name}_ARG{}", i + 1));
                if let Some(flag) = flag {
                    val.0.insert(0, Seg::Lit(format!("{flag}=")));
                }
                *arg = val;
            }
        }
        Transport::Http { url, headers } | Transport::Sse { url, headers } => {
            for (key, val) in headers.iter_mut().filter(|(k, _)| literal.contains(k)) {
                let bearer = val.as_literal().is_some_and(|t| t.starts_with("Bearer "));
                let mut new = reference(&format!("{name}_{key}"));
                if bearer {
                    new.0.insert(0, Seg::Lit("Bearer ".into()));
                }
                *val = new;
            }
            if literal.iter().any(|l| l == "url") {
                *url = reference(&format!("{name}_URL"));
            }
        }
        Transport::Other(_) => {}
    }
    (out, vars)
}

const PORTABLE: Dialect = Dialect { agent: "export", syntax: EnvSyntax::Braces, remote: Remote::Typed };

/// The widely used `{"mcpServers": …}` document, without any secrets.
pub fn export(inv: &Inventory, names: &[String]) -> Result<Value> {
    let mut servers = serde_json::Map::new();
    let mut all: Vec<&str> =
        inv.mcp().map(|m| m.name.as_str()).filter(|n| names.is_empty() || names.iter().any(|w| w == n)).collect();
    all.dedup();
    for name in all {
        if servers.contains_key(name) {
            continue;
        }
        let server = match pick(inv, name, None) {
            Ok(s) => s,
            Err(e) if names.is_empty() => {
                // Ambiguous: export the first and let its name say from where.
                inv.mcp().find(|m| m.name == name).ok_or(e)?
            }
            Err(e) => return Err(e),
        };
        let mut transport = without_secrets(name, &server.transport).0;
        if let Transport::Stdio { cwd, .. } = &mut transport {
            *cwd = None; // a path on this machine means nothing elsewhere
        }
        if let Ok(value) = PORTABLE.write(&transport) {
            servers.insert(name.into(), value);
        }
    }
    for name in names {
        ensure!(servers.contains_key(name), "there is no MCP server called `{name}`");
    }
    Ok(json!({ "mcpServers": servers }))
}

/// Read servers from an exported file, `.mcp.json` or VS Code's `mcp.json`.
pub fn import(text: &str) -> Result<Vec<(String, Transport)>> {
    let value = parse(text, Format::Json).context("this is not valid JSON")?;
    let map = ["mcpServers", "servers"].iter().find_map(|k| value.get(k)).unwrap_or(&value);
    let syntax = if text.contains("${env:") { EnvSyntax::DollarEnv } else { EnvSyntax::Braces };
    let dialect = Dialect { syntax, remote: Remote::TypedKebab, ..PORTABLE };
    let mut out = vec![];
    for (name, node) in map.as_object().context("expected an object of servers")? {
        let (transport, _, _) =
            dialect.read(node).with_context(|| format!("`{}` is not a server definition", printable(name)))?;
        ensure!(!matches!(transport, Transport::Other(_)), "`{}` has neither a command nor a URL", printable(name));
        out.push((name.clone(), transport));
    }
    ensure!(!out.is_empty(), "the file contains no servers");
    Ok(out)
}

#[cfg(test)]
mod tests;
