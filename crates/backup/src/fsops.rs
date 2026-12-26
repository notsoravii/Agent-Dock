//! File-system primitives that are careful about links, atomicity and size.

use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};

/// One file of a directory tree, held in memory so that what was previewed is
/// exactly what gets written.
#[derive(Clone, PartialEq, Eq)]
pub struct TreeFile {
    /// `/`-separated path below the root.
    pub rel: String,
    pub bytes: Vec<u8>,
    pub executable: bool,
}

const MAX_TREE_BYTES: u64 = 100 * 1024 * 1024;
const MAX_TREE_FILES: usize = 10_000;

pub fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Read a directory: its files, and what was left out. Links are never
/// followed: a skill must not be able to pull in `~/.ssh` by linking to it.
/// Git's own folders are left out too.
pub fn read_tree(root: &Path) -> Result<(Vec<TreeFile>, Vec<String>)> {
    let (mut files, mut links, mut total) = (vec![], vec![], 0u64);
    let mut pending = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = pending.pop() {
        for entry in std::fs::read_dir(&dir).with_context(|| format!("cannot read {}", dir.display()))? {
            let entry = entry?;
            let name = entry.file_name().into_string().map_err(|n| anyhow::anyhow!("unsupported file name {n:?}"))?;
            let rel = format!("{prefix}{name}");
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                links.push(rel);
            } else if kind.is_dir() {
                if name == ".git" {
                    links.push(rel);
                } else {
                    pending.push((entry.path(), format!("{rel}/")));
                }
            } else if kind.is_file() {
                let meta = entry.metadata()?;
                total += meta.len();
                ensure!(
                    total <= MAX_TREE_BYTES && files.len() < MAX_TREE_FILES,
                    "{} is too large to be handled as a skill",
                    root.display()
                );
                files.push(TreeFile { rel, bytes: std::fs::read(entry.path())?, executable: is_executable(&meta) });
            }
        }
    }
    files.sort_by(|a, b| a.rel.cmp(&b.rel));
    links.sort();
    Ok((files, links))
}

/// Content hash of a tree, independent of platform and timestamps.
pub fn hash_tree(files: &[TreeFile]) -> String {
    let mut hasher = Sha256::new();
    for file in files {
        hasher.update(file.rel.as_bytes());
        hasher.update([0]);
        hasher.update(sha256(&file.bytes));
    }
    hasher.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

pub fn write_tree(root: &Path, files: &[TreeFile]) -> Result<()> {
    std::fs::create_dir_all(root).with_context(|| format!("cannot create {}", root.display()))?;
    for file in files {
        ensure!(
            !file.rel.is_empty()
                && file.rel.split('/').all(|s| !matches!(s, "" | "." | "..") && !s.contains(['\\', ':'])),
            "refusing unsafe path {:?}",
            file.rel
        );
        let path = file.rel.split('/').fold(root.to_path_buf(), |p, s| p.join(s));
        std::fs::create_dir_all(path.parent().context("no parent")?)?;
        std::fs::write(&path, &file.bytes).with_context(|| format!("cannot write {}", path.display()))?;
        if file.executable {
            set_executable(&path)?;
        }
    }
    Ok(())
}

/// Replace a file's contents in one step, so a crash leaves either the old or
/// the new version. A linked file (dotfiles repositories) stays a link.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let target = if is_link(path) { std::fs::canonicalize(path)? } else { path.to_path_buf() };
    let dir = target.parent().context("a file needs a directory")?;
    std::fs::create_dir_all(dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let mut temp =
        tempfile::NamedTempFile::new_in(dir).with_context(|| format!("cannot write in {}", dir.display()))?;
    temp.write_all(bytes)?;
    if let Ok(meta) = std::fs::metadata(&target) {
        ensure!(!meta.permissions().readonly(), "{} is read-only", target.display());
        std::fs::set_permissions(temp.path(), meta.permissions())?;
    }
    temp.as_file().sync_all()?;
    temp.persist(&target).with_context(|| format!("cannot replace {}", target.display()))?;
    Ok(())
}

pub fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// Something is there, even if it is a dangling link.
pub fn occupied(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// Delete a file, a tree, or a link (never what the link points to).
pub fn delete_any(path: &Path) -> Result<()> {
    let result = if is_link(path) {
        // Windows directory links are removed as directories.
        std::fs::remove_file(path).or_else(|_| std::fs::remove_dir(path))
    } else if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    };
    result.with_context(|| format!("cannot remove {}", path.display()))
}

pub fn link_dir(target: &Path, link: &Path) -> Result<()> {
    if occupied(link) {
        bail!("{} already exists", link.display());
    }
    std::fs::create_dir_all(link.parent().context("no parent")?)?;
    #[cfg(unix)]
    let result = std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    let result = std::os::windows::fs::symlink_dir(target, link);
    result.with_context(|| format!("cannot create the link {}", link.display()))
}

/// Whether directory links can be created next to `near`. Windows only allows
/// it with Developer Mode or elevation, so this has to be tried.
pub fn can_link(scratch: &Path) -> bool {
    let probe: PathBuf = scratch.join(format!(".link-probe-{}", std::process::id()));
    let ok = std::fs::create_dir_all(scratch).is_ok() && link_dir(scratch, &probe).is_ok();
    if ok {
        let _ = delete_any(&probe);
    }
    ok
}

#[cfg(unix)]
fn is_executable(meta: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o100 != 0
}

#[cfg(not(unix))]
fn is_executable(_: &std::fs::Metadata) -> bool {
    false
}

#[cfg(unix)]
fn set_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    Ok(std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?)
}

#[cfg(not(unix))]
fn set_executable(_: &Path) -> Result<()> {
    Ok(())
}
