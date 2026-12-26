//! Turning a plan into something a person can approve: a small diff with every
//! secret masked, whether it is being added, removed or merely nearby.

use crate::plan::{Change, Plan};
use agentdock_config::{Format, secrets};
use agentdock_core::{mask, printable, tilde};
use similar::{ChangeTag, TextDiff};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    /// A file or directory being touched.
    Header,
    Context,
    Added,
    Removed,
    Note,
    Warning,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub kind: LineKind,
    pub text: String,
}

fn line(kind: LineKind, text: impl AsRef<str>) -> Line {
    Line { kind, text: printable(text.as_ref()) }
}

/// Literal secrets of a file, longest first, in raw and JSON-escaped form. The
/// diff is shown by line, so one that spans lines is hidden line by line.
fn secrets_in(text: &str, path: &Path) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for found in secrets::scan(text, Format::of(path)) {
        let json = serde_json::Value::String(found.value.clone()).to_string();
        out.push(json[1..json.len() - 1].to_string());
        out.extend(found.value.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()));
    }
    out.sort_by(|a, b| b.len().cmp(&a.len()).then(a.cmp(b)));
    out.dedup();
    out
}

pub fn preview(plan: &Plan, home: &Path) -> Vec<Line> {
    let show = |p: &Path| tilde(p, home);
    let mut out = vec![];
    for change in &plan.changes {
        match change {
            Change::Write { path, before, after } => {
                let verb = if before.is_some() { "modify" } else { "create" };
                out.push(line(LineKind::Header, format!("{verb} {}", show(path))));
                let old = before.as_deref().unwrap_or("");
                let mut hide = secrets_in(old, path);
                hide.extend(secrets_in(after, path));
                let clean = |text: &str| {
                    let text = text.trim_end_matches(['\n', '\r']);
                    let masked = hide.iter().fold(text.to_string(), |t, s| t.replace(s, &mask::mask(s)));
                    mask::redact(&masked)
                };
                let diff = TextDiff::from_lines(old, after.as_str());
                for (i, group) in diff.grouped_ops(2).iter().enumerate() {
                    if i > 0 {
                        out.push(line(LineKind::Context, "⋯"));
                    }
                    for change in group.iter().flat_map(|op| diff.iter_changes(op)) {
                        let kind = match change.tag() {
                            ChangeTag::Insert => LineKind::Added,
                            ChangeTag::Delete => LineKind::Removed,
                            ChangeTag::Equal => LineKind::Context,
                        };
                        out.push(line(kind, clean(change.value())));
                    }
                }
            }
            Change::Link { target, link } => {
                out.push(line(LineKind::Header, format!("link {} → {}", show(link), show(target))));
            }
            Change::Tree { to, files, from } => {
                out.push(line(LineKind::Header, format!("copy {from} → {}", show(to))));
                list(&mut out, LineKind::Added, files.iter().map(|f| f.rel.as_str()));
            }
            Change::Remove { path, contents } => {
                let what = if crate::fsops::is_link(path) { "remove link" } else { "remove" };
                out.push(line(LineKind::Header, format!("{what} {}", show(path))));
                list(&mut out, LineKind::Removed, contents.iter().map(String::as_str));
            }
        }
    }
    out.extend(plan.notes.iter().map(|n| line(LineKind::Note, n)));
    out.extend(plan.warnings.iter().map(|w| line(LineKind::Warning, w)));
    out
}

/// Every file is listed for removals: that is what the user is agreeing to.
fn list<'a>(out: &mut Vec<Line>, kind: LineKind, names: impl Iterator<Item = &'a str>) {
    out.extend(names.map(|n| line(kind, n)));
}
