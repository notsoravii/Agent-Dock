//! Reading and *minimally* editing the JSON/JSONC, TOML, YAML and dotenv files
//! agents use.
//!
//! [`apply`] is the only way text gets changed. It performs each edit twice:
//! once on the text (keeping comments and layout) and once on the parsed value.
//! If re-parsing the new text does not give exactly the expected value, the
//! edit is refused, so a formatting quirk can never damage unrelated settings.

mod json;
pub mod secrets;
mod toml;
mod yaml;

use agentdock_core::FileStatus;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// JSON, tolerating comments and trailing commas.
    Json,
    Toml,
    Yaml,
    Dotenv,
}

impl Format {
    pub fn of(path: &Path) -> Option<Format> {
        let name = path.file_name()?.to_string_lossy().to_lowercase();
        if name == ".env" || name.starts_with(".env.") || name.ends_with(".env") {
            return Some(Format::Dotenv);
        }
        match name.rsplit('.').next()? {
            "json" | "jsonc" => Some(Format::Json),
            "toml" => Some(Format::Toml),
            "yml" | "yaml" => Some(Format::Yaml),
            _ => None,
        }
    }
}

/// A change at a JSON-pointer-style location. Array elements are addressed by
/// index. No `Debug`: values may be secrets.
#[derive(Clone, PartialEq)]
pub enum Edit {
    /// Create or replace, creating missing parents.
    Set {
        path: Vec<String>,
        value: Value,
    },
    /// Append to an array, creating it when missing.
    Push {
        path: Vec<String>,
        value: Value,
    },
    Remove {
        path: Vec<String>,
    },
}

impl Edit {
    pub fn set(path: &[&str], value: impl Into<Value>) -> Edit {
        Edit::Set { path: path.iter().map(|s| s.to_string()).collect(), value: value.into() }
    }
    pub fn push(path: &[&str], value: impl Into<Value>) -> Edit {
        Edit::Push { path: path.iter().map(|s| s.to_string()).collect(), value: value.into() }
    }
    pub fn remove(path: &[&str]) -> Edit {
        Edit::Remove { path: path.iter().map(|s| s.to_string()).collect() }
    }
    pub fn path(&self) -> &[String] {
        match self {
            Edit::Set { path, .. } | Edit::Push { path, .. } | Edit::Remove { path } => path,
        }
    }
}

/// Parse a file's text. An empty file is an empty object in every format.
pub fn parse(text: &str, format: Format) -> Result<Value> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let value = match format {
        Format::Json => json::parse(text)?,
        Format::Toml => toml::parse(text)?,
        Format::Yaml => yaml::parse(text)?,
        Format::Dotenv => Value::Object(
            text.lines().filter_map(dotenv_line).map(|(k, v)| (k.to_string(), Value::String(v))).collect(),
        ),
    };
    Ok(if value.is_null() { Value::Object(Map::new()) } else { value })
}

/// Apply `edits` to `original`, changing as little text as possible.
pub fn apply(original: &str, format: Format, edits: &[Edit]) -> Result<String> {
    let (bom, body) = match original.strip_prefix('\u{feff}') {
        Some(rest) => ("\u{feff}", rest),
        None => ("", original),
    };
    let crlf = body.matches("\r\n").count() * 2 > body.matches('\n').count();
    let mut text = body.replace("\r\n", "\n");
    for edit in edits {
        ensure!(!edit.path().is_empty(), "an edit needs a location");
        let mut expected = parse(&text, format)?;
        ensure!(expected.is_object(), "the top level of the file is not a table of settings");
        apply_value(&mut expected, edit)?;
        let next = match format {
            Format::Json => json::edit(&text, edit)?,
            Format::Toml => toml::edit(&text, edit)?,
            Format::Yaml => yaml::edit(&text, edit, &expected)?,
            Format::Dotenv => dotenv_edit(&text, edit)?,
        };
        let actual = parse(&next, format).context("the edited file would no longer parse")?;
        ensure!(
            actual == expected,
            "cannot change {} safely in this file's layout; nothing was modified, please edit it by hand",
            agentdock_core::pointer(edit.path())
        );
        text = next;
    }
    Ok(format!("{bom}{}", if crlf { text.replace('\n', "\r\n") } else { text }))
}

/// The value at a location, if present.
pub fn get<'a>(value: &'a Value, path: &[String]) -> Option<&'a Value> {
    path.iter().try_fold(value, |node, seg| match node {
        Value::Object(map) => map.get(seg),
        Value::Array(items) => items.get(seg.parse::<usize>().ok()?),
        _ => None,
    })
}

fn apply_value(root: &mut Value, edit: &Edit) -> Result<()> {
    let (last, parents) = edit.path().split_last().context("an edit needs a location")?;
    if let Edit::Remove { path } = edit {
        let parent = path[..path.len() - 1].iter().try_fold(root, |node, seg| step(node, seg));
        return match parent {
            Some(Value::Object(map)) if map.contains_key(last) => {
                map.shift_remove(last);
                Ok(())
            }
            Some(Value::Array(items)) if last.parse().is_ok_and(|i: usize| i < items.len()) => {
                items.remove(last.parse()?);
                Ok(())
            }
            _ => bail!("{} does not exist in this file", agentdock_core::pointer(path)),
        };
    }
    let mut node = root;
    for seg in parents {
        if node.is_null() {
            *node = Value::Object(Map::new());
        }
        if let Value::Object(map) = node {
            map.entry(seg.as_str()).or_insert(Value::Null);
        }
        node = step(node, seg).with_context(|| format!("`{seg}` is not a section of this file"))?;
    }
    if node.is_null() {
        *node = Value::Object(Map::new());
    }
    match (edit, node) {
        (Edit::Set { value, .. }, Value::Object(map)) => {
            map.insert(last.clone(), value.clone());
        }
        (Edit::Set { value, .. }, Value::Array(items)) => {
            *items.get_mut(last.parse::<usize>()?).context("no such list entry")? = value.clone();
        }
        (Edit::Push { value, .. }, Value::Object(map)) => {
            let list = map.entry(last.as_str()).or_insert(Value::Null);
            if list.is_null() {
                *list = Value::Array(vec![]);
            }
            list.as_array_mut().with_context(|| format!("`{last}` is not a list"))?.push(value.clone());
        }
        _ => bail!("`{last}` cannot be set here"),
    }
    Ok(())
}

fn step<'a>(node: &'a mut Value, seg: &str) -> Option<&'a mut Value> {
    match node {
        Value::Object(map) => map.get_mut(seg),
        Value::Array(items) => items.get_mut(seg.parse::<usize>().ok()?),
        _ => None,
    }
}

fn dotenv_line(line: &str) -> Option<(&str, String)> {
    let line = line.trim();
    if line.starts_with('#') {
        return None;
    }
    let (key, raw) = line.strip_prefix("export ").unwrap_or(line).split_once('=')?;
    let raw = raw.trim();
    let quoted = |q: char| raw.strip_prefix(q).and_then(|r| r.split_once(q)).map(|(v, _)| v);
    let value = quoted('"').or_else(|| quoted('\'')).unwrap_or_else(|| raw.split(" #").next().unwrap_or("").trim());
    Some((key.trim(), value.to_string()))
}

fn dotenv_edit(text: &str, edit: &Edit) -> Result<String> {
    let [key] = edit.path() else { bail!("dotenv files have no nested settings") };
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    let at = lines.iter().position(|l| dotenv_line(l).is_some_and(|(k, _)| k == key));
    match (edit, at) {
        (Edit::Set { value, .. }, at) => {
            let value = value.as_str().context("dotenv values are text")?;
            ensure!(!value.contains(['\n', '"']), "this value cannot be stored in a dotenv file");
            let line =
                if value.contains([' ', '#', '\'']) { format!("{key}=\"{value}\"") } else { format!("{key}={value}") };
            match at {
                Some(i) => lines[i] = line,
                None => lines.push(line),
            }
        }
        (Edit::Remove { .. }, Some(i)) => {
            lines.remove(i);
        }
        _ => bail!("dotenv files only support setting and removing keys"),
    }
    Ok(lines.iter().map(|l| format!("{l}\n")).collect())
}

/// Largest configuration file we are willing to parse. Claude Code's state
/// file grows with use, so this is generous.
const MAX_BYTES: u64 = 64 * 1024 * 1024;

/// A file read from disk. Missing and broken files are ordinary outcomes.
pub struct Doc {
    pub value: Value,
    pub status: FileStatus,
}

pub fn load(path: &Path) -> Doc {
    let fail = |status| Doc { value: Value::Object(Map::new()), status };
    let Some(format) = Format::of(path) else {
        return fail(FileStatus::Unreadable("unknown file type".into()));
    };
    match std::fs::metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return fail(FileStatus::Missing),
        Err(e) => return fail(FileStatus::Unreadable(e.to_string())),
        Ok(m) if !m.is_file() => return fail(FileStatus::Unreadable("not a regular file".into())),
        Ok(m) if m.len() > MAX_BYTES => return fail(FileStatus::Unreadable("file is too large".into())),
        Ok(_) => {}
    }
    match std::fs::read_to_string(path) {
        Err(e) => fail(FileStatus::Unreadable(e.to_string())),
        Ok(text) => match parse(&text, format) {
            Ok(value) => Doc { value, status: FileStatus::Ok },
            // Parser messages can quote the offending line.
            Err(e) => fail(FileStatus::Malformed(agentdock_core::mask::redact(&format!("{e:#}")))),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn formats_are_recognised_by_file_name() {
        for (name, format) in [
            ("a/settings.json", Some(Format::Json)),
            ("opencode.jsonc", Some(Format::Json)),
            ("config.toml", Some(Format::Toml)),
            (".aider.conf.yml", Some(Format::Yaml)),
            (".env", Some(Format::Dotenv)),
            (".env.local", Some(Format::Dotenv)),
            ("SKILL.md", None),
        ] {
            assert_eq!(Format::of(Path::new(name)), format, "{name}");
        }
    }

    #[test]
    fn empty_files_are_empty_objects_and_editable() {
        for format in [Format::Json, Format::Toml, Format::Yaml] {
            assert_eq!(parse("", format).unwrap(), json!({}));
            let out = apply("", format, &[Edit::set(&["a", "b"], json!({"c": [1, "x"]}))]).unwrap();
            assert_eq!(parse(&out, format).unwrap(), json!({"a": {"b": {"c": [1, "x"]}}}), "{out}");
        }
    }

    #[test]
    fn line_endings_and_bom_survive() {
        let out = apply("\u{feff}{\r\n  \"a\": 1\r\n}\r\n", Format::Json, &[Edit::set(&["b"], 2)]).unwrap();
        assert!(out.starts_with('\u{feff}'));
        assert_eq!(out.matches('\n').count(), out.matches("\r\n").count());
        let out = apply("a = 1\r\n\r\n[t]\r\nb = 2\r\n", Format::Toml, &[Edit::set(&["t", "c"], 3)]).unwrap();
        assert_eq!(out.matches('\n').count(), out.matches("\r\n").count(), "{out:?}");
    }

    #[test]
    fn removing_something_absent_is_an_error_not_a_no_op() {
        for (text, format) in
            [("{}", Format::Json), ("", Format::Toml), ("a: 1\n", Format::Yaml), ("A=1\n", Format::Dotenv)]
        {
            assert!(apply(text, format, &[Edit::remove(&["zzz"])]).is_err());
        }
    }

    #[test]
    fn malformed_input_is_never_edited() {
        for (text, format) in [("{\"a\": ", Format::Json), ("a = ", Format::Toml), ("a: [1", Format::Yaml)] {
            assert!(apply(text, format, &[Edit::set(&["b"], 1)]).is_err());
        }
    }

    #[test]
    fn dotenv_edits_touch_one_line() {
        let text = "# keys\nexport A=\"1 2\"\nB=x # note\n";
        assert_eq!(parse(text, Format::Dotenv).unwrap(), json!({"A": "1 2", "B": "x"}));
        let out = apply(text, Format::Dotenv, &[Edit::set(&["B"], "y"), Edit::set(&["C"], "z w")]).unwrap();
        assert_eq!(out, "# keys\nexport A=\"1 2\"\nB=y\nC=\"z w\"\n");
    }

    #[test]
    fn load_reports_missing_and_malformed_without_leaking() {
        let dir = std::env::temp_dir().join(format!("agentdock-config-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(load(&dir.join("none.json")).status, FileStatus::Missing);
        let bad = dir.join("bad.toml");
        std::fs::write(&bad, "key = sk-abcdefghijklmnopqrstuvwxyz\n").unwrap();
        let FileStatus::Malformed(message) = load(&bad).status else { panic!("expected malformed") };
        assert!(!message.contains("abcdefghijkl"), "{message}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn parse_errors_do_not_quote_the_file() {
        for (text, format) in [
            ("ok = 1\napi_key = \"hunter2\n", Format::Toml),
            ("a: 1\napi_key: \"hunter2\n b: [", Format::Yaml),
            ("{\"api_key\": \"hunter2\", hunter2 }", Format::Json),
            ("{\"api_key\": hunter2}", Format::Json),
        ] {
            let error = format!("{:#}", parse(text, format).unwrap_err());
            assert!(!error.contains("hunter2"), "{error}");
        }
    }
}
