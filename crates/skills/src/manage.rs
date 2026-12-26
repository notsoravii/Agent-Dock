//! Plans for installing, connecting, disconnecting, removing and updating.

use crate::source::{Candidate, Fetched, Source, fetch};
use crate::{check_name, library};
use agentdock_adapters::Adapter;
use agentdock_backup::{Change, Ctx, Plan, TreeFile, can_link, hash_tree, read_tree};
use agentdock_core::{Env, Inventory, Scope, Skill, Support};
use agentdock_storage::SkillRecord;
use anyhow::{Context, Result, bail, ensure};
use std::path::{Path, PathBuf};

type Agents<'a> = &'a [&'static dyn Adapter];

/// Whether an agent can load this skill, and if not, why.
pub fn usable_by(adapter: &dyn Adapter, skill: &Skill) -> Result<(), String> {
    let cap = adapter.capabilities().skills;
    if cap.support == Support::Unsupported {
        return Err(cap.note.into());
    }
    match skill.problems.first() {
        Some(problem) => Err(problem.clone()),
        None => Ok(()),
    }
}

/// Where this agent wants new skills.
fn home_for(env: &Env, adapter: &dyn Adapter, scope: Scope) -> Result<PathBuf> {
    let cap = adapter.capabilities().skills;
    ensure!(cap.support != Support::Unsupported, "{}", cap.note);
    ensure!(scope == Scope::Global || env.project.is_some(), "you are not inside a project");
    let dir = adapter.skill_dirs(env).into_iter().find(|d| d.scope == scope && d.preferred);
    Ok(dir.with_context(|| format!("{} has no {scope} skill directory", adapter.name()))?.path)
}

/// Installed agents, other than those asked for, that will also see `dir`.
fn bystanders(inv: &Inventory, dir: &Path, chosen: Agents) -> Vec<&'static str> {
    inv.installed()
        .filter(|a| a.skill_dirs.iter().any(|d| d.path == dir) && !chosen.iter().any(|c| c.id() == a.id))
        .map(|a| a.name)
        .collect()
}

pub fn plan_install(
    ctx: &Ctx,
    inv: &Inventory,
    fetched: &Fetched,
    pick: &Candidate,
    agents: Agents,
    scope: Scope,
) -> Result<Plan> {
    check_name(&pick.name)?;
    let mut plan = Plan::new("skill", format!("install skill {}", pick.name));
    plan.warnings.extend(pick.problems.iter().cloned());
    let scripts = pick
        .files
        .iter()
        .filter(|f| f.executable || [".sh", ".py", ".js", ".ps1", ".bat", ".cmd"].iter().any(|e| f.rel.ends_with(e)))
        .count();
    if scripts > 0 {
        plan.warnings
            .push(format!("contains {scripts} script(s) that an agent may run; read them before you trust this skill"));
    }
    let record = |path: &Path| SkillRecord {
        path: path.to_string_lossy().into_owned(),
        name: pick.name.clone(),
        source: fetched.source.label(),
        subdir: pick.subdir.clone(),
        revision: fetched.revision.clone(),
        hash: hash_tree(&pick.files),
        available: None,
    };
    let create = |plan: &mut Plan, to: PathBuf| {
        plan.remember.push(record(&to));
        plan.changes.push(Change::Tree { to, files: pick.files.clone(), from: fetched.source.label() });
    };

    if scope == Scope::Project {
        // Project skills are committed, so each agent gets real files.
        ensure!(!agents.is_empty(), "choose which agents get this project skill with --agent");
        for dir in unique_dirs(ctx.env, agents, scope)? {
            free(inv, &dir.join(&pick.name), &pick.name)?;
            note_bystanders(&mut plan, inv, &dir, agents);
            create(&mut plan, dir.join(&pick.name));
        }
        return Ok(plan);
    }
    let home = library(ctx.env).join(&pick.name);
    free(inv, &home, &pick.name)?;
    create(&mut plan, home.clone());
    if agents.is_empty() {
        plan.notes
            .push(format!("Installed but not connected. Next: agentdock skills connect {} --agent <agent>", pick.name));
    }
    place(ctx, inv, &mut plan, &pick.name, &home, &pick.files, agents)?;
    Ok(plan)
}

/// Make a skill that already exists on this machine available to more agents.
pub fn plan_connect(ctx: &Ctx, inv: &Inventory, name: &str, agents: Agents, scope: Scope) -> Result<Plan> {
    ensure!(!agents.is_empty(), "choose at least one agent with --agent");
    let skill = pick_one(inv, name)?;
    check_name(&skill.name)?;
    let mut plan = Plan::new("skill", format!("connect skill {}", skill.name));
    let mut wanted: Vec<&'static dyn Adapter> = vec![];
    for adapter in agents {
        usable_by(*adapter, skill)
            .map_err(|why| anyhow::anyhow!("{} cannot use {}: {why}", adapter.name(), skill.name))?;
        let already =
            inv.skills.iter().find(|s| s.name == skill.name && s.agents.contains(&adapter.id()) && s.scope == scope);
        match already {
            Some(s) if s.real_path == skill.real_path || (!s.hash.is_empty() && s.hash == skill.hash) => {
                plan.notes.push(format!("{} already loads it from {}", adapter.name(), inv.show(&s.path)))
            }
            Some(s) => {
                bail!("{} already has a different skill called {} at {}", adapter.name(), s.name, inv.show(&s.path))
            }
            None => wanted.push(*adapter),
        }
    }
    let (files, links) = read_tree(&skill.real_path)?;
    if !links.is_empty() {
        plan.warnings.push(format!("not copied with the skill: {}", links.join(", ")));
    }
    if scope == Scope::Project {
        for dir in unique_dirs(ctx.env, &wanted, scope)? {
            free(inv, &dir.join(&skill.name), &skill.name)?;
            note_bystanders(&mut plan, inv, &dir, &wanted);
            plan.changes.push(Change::Tree {
                to: dir.join(&skill.name),
                files: files.clone(),
                from: inv.show(&skill.real_path),
            });
        }
    } else {
        // Spelled as in its own record, so that updates find it.
        let origin = if skill.linked { &skill.real_path } else { &skill.path };
        place(ctx, inv, &mut plan, &skill.name, origin, &files, &wanted)?;
    }
    Ok(plan)
}

/// Link, or copy where links are not documented to work, into each agent's
/// global directory.
fn place(
    ctx: &Ctx,
    inv: &Inventory,
    plan: &mut Plan,
    name: &str,
    origin: &Path,
    files: &[TreeFile],
    agents: Agents,
) -> Result<()> {
    let mut linkable = None;
    for dir in unique_dirs(ctx.env, agents, Scope::Global)? {
        let target = dir.join(name);
        free(inv, &target, name)?;
        note_bystanders(plan, inv, &dir, agents);
        // A shared directory is only linked if everyone who asked follows links.
        let mut here = agents.iter().filter(|a| a.skill_dirs(ctx.env).iter().any(|d| d.path == dir));
        let follows = here.all(|a| a.follows_skill_links());
        if follows && *linkable.get_or_insert_with(|| can_link(&ctx.env.data_dir)) {
            plan.changes.push(Change::Link { target: origin.into(), link: target });
        } else {
            plan.remember.push(SkillRecord {
                path: target.to_string_lossy().into_owned(),
                name: name.into(),
                source: origin.display().to_string(),
                subdir: String::new(),
                revision: None,
                hash: hash_tree(files),
                available: None,
            });
            plan.changes.push(Change::Tree { to: target, files: files.to_vec(), from: inv.show(origin) });
        }
    }
    Ok(())
}

fn unique_dirs(env: &Env, agents: Agents, scope: Scope) -> Result<Vec<PathBuf>> {
    let mut out: Vec<PathBuf> = vec![];
    for adapter in agents {
        let dir = home_for(env, *adapter, scope)?;
        if !out.contains(&dir) {
            out.push(dir);
        }
    }
    // An agent that also reads another chosen directory would see two copies.
    for i in (0..out.len()).rev() {
        let mut owners = agents
            .iter()
            .map(|a| a.skill_dirs(env))
            .filter(|dirs| dirs.iter().any(|d| d.preferred && d.path == out[i]));
        if owners.all(|dirs| dirs.iter().any(|d| d.path != out[i] && out.contains(&d.path))) {
            out.remove(i);
        }
    }
    Ok(out)
}

fn note_bystanders(plan: &mut Plan, inv: &Inventory, dir: &Path, chosen: Agents) {
    let others = bystanders(inv, dir, chosen);
    if !others.is_empty() {
        plan.notes.push(format!("{} is shared: {} will also load this skill.", inv.show(dir), others.join(", ")));
    }
}

fn free(inv: &Inventory, path: &Path, name: &str) -> Result<()> {
    ensure!(
        std::fs::symlink_metadata(path).is_err(),
        "{} already exists; use `agentdock skills update {name}` or remove it first",
        inv.show(path)
    );
    Ok(())
}

/// All places a skill of this name (or at this path) exists.
fn matching<'a>(inv: &'a Inventory, name: &str) -> Result<Vec<&'a Skill>> {
    let hits: Vec<&Skill> = inv.skills.iter().filter(|s| s.name == name || s.path == Path::new(name)).collect();
    ensure!(!hits.is_empty(), "there is no skill called `{name}`; see `agentdock skills list`");
    Ok(hits)
}

fn pick_one<'a>(inv: &'a Inventory, name: &str) -> Result<&'a Skill> {
    let hits = matching(inv, name)?;
    let first = *hits.iter().find(|s| !s.linked).unwrap_or(&hits[0]);
    if let Some(other) =
        hits.iter().find(|s| s.real_path != first.real_path && (s.hash != first.hash || s.hash.is_empty()))
    {
        bail!(
            "there are different skills called `{name}`; give the full path of the one you mean:\n  {}\n  {}",
            first.path.display(),
            other.path.display()
        );
    }
    Ok(first)
}

/// Stop one agent from loading a skill. The last real copy is moved to the
/// library, never destroyed.
pub fn plan_disconnect(ctx: &Ctx, inv: &Inventory, name: &str, adapter: &dyn Adapter, shared_ok: bool) -> Result<Plan> {
    let hits = matching(inv, name)?;
    let here: Vec<&Skill> = hits.iter().copied().filter(|s| s.agents.contains(&adapter.id())).collect();
    ensure!(!here.is_empty(), "{} does not load `{name}`", adapter.name());
    let mut plan = Plan::new("skill", format!("disconnect skill {name} from {}", adapter.name()));
    for skill in &here {
        let others: Vec<&str> = skill.agents.iter().filter(|a| **a != adapter.id()).copied().collect();
        if !others.is_empty() {
            ensure!(
                shared_ok,
                "{} is in a directory that {} also load; pass --shared to disconnect all of them",
                inv.show(&skill.path),
                others.join(", ")
            );
            plan.warnings.push(format!("{} will also lose this skill", others.join(", ")));
        }
        let survives =
            inv.skills.iter().any(|s| s.real_path == skill.real_path && !here.iter().any(|h| h.path == s.path))
                || skill.linked
                || hits
                    .iter()
                    .any(|s| !here.iter().any(|h| h.path == s.path) && !s.hash.is_empty() && s.hash == skill.hash);
        let shelf = library(ctx.env).join(&skill.name);
        if !survives
            && check_name(&skill.name).is_ok()
            && std::fs::symlink_metadata(&shelf).is_err()
            && !plan.changes.iter().any(|c| c.path() == shelf)
        {
            let files = read_tree(&skill.path)?.0;
            plan.notes.push(format!("The skill is kept in {} so it can be connected again.", inv.show(&shelf)));
            plan.changes.push(Change::Tree { to: shelf, files, from: inv.show(&skill.path) });
        }
        plan.remove(&skill.path)?;
        plan.forget.push(skill.path.clone());
    }
    Ok(plan)
}

pub struct Removal {
    pub plan: Plan,
    /// Agents that lose the skill. More than one needs explicit consent.
    pub agents: Vec<&'static str>,
}

/// Delete a skill everywhere it exists, links included.
pub fn plan_remove(inv: &Inventory, name: &str) -> Result<Removal> {
    let named = matching(inv, name)?;
    // A path names one place; links to it must go too or they would dangle.
    let hits: Vec<&Skill> =
        inv.skills.iter().filter(|s| named.iter().any(|n| n.path == s.path || n.real_path == s.real_path)).collect();
    let mut plan = Plan::new("skill", format!("remove skill {name}"));
    let mut agents: Vec<&'static str> = vec![];
    // Links first, so none points at nothing even for a moment.
    for skill in hits.iter().filter(|s| s.linked).chain(hits.iter().filter(|s| !s.linked)) {
        plan.remove(&skill.path)?;
        plan.forget.push(skill.path.clone());
        agents.extend(skill.agents.iter().filter(|a| !agents.contains(a)).copied().collect::<Vec<_>>());
        if skill.linked
            && !inv.skills.iter().any(|s| s.path == skill.real_path)
            && !plan.notes.iter().any(|n| n.contains("elsewhere"))
        {
            plan.notes
                .push(format!("The original at {} is elsewhere and stays untouched.", inv.show(&skill.real_path)));
        }
    }
    Ok(Removal { plan, agents })
}

/// The newest contents of a recorded skill, from where it was installed.
fn latest(record: &SkillRecord, cache: &mut Vec<(String, Result<Fetched, String>)>) -> Newest {
    if !cache.iter().any(|(s, _)| *s == record.source) {
        let fetched = Source::parse(&record.source).and_then(|s| fetch(&s)).map_err(|e| format!("{e:#}"));
        cache.push((record.source.clone(), fetched));
    }
    let (_, fetched) = cache.iter().find(|(s, _)| *s == record.source).context("just cached")?;
    let fetched = fetched.as_ref().map_err(|e| anyhow::anyhow!("{e}"))?;
    let hit = fetched
        .candidates
        .iter()
        .find(|c| c.subdir == record.subdir)
        .or_else(|| fetched.candidates.iter().find(|c| c.name == record.name));
    let hit = hit.with_context(|| format!("{} no longer contains {}", record.source, record.name))?;
    Ok((hit.files.clone(), fetched.revision.clone()))
}

type Newest = Result<(Vec<TreeFile>, Option<String>)>;

/// The newest contents of each recorded skill. A copy of another recorded
/// folder comes after it and gets what that folder will hold, so one update
/// brings both up to date.
fn newest(ctx: &Ctx, name: Option<&str>) -> Result<Vec<(SkillRecord, Newest)>> {
    let mut records: Vec<SkillRecord> =
        ctx.store.skills()?.into_iter().filter(|r| name.is_none_or(|n| n == r.name)).collect();
    let mut cache = vec![];
    let mut out: Vec<(SkillRecord, Newest)> = vec![];
    while !records.is_empty() {
        let next = records.iter().position(|r| !records.iter().any(|o| o.path == r.source)).unwrap_or(0);
        let record = records.remove(next);
        let original = out.iter().find(|(o, _)| o.path == record.source).and_then(|(_, found)| found.as_ref().ok());
        let found = match original {
            Some((files, _)) => Ok((files.clone(), None)),
            None => latest(&record, &mut cache),
        };
        out.push((record, found));
    }
    Ok(out)
}

/// Look for newer versions. Contacts the Git remotes the skills came from.
/// Each skill gets whether something newer exists, or why that is unknown.
pub fn check_updates(ctx: &Ctx, name: Option<&str>) -> Result<Vec<(SkillRecord, Result<bool, String>)>> {
    let mut out = vec![];
    for (mut record, found) in newest(ctx, name)? {
        let state = found.map(|(files, _)| hash_tree(&files)).map_err(|e| format!("{e:#}"));
        if let Ok(hash) = &state {
            record.available = (*hash != record.hash).then(|| hash.clone());
            ctx.store.put_skill(&record)?;
        }
        let newer = record.available.is_some();
        out.push((record, state.map(|_| newer)));
    }
    Ok(out)
}

pub fn plan_update(ctx: &Ctx, inv: &Inventory, name: Option<&str>) -> Result<Plan> {
    let skills = newest(ctx, name)?;
    if let (Some(name), true) = (name, skills.is_empty()) {
        bail!("AgentDock did not install `{name}`, so it does not know where to update it from");
    }
    let mut plan = Plan::new("skill", name.map_or("update skills".into(), |n| format!("update skill {n}")));
    for (record, found) in skills {
        let path = PathBuf::from(&record.path);
        if !path.is_dir() {
            plan.warnings.push(format!("{} is gone; skipped", inv.show(&path)));
            continue;
        }
        let (files, revision) = match found {
            Ok(found) => found,
            Err(e) => {
                plan.warnings.push(format!("{}: {e:#}", record.name));
                continue;
            }
        };
        let hash = hash_tree(&files);
        let installed = hash_tree(&read_tree(&path)?.0);
        if hash == installed {
            continue;
        }
        if installed != record.hash {
            plan.warnings.push(format!(
                "{} was edited after installation; the edits will be replaced (a backup is kept)",
                inv.show(&path)
            ));
        }
        plan.remove(&path)?;
        plan.changes.push(Change::Tree { to: path, files, from: record.source.clone() });
        plan.remember.push(SkillRecord { hash, revision, available: None, ..record });
    }
    Ok(plan)
}
