use super::App;
use crate::args::MapArgs;
use crate::out::{Cell, Tone, dim};
use agentdock_connections::{Edge, Kind, Map, duplicates, groups, removable, skill_coverage};
use anyhow::{Result, ensure};
use serde_json::json;
use std::process::ExitCode;

pub fn run(app: &App, args: MapArgs) -> Result<ExitCode> {
    let inv = app.scan(false);
    let out = &app.out;
    if args.shared {
        let shared: Vec<_> =
            groups(&inv).into_iter().filter(|g| g.members.iter().any(|m| m.agent != g.members[0].agent)).collect();
        if out.json {
            let rows: Vec<_> = shared.iter().map(|g| json!({ "server": g.label, "places": g.members.iter().map(|m| json!({ "agent": m.agent, "name": m.name, "file": m.file })).collect::<Vec<_>>() })).collect();
            out.value(&rows)?;
        }
        let rows = shared
            .iter()
            .flat_map(|g| g.members.iter().map(|m| [g.label.clone().into(), m.agent.into(), dim(inv.show(&m.file))]))
            .collect();
        out.table(["SERVER", "AGENT", "FILE"], rows);
    } else if args.duplicates {
        let dups = duplicates(&inv);
        if out.json {
            out.value(&dups)?;
        }
        let rows = dups
            .iter()
            .map(|d| {
                let places: Vec<String> = d.places.iter().map(|p| inv.show(p)).collect();
                [
                    kind(d.kind).into(),
                    d.name.clone().into(),
                    d.agent.into(),
                    if d.differ { Cell("differ".into(), Tone::Warn) } else { "identical".into() },
                    dim(places.join(", ")),
                ]
            })
            .collect();
        out.table(["KIND", "NAME", "AGENT", "COPIES", "PLACES"], rows);
    } else if args.removable {
        let spare = removable(&inv);
        if out.json {
            out.value(&spare)?;
        }
        out.table(
            ["KIND", "NAME", "REASON", "PLACE"],
            spare
                .iter()
                .map(|r| [kind(r.kind).into(), r.name.clone().into(), r.why.clone().into(), dim(inv.show(&r.path))])
                .collect(),
        );
    } else {
        let map = Map::build(&inv);
        let edges: Vec<&Edge> = match &args.name {
            Some(name) => map.around(name),
            None => map.edges.iter().collect(),
        };
        if let Some(name) = &args.name {
            ensure!(!edges.is_empty(), "nothing called `{name}` is connected to anything");
        }
        let edges: Vec<&Edge> = edges.into_iter().filter(|e| !args.broken || e.broken.is_some()).collect();
        if out.json {
            let mut value = if args.name.is_some() || args.broken { json!({ "edges": edges }) } else { map.to_json() };
            if let Some(name) = args.name.as_ref().filter(|n| inv.skills.iter().any(|s| s.name == **n)) {
                value["coverage"] = json!(skill_coverage(&inv, name));
            }
            out.value(&value)?;
        }
        let rows = edges
            .iter()
            .filter(|e| args.name.is_some() || args.broken || e.relation != "reads")
            .map(|e| {
                let relation = match &e.broken {
                    Some(why) => Cell(format!("{} ({why})", e.relation), Tone::Warn),
                    None => e.relation.into(),
                };
                [map.label(&e.from).into(), relation, map.label(&e.to).into(), dim(inv.locate(&e.file, &e.pointer))]
            })
            .collect();
        out.table(["SOURCE", "RELATION", "TARGET", "DEFINED IN"], rows);
        if let Some(name) = args.name.as_ref().filter(|n| inv.skills.iter().any(|s| s.name == **n)) {
            let coverage = skill_coverage(&inv, name);
            if !coverage.missing.is_empty() {
                out.say("");
                out.say(format!("Not connected: {}", coverage.missing.join(", ")));
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn kind(kind: Kind) -> &'static str {
    match kind {
        Kind::Mcp => "mcp",
        Kind::Skill => "skill",
        _ => "other",
    }
}
