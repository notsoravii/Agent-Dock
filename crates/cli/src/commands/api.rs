use super::{App, find_all};
use crate::args::Api;
use crate::out::{Cell, Tone, dim};
use agentdock_core::{CredStatus, Credential, Inventory, mask};
use agentdock_credentials::provider_account;
use agentdock_providers::*;
use agentdock_storage::ProviderRecord;
use anyhow::{Result, bail, ensure};
use serde_json::json;
use std::io::IsTerminal;
use std::process::ExitCode;
use std::time::Duration;

fn table(app: &App, first: &str, rows: Vec<&Credential>, inv: &Inventory) {
    let rows = rows
        .into_iter()
        .map(|c| {
            let tone = match c.status {
                CredStatus::Present => Tone::Good,
                CredStatus::Missing => Tone::Bad,
                CredStatus::Exposed => Tone::Warn,
                CredStatus::Unverified => Tone::Dim,
            };
            [
                c.owner.clone().into(),
                c.agent.into(),
                c.source.clone().into(),
                c.masked.clone().into(),
                Cell(c.status.to_string(), tone),
                dim(inv.show(&c.file)),
            ]
        })
        .collect();
    app.out.table([first, "AGENT", "CREDENTIAL SOURCE", "MASKED", "STATUS", "FILE"], rows);
}

pub fn credentials(app: &App) -> Result<ExitCode> {
    let inv = app.scan(false);
    if app.out.json {
        app.out.value(&inv.credentials)?;
    }
    table(app, "USED FOR", inv.credentials.iter().collect(), &inv);
    Ok(ExitCode::SUCCESS)
}

pub fn run(app: &App, cmd: Api) -> Result<ExitCode> {
    let ctx = app.ctx();
    let out = &app.out;
    match cmd {
        Api::List => {
            let inv = app.scan(false);
            let registered = app.store.providers()?;
            let stored = |p: &ProviderRecord| app.secrets.get(&provider_account(&p.id)).ok().flatten().is_some();
            if out.json {
                out.value(&json!({
                    "connected": inv.providers().map(|p| p.to_json()).collect::<Vec<_>>(),
                    "credentials": inv.credentials.iter().filter(|c| !c.owner.starts_with("mcp:")).collect::<Vec<_>>(),
                    "registered": registered.iter().map(|p| record_json(p, stored(p))).collect::<Vec<_>>(),
                }))?;
                return Ok(ExitCode::SUCCESS);
            }
            table(app, "PROVIDER", inv.credentials.iter().filter(|c| !c.owner.starts_with("mcp:")).collect(), &inv);
            if !registered.is_empty() {
                out.heading("Registered with AgentDock");
                let rows = registered
                    .iter()
                    .map(|p| {
                        let key = if stored(p) { Cell("stored".into(), Tone::Good) } else { dim("not stored") };
                        [
                            p.id.clone().into(),
                            p.base_url.clone().into(),
                            p.env_key.clone().unwrap_or_default().into(),
                            key,
                            users(&inv, &p.id).join(", ").into(),
                        ]
                    })
                    .collect();
                out.table(["PROVIDER", "ADDRESS", "VARIABLE", "KEY", "USED BY"], rows);
            }
        }
        Api::Inspect { provider } => {
            let inv = app.scan(false);
            let p = lookup(&ctx, &provider)?;
            let compat = compatibility(&app.env, &p);
            let used: Vec<_> = inv.providers().filter(|q| q.kind == p.id || q.id == p.id).collect();
            if out.json {
                out.value(&json!({
                    "provider": record_json(&p, app.secrets.get(&provider_account(&p.id)).ok().flatten().is_some()),
                    "connected": used.iter().map(|q| q.to_json()).collect::<Vec<_>>(),
                    "compatibility": compat.iter().map(|(a, r)| json!({ "agent": a, "ok": r.is_ok(), "reason": r.as_ref().err() })).collect::<Vec<_>>(),
                }))?;
                return Ok(ExitCode::SUCCESS);
            }
            out.tone(&p.name, Tone::Strong);
            out.say(format!("  address   {}", p.base_url));
            if let Some(var) = &p.env_key {
                out.say(format!("  variable  {var} ({})", if app.env.var(var).is_some() { "set" } else { "not set" }));
            }
            out.heading("Connected");
            let rows = used
                .iter()
                .map(|q| {
                    [
                        q.agent.into(),
                        q.credential.describe().into(),
                        q.models.join(", ").into(),
                        dim(inv.locate(&q.file, &agentdock_core::pointer(&q.pointer))),
                    ]
                })
                .collect();
            out.table(["AGENT", "CREDENTIAL", "MODELS", "DEFINED IN"], rows);
            out.heading("Compatibility");
            let rows = compat
                .into_iter()
                .map(|(a, r)| [a.into(), r.map_or_else(dim, |()| Cell("can be connected".into(), Tone::Good))])
                .collect();
            out.table(["AGENT", ""], rows);
        }
        Api::Add { id, name, base_url, env, model, store_key } => {
            let mut p = match lookup(&ctx, &id) {
                Ok(p) => p,
                Err(e) => ProviderRecord {
                    id: id.clone(),
                    name: id.clone(),
                    base_url: base_url.clone().ok_or(e)?,
                    env_key: None,
                    model: None,
                },
            };
            if let Some(url) = base_url {
                ensure!(
                    agentdock_adapters::catalog::by_id(&p.id).is_none(),
                    "`{}` is a built-in provider; register another address under its own id",
                    p.id
                );
                p.base_url = url.trim_end_matches('/').into();
            }
            p.name = name.unwrap_or(p.name);
            p.env_key = env.or(p.env_key);
            p.model = model.or(p.model);
            check(&p)?;
            let var = p.env_key.clone();
            ensure!(!store_key || var.is_some(), "give the variable agents will read the key from with --env");
            if app.global.dry_run {
                if out.json {
                    out.value(&record_json(&p, false))?;
                }
                out.tone(format!("Dry run: {} would be registered with address {}.", p.id, p.base_url), Tone::Dim);
                return Ok(ExitCode::SUCCESS);
            }
            if let (true, Some(var)) = (store_key, var) {
                let key = read_key(&format!("Key for {} (${var}): ", p.name))?;
                app.secrets.set(&provider_account(&p.id), &key)?;
                out.say(format!("Stored {} in the {}.", mask::mask(&key), app.secrets.name()));
            }
            app.store.put_provider(&p)?;
            if out.json {
                out.value(&record_json(&p, store_key))?;
            }
            out.tone(format!("Registered {}.", p.id), Tone::Good);
            out.say(format!("Next: agentdock api connect {} --agent <agent>", p.id));
        }
        Api::Remove { id } => {
            ensure!(app.store.provider(&id)?.is_some(), "`{id}` is not registered");
            let used = users(&app.scan(false), &id);
            if !used.is_empty() {
                out.say(format!(
                    "{} stay(s) configured with it; use `agentdock api disconnect` there.",
                    used.join(", ")
                ));
            }
            if app.global.dry_run {
                out.say(format!("Dry run: {id} and its stored key would be removed."));
                if out.json {
                    out.value(&json!({ "removed": null }))?;
                }
                return Ok(ExitCode::SUCCESS);
            }
            app.agree(&format!("Unregister {id} and delete its stored key?"))?;
            app.secrets.delete(&provider_account(&id))?;
            app.store.remove_provider(&id)?;
            if out.json {
                out.value(&json!({ "removed": id }))?;
            }
            out.tone(format!("Removed {id}."), Tone::Good);
        }
        Api::Connect { id, targets, model } => {
            let p = lookup(&ctx, &id)?;
            return app.apply(plan_connect(
                &ctx,
                &app.scan(false),
                &p,
                model.as_deref(),
                &find_all(&targets.agents)?,
                targets.place.scope(),
            )?);
        }
        Api::Disconnect { id, agent } => {
            return app.apply(plan_disconnect(&ctx, &app.scan(false), &id, agentdock_adapters::find(&agent)?)?);
        }
        Api::Test { id, agent, models } => {
            let agent = agent.map(|a| agentdock_adapters::find(&a)).transpose()?.map(|a| a.id());
            let trial = plan_test(&ctx, &app.scan(false), &id, agent)?;
            out.say(format!("This sends one request to {} using the key from {}.", trial.url, trial.key_source));
            if app.global.dry_run {
                if out.json {
                    out.value(&json!({ "tested": false, "url": trial.url, "key_source": trial.key_source }))?;
                }
                return Ok(ExitCode::SUCCESS);
            }
            app.agree("Continue?")?;
            let report = test(&trial, Duration::from_secs(20));
            if out.json {
                out.value(&report)?;
            }
            out.tone(
                format!("{} ({} ms)", report.detail, report.millis),
                if report.ok { Tone::Good } else { Tone::Bad },
            );
            if models {
                report.models.iter().for_each(|m| out.say(format!("  {m}")));
            }
            return Ok(if report.ok { ExitCode::SUCCESS } else { ExitCode::FAILURE });
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn record_json(p: &ProviderRecord, stored: bool) -> serde_json::Value {
    json!({ "id": p.id, "name": p.name, "base_url": p.base_url, "env_key": p.env_key, "model": p.model, "key_stored": stored })
}

/// From a hidden prompt, or from a pipe. Never from an argument, which other
/// programs and the shell history could see.
fn read_key(prompt: &str) -> Result<String> {
    let key = if std::io::stdin().is_terminal() {
        agentdock_tui::read_hidden(prompt)?
    } else {
        std::io::read_to_string(std::io::stdin())?
    };
    let key = key.trim().to_string();
    if key.is_empty() || key.contains(char::is_whitespace) {
        bail!("that is not a key; nothing was stored");
    }
    Ok(key)
}
