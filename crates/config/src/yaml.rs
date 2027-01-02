//! YAML editing by line ranges. YAML has no lossless writer we trust with other
//! people's comments, so edits replace, insert or delete whole blocks located by
//! indentation. Layouts this cannot follow (non-empty flow collections, deep
//! edits inside lists) are refused; `crate::apply` verifies the rest.

use crate::Edit;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Number, Value};
use yaml_rust2::{Yaml, YamlLoader};

pub fn parse(text: &str) -> Result<Value> {
    let docs = YamlLoader::load_from_str(text).map_err(|e| anyhow::anyhow!("{e}"))?;
    ensure!(docs.len() <= 1, "files with several YAML documents are not supported");
    docs.first().map_or(Ok(Value::Null), convert)
}

fn convert(node: &Yaml) -> Result<Value> {
    Ok(match node {
        Yaml::Real(text) => match text.parse::<f64>().ok().and_then(Number::from_f64) {
            Some(n) => Value::Number(n),
            None => Value::String(text.clone()),
        },
        Yaml::Integer(i) => Value::Number((*i).into()),
        Yaml::String(s) => Value::String(s.clone()),
        Yaml::Boolean(b) => Value::Bool(*b),
        Yaml::Array(items) => Value::Array(items.iter().map(convert).collect::<Result<_>>()?),
        Yaml::Hash(hash) => {
            let mut map = Map::new();
            for (k, v) in hash {
                let key = match convert(k)? {
                    Value::String(s) => s,
                    other => other.to_string(),
                };
                map.insert(key, convert(v)?);
            }
            Value::Object(map)
        }
        Yaml::Null => Value::Null,
        Yaml::Alias(_) | Yaml::BadValue => bail!("unsupported YAML construct"),
    })
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

fn significant(line: &str) -> bool {
    let t = line.trim();
    !(t.is_empty() || t.starts_with('#') || t == "---" || t == "..." || t.starts_with('%'))
}

fn is_item(line: &str) -> bool {
    let t = line.trim_start_matches(' ');
    t == "-" || t.starts_with("- ")
}

/// Split `key: rest`, handling quoted keys.
fn key_of(line: &str) -> Option<(String, &str)> {
    let t = line.trim_start_matches(' ');
    if let Some(quote) = t.chars().next().filter(|c| matches!(c, '"' | '\'')) {
        let (key, rest) = t[1..].split_once(quote)?;
        return Some((key.to_string(), rest.trim_start().strip_prefix(':')?.trim()));
    }
    let at = t.match_indices(':').map(|(i, _)| i).find(|i| matches!(t.as_bytes().get(i + 1), None | Some(b' ')))?;
    Some((t[..at].trim_end().to_string(), t[at + 1..].trim()))
}

#[derive(Clone, Copy)]
struct Block {
    start: usize,
    end: usize,
    indent: usize,
}

/// Lines `lo..hi` hold one collection: its indentation and whether it is a list.
fn collection(lines: &[String], lo: usize, hi: usize) -> Option<(usize, bool)> {
    let first = (lo..hi).find(|i| significant(&lines[*i]))?;
    Some((indent_of(&lines[first]), is_item(&lines[first])))
}

fn entries(lines: &[String], lo: usize, hi: usize) -> Vec<Block> {
    let Some((indent, list)) = collection(lines, lo, hi) else { return vec![] };
    let starts: Vec<usize> = (lo..hi)
        .filter(|i| {
            let line = &lines[*i];
            // In a mapping, `- x` at the same indentation belongs to the key above.
            significant(line) && indent_of(line) == indent && is_item(line) == list
        })
        .collect();
    starts
        .iter()
        .enumerate()
        .map(|(n, &start)| {
            let limit = starts.get(n + 1).copied().unwrap_or(hi);
            // Trailing blanks and comments introduce whatever comes next.
            let end = (start..limit).rev().find(|i| significant(&lines[*i])).unwrap_or(start) + 1;
            Block { start, end, indent }
        })
        .collect()
}

fn lookup(lines: &[String], lo: usize, hi: usize, seg: &str) -> Option<Block> {
    let blocks = entries(lines, lo, hi);
    match collection(lines, lo, hi)? {
        (_, true) => blocks.into_iter().nth(seg.parse().ok()?),
        (_, false) => blocks.into_iter().find(|b| key_of(&lines[b.start]).is_some_and(|(k, _)| k == seg)),
    }
}

fn strip_comment(rest: &str) -> &str {
    if rest.starts_with('#') { "" } else { rest.split(" #").next().unwrap_or(rest).trim() }
}

/// Make sure the value of the key at `block` can take block-style children.
/// Returns true when it is currently empty.
fn open_block(lines: &[String], block: Block) -> Result<bool> {
    let (key, rest) = key_of(&lines[block.start]).context("expected a key")?;
    match strip_comment(rest) {
        "" => Ok(block.end == block.start + 1),
        "{}" | "[]" | "null" | "~" => Ok(true),
        r if r.starts_with(['{', '[']) => {
            bail!("`{key}` is written on one line; expand it into block style or edit it by hand")
        }
        _ => bail!("`{key}` is not a section"),
    }
}

fn scalar(value: &Value) -> String {
    match value {
        Value::String(s) => {
            let plain = !s.is_empty()
                && s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/'))
                && !["true", "false", "null", "yes", "no", "on", "off", "y", "n"].contains(&s.to_lowercase().as_str());
            // A JSON string is a valid double-quoted YAML scalar.
            if plain { s.clone() } else { value.to_string() }
        }
        other => other.to_string(),
    }
}

fn render(prefix: &str, value: &Value, indent: usize) -> Vec<String> {
    let pad = " ".repeat(indent);
    match value {
        Value::Object(map) if !map.is_empty() => {
            let mut out = vec![format!("{pad}{prefix}")];
            for (k, v) in map {
                out.extend(render(&format!("{}:", scalar(&Value::String(k.clone()))), v, indent + 2));
            }
            out
        }
        Value::Array(items) if !items.is_empty() => {
            let mut out = vec![format!("{pad}{prefix}")];
            for item in items {
                out.extend(render_item(item, indent + 2));
            }
            out
        }
        other => vec![format!("{pad}{prefix} {}", scalar(other))],
    }
}

fn render_item(value: &Value, indent: usize) -> Vec<String> {
    let pad = " ".repeat(indent);
    match value {
        Value::Object(map) if !map.is_empty() => {
            // `- first: …` with the remaining keys aligned under it.
            let mut out = render("", value, indent);
            out.remove(0);
            out[0] = format!("{pad}- {}", &out[0][indent + 2..]);
            out
        }
        Value::Array(items) if !items.is_empty() => vec![format!("{pad}- {value}")],
        other => vec![format!("{pad}- {}", scalar(other))],
    }
}

/// Rewrite the text after `key:` on one line, keeping any trailing comment.
fn set_inline(line: &str, new_rest: &str) -> String {
    let line = line.trim_end();
    let (_, rest) = key_of(line).expect("caller checked this is a key line");
    let head = line[..line.len() - rest.len()].trim_end();
    let comment = if rest.starts_with('#') { Some(rest) } else { rest.find(" #").map(|i| &rest[i + 1..]) };
    let mut out = head.to_string();
    for part in [Some(new_rest).filter(|r| !r.is_empty()), comment].into_iter().flatten() {
        out.push(' ');
        out.push_str(part);
    }
    out
}

pub fn edit(text: &str, edit: &Edit, expected: &Value) -> Result<String> {
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    let path = edit.path();
    // An explicit empty document (`{}`) becomes an empty file we can append to.
    if let Some(i) = lines.iter().position(|l| significant(l)).filter(|i| lines[*i].trim() == "{}") {
        lines.remove(i);
    }

    // Follow the path as far as it exists.
    let (mut lo, mut hi) = (0, lines.len());
    let mut found: Vec<Block> = vec![];
    for (depth, seg) in path.iter().enumerate() {
        let Some(block) = lookup(&lines, lo, hi, seg) else { break };
        found.push(block);
        if depth + 1 < path.len() {
            ensure!(!is_item(&lines[block.start]), "edits inside list entries are not supported for YAML");
            if open_block(&lines, block)? {
                break;
            }
        }
        (lo, hi) = (block.start + 1, block.end);
    }
    let complete = found.len() == path.len();
    let last = path.last().context("empty location")?;

    match edit {
        Edit::Remove { .. } => {
            ensure!(complete, "`{last}` does not exist");
            let block = found[found.len() - 1];
            lines.drain(block.start..block.end);
            if let Some(parent) = found.len().checked_sub(2).map(|i| found[i]) {
                let empty = match crate::get(expected, &path[..path.len() - 1]) {
                    Some(Value::Object(map)) if map.is_empty() => Some("{}"),
                    Some(Value::Array(items)) if items.is_empty() => Some("[]"),
                    _ => None,
                };
                if let Some(empty) = empty {
                    lines[parent.start] = set_inline(&lines[parent.start], empty);
                }
            }
        }
        Edit::Set { value, .. } if complete => {
            let block = found[found.len() - 1];
            let new = if is_item(&lines[block.start]) {
                render_item(value, block.indent)
            } else {
                render(&format!("{}:", scalar(&Value::String(last.clone()))), value, block.indent)
            };
            lines.splice(block.start..block.end, new);
        }
        Edit::Push { value, .. } if complete => {
            let block = found[found.len() - 1];
            if open_block(&lines, block)? {
                lines[block.start] = set_inline(&lines[block.start], "");
                lines.splice(block.start + 1..block.start + 1, render_item(value, block.indent + 2));
            } else {
                let (indent, list) = collection(&lines, block.start + 1, block.end).context("empty list")?;
                ensure!(list, "`{last}` is not a list");
                lines.splice(block.end..block.end, render_item(value, indent));
            }
        }
        Edit::Set { value, .. } | Edit::Push { value, .. } => {
            // Wrap the value in the parents that do not exist yet.
            let mut value =
                if matches!(edit, Edit::Push { .. }) { Value::Array(vec![value.clone()]) } else { value.clone() };
            for seg in path[found.len() + 1..].iter().rev() {
                value = Value::Object(Map::from_iter([(seg.clone(), value)]));
            }
            let key = format!("{}:", scalar(&Value::String(path[found.len()].clone())));
            match found.last().copied() {
                None => {
                    let indent = collection(&lines, 0, lines.len()).map_or(0, |(i, _)| i);
                    lines.extend(render(&key, &value, indent));
                }
                Some(parent) if open_block(&lines, parent)? => {
                    lines[parent.start] = set_inline(&lines[parent.start], "");
                    lines.splice(parent.start + 1..parent.start + 1, render(&key, &value, parent.indent + 2));
                }
                Some(parent) => {
                    let (indent, _) = collection(&lines, parent.start + 1, parent.end).context("empty section")?;
                    lines.splice(parent.end..parent.end, render(&key, &value, indent));
                }
            }
        }
    }
    Ok(lines.iter().map(|l| format!("{l}\n")).collect())
}

#[cfg(test)]
mod tests {
    use crate::{Edit, Format, apply, parse};
    use serde_json::json;

    const GOOSE: &str = r#"# goose
active_provider: anthropic   # current
extensions:
  developer:
    enabled: true
    type: builtin

  # my files
  files:
    type: stdio
    cmd: npx
    args: ["-y", "server: fs", "/tmp"]
    envs: {}
GOOSE_MODE: "smart_approve"
"#;

    fn lost_lines(before: &str, after: &str) -> Vec<String> {
        before.lines().filter(|l| !after.contains(*l)).map(String::from).collect()
    }

    #[test]
    fn inserting_a_mapping_entry_is_a_pure_insertion() {
        let server = json!({"type": "stdio", "enabled": true, "cmd": "uvx", "args": ["a b", "-x"], "envs": {}});
        let out = apply(GOOSE, Format::Yaml, &[Edit::set(&["extensions", "git"], server.clone())]).unwrap();
        assert_eq!(lost_lines(GOOSE, &out), Vec::<String>::new(), "{out}");
        assert_eq!(parse(&out, Format::Yaml).unwrap()["extensions"]["git"], server);
    }

    #[test]
    fn add_then_remove_is_the_identity() {
        let edits = [Edit::set(&["extensions", "git"], json!({"cmd": "x"})), Edit::remove(&["extensions", "git"])];
        assert_eq!(apply(GOOSE, Format::Yaml, &edits).unwrap(), GOOSE);
    }

    #[test]
    fn removing_the_last_entry_leaves_an_empty_section() {
        let out = apply("a:  # note\n  b: 1\nc: 2\n", Format::Yaml, &[Edit::remove(&["a", "b"])]).unwrap();
        assert_eq!(out, "a: {} # note\nc: 2\n");
        let out = apply(&out, Format::Yaml, &[Edit::set(&["a", "d"], 5)]).unwrap();
        assert_eq!(out, "a: # note\n  d: 5\nc: 2\n");
    }

    #[test]
    fn expanding_an_empty_mapping_with_trailing_spaces() {
        let out = apply("a: {}   \nb: 2\n", Format::Yaml, &[Edit::set(&["a", "x"], 1)]).unwrap();
        assert_eq!(out, "a:\n  x: 1\nb: 2\n");
    }

    #[test]
    fn removing_the_last_entry_preserves_a_comment_with_trailing_spaces() {
        let out = apply("a:   # note  \n  b: 1\n", Format::Yaml, &[Edit::remove(&["a", "b"])]).unwrap();
        assert_eq!(out, "a: {} # note\n");
    }

    #[test]
    fn lists_work_at_either_indentation_style() {
        for text in [
            "mcpServers:\n- name: a\n  command: x\nmodels: []\n",
            "mcpServers:\n  - name: a\n    command: x\nmodels: []\n",
        ] {
            let edits = [
                Edit::push(&["mcpServers"], json!({"name": "b", "args": ["-y"]})),
                Edit::push(&["models"], json!({"name": "m"})),
                Edit::remove(&["mcpServers", "0"]),
            ];
            let value = parse(&apply(text, Format::Yaml, &edits).unwrap(), Format::Yaml).unwrap();
            assert_eq!(value, json!({"mcpServers": [{"name": "b", "args": ["-y"]}], "models": [{"name": "m"}]}));
        }
    }

    #[test]
    fn strings_that_look_like_other_types_stay_strings() {
        for tricky in
            ["yes", "123", "null", "a: b", "#x", "- x", "", "multi\nline", "${{ secrets.X }}", "\\path", "'q'"]
        {
            let out = apply("", Format::Yaml, &[Edit::set(&["k"], tricky)]).unwrap();
            assert_eq!(parse(&out, Format::Yaml).unwrap()["k"], tricky, "{out}");
        }
    }

    #[test]
    fn one_line_collections_are_refused_not_mangled() {
        let err = apply("extensions: {a: {b: 1}}\n", Format::Yaml, &[Edit::set(&["extensions", "c"], 1)]).unwrap_err();
        assert!(err.to_string().contains("one line"), "{err}");
    }

    #[test]
    fn block_scalars_that_look_like_keys_are_not_confused() {
        let text = "prompt: |\n  extensions:\n    x: 1\nextensions:\n  y:\n    z: 1\n";
        let out = apply(text, Format::Yaml, &[Edit::remove(&["extensions", "y"])]).unwrap();
        assert_eq!(out, "prompt: |\n  extensions:\n    x: 1\nextensions: {}\n");
    }

    #[test]
    fn several_documents_are_refused() {
        assert!(parse("a: 1\n---\nb: 2\n", Format::Yaml).is_err());
    }
}
