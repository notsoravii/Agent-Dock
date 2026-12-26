use super::App;
use crate::args::Agents;
use crate::out::{Cell, Tone, dim};
use agentdock_core::{Cap, FileStatus, Scope, Support};
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::path::PathBuf;
use std::process::ExitCode;

fn support(cap: Cap) -> Cell {
    let tone = match cap.support {
        Support::Supported => Tone::Good,
        Support::Partial | Support::ReadOnly => Tone::Warn,
        Support::Unsupported => Tone::Dim,
    };
    Cell(cap.support.to_string(), tone)
}

pub fn run(app: &App, cmd: Agents) -> Result<ExitCode> {
    let out = &app.out;
    match cmd {
        Agents::List => {
            let inv = app.scan(true);
            if out.json {
                out.value(&inv.agents.iter().map(|a| a.to_json()).collect::<Vec<_>>())?;
            }
            let rows = inv
                .agents
                .iter()
                .map(|a| {
                    let state = if a.installed {
                        Cell("installed".into(), Tone::Good)
                    } else if a.evidence.is_empty() {
                        dim("not found")
                    } else {
                        Cell("leftovers".into(), Tone::Warn)
                    };
                    [
                        a.id.into(),
                        a.name.into(),
                        state,
                        a.version.clone().map_or(dim("—"), Cell::from),
                        dim(a.evidence.first().cloned().unwrap_or_default()),
                    ]
                })
                .collect();
            out.table(["ID", "AGENT", "STATE", "VERSION", "EVIDENCE"], rows);
        }
        Agents::Matrix => {
            let all = agentdock_adapters::all();
            if out.json {
                out.value(
                    &all.iter()
                        .map(|a| json!({ "id": a.id(), "name": a.name(), "capabilities": a.capabilities() }))
                        .collect::<Vec<_>>(),
                )?;
            }
            let caps = |a: &dyn agentdock_adapters::Adapter| {
                let c = a.capabilities();
                [
                    ("detection", c.detection),
                    ("version", c.version),
                    ("skills", c.skills),
                    ("MCP", c.mcp),
                    ("providers", c.providers),
                    ("credentials", c.credentials),
                ]
            };
            let rows = all
                .iter()
                .map(|a| {
                    let [d, v, s, m, p, c] = caps(*a).map(|(_, cap)| support(cap));
                    [a.name().into(), d, v, s, m, p, c]
                })
                .collect();
            out.table(["AGENT", "DETECTION", "VERSION", "SKILLS", "MCP", "PROVIDERS", "CREDENTIALS"], rows);
            out.heading("Limitations");
            for a in all {
                for (what, cap) in caps(*a).into_iter().filter(|(_, c)| !c.note.is_empty()) {
                    out.say(format!("  {}, {what}: {}", a.name(), cap.note));
                }
            }
        }
        Agents::Inspect { agent } => {
            let adapter = agentdock_adapters::find(&agent)?;
            let inv = app.scan(true);
            let a = inv.agent(adapter.id()).context("agent was not scanned")?;
            let target = |scope| adapter.mcp_file(&app.env, scope).map(|p| inv.show(&p));
            if out.json {
                let mut value = a.to_json();
                value["skills"] = json!(inv.skills.iter().filter(|s| s.agents.contains(&a.id)).collect::<Vec<_>>());
                value["credentials"] = json!(inv.credentials.iter().filter(|c| c.agent == a.id).collect::<Vec<_>>());
                value["mcp_written_to"] = json!({ "global": adapter.mcp_file(&app.env, Scope::Global), "project": adapter.mcp_file(&app.env, Scope::Project) });
                out.value(&value)?;
                return Ok(ExitCode::SUCCESS);
            }
            out.tone(format!("{} {}", a.name, a.version.as_deref().unwrap_or("")), Tone::Strong);
            if !a.installed {
                out.tone("Not installed.", Tone::Warn);
            }
            for e in &a.evidence {
                out.say(format!("  {e}"));
            }
            out.heading("Configuration files");
            files_table(app, a.files.iter().collect(), &inv);
            out.heading("Skill folders");
            for d in &a.skill_dirs {
                let n = inv.skills.iter().filter(|s| s.path.parent() == Some(&d.path)).count();
                out.say(format!(
                    "  {}  {n} skill(s){}",
                    inv.show(&d.path),
                    if d.preferred { ", new skills go here" } else { "" }
                ));
            }
            out.heading("MCP servers");
            out.table(
                ["NAME", "TRANSPORT", "ENDPOINT", "FILE"],
                a.mcp
                    .iter()
                    .map(|m| {
                        [
                            m.name.clone().into(),
                            m.transport.kind().into(),
                            m.transport.summary().into(),
                            dim(inv.show(&m.file)),
                        ]
                    })
                    .collect(),
            );
            for (scope, path) in [("globally", target(Scope::Global)), ("in a project", target(Scope::Project))] {
                if let Some(path) = path {
                    out.tone(format!("  New servers added {scope} go to {path}"), Tone::Dim);
                }
            }
            out.heading("Providers");
            let rows = a
                .providers
                .iter()
                .map(|p| {
                    [
                        p.id.clone().into(),
                        if p.active { Cell("active".into(), Tone::Good) } else { dim("") },
                        p.credential.describe().into(),
                        p.models.join(", ").into(),
                        dim(inv.show(&p.file)),
                    ]
                })
                .collect();
            out.table(["PROVIDER", "", "CREDENTIAL", "MODELS", "FILE"], rows);
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn files_table(app: &App, files: Vec<&agentdock_core::ConfigFile>, inv: &agentdock_core::Inventory) {
    let rows = files
        .into_iter()
        .map(|f| {
            let state = match &f.status {
                FileStatus::Ok => Cell("ok".into(), Tone::Good),
                FileStatus::Missing => dim("absent"),
                FileStatus::Malformed(e) => Cell(format!("malformed: {e}"), Tone::Bad),
                FileStatus::Unreadable(e) => Cell(format!("unreadable: {e}"), Tone::Bad),
            };
            [f.agent.into(), f.scope.to_string().into(), inv.show(&f.path).into(), state]
        })
        .collect();
    app.out.table(["AGENT", "SCOPE", "FILE", "STATE"], rows);
}

pub fn files(app: &App) -> Result<ExitCode> {
    let inv = app.scan(false);
    if app.out.json {
        app.out.value(&inv.agents.iter().flat_map(|a| &a.files).collect::<Vec<_>>())?;
    }
    files_table(app, inv.agents.iter().flat_map(|a| &a.files).collect(), &inv);
    Ok(ExitCode::SUCCESS)
}

pub fn validate(app: &App) -> Result<ExitCode> {
    let inv = app.scan(false);
    let files = inv.files();
    let bad = files.iter().filter(|f| f.status != FileStatus::Ok).count();
    if app.out.json {
        app.out.value(&json!({ "ok": bad == 0, "files": files }))?;
    }
    files_table(app, files.clone(), &inv);
    app.out.say("");
    app.out.say(format!("{} file(s), {bad} with problems", files.len()));
    Ok(if bad == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE })
}

pub fn export(app: &App, output: Option<PathBuf>) -> Result<ExitCode> {
    let Some(path) = output else {
        app.out.value(&app.scan(true).to_json())?;
        return Ok(ExitCode::SUCCESS);
    };
    if app.global.dry_run {
        ensure!(std::fs::symlink_metadata(&path).is_err(), "cannot create {}: it already exists", path.display());
        app.out.say(format!("Would write {} (secrets are masked)", path.display()));
        app.out.tone("Dry run: nothing was written.", Tone::Dim);
        if app.out.json {
            app.out.value(&json!({ "written": null }))?;
        }
        return Ok(ExitCode::SUCCESS);
    }
    // Never replaces: the path may be one of the files we manage.
    let mut file = std::fs::File::create_new(&path).with_context(|| format!("cannot create {}", path.display()))?;
    let text = serde_json::to_string_pretty(&app.scan(true).to_json())?;
    std::io::Write::write_all(&mut file, text.as_bytes())?;
    app.out.say(format!("Wrote {} (secrets are masked)", path.display()));
    if app.out.json {
        app.out.value(&json!({ "written": path }))?;
    }
    Ok(ExitCode::SUCCESS)
}
