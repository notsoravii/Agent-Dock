//! Backups on disk: `<data>/backups/<id>/manifest.json` plus one numbered blob
//! per file. Secrets are cut out of the blobs and kept in the OS credential
//! store; restoring puts them back.

use crate::Ctx;
use crate::fsops::{self, TreeFile, sha256};
use crate::plan::{Change, Plan, read_text};
use agentdock_config::{Format, get, parse, secrets};
use agentdock_core::{Env, FileRole, FileStatus, Inventory, Skill, mask::mask};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub version: u32,
    pub id: String,
    pub created: String,
    /// `operation` for automatic backups, `manual` for requested ones.
    pub kind: String,
    pub title: String,
    /// True only when the user asked for plaintext secrets.
    pub includes_secrets: bool,
    pub entries: Vec<Entry>,
    /// Masked description of the environment at the time.
    pub inventory: Option<Value>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Entry {
    pub path: PathBuf,
    pub what: What,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blob: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default)]
    pub executable: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secrets: Vec<SecretRef>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", tag = "kind")]
pub enum What {
    File,
    /// A directory; its files follow as separate entries.
    Dir,
    Link {
        target: PathBuf,
    },
    /// Nothing was there: restoring means removing what was created.
    Absent,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct SecretRef {
    /// Account in the OS credential store, when it could be saved there.
    pub account: Option<String>,
    /// Location in the file, to reuse the current secret as a fallback.
    pub pointer: Vec<String>,
    /// What the secret looks like when shown, to recognise it elsewhere.
    #[serde(default)]
    pub masked: String,
}

impl SecretRef {
    fn new(found: &secrets::Found, account: Option<String>) -> SecretRef {
        SecretRef { account, pointer: found.pointer.clone(), masked: mask(&found.value) }
    }

    fn place(&self) -> String {
        match self.pointer.as_slice() {
            [] => "in its text".into(),
            at => format!("at {}", agentdock_core::pointer(at)),
        }
    }
}

#[derive(Default)]
pub struct Request<'a> {
    pub kind: &'static str,
    pub title: &'a str,
    pub paths: &'a [PathBuf],
    pub inventory: Option<Value>,
    pub include_secrets: bool,
}

fn root(ctx: &Ctx) -> PathBuf {
    ctx.env.data_dir.join("backups")
}

fn dir_of(ctx: &Ctx, id: &str) -> Result<PathBuf> {
    // Ids become paths: accept only what `create` produces.
    ensure!(!id.is_empty() && id.chars().all(|c| c.is_ascii_digit() || c == '-'), "`{id}` is not a backup id");
    Ok(root(ctx).join(id))
}

/// What a requested backup covers. With no kind chosen, everything.
#[derive(Clone, Copy, Default)]
pub struct Selection<'a> {
    pub agent: Option<&'a str>,
    pub skills: bool,
    pub mcp: bool,
    pub providers: bool,
    /// Files that exist only to hold credentials.
    pub credential_files: bool,
}

pub fn select(env: &Env, inv: &Inventory, want: Selection) -> Vec<PathBuf> {
    let all = !(want.skills || want.mcp || want.providers);
    let mut out: Vec<PathBuf> = vec![];
    for agent in inv.agents.iter().filter(|a| want.agent.is_none_or(|w| w == a.id)) {
        for f in agent.files.iter().filter(|f| f.status != FileStatus::Missing) {
            let holds = all
                || (want.mcp && agent.mcp.iter().any(|m| m.file == f.path))
                || (want.providers && agent.providers.iter().any(|p| p.file == f.path));
            if holds && (f.role != FileRole::Credentials || want.credential_files) {
                out.push(f.path.clone());
            }
        }
    }
    if all || want.skills {
        let library = env.data_dir.join("skills");
        let mine = |s: &&Skill| {
            want.agent.is_none_or(|w| {
                s.agents.contains(&w)
                    || s.path.starts_with(&library)
                        && inv.skills.iter().any(|o| o.real_path == s.path && o.agents.contains(&w))
            })
        };
        out.extend(inv.skills.iter().filter(mine).map(|s| s.path.clone()));
    }
    out.sort();
    out.dedup();
    out
}

/// Take a backup. Returns it with anything worth telling the user.
pub fn create(ctx: &Ctx, request: Request) -> Result<(Manifest, Vec<String>)> {
    let stamp = ctx.store.now("%Y%m%d-%H%M%S")?;
    let base = root(ctx);
    std::fs::create_dir_all(&base)?;
    agentdock_storage::restrict(&base)?;
    // `create_dir` fails if it exists, so two backups never share a folder.
    let (id, dir) = (0..1000)
        .map(|n| if n == 0 { stamp.clone() } else { format!("{stamp}-{n}") })
        .map(|id| (id.clone(), base.join(id)))
        .find(|(_, dir)| std::fs::create_dir(dir).is_ok())
        .with_context(|| format!("cannot create a backup in {}", base.display()))?;

    let mut writer =
        Writer { ctx, dir: &dir, id: &id, plain: request.include_secrets, entries: vec![], unsaved: 0, accounts: 0 };
    let result = request.paths.iter().try_for_each(|p| writer.add(p)).and_then(|()| {
        let manifest = Manifest {
            version: 1,
            id: id.clone(),
            created: ctx.store.now("%Y-%m-%dT%H:%M:%SZ")?,
            kind: request.kind.into(),
            title: request.title.into(),
            includes_secrets: request.include_secrets,
            entries: std::mem::take(&mut writer.entries),
            inventory: request.inventory,
        };
        let text = serde_json::to_string_pretty(&manifest)?;
        std::fs::write(dir.join("manifest.json"), &text)?;
        std::fs::write(dir.join("manifest.sha256"), sha256(text.as_bytes()))?;
        Ok(manifest)
    });
    match result {
        Ok(manifest) => {
            let mut warnings = vec![];
            if writer.accounts > writer.unsaved {
                warnings.push(format!(
                    "{} secret(s) were left out of the backup files and kept in the {}",
                    writer.accounts - writer.unsaved,
                    ctx.secrets.name()
                ));
            }
            if writer.unsaved > 0 {
                warnings.push(format!(
                    "{} secret(s) were left out and could not be saved in the OS credential store; restoring this backup will reuse the ones in your current files",
                    writer.unsaved
                ));
            }
            Ok((manifest, warnings))
        }
        Err(e) => {
            for n in 0..writer.accounts {
                let _ = ctx.secrets.delete(&account(&id, n));
            }
            let _ = std::fs::remove_dir_all(&dir);
            Err(e)
        }
    }
}

fn account(id: &str, n: usize) -> String {
    format!("backup/{id}/{n}")
}

struct Writer<'a> {
    ctx: &'a Ctx<'a>,
    dir: &'a Path,
    id: &'a str,
    plain: bool,
    entries: Vec<Entry>,
    unsaved: usize,
    accounts: usize,
}

impl Writer<'_> {
    fn add(&mut self, path: &Path) -> Result<()> {
        if self.entries.iter().any(|e| e.path == path) {
            return Ok(());
        }
        let bare =
            |what| Entry { path: path.into(), what, blob: None, sha256: None, executable: false, secrets: vec![] };
        if !fsops::occupied(path) {
            self.entries.push(bare(What::Absent));
        } else if fsops::is_link(path) && path.is_dir() {
            self.entries.push(bare(What::Link { target: std::fs::read_link(path)? }));
        } else if path.is_dir() {
            self.entries.push(bare(What::Dir));
            for file in fsops::read_tree(path)?.0 {
                let full = file.rel.split('/').fold(path.to_path_buf(), |p, s| p.join(s));
                self.file(full, file.bytes, file.executable)?;
            }
        } else {
            let bytes = std::fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
            self.file(path.into(), bytes, false)?;
        }
        Ok(())
    }

    fn file(&mut self, path: PathBuf, bytes: Vec<u8>, executable: bool) -> Result<()> {
        let mut refs = vec![];
        let mut stored = bytes;
        if !self.plain
            && let Ok(text) = std::str::from_utf8(&stored)
        {
            let (safe, found) = secrets::extract(text, Format::of(&path))
                .with_context(|| format!("cannot store {} without its secrets", path.display()))?;
            for secret in found {
                let account = account(self.id, self.accounts);
                let saved = self.ctx.secrets.set(&account, &secret.value).is_ok();
                self.accounts += 1;
                self.unsaved += usize::from(!saved);
                refs.push(SecretRef::new(&secret, saved.then_some(account)));
            }
            stored = safe.into_bytes();
        }
        let blob = format!("{:04}", self.entries.len());
        std::fs::write(self.dir.join(&blob), &stored)?;
        let sha256 = Some(sha256(&stored));
        self.entries.push(Entry { path, what: What::File, blob: Some(blob), sha256, executable, secrets: refs });
        Ok(())
    }
}

pub fn load(ctx: &Ctx, id: &str) -> Result<Manifest> {
    let path = dir_of(ctx, id)?.join("manifest.json");
    let text = std::fs::read_to_string(&path).with_context(|| format!("there is no backup `{id}`"))?;
    let manifest: Manifest = serde_json::from_str(&text).with_context(|| format!("backup `{id}` is damaged"))?;
    ensure!(manifest.version == 1, "backup `{id}` was made by a newer AgentDock");
    Ok(manifest)
}

/// Newest first. Damaged backups are returned by id so they can be reported.
pub fn list(ctx: &Ctx) -> Result<(Vec<Manifest>, Vec<String>)> {
    let Ok(entries) = std::fs::read_dir(root(ctx)) else { return Ok((vec![], vec![])) };
    let mut ids: Vec<String> = entries.flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
    ids.sort_by(|a, b| b.cmp(a));
    let (mut good, mut bad) = (vec![], vec![]);
    for id in ids {
        match load(ctx, &id) {
            Ok(m) => good.push(m),
            Err(_) => bad.push(id),
        }
    }
    Ok((good, bad))
}

/// Compare every byte with the checksums taken when the backup was made.
pub fn verify(ctx: &Ctx, id: &str) -> Result<()> {
    let dir = dir_of(ctx, id)?;
    let manifest = load(ctx, id)?;
    let text = std::fs::read(dir.join("manifest.json"))?;
    let expected = std::fs::read_to_string(dir.join("manifest.sha256")).unwrap_or_default();
    ensure!(sha256(&text) == expected.trim(), "the manifest of backup `{id}` has been altered");
    for entry in &manifest.entries {
        read_blob(&dir, entry)?;
    }
    Ok(())
}

fn read_blob(dir: &Path, entry: &Entry) -> Result<Vec<u8>> {
    let Some(blob) = &entry.blob else { return Ok(vec![]) };
    ensure!(blob.chars().all(|c| c.is_ascii_digit()), "invalid file reference in the backup");
    let bytes =
        std::fs::read(dir.join(blob)).with_context(|| format!("the copy of {} is missing", entry.path.display()))?;
    ensure!(Some(sha256(&bytes)) == entry.sha256, "the copy of {} is damaged", entry.path.display());
    Ok(bytes)
}

pub fn delete(ctx: &Ctx, id: &str) -> Result<()> {
    let dir = dir_of(ctx, id)?;
    let manifest = load(ctx, id)?;
    for account in manifest.entries.iter().flat_map(|e| &e.secrets).filter_map(|s| s.account.as_ref()) {
        ctx.secrets.delete(account)?;
    }
    std::fs::remove_dir_all(&dir).with_context(|| format!("cannot delete {}", dir.display()))
}

/// Build the plan that returns the selected paths to their backed-up state. It
/// goes through the same preview, backup and rollback as any other change.
pub fn plan_restore(ctx: &Ctx, id: &str, select: &dyn Fn(&Path) -> bool) -> Result<Plan> {
    verify(ctx, id)?;
    let dir = dir_of(ctx, id)?;
    let manifest = load(ctx, id)?;
    let mut plan = Plan::new("restore", format!("restore backup {id} ({})", manifest.title));
    let roots: Vec<&Path> = manifest.entries.iter().filter(|e| e.what == What::Dir).map(|e| e.path.as_path()).collect();
    let mut matched = false;
    for entry in &manifest.entries {
        let inside = roots.iter().any(|r| entry.path != *r && entry.path.starts_with(r));
        if inside || !select(&entry.path) {
            continue;
        }
        matched = true;
        match &entry.what {
            What::Absent => {
                if fsops::occupied(&entry.path) {
                    plan.remove(&entry.path)?;
                }
            }
            What::Link { target } => {
                if std::fs::read_link(&entry.path).ok().as_ref() == Some(target) {
                    continue;
                }
                if fsops::occupied(&entry.path) {
                    plan.remove(&entry.path)?;
                }
                plan.changes.push(Change::Link { target: target.clone(), link: entry.path.clone() });
            }
            What::Dir => {
                let mut files = vec![];
                for file in manifest.entries.iter().filter(|e| e.what == What::File && e.path.starts_with(&entry.path))
                {
                    let rel = file.path.strip_prefix(&entry.path)?;
                    let rel: Vec<String> =
                        rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
                    files.push(TreeFile {
                        rel: rel.join("/"),
                        bytes: fill(ctx, &dir, file)?,
                        executable: file.executable,
                    });
                }
                files.sort_by(|a, b| a.rel.cmp(&b.rel));
                if fsops::occupied(&entry.path) {
                    let same = !fsops::is_link(&entry.path)
                        && fsops::read_tree(&entry.path).is_ok_and(|(now, _)| now == files);
                    if same {
                        continue;
                    }
                    plan.remove(&entry.path)?;
                }
                plan.changes.push(Change::Tree { to: entry.path.clone(), files, from: format!("backup {id}") });
            }
            What::File => {
                let after = String::from_utf8(fill(ctx, &dir, entry)?)
                    .map_err(|_| anyhow::anyhow!("{} is not a text file", entry.path.display()))?;
                let before = read_text(&entry.path)?;
                if before.as_deref() != Some(&after) {
                    plan.changes.push(Change::Write { path: entry.path.clone(), before, after });
                }
            }
        }
    }
    ensure!(matched, "backup `{id}` contains nothing that matches");
    // A link may lead to a folder that this same restore brings back.
    plan.changes.sort_by_key(|c| matches!(c, Change::Link { .. }));
    Ok(plan)
}

/// Read a blob and put its secrets back.
fn fill(ctx: &Ctx, dir: &Path, entry: &Entry) -> Result<Vec<u8>> {
    let bytes = read_blob(dir, entry)?;
    if entry.secrets.is_empty() {
        return Ok(bytes);
    }
    let text = String::from_utf8(bytes)?;
    let format = Format::of(&entry.path);
    let now = read_text(&entry.path).ok().flatten().unwrap_or_default();
    let mut values = vec![];
    for (secret, current) in entry.secrets.iter().zip(reuse(&text, &now, format, &entry.secrets)) {
        let saved = match &secret.account {
            Some(account) => ctx.secrets.get(account)?,
            None => None,
        };
        let Some(value) = saved.or(current) else {
            bail!(
                "{} needs the secret {}, which is not in the OS credential store and no longer in the current file",
                entry.path.display(),
                secret.place()
            )
        };
        values.push(secrets::Found { pointer: secret.pointer.clone(), value });
    }
    let text =
        secrets::insert(&text, format, &values).with_context(|| format!("cannot restore {}", entry.path.display()))?;
    Ok(text.into_bytes())
}

/// For each secret of `old`, a file stored without them: the same secret in
/// the file as it is `now`.
fn reuse(old: &str, now: &str, format: Option<Format>, refs: &[SecretRef]) -> Vec<Option<String>> {
    let found = secrets::scan(now, format);
    let masked =
        |text: &str, masks: Vec<secrets::Found>| parse(&secrets::insert(text, format, &masks).ok()?, format?).ok();
    let before = masked(
        old,
        refs.iter().map(|r| secrets::Found { pointer: r.pointer.clone(), value: r.masked.clone() }).collect(),
    );
    let after = secrets::extract(now, format).ok().and_then(|(text, mine)| {
        masked(&text, mine.into_iter().map(|f| secrets::Found { value: mask(&f.value), ..f }).collect())
    });
    refs.iter()
        .map(|want| {
            // The same key, wherever it is by now. Short ones all look alike.
            let mut same = found.iter().filter(|f| want.masked != mask("") && mask(&f.value) == want.masked);
            if let Some(first) = same.next()
                && same.all(|f| f.value == first.value)
            {
                return Some(first.value.clone());
            }
            // The same place. Lists shift, so there only if the whole list is as it was.
            let at = found.iter().find(|f| !f.pointer.is_empty() && f.pointer == want.pointer)?;
            let part =
                |tree: &'_ Option<Value>, n: usize| tree.as_ref().and_then(|t| get(t, &want.pointer[..n])).cloned();
            let list = (0..want.pointer.len()).find(|n| part(&after, *n).is_none_or(|v| v.is_array()));
            list.is_none_or(|n| part(&after, n).is_some() && part(&before, n) == part(&after, n))
                .then(|| at.value.clone())
        })
        .collect()
}

/// Where `before` has secrets that a restore could not take from `after`, and
/// how long they are.
pub(crate) fn lost(path: &Path, before: &str, after: &str) -> Vec<(String, usize)> {
    let format = Format::of(path);
    // A file that cannot be backed up will not be changed either.
    let Ok((text, found)) = secrets::extract(before, format) else { return vec![] };
    let refs: Vec<SecretRef> = found.iter().map(|f| SecretRef::new(f, None)).collect();
    let kept = reuse(&text, after, format, &refs);
    let gone = found.iter().zip(&refs).zip(kept).filter(|((f, _), now)| now.as_ref() != Some(&f.value));
    gone.map(|((f, r), _)| (r.place(), f.value.encode_utf16().count())).collect()
}
