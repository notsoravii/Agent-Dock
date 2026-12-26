use crate::fsops::{self, TreeFile};
use crate::{Ctx, Line, snapshot};
use agentdock_config::{Edit, Format, apply, parse};
use agentdock_storage::SkillRecord;
use anyhow::{Context, Result, bail, ensure};
use std::path::{Path, PathBuf};

/// One step. No `Debug`: file contents may hold secrets.
pub enum Change {
    /// Create (`before` is `None`) or modify a text file.
    Write { path: PathBuf, before: Option<String>, after: String },
    /// Link a directory.
    Link { target: PathBuf, link: PathBuf },
    /// Create a directory with these files.
    Tree { to: PathBuf, files: Vec<TreeFile>, from: String },
    /// Remove a file, link or directory. `contents` lists what is inside.
    Remove { path: PathBuf, contents: Vec<String> },
}

impl Change {
    pub fn path(&self) -> &Path {
        match self {
            Change::Write { path, .. } | Change::Remove { path, .. } => path,
            Change::Link { link, .. } => link,
            Change::Tree { to, .. } => to,
        }
    }
}

/// A set of changes that succeed or fail together.
pub struct Plan {
    pub kind: &'static str,
    pub title: String,
    pub changes: Vec<Change>,
    pub notes: Vec<String>,
    pub warnings: Vec<String>,
    /// Bookkeeping stored if the plan succeeds.
    pub remember: Vec<SkillRecord>,
    pub forget: Vec<PathBuf>,
}

#[derive(Debug)]
pub struct Outcome {
    pub operation: i64,
    pub backup: String,
    pub warnings: Vec<String>,
}

impl Plan {
    pub fn new(kind: &'static str, title: impl Into<String>) -> Plan {
        Plan {
            kind,
            title: title.into(),
            changes: vec![],
            notes: vec![],
            warnings: vec![],
            remember: vec![],
            forget: vec![],
        }
    }

    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    /// Edit a configuration file, creating it when it does not exist. Edits to
    /// the same file accumulate.
    pub fn edit(&mut self, path: &Path, edits: &[Edit]) -> Result<()> {
        let format = Format::of(path).with_context(|| format!("{} is not a known format", path.display()))?;
        for change in &mut self.changes {
            if let Change::Write { path: p, after, .. } = change
                && p == path
            {
                *after = apply(after, format, edits)?;
                return Ok(());
            }
        }
        let before = read_text(path)?;
        let after = apply(before.as_deref().unwrap_or(""), format, edits)
            .with_context(|| format!("cannot edit {}", path.display()))?;
        if before.as_deref() != Some(&after) {
            self.changes.push(Change::Write { path: path.into(), before, after });
        }
        Ok(())
    }

    pub fn remove(&mut self, path: &Path) -> Result<()> {
        ensure!(fsops::occupied(path), "{} does not exist", path.display());
        let contents = if path.is_dir() && !fsops::is_link(path) {
            let (files, lost) = fsops::read_tree(path)?;
            // The backup holds files only, so this part cannot be undone.
            if !lost.is_empty() {
                let history = lost.iter().any(|l| l.rsplit('/').next() == Some(".git"));
                self.warnings.push(format!(
                    "the backup cannot keep {} from {}{}",
                    lost.join(", "),
                    path.display(),
                    if history { ": Git history that was not pushed will be lost" } else { "" }
                ));
            }
            files.into_iter().map(|f| f.rel).chain(lost).collect()
        } else {
            vec![]
        };
        self.changes.push(Change::Remove { path: path.into(), contents });
        Ok(())
    }

    /// Warn about secrets that undoing this would miss: gone from the file, and
    /// too much for the credential store. Call it before [`Plan::preview`], while
    /// they can still be saved.
    pub fn warn_lost(&mut self, ctx: &Ctx) {
        // Tried with a harmless text of the same length: nothing is agreed to yet.
        let keeps =
            |size: usize| ctx.secrets.set("probe", &"x".repeat(size)).is_ok() && ctx.secrets.delete("probe").is_ok();
        let after = |path: &Path| {
            let text = self.changes.iter().find_map(|change| match change {
                Change::Write { path: p, after, .. } if p == path => Some(after.as_str()),
                Change::Tree { to, files, .. } => {
                    let rel = path.strip_prefix(to).ok()?;
                    std::str::from_utf8(&files.iter().find(|f| Path::new(&f.rel) == rel)?.bytes).ok()
                }
                _ => None,
            });
            text.unwrap_or("")
        };
        let mut warnings = vec![];
        for change in &self.changes {
            let before = match change {
                Change::Write { path, before: Some(text), .. } => vec![(path.clone(), text.clone())],
                // Removing a link leaves what it leads to.
                Change::Remove { path, .. } if !fsops::is_link(path) => texts(path),
                _ => vec![],
            };
            for (path, text) in before {
                let lost = snapshot::lost(&path, &text, after(&path)).into_iter().filter(|(_, size)| !keeps(*size));
                let places: Vec<String> = lost.map(|(place, _)| place).collect();
                if !places.is_empty() {
                    warnings.push(format!(
                        "this cannot be undone: {} loses the secret {}, and the OS credential store cannot keep it. Copy it somewhere safe first if you may need it again",
                        agentdock_core::tilde(&path, &ctx.env.home),
                        places.join(" and the one ")
                    ));
                }
            }
        }
        self.warnings.extend(warnings);
    }

    /// The text `path` will have, when this plan changes it.
    pub fn text(&self, path: &Path) -> Option<&str> {
        self.changes.iter().find_map(|change| match change {
            Change::Write { path: p, after, .. } if p == path => Some(after.as_str()),
            _ => None,
        })
    }

    /// What will happen, with secrets masked.
    pub fn preview(&self, home: &Path) -> Vec<Line> {
        crate::diff::preview(self, home)
    }

    /// Back up, apply, verify, record. On any failure every completed step is
    /// undone before the error is returned.
    pub fn apply(self, ctx: &Ctx) -> Result<Outcome> {
        ensure!(!self.is_empty(), "there is nothing to change");
        let _lock = lock(&ctx.env.data_dir)?;
        self.check_unchanged()?;

        let paths: Vec<PathBuf> = self.changes.iter().map(|c| c.path().to_path_buf()).collect();
        let (backup, warnings) = snapshot::create(
            ctx,
            snapshot::Request { kind: "operation", title: &self.title, paths: &paths, ..Default::default() },
        )
        .context("no backup could be taken, so nothing was changed")?;

        let files: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
        // Recorded first: if the process dies midway, `doctor` can say so.
        let operation = ctx.store.record(self.kind, &self.title, "started", Some(&backup.id), &files)?;

        let mut undo: Vec<Undo> = vec![];
        let result = self.changes.iter().try_for_each(|change| step(change, &mut undo)).and_then(|()| {
            self.remember.iter().try_for_each(|r| ctx.store.put_skill(r))?;
            self.forget.iter().try_for_each(|p| ctx.store.forget_skill(&p.to_string_lossy()))?;
            ctx.store.set_status(operation, "applied")
        });
        match result {
            Ok(()) => {
                let mut warnings = warnings;
                for u in undo {
                    if let Undo::MoveBack { trash, .. } = u
                        && let Err(e) = fsops::delete_any(&trash)
                    {
                        warnings.push(format!("{e:#}; delete it by hand"));
                    }
                }
                Ok(Outcome { operation, backup: backup.id, warnings })
            }
            Err(error) => {
                let failed: Vec<String> =
                    undo.into_iter().rev().filter_map(|u| u.run().err()).map(|e| format!("{e:#}")).collect();
                if failed.is_empty() {
                    ctx.store.set_status(operation, "rolled back")?;
                    Err(error.context("the change failed and was rolled back; your files are as they were"))
                } else {
                    ctx.store.set_status(operation, "rollback incomplete")?;
                    bail!(
                        "the change failed ({error:#}) and could not be fully undone ({}); run `agentdock restore {}`",
                        failed.join("; "),
                        backup.id
                    )
                }
            }
        }
    }

    /// Refuse to apply a preview that no longer describes reality.
    fn check_unchanged(&self) -> Result<()> {
        for (i, change) in self.changes.iter().enumerate() {
            // Replacing a folder is a removal followed by a creation.
            let freed =
                || self.changes[..i].iter().any(|c| matches!(c, Change::Remove { path, .. } if path == change.path()));
            match change {
                Change::Write { path, before, .. } => ensure!(
                    read_text(path)? == *before,
                    "{} changed while you were deciding; run the command again",
                    path.display()
                ),
                Change::Link { link: path, .. } | Change::Tree { to: path, .. } => {
                    ensure!(freed() || !fsops::occupied(path), "{} already exists", path.display())
                }
                Change::Remove { path, .. } => ensure!(fsops::occupied(path), "{} is already gone", path.display()),
            }
        }
        Ok(())
    }
}

pub(crate) fn read_text(path: &Path) -> Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("cannot read {}", path.display())),
    }
}

/// The text files at `path`, which may be a folder.
fn texts(path: &Path) -> Vec<(PathBuf, String)> {
    if !path.is_dir() {
        return read_text(path).ok().flatten().map(|text| (path.to_path_buf(), text)).into_iter().collect();
    }
    let files = fsops::read_tree(path).map(|(files, _)| files).unwrap_or_default();
    let at = |rel: &str| rel.split('/').fold(path.to_path_buf(), |p, part| p.join(part));
    files.into_iter().filter_map(|f| Some((at(&f.rel), String::from_utf8(f.bytes).ok()?))).collect()
}

/// How to reverse a completed (or half-completed) step.
enum Undo {
    Content { path: PathBuf, before: Option<String> },
    Delete(PathBuf),
    MoveBack { trash: PathBuf, path: PathBuf },
}

impl Undo {
    fn run(self) -> Result<()> {
        match self {
            // The step may have failed before it changed anything.
            Undo::Content { path, before: Some(text) }
                if read_text(&path).is_ok_and(|now| now.as_ref() == Some(&text)) =>
            {
                Ok(())
            }
            Undo::Content { path, before: Some(text) } => fsops::write_atomic(&path, text.as_bytes()),
            Undo::Content { path, before: None } | Undo::Delete(path) => {
                if fsops::occupied(&path) {
                    fsops::delete_any(&path)
                } else {
                    Ok(())
                }
            }
            Undo::MoveBack { trash, path } => {
                if fsops::occupied(&trash) {
                    std::fs::rename(&trash, &path).with_context(|| format!("cannot put back {}", path.display()))?;
                }
                Ok(())
            }
        }
    }
}

fn step(change: &Change, undo: &mut Vec<Undo>) -> Result<()> {
    match change {
        Change::Write { path, before, after } => {
            undo.push(Undo::Content { path: path.clone(), before: before.clone() });
            fsops::write_atomic(path, after.as_bytes())?;
            let written = read_text(path)?;
            ensure!(written.as_deref() == Some(after), "{} did not keep what was written", path.display());
            if let Some(format) = Format::of(path) {
                parse(after, format).with_context(|| format!("{} is no longer valid", path.display()))?;
            }
        }
        Change::Link { target, link } => {
            fsops::link_dir(target, link)?;
            undo.push(Undo::Delete(link.clone()));
            ensure!(link.is_dir(), "{} does not lead anywhere", link.display());
        }
        Change::Tree { to, files, .. } => {
            ensure!(!fsops::occupied(to), "{} already exists", to.display());
            undo.push(Undo::Delete(to.clone()));
            fsops::write_tree(to, files)?;
        }
        Change::Remove { path, .. } => {
            // Renamed aside first, so putting it back cannot fail halfway.
            let name = path.file_name().context("cannot remove a root directory")?.to_string_lossy();
            let trash = path.with_file_name(format!(".{name}.agentdock-{}", std::process::id()));
            ensure!(!fsops::occupied(&trash), "{} is in the way", trash.display());
            undo.push(Undo::MoveBack { trash: trash.clone(), path: path.clone() });
            std::fs::rename(path, &trash).with_context(|| format!("cannot remove {}", path.display()))?;
        }
    }
    Ok(())
}

/// One AgentDock at a time may change things. Released when dropped.
fn lock(data_dir: &Path) -> Result<std::fs::File> {
    std::fs::create_dir_all(data_dir)?;
    let file = std::fs::File::create(data_dir.join("lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(_) => bail!("another AgentDock is making changes; try again when it has finished"),
    }
}
