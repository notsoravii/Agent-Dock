use super::{App, find_all};
use crate::args::{Mcp, RemoteKind, SecretChoice};
use crate::out::{Cell, Tone, dim};
use agentdock_core::*;
use agentdock_mcp::*;
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::process::ExitCode;
use std::time::Duration;

fn choice(s: &SecretChoice) -> Secrets {
    match (s.use_env, s.copy_secrets) {
        (true, _) => Secrets::Reference,
        (_, true) => Secrets::Copy,
        _ => Secrets::Refuse,
    }
}

fn id_of(agent: Option<String>) -> Result<Option<&'static str>> {
    Ok(agent.map(|a| agentdock_adapters::find(&a)).transpose()?.map(|a| a.id()))
}

/// Where problems show up without starting anything: static checks plus unset
/// variables, as this server's agent sees them.
fn problems(app: &App, inv: &Inventory, m: &McpServer) -> Vec<String> {
    let mut out = check(&app.env, m);
    let sees = inv.agent(m.agent).map(|a| a.environment(&app.env));
    let unset: Vec<String> =
        m.transport.required_env().into_iter().filter(|v| sees.as_ref().is_some_and(|e| e.var(v).is_none())).collect();
    if !unset.is_empty() {
        out.push(format!("not set: {}", unset.join(", ")));
    }
    out
}

pub fn run(app: &App, cmd: Mcp) -> Result<ExitCode> {
    let inv = app.scan(false);
    let out = &app.out;
    match cmd {
        Mcp::List { agent } => {
            let agent = id_of(agent)?;
            let servers: Vec<&McpServer> = inv.mcp().filter(|m| agent.is_none_or(|a| a == m.agent)).collect();
            if out.json {
                out.value(&servers.iter().map(|m| m.to_json()).collect::<Vec<_>>())?;
            }
            let rows = servers
                .iter()
                .map(|m| {
                    let state = if m.enabled { Cell("enabled".into(), Tone::Good) } else { dim("disabled") };
                    [
                        m.name.clone().into(),
                        m.agent.into(),
                        m.scope.to_string().into(),
                        m.transport.kind().into(),
                        state,
                        m.transport.summary().into(),
                        dim(inv.show(&m.file)),
                    ]
                })
                .collect();
            out.table(["SERVER", "AGENT", "SCOPE", "TRANSPORT", "STATE", "ENDPOINT", "FILE"], rows);
        }
        Mcp::Inspect { name } => {
            let hits: Vec<&McpServer> = inv.mcp().filter(|m| m.name == name).collect();
            ensure!(!hits.is_empty(), "there is no MCP server called `{name}`");
            if out.json {
                let rows: Vec<_> = hits
                    .iter()
                    .map(|m| {
                        let mut v = m.to_json();
                        v["problems"] = json!(problems(app, &inv, m));
                        v["agent_specific_settings"] = json!(m.extras);
                        v
                    })
                    .collect();
                out.value(&rows)?;
            }
            for m in hits {
                out.tone(format!("{} in {} ({})", m.name, m.agent, m.scope), Tone::Strong);
                out.say(format!("  {}  {}", m.transport.kind(), m.transport.summary()));
                for (k, v) in m.transport.bindings() {
                    out.say(format!("  {k} = {}", v.display(k)));
                }
                if !m.extras.is_empty() {
                    out.say(format!("  only for this agent: {}", m.extras.join(", ")));
                }
                out.tone(format!("  {}", inv.locate(&m.file, &pointer(&m.pointer))), Tone::Dim);
                for p in problems(app, &inv, m) {
                    out.tone(format!("  {p}"), Tone::Warn);
                }
                out.say("");
            }
        }
        Mcp::Add { name, targets, url, transport, env, header, secrets, command } => {
            let parse = |text: &str| Val::parse(text, EnvSyntax::Braces);
            let server = match (url, command.split_first()) {
                (Some(url), _) => {
                    let headers = header
                        .iter()
                        .map(|h| {
                            h.split_once(':')
                                .map(|(k, v)| (k.trim().to_string(), parse(v.trim())))
                                .with_context(|| "headers are written as \"Name: value\"")
                        })
                        .collect::<Result<_>>()?;
                    match transport {
                        RemoteKind::Http => Transport::Http { url: parse(&url), headers },
                        RemoteKind::Sse => Transport::Sse { url: parse(&url), headers },
                    }
                }
                (None, Some((program, args))) => {
                    let env = env
                        .iter()
                        .map(|e| {
                            let (k, v) =
                                e.split_once('=').map_or((e.as_str(), Val::env(e.as_str())), |(k, v)| (k, parse(v)));
                            ensure!(val::is_var_name(k), "`{}` is not a variable name", mask::redact(k));
                            Ok((k.to_string(), v))
                        })
                        .collect::<Result<_>>()?;
                    Transport::Stdio {
                        command: parse(program),
                        args: args.iter().map(|a| parse(a)).collect(),
                        cwd: None,
                        env,
                    }
                }
                _ => anyhow::bail!("give a command after `--`, or an address with --url"),
            };
            let probe = McpServer {
                name: name.clone(),
                agent: "new",
                scope: targets.place.scope(),
                file: Default::default(),
                pointer: vec![],
                transport: server.clone(),
                enabled: true,
                extras: vec![],
            };
            let mut plan = plan_add(
                &app.env,
                &inv,
                &name,
                &server,
                &find_all(&targets.agents)?,
                targets.place.scope(),
                choice(&secrets),
            )?;
            plan.warnings.extend(check(&app.env, &probe));
            return app.apply(plan);
        }
        Mcp::Connect { name, targets, from, rename, secrets } => {
            let server = pick(&inv, &name, id_of(from)?)?;
            let mut plan = plan_add(
                &app.env,
                &inv,
                rename.as_deref().unwrap_or(&name),
                &server.transport,
                &find_all(&targets.agents)?,
                targets.place.scope(),
                choice(&secrets),
            )?;
            if !server.extras.is_empty() {
                plan.notes.push(format!(
                    "Not carried over, only {} understands them: {}",
                    server.agent,
                    server.extras.join(", ")
                ));
            }
            return app.apply(plan);
        }
        Mcp::Disconnect { name, agent, place } => {
            return app.apply(plan_remove(&inv, &name, id_of(Some(agent))?, Some(place.scope()))?.0);
        }
        Mcp::Remove { name, shared } => {
            let (plan, agents) = plan_remove(&inv, &name, None, None)?;
            app.agree_shared(&agents, shared, &name)?;
            return app.apply(plan);
        }
        Mcp::Validate { name } => {
            let servers: Vec<&McpServer> = inv.mcp().filter(|m| name.as_ref().is_none_or(|n| *n == m.name)).collect();
            ensure!(
                name.is_none() || !servers.is_empty(),
                "there is no MCP server called `{}`",
                name.unwrap_or_default()
            );
            let checked: Vec<_> = servers.iter().map(|m| (m, problems(app, &inv, m))).collect();
            let bad = checked.iter().any(|(_, p)| !p.is_empty());
            if out.json {
                out.value(
                    &checked
                        .iter()
                        .map(|(m, p)| json!({ "name": m.name, "agent": m.agent, "file": m.file, "problems": p }))
                        .collect::<Vec<_>>(),
                )?;
            }
            let rows = checked
                .iter()
                .map(|(m, p)| {
                    [
                        m.name.clone().into(),
                        m.agent.into(),
                        if p.is_empty() { Cell("ok".into(), Tone::Good) } else { Cell(p.join("; "), Tone::Warn) },
                    ]
                })
                .collect();
            out.table(["SERVER", "AGENT", "CONFIGURATION"], rows);
            out.say("");
            out.tone("Only configuration was checked. `agentdock mcp test NAME` connects to a server.", Tone::Dim);
            return Ok(if bad { ExitCode::FAILURE } else { ExitCode::SUCCESS });
        }
        Mcp::Test { name, agent, timeout } => {
            let m = pick(&inv, &name, id_of(agent)?)?;
            let action = if m.transport.kind() == "stdio" { "run this command" } else { "connect to this address" };
            out.say(format!("As configured in {}, AgentDock will {action}:", m.agent));
            out.say(format!("  {}", m.transport.summary()));
            if app.global.dry_run {
                if out.json {
                    out.value(&json!({ "tested": false, "agent": m.agent, "endpoint": m.transport.summary() }))?;
                }
                return Ok(ExitCode::SUCCESS);
            }
            app.agree("Continue?")?;
            let env = inv.agent(m.agent).map_or(app.env.clone(), |a| a.environment(&app.env));
            let report = probe::test(&env, &m.transport, Duration::from_secs(timeout.clamp(1, 600)));
            if out.json {
                out.value(&report)?;
            }
            out.tone(&report.detail, if report.ok { Tone::Good } else { Tone::Bad });
            if let Some(server) = &report.server {
                out.say(format!(
                    "  {server}, protocol {}, {} ms",
                    report.protocol.as_deref().unwrap_or("?"),
                    report.millis
                ));
            }
            if !report.tools.is_empty() {
                out.say(format!("  tools: {}", report.tools.join(", ")));
            }
            return Ok(if report.ok { ExitCode::SUCCESS } else { ExitCode::FAILURE });
        }
        Mcp::Export { names } => out.value(&export(&inv, &names)?)?,
        Mcp::Import { file, name, targets, secrets } => {
            let text = std::fs::read_to_string(&file).with_context(|| format!("cannot read {}", file.display()))?;
            let servers: Vec<_> =
                import(&text)?.into_iter().filter(|(n, _)| name.as_ref().is_none_or(|w| w == n)).collect();
            ensure!(!servers.is_empty(), "the file has no server called `{}`", name.unwrap_or_default());
            let agents = find_all(&targets.agents)?;
            let mut all = agentdock_backup::Plan::new("mcp", format!("import {} MCP server(s)", servers.len()));
            for (name, server) in &servers {
                plan_add_to(&mut all, &app.env, &inv, name, server, &agents, targets.place.scope(), choice(&secrets))?;
            }
            return app.apply(all);
        }
    }
    Ok(ExitCode::SUCCESS)
}
