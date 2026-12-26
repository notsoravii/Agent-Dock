use super::App;
use crate::out::{Cell, Tone, dim};
use agentdock_audit::{Finding, Risk};
use agentdock_core::{CredStatus, FileStatus};
use agentdock_credentials::SecretStore;
use anyhow::Result;
use serde_json::json;
use std::process::ExitCode;

pub fn scan(app: &mut App) -> Result<ExitCode> {
    let inv = app.scan(true);
    let delta = app.store.track(&inv)?;
    if app.out.json {
        let mut value = inv.to_json();
        value["changes"] = json!({ "added": delta.added, "gone": delta.gone });
        app.out.value(&value)?;
        return Ok(ExitCode::SUCCESS);
    }
    summary(app, &inv);
    for (mark, tone, items) in [("+", Tone::Good, &delta.added), ("-", Tone::Bad, &delta.gone)] {
        if !items.is_empty() {
            app.out.heading(if mark == "+" { "New since the last scan" } else { "Gone since the last scan" });
        }
        for item in items {
            app.out.tone(format!("  {mark} {item}"), tone);
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn summary(app: &App, inv: &agentdock_core::Inventory) {
    let rows = inv
        .agents
        .iter()
        .filter(|a| a.installed)
        .map(|a| {
            [
                a.name.into(),
                a.version.clone().map_or(dim("unknown"), Cell::from),
                inv.skills.iter().filter(|s| s.agents.contains(&a.id)).count().to_string().into(),
                a.mcp.len().to_string().into(),
                a.providers.len().to_string().into(),
            ]
        })
        .collect::<Vec<_>>();
    if rows.is_empty() {
        app.out.say("No supported agent was found. See `agentdock agents list`.");
    } else {
        app.out.table(["AGENT", "VERSION", "SKILLS", "MCP", "PROVIDERS"], rows);
    }
}

pub fn status(app: &App) -> Result<ExitCode> {
    let inv = app.scan(true);
    let findings = agentdock_audit::audit(&app.env, &inv, &app.store)?;
    // One unset variable is one missing credential, however many agents use it.
    let mut missing: Vec<_> = inv
        .credentials
        .iter()
        .filter(|c| c.status == CredStatus::Missing)
        .map(|c| if c.name == "—" { (c.agent, &c.owner) } else { ("", &c.name) })
        .collect();
    missing.sort();
    missing.dedup();
    let missing = missing.len();
    let broken = inv.files().iter().filter(|f| f.status != FileStatus::Ok).count();
    let servers = agentdock_connections::groups(&inv).len();
    let mut providers: Vec<&str> =
        inv.providers().map(|p| if p.kind == "custom" { p.id.as_str() } else { p.kind.as_str() }).collect();
    providers.sort();
    providers.dedup();
    let mut skills: Vec<_> = inv.skills.iter().map(|s| &s.real_path).collect();
    skills.sort();
    skills.dedup();
    let count = |risk| findings.iter().filter(|f| f.risk == risk).count();
    if app.out.json {
        app.out.value(&json!({
            "project": inv.project,
            "agents": inv.installed().map(|a| json!({ "id": a.id, "name": a.name, "version": a.version })).collect::<Vec<_>>(),
            "skills": skills.len(),
            "mcp_servers": servers,
            "providers": providers,
            "missing_credentials": missing,
            "broken_configs": broken,
            "duplicates": agentdock_connections::duplicates(&inv).len(),
            "findings": { "high": count(Risk::High), "medium": count(Risk::Medium), "low": count(Risk::Low) },
        }))?;
        return Ok(ExitCode::SUCCESS);
    }
    summary(app, &inv);
    app.out.say("");
    app.out.say(format!("Skills {}  ·  MCP servers {servers}  ·  Providers {}", skills.len(), providers.len()));
    let line =
        |label: &str, n: usize| app.out.tone(format!("{label} {n}"), if n == 0 { Tone::Dim } else { Tone::Warn });
    line("Missing credentials", missing);
    line("Broken configuration files", broken);
    line("Duplicates", agentdock_connections::duplicates(&inv).len());
    app.out.say(format!(
        "Findings: {} high, {} medium, {} low (agentdock audit)",
        count(Risk::High),
        count(Risk::Medium),
        count(Risk::Low)
    ));
    Ok(ExitCode::SUCCESS)
}

pub fn audit(app: &App) -> Result<ExitCode> {
    let inv = app.scan(false);
    let findings = agentdock_audit::audit(&app.env, &inv, &app.store)?;
    if app.out.json {
        app.out.value(&findings)?;
        return Ok(ExitCode::SUCCESS);
    }
    if findings.is_empty() {
        app.out.tone("No problems found.", Tone::Good);
    }
    for f in &findings {
        show(app, f, &inv);
    }
    Ok(ExitCode::SUCCESS)
}

fn show(app: &App, f: &Finding, inv: &agentdock_core::Inventory) {
    let tone = match f.risk {
        Risk::High => Tone::Bad,
        Risk::Medium => Tone::Warn,
        Risk::Low => Tone::Dim,
    };
    app.out.tone(format!("{} · {}", f.risk.to_string().to_uppercase(), f.problem), tone);
    app.out.say(format!("  evidence  {}", f.evidence));
    if !f.agents.is_empty() {
        app.out.say(format!("  affects   {}", f.agents.join(", ")));
    }
    if let Some(file) = &f.file {
        app.out.say(format!("  file      {}", inv.show(file)));
    }
    app.out.say(format!("  fix       {}", f.fix));
    app.out.say(format!("  changes   {}", f.changes));
    if let Some(command) = &f.command {
        app.out.say(format!("  run       {command}"));
    }
    app.out.say("");
}

/// Checks of AgentDock's own footing; `audit` is about the agents.
pub fn doctor(app: &App) -> Result<ExitCode> {
    let mut checks: Vec<(&str, Result<String, String>, bool)> = vec![];
    let data = &app.env.data_dir;
    let writable = tempfile_in(data)
        .map(|()| data.display().to_string())
        .map_err(|e| format!("{} is not writable: {e}", data.display()));
    checks.push(("data folder", writable, true));
    checks.push((
        "history database",
        app.store.operations(1).map(|_| "readable".into()).map_err(|e| e.to_string()),
        true,
    ));
    checks.push(("credential store", keychain(&*app.secrets), false));
    let git = app.env.find_binary("git").map(|p| p.display().to_string());
    checks.push(("git", git.ok_or("not found; skills can only be installed from folders".into()), false));
    let links = agentdock_backup::can_link(data);
    checks.push((
        "folder links",
        if links {
            Ok("available".into())
        } else {
            Err("not permitted (on Windows, turn on Developer Mode); skills are copied instead".into())
        },
        false,
    ));
    let (backups, damaged) = agentdock_backup::list(&app.ctx())?;
    let bad: Vec<String> = backups
        .iter()
        .filter(|b| agentdock_backup::verify(&app.ctx(), &b.id).is_err())
        .map(|b| b.id.clone())
        .chain(damaged)
        .collect();
    checks.push((
        "backups",
        if bad.is_empty() {
            Ok(if backups.is_empty() { "none yet".into() } else { format!("{} intact", backups.len()) })
        } else {
            Err(format!("damaged: {}", bad.join(", ")))
        },
        true,
    ));
    let stuck = app
        .store
        .operations(200)?
        .iter()
        .filter(|o| matches!(o.status.as_str(), "started" | "rollback incomplete"))
        .count();
    checks.push((
        "past changes",
        if stuck == 0 {
            Ok("all completed".into())
        } else {
            Err(format!("{stuck} interrupted; see `agentdock audit`"))
        },
        true,
    ));
    let inv = app.scan(false);
    let broken: Vec<String> =
        inv.files().iter().filter(|f| f.status != FileStatus::Ok).map(|f| inv.show(&f.path)).collect();
    checks.push((
        "agent configuration",
        if broken.is_empty() {
            Ok(format!("{} file(s) readable", inv.files().len()))
        } else {
            Err(format!("broken: {}", broken.join(", ")))
        },
        true,
    ));

    let failed = checks.iter().any(|(_, r, essential)| *essential && r.is_err());
    if app.out.json {
        let rows: Vec<_> = checks
            .iter()
            .map(|(name, r, essential)| json!({ "check": name, "ok": r.is_ok(), "essential": essential, "detail": r.as_ref().unwrap_or_else(|e| e) }))
            .collect();
        app.out.value(&json!({ "ok": !failed, "version": env!("CARGO_PKG_VERSION"), "checks": rows }))?;
    } else {
        let rows = checks
            .into_iter()
            .map(|(name, r, essential)| {
                let state = match (&r, essential) {
                    (Ok(_), _) => Cell("ok".into(), Tone::Good),
                    (Err(_), true) => Cell("problem".into(), Tone::Bad),
                    (Err(_), false) => Cell("limited".into(), Tone::Warn),
                };
                [name.into(), state, r.unwrap_or_else(|e| e).into()]
            })
            .collect();
        app.out.table(["CHECK", "STATE", "DETAIL"], rows);
    }
    Ok(if failed { ExitCode::FAILURE } else { ExitCode::SUCCESS })
}

fn tempfile_in(dir: &std::path::Path) -> std::io::Result<()> {
    let probe = dir.join(format!(".probe-{}", std::process::id()));
    std::fs::write(&probe, b"")?;
    std::fs::remove_file(&probe)
}

/// Store, read back and delete a harmless value.
fn keychain(store: &dyn SecretStore) -> Result<String, String> {
    let test = || -> Result<bool> {
        store.set("doctor", "probe")?;
        let same = store.get("doctor")?.as_deref() == Some("probe");
        store.delete("doctor")?;
        Ok(same)
    };
    match test() {
        Ok(true) => Ok(store.name().into()),
        Ok(false) => Err(format!("{} does not return what was stored", store.name())),
        Err(e) => Err(format!("{e:#}; keys cannot be stored and backups omit secrets")),
    }
}
