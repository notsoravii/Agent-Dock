use super::App;
use crate::args::{Backup, BackupArgs, BackupCreate, RestoreArgs};
use crate::out::{Cell, Tone, dim};
use agentdock_backup::{Request, Selection, What};
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::path::Path;
use std::process::ExitCode;

pub fn run(app: &App, args: BackupArgs) -> Result<ExitCode> {
    let ctx = app.ctx();
    let out = &app.out;
    match args.action {
        None => return create(app, args.create),
        Some(Backup::List) => {
            let (good, damaged) = agentdock_backup::list(&ctx)?;
            if out.json {
                let rows: Vec<_> = good.iter().map(|m| json!({ "id": m.id, "created": m.created, "kind": m.kind, "title": m.title, "files": m.entries.len(), "includes_secrets": m.includes_secrets })).collect();
                out.value(&json!({ "backups": rows, "damaged": damaged }))?;
            }
            let rows = good
                .iter()
                .map(|m| {
                    [
                        m.id.clone().into(),
                        dim(&m.created),
                        m.kind.clone().into(),
                        m.entries.len().to_string().into(),
                        m.title.clone().into(),
                    ]
                })
                .collect();
            out.table(["ID", "CREATED", "KIND", "ITEMS", "TITLE"], rows);
            damaged.iter().for_each(|d| out.tone(format!("{d}: damaged"), Tone::Bad));
        }
        Some(Backup::Show { id }) => {
            let m = agentdock_backup::load(&ctx, &id)?;
            if out.json {
                out.value(&m)?;
            }
            out.tone(format!("{} · {}", m.id, m.title), Tone::Strong);
            let rows = m
                .entries
                .iter()
                .map(|e| {
                    let what = match &e.what {
                        What::File => "file".into(),
                        What::Dir => "folder".into(),
                        What::Link { target } => format!("link to {}", target.display()),
                        What::Absent => "did not exist".into(),
                    };
                    let secrets = if e.secrets.is_empty() {
                        dim("")
                    } else {
                        Cell(format!("{} secret(s) kept separately", e.secrets.len()), Tone::Warn)
                    };
                    [agentdock_core::tilde(&e.path, &app.env.home).into(), what.into(), secrets]
                })
                .collect();
            out.table(["PATH", "WHAT", ""], rows);
        }
        Some(Backup::Verify { id }) => {
            let ids = match id {
                Some(id) => vec![id],
                None => {
                    let (good, damaged) = agentdock_backup::list(&ctx)?;
                    good.into_iter().map(|m| m.id).chain(damaged).collect()
                }
            };
            let results: Vec<_> = ids.into_iter().map(|id| (agentdock_backup::verify(&ctx, &id), id)).collect();
            if out.json {
                out.value(&results.iter().map(|(r, id)| json!({ "id": id, "ok": r.is_ok(), "error": r.as_ref().err().map(|e| format!("{e:#}")) })).collect::<Vec<_>>())?;
            }
            for (r, id) in &results {
                match r {
                    Ok(()) => out.tone(format!("{id}  intact"), Tone::Good),
                    Err(e) => out.tone(format!("{id}  {e:#}"), Tone::Bad),
                }
            }
            return Ok(if results.iter().all(|(r, _)| r.is_ok()) { ExitCode::SUCCESS } else { ExitCode::FAILURE });
        }
        Some(Backup::Delete { id }) => {
            let m = agentdock_backup::load(&ctx, &id)?;
            delete(app, vec![(m.id, m.title)])?;
        }
        Some(Backup::Prune { keep }) => {
            let old = agentdock_backup::list(&ctx)?.0.into_iter().skip(keep).map(|m| (m.id, m.title)).collect();
            delete(app, old)?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn delete(app: &App, backups: Vec<(String, String)>) -> Result<()> {
    if backups.is_empty() {
        app.out.say("Nothing to delete.");
    }
    backups.iter().for_each(|(id, title)| app.out.say(format!("  {id}  {title}")));
    if !backups.is_empty() && !app.global.dry_run {
        app.agree(&format!("Delete {} backup(s) for good?", backups.len()))?;
        for (id, _) in &backups {
            agentdock_backup::delete(&app.ctx(), id)?;
        }
        app.out.tone("Deleted.", Tone::Good);
    }
    if app.out.json {
        let ids: Vec<&String> = backups.iter().map(|(id, _)| id).collect();
        app.out.value(&json!({ "deleted": !app.global.dry_run, "backups": ids }))?;
    }
    Ok(())
}

fn create(app: &App, args: BackupCreate) -> Result<ExitCode> {
    let inv = app.scan(true);
    let agent = args.agent.as_deref().map(agentdock_adapters::find).transpose()?;
    let selection = Selection {
        agent: agent.map(|a| a.id()),
        skills: args.skills,
        mcp: args.mcp,
        providers: args.providers,
        credential_files: args.credential_files,
    };
    let paths = agentdock_backup::select(&app.env, &inv, selection);
    ensure!(!paths.is_empty(), "there is nothing to back up");
    let mut parts: Vec<&str> = [(args.skills, "skills"), (args.mcp, "MCP servers"), (args.providers, "providers")]
        .iter()
        .filter(|(on, _)| *on)
        .map(|(_, n)| *n)
        .collect();
    if parts.is_empty() {
        parts.push("everything");
    }
    let title = format!("{}{}", parts.join(", "), agent.map_or(String::new(), |a| format!(" of {}", a.name())));
    if app.global.dry_run {
        paths.iter().for_each(|p| app.out.say(inv.show(p)));
        app.out.tone("Dry run: no backup was created.", Tone::Dim);
        if app.out.json {
            app.out.value(&json!({ "created": false, "paths": paths }))?;
        }
        return Ok(ExitCode::SUCCESS);
    }
    if args.include_secrets {
        app.agree("Secrets will be stored in plaintext in the backup. Continue?")?;
    }
    let (m, messages) = agentdock_backup::create(
        &app.ctx(),
        Request {
            kind: "manual",
            title: &title,
            paths: &paths,
            inventory: Some(inv.to_json()),
            include_secrets: args.include_secrets,
        },
    )?;
    if app.out.json {
        app.out.value(&json!({ "created": true, "id": m.id, "items": m.entries.len(), "messages": messages }))?;
    }
    app.out.tone(format!("Backup {} created: {title}, {} item(s).", m.id, m.entries.len()), Tone::Good);
    messages.iter().for_each(|w| app.out.say(format!("  {w}")));
    Ok(ExitCode::SUCCESS)
}

pub fn restore(app: &App, args: RestoreArgs) -> Result<ExitCode> {
    let id = match args.id {
        Some(id) => id,
        None => {
            let last = app.store.operations(100)?.into_iter().find(|o| o.status == "applied" && o.backup.is_some());
            last.and_then(|o| o.backup).context("there is no change to undo")?
        }
    };
    let inv = app.scan(false);
    let agent = args.agent.as_deref().map(agentdock_adapters::find).transpose()?;
    let path = args.path.map(std::path::absolute).transpose()?;
    let select = |p: &Path| {
        let of_agent = agent.is_none_or(|a| {
            inv.agent(a.id()).is_some_and(|a| {
                a.files.iter().any(|f| f.path == p) || a.skill_dirs.iter().any(|d| p.starts_with(&d.path))
            })
        });
        of_agent && path.as_ref().is_none_or(|want| p.starts_with(want))
    };
    app.apply(agentdock_backup::plan_restore(&app.ctx(), &id, &select)?)
}

pub fn history(app: &App, limit: usize) -> Result<ExitCode> {
    let ops = app.store.operations(limit)?;
    if app.out.json {
        app.out.value(&ops.iter().map(|o| json!({ "id": o.id, "at": o.at, "kind": o.kind, "summary": o.summary, "status": o.status, "backup": o.backup, "files": o.files })).collect::<Vec<_>>())?;
    }
    let rows = ops
        .iter()
        .map(|o| {
            let tone = if o.status == "applied" { Tone::Good } else { Tone::Warn };
            [
                dim(&o.at),
                Cell(o.status.clone(), tone),
                o.summary.clone().into(),
                dim(o.backup.clone().unwrap_or_default()),
            ]
        })
        .collect();
    app.out.table(["WHEN", "STATUS", "CHANGE", "BACKUP"], rows);
    Ok(ExitCode::SUCCESS)
}
