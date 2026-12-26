use super::{App, find_all};
use crate::args::Skills;
use crate::out::{Cell, Tone, dim};
use agentdock_connections::in_use;
use agentdock_core::{Inventory, Skill};
use agentdock_skills::*;
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use std::process::ExitCode;

pub fn run(app: &App, cmd: Skills) -> Result<ExitCode> {
    let inv = app.scan(false);
    let ctx = app.ctx();
    match cmd {
        Skills::List { agent, unused } => {
            let agent = agent.map(|a| agentdock_adapters::find(&a)).transpose()?;
            let skills = inv
                .skills
                .iter()
                .filter(|s| agent.is_none_or(|a| s.agents.contains(&a.id())) && !(unused && in_use(&inv, s)))
                .collect();
            list(app, &inv, skills)?;
        }
        Skills::Search { query, source: None } => {
            let q = query.to_lowercase();
            list(
                app,
                &inv,
                inv.skills
                    .iter()
                    .filter(|s| s.name.to_lowercase().contains(&q) || s.description.to_lowercase().contains(&q))
                    .collect(),
            )?;
        }
        Skills::Search { query, source: Some(source) } => {
            let q = query.to_lowercase();
            let found = fetch(&Source::parse(&source)?)?;
            let hits: Vec<_> = found
                .candidates
                .iter()
                .filter(|c| c.name.contains(&q) || c.description.to_lowercase().contains(&q))
                .collect();
            if app.out.json {
                app.out.value(&hits.iter().map(|c| json!({ "name": c.name, "description": c.description, "folder": c.subdir, "problems": c.problems })).collect::<Vec<_>>())?;
            }
            app.out.table(
                ["SKILL", "DESCRIPTION"],
                hits.iter().map(|c| [c.name.clone().into(), dim(short(&c.description))]).collect(),
            );
            if let Some(first) = hits.first() {
                app.out.say("");
                app.out.say(format!("Install with: agentdock skills install {source} --skill {}", first.name));
            }
        }
        Skills::Inspect { name } => inspect(app, &inv, &name)?,
        Skills::Install { source, skill, targets } => {
            let fetched = fetch(&Source::parse(&source)?)?;
            let names = || fetched.candidates.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(", ");
            let pick = match (&skill, fetched.candidates.as_slice()) {
                (Some(want), all) => all
                    .iter()
                    .find(|c| c.name == *want)
                    .with_context(|| format!("there is no `{want}` there; it has: {}", names()))?,
                (None, [one]) => one,
                (None, _) => bail!("several skills were found; choose one with --skill: {}", names()),
            };
            return app.apply(plan_install(
                &ctx,
                &inv,
                &fetched,
                pick,
                &find_all(&targets.agents)?,
                targets.place.scope(),
            )?);
        }
        Skills::Connect { name, targets } => {
            return app.apply(plan_connect(&ctx, &inv, &name, &find_all(&targets.agents)?, targets.place.scope())?);
        }
        Skills::Disconnect { name, agent, shared } => {
            return app.apply(plan_disconnect(&ctx, &inv, &name, agentdock_adapters::find(&agent)?, shared)?);
        }
        Skills::Remove { name, shared } => {
            let removal = plan_remove(&inv, &name)?;
            app.agree_shared(&removal.agents, shared, &name)?;
            return app.apply(removal.plan);
        }
        Skills::Update { name, check: true } => {
            let results = check_updates(&ctx, name.as_deref())?;
            if app.out.json {
                app.out.value(&results.iter().map(|(r, s)| json!({ "name": r.name, "path": r.path, "source": r.source, "update": s.as_ref().ok(), "error": s.as_ref().err() })).collect::<Vec<_>>())?;
            }
            let rows = results
                .iter()
                .map(|(r, s)| {
                    let state = match s {
                        Ok(true) => Cell("update available".into(), Tone::Warn),
                        Ok(false) => Cell("current".into(), Tone::Good),
                        Err(e) => Cell(format!("unknown: {e}"), Tone::Bad),
                    };
                    [r.name.clone().into(), state, dim(inv.show(std::path::Path::new(&r.path)))]
                })
                .collect();
            app.out.table(["SKILL", "STATE", "PLACE"], rows);
        }
        Skills::Update { name, check: false } => return app.apply(plan_update(&ctx, &inv, name.as_deref())?),
    }
    Ok(ExitCode::SUCCESS)
}

fn list(app: &App, inv: &Inventory, skills: Vec<&Skill>) -> Result<()> {
    if app.out.json {
        return app.out.value(&skills);
    }
    let rows = skills
        .iter()
        .map(|s| {
            let state = match (s.problems.is_empty(), in_use(inv, s)) {
                (false, _) => Cell("invalid".into(), Tone::Bad),
                (_, false) => Cell("not connected".into(), Tone::Warn),
                _ => Cell("ok".into(), Tone::Good),
            };
            [
                s.name.clone().into(),
                s.scope.to_string().into(),
                state,
                s.agents.join(", ").into(),
                dim(inv.show(&s.path)),
            ]
        })
        .collect();
    app.out.table(["SKILL", "SCOPE", "STATE", "AGENTS", "PLACE"], rows);
    Ok(())
}

fn inspect(app: &App, inv: &Inventory, name: &str) -> Result<()> {
    let hits: Vec<&Skill> = inv.skills.iter().filter(|s| s.name == name).collect();
    ensure!(!hits.is_empty(), "there is no skill called `{name}`");
    let usable: Vec<_> = agentdock_adapters::all().iter().map(|a| (a.id(), usable_by(*a, hits[0]))).collect();
    let records = app.store.skills()?;
    let origin =
        hits.iter().find_map(|s| records.iter().find(|r| s.path.to_string_lossy() == r.path && !r.source.is_empty()));
    if app.out.json {
        return app.out.value(&json!({
            "places": hits,
            "coverage": agentdock_connections::skill_coverage(inv, name),
            "compatibility": usable.iter().map(|(a, r)| json!({ "agent": a, "ok": r.is_ok(), "reason": r.as_ref().err() })).collect::<Vec<_>>(),
            "installed_from": origin.map(|r| json!({ "source": r.source, "folder": r.subdir, "revision": r.revision })),
        }));
    }
    app.out.tone(name, Tone::Strong);
    app.out.say(&hits[0].description);
    if let Some(r) = origin {
        app.out.say(format!(
            "Installed from {} {}",
            r.source,
            r.revision.as_deref().map_or("", |v| &v[..v.len().min(10)])
        ));
    }
    app.out.heading("Places");
    for s in &hits {
        let link = if s.linked { format!(" → {}", inv.show(&s.real_path)) } else { String::new() };
        app.out.say(format!(
            "  {}{link}  ({})",
            inv.show(&s.path),
            if s.agents.is_empty() { "library".into() } else { s.agents.join(", ") }
        ));
        for p in &s.problems {
            app.out.tone(format!("    {p}"), Tone::Bad);
        }
    }
    app.out.heading("Agents");
    let coverage = agentdock_connections::skill_coverage(inv, name);
    let rows = usable
        .into_iter()
        .map(|(a, r)| {
            let state = match r {
                _ if coverage.have.contains(&a) => Cell("connected".into(), Tone::Good),
                Ok(()) => "can use it".into(),
                Err(e) => dim(e),
            };
            [a.into(), state]
        })
        .collect();
    app.out.table(["AGENT", "STATE"], rows);
    Ok(())
}

fn short(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= 100 { line } else { line.chars().take(99).chain(['…']).collect() }
}
