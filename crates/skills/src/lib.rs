//! Skills: folders with a `SKILL.md` that agents load on demand.

mod manage;
mod source;

pub use manage::{
    Removal, check_updates, plan_connect, plan_disconnect, plan_install, plan_remove, plan_update, usable_by,
};
pub use source::{Candidate, Fetched, Source, fetch};

use agentdock_backup::{hash_tree, read_tree};
use agentdock_config::{Format, parse};
use agentdock_core::{Agent, Env, Scope, Skill};
use anyhow::{Result, ensure};
use std::path::{Path, PathBuf};

/// Skills AgentDock installed that no agent loads directly.
pub fn library(env: &Env) -> PathBuf {
    env.data_dir.join("skills")
}

pub struct Meta {
    pub name: Option<String>,
    pub description: String,
    /// Violations of the Agent Skills specification.
    pub problems: Vec<String>,
}

/// Read and validate the text of a `SKILL.md`.
pub fn parse_skill_md(text: &str, folder: &str) -> Meta {
    let mut meta = Meta { name: None, description: String::new(), problems: vec![] };
    let text = text.strip_prefix('\u{feff}').unwrap_or(text).replace("\r\n", "\n");
    let Some(front) = text.strip_prefix("---\n").and_then(|t| t.split_once("\n---")).map(|(f, _)| f) else {
        meta.problems.push("SKILL.md does not start with a `---` frontmatter block".into());
        return meta;
    };
    let value = match parse(front, Format::Yaml) {
        Ok(v) if v.is_object() => v,
        Ok(_) => {
            meta.problems.push("the frontmatter is not a list of `key: value` settings".into());
            return meta;
        }
        Err(e) => {
            meta.problems.push(format!("the frontmatter is not valid YAML: {e:#}"));
            return meta;
        }
    };
    let field =
        |key: &str| value.get(key).and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    meta.name = field("name");
    match &meta.name {
        None => meta.problems.push("`name` is missing".into()),
        Some(name) => {
            if let Err(e) = check_name(name) {
                meta.problems.push(format!("{e:#}"));
            } else if name != folder {
                meta.problems.push(format!("`name` is `{name}` but the folder is called `{folder}`"));
            }
        }
    }
    match field("description") {
        None => meta.problems.push("`description` is missing, so agents cannot tell when to use it".into()),
        Some(d) => {
            if d.chars().count() > 1024 {
                meta.problems.push("`description` is longer than 1024 characters".into());
            }
            meta.description = d;
        }
    }
    meta
}

/// Names become folder names, so this is also what keeps an install inside its
/// target directory.
pub fn check_name(name: &str) -> Result<()> {
    let ok = (1..=64).contains(&name.len())
        && name
            .split('-')
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()));
    ensure!(
        ok,
        "`{}` is not a valid skill name (lowercase letters, digits and single hyphens, at most 64)",
        agentdock_core::printable(name)
    );
    Ok(())
}

/// Find every skill in the directories the given agents load, plus the library.
pub fn discover(env: &Env, agents: &[Agent]) -> Vec<Skill> {
    let mut dirs: Vec<(PathBuf, Scope, Vec<&'static str>)> = vec![];
    // Only installed agents can be said to use anything.
    for agent in agents.iter().filter(|a| a.installed) {
        for dir in &agent.skill_dirs {
            match dirs.iter_mut().find(|(p, _, _)| *p == dir.path) {
                Some((_, _, ids)) => ids.push(agent.id),
                None => dirs.push((dir.path.clone(), dir.scope, vec![agent.id])),
            }
        }
    }
    dirs.push((library(env), Scope::Global, vec![]));

    let mut found: Vec<(PathBuf, Scope, Vec<&'static str>)> = vec![];
    for (dir, scope, ids) in dirs {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            // Hidden folders are the agents' own (`.system`) or work in progress.
            if !entry.file_name().to_string_lossy().starts_with('.') {
                found.push((entry.path(), scope, ids.clone()));
            }
        }
    }
    // Reading many small files dominates; spread it over a few threads.
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(8);
    let chunk = found.len().div_ceil(threads).max(1);
    let mut skills: Vec<Skill> = std::thread::scope(|scope| {
        let workers: Vec<_> = found
            .chunks(chunk)
            .map(|part| scope.spawn(|| part.iter().filter_map(|(p, s, a)| inspect(p, *s, a)).collect::<Vec<_>>()))
            .collect();
        workers.into_iter().flat_map(|w| w.join().unwrap_or_default()).collect()
    });
    skills.sort_by(|a, b| a.name.cmp(&b.name).then(a.path.cmp(&b.path)));
    skills
}

fn inspect(path: &Path, scope: Scope, agents: &[&'static str]) -> Option<Skill> {
    let folder = path.file_name()?.to_string_lossy().into_owned();
    let linked = std::fs::symlink_metadata(path).ok()?.file_type().is_symlink();
    let mut skill = Skill {
        name: folder.clone(),
        description: String::new(),
        path: path.into(),
        real_path: real_path(path),
        linked,
        scope,
        agents: agents.to_vec(),
        problems: vec![],
        hash: String::new(),
    };
    if !path.is_dir() {
        // Loose files are not skills; a link to nowhere is a broken one.
        if !linked || path.exists() {
            return None;
        }
        skill.problems.push("the link leads nowhere".into());
        return Some(skill);
    }
    let names: Vec<String> =
        std::fs::read_dir(path).ok()?.flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
    // Compare names ourselves: Windows and macOS would open `skill.md` too,
    // hiding a mistake that breaks the skill on Linux.
    if !names.iter().any(|n| n == "SKILL.md") {
        let near = names.iter().find(|n| n.eq_ignore_ascii_case("skill.md"));
        match near {
            Some(n) => skill.problems.push(format!("the file is called `{n}`; it must be `SKILL.md`")),
            None if names.iter().any(|n| n.ends_with(".md")) => skill.problems.push("there is no SKILL.md".into()),
            None => return None,
        }
        return Some(skill);
    }
    match std::fs::read_to_string(path.join("SKILL.md")) {
        Ok(text) => {
            let meta = parse_skill_md(&text, &folder);
            skill.name = meta.name.unwrap_or(folder);
            skill.description = meta.description;
            skill.problems = meta.problems;
        }
        Err(e) => skill.problems.push(format!("SKILL.md cannot be read: {e}")),
    }
    skill.hash = fingerprint(path);
    Some(skill)
}

/// Content hash; empty when the folder is too large to compare cheaply.
fn fingerprint(path: &Path) -> String {
    const LIMIT: u64 = 8 * 1024 * 1024;
    let (mut size, mut pending) = (0u64, vec![path.to_path_buf()]);
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                pending.push(entry.path());
            } else {
                // Count each file as at least a block, to bound the file count.
                size += meta.len().max(4096);
            }
            if size > LIMIT {
                return String::new();
            }
        }
    }
    read_tree(path).map(|(files, _)| hash_tree(&files)).unwrap_or_default()
}

/// Follow links; on Windows without the `\\?\` prefix that breaks comparison.
pub fn real_path(path: &Path) -> PathBuf {
    let Ok(real) = std::fs::canonicalize(path) else { return path.into() };
    match real.to_str().and_then(|s| s.strip_prefix(r"\\?\")).filter(|s| !s.starts_with("UNC")) {
        Some(plain) => plain.into(),
        None => real,
    }
}

#[cfg(test)]
mod tests;
