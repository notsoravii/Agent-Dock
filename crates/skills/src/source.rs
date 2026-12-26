//! Where skills are installed from: a local folder or a Git repository.

use crate::{check_name, parse_skill_md};
use agentdock_backup::{TreeFile, read_tree};
use anyhow::{Context, Result, bail, ensure};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Local(PathBuf),
    Git { url: String, reference: Option<String>, subdir: String },
}

impl Source {
    /// Accepts a folder, a Git URL, a GitHub tree URL or `owner/repo[/folder]`,
    /// each with an optional `#branch-or-tag`.
    pub fn parse(text: &str) -> Result<Source> {
        let path = Path::new(text);
        if path.is_dir() {
            return Ok(Source::Local(crate::real_path(path)));
        }
        let (body, reference) = match text.split_once('#') {
            Some((b, r)) => (b, Some(r.to_string())),
            None => (text, None),
        };
        if let Some(r) = &reference {
            check_reference(r)?;
        }
        // The address is stored and shown; Git has its own credential helpers.
        let user = body
            .split_once("://")
            .and_then(|(scheme, rest)| Some((scheme, rest.split('/').next()?.rsplit_once('@')?.0)));
        ensure!(
            user.is_none_or(|(scheme, user)| scheme == "ssh" && !user.contains(':'))
                && !(body.contains("://") && body.contains('?')),
            "this address contains a credential or a query; remove it and let Git's credential helper sign in"
        );
        if let Some(rest) = body.strip_prefix("https://github.com/") {
            let parts: Vec<&str> = rest.trim_end_matches('/').split('/').collect();
            if let [owner, repo, "tree", branch, folder @ ..] = parts.as_slice() {
                check_reference(branch)?;
                let subdir = folder.join("/");
                check_folder(&subdir)?;
                return Ok(Source::Git {
                    url: format!("https://github.com/{owner}/{repo}"),
                    reference: Some(branch.to_string()),
                    subdir,
                });
            }
        }
        if ["https://", "ssh://", "git@", "file://"].iter().any(|p| body.starts_with(p)) {
            return Ok(Source::Git { url: body.into(), reference, subdir: String::new() });
        }
        ensure!(!body.contains("://"), "unsupported address `{body}`; use https, ssh or a local folder");
        let parts: Vec<&str> = body.split('/').collect();
        let plain = |s: &&str| {
            !s.is_empty()
                && !s.starts_with(['.', '-'])
                && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        };
        if parts.len() >= 2 && parts.iter().all(plain) {
            return Ok(Source::Git {
                url: format!("https://github.com/{}/{}", parts[0], parts[1]),
                reference,
                subdir: parts[2..].join("/"),
            });
        }
        bail!("`{text}` is neither a folder, a Git URL nor owner/repo")
    }

    /// The form stored with the installed skill.
    pub fn label(&self) -> String {
        match self {
            Source::Local(path) => path.display().to_string(),
            Source::Git { url, reference: Some(r), .. } => format!("{url}#{r}"),
            Source::Git { url, .. } => url.clone(),
        }
    }
}

fn check_reference(r: &str) -> Result<()> {
    ensure!(!r.is_empty() && !r.starts_with('-') && !r.contains(char::is_whitespace), "invalid branch or tag `{r}`");
    Ok(())
}

/// `C:` and `\\` would leave the checkout on Windows.
fn check_folder(subdir: &str) -> Result<()> {
    ensure!(!subdir.split('/').any(|s| s == ".." || s.contains([':', '\\'])), "invalid folder `{subdir}`");
    Ok(())
}

/// A skill found inside a source.
pub struct Candidate {
    pub name: String,
    pub description: String,
    /// Folder relative to the source root, `/`-separated.
    pub subdir: String,
    pub files: Vec<TreeFile>,
    pub problems: Vec<String>,
}

pub struct Fetched {
    pub source: Source,
    pub revision: Option<String>,
    pub candidates: Vec<Candidate>,
}

/// Read a source. Git repositories are cloned into a temporary folder; nothing
/// from them is executed.
pub fn fetch(source: &Source) -> Result<Fetched> {
    match source {
        Source::Local(path) => {
            Ok(Fetched { source: source.clone(), revision: None, candidates: candidates(path, "")? })
        }
        Source::Git { url, reference, subdir } => {
            check_folder(subdir)?;
            let temp = tempfile::Builder::new().prefix("agentdock-git-").tempdir()?;
            let checkout = temp.path().join("repo");
            clone(url, reference.as_deref(), &checkout, Duration::from_secs(300))?;
            let revision = git(&checkout, &["rev-parse", "HEAD"])?.trim().to_string();
            let root = subdir.split('/').filter(|s| !s.is_empty()).fold(checkout.clone(), |p, s| p.join(s));
            ensure!(root.is_dir(), "the repository has no folder `{subdir}`");
            Ok(Fetched { source: source.clone(), revision: Some(revision), candidates: candidates(&root, subdir)? })
        }
    }
}

pub(crate) fn clone(url: &str, reference: Option<&str>, into: &Path, limit: Duration) -> Result<()> {
    let mut command = Command::new("git");
    command
        // No password prompts, hooks or exotic transports. The user's and the
        // system's settings stay: proxies, certificates and logins are there.
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_LFS_SKIP_SMUDGE", "1")
        // Give up on a connection that has gone quiet.
        .args(["-c", "http.lowSpeedLimit=1000", "-c", "http.lowSpeedTime=30"])
        .args(["-c", "core.hooksPath=/dev/null", "-c", "protocol.ext.allow=never", "-c", "core.symlinks=false"])
        .args(["-c", "core.autocrlf=false"])
        .args(["clone", "--quiet", "--depth", "1", "--no-recurse-submodules"]);
    if let Some(r) = reference {
        command.args(["--branch", r]);
    }
    // Git's messages go to a file: a full pipe would stop it.
    let mut log = tempfile::tempfile()?;
    let command =
        command.arg("--").arg(url).arg(into).stdin(Stdio::null()).stdout(Stdio::null()).stderr(log.try_clone()?);
    let mut child = command.spawn().context("Git is needed to install from a repository, but `git` was not found")?;
    let shown = agentdock_core::mask::redact_url(url);
    let end = Instant::now() + limit;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            bail!("git did not finish fetching {shown} within {} seconds", limit.as_secs());
        }
        std::thread::sleep(Duration::from_millis(30));
    };
    let mut said = vec![];
    log.seek(SeekFrom::Start(0))?;
    log.read_to_end(&mut said)?;
    ensure!(
        status.success(),
        "git could not fetch {shown}: {}",
        agentdock_core::mask::redact(String::from_utf8_lossy(&said).trim())
    );
    Ok(())
}

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output()?;
    ensure!(out.status.success(), "git {} failed", args.join(" "));
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// A folder with a SKILL.md is one skill; otherwise look inside, a few levels.
fn candidates(root: &Path, prefix: &str) -> Result<Vec<Candidate>> {
    let mut out = vec![];
    let mut pending = vec![(root.to_path_buf(), prefix.to_string(), 0)];
    while let Some((dir, rel, depth)) = pending.pop() {
        if dir.join("SKILL.md").is_file() {
            out.push(candidate(&dir, rel)?);
            continue;
        }
        if depth == 4 {
            continue;
        }
        for entry in std::fs::read_dir(&dir)?.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let hidden_code = matches!(name.as_str(), ".git" | "node_modules" | "target");
            if entry.file_type().is_ok_and(|t| t.is_dir()) && !hidden_code {
                let rel = if rel.is_empty() { name } else { format!("{rel}/{name}") };
                pending.push((entry.path(), rel, depth + 1));
            }
        }
    }
    ensure!(!out.is_empty(), "no SKILL.md was found there");
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

fn candidate(dir: &Path, subdir: String) -> Result<Candidate> {
    let (files, mut links) = read_tree(dir)?;
    links.retain(|l| l.rsplit('/').next() != Some(".git"));
    let folder = subdir.rsplit('/').next().filter(|s| !s.is_empty()).map(String::from);
    let folder = folder.or_else(|| Some(dir.file_name()?.to_string_lossy().into_owned())).unwrap_or_default();
    let text = String::from_utf8_lossy(&files.iter().find(|f| f.rel == "SKILL.md").context("SKILL.md vanished")?.bytes)
        .into_owned();
    let declared = parse_skill_md(&text, &folder).name;
    // The folder we create is named after the skill, so judge it by that.
    let name = declared.unwrap_or(folder);
    check_name(&name)?;
    let meta = parse_skill_md(&text, &name);
    let mut problems = meta.problems;
    if !links.is_empty() {
        problems.push(format!("links are not installed: {}", links.join(", ")));
    }
    Ok(Candidate { name, description: meta.description, subdir, files, problems })
}
