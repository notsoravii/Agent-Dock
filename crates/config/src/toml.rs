use crate::Edit;
use anyhow::{Context, Result, bail};
use serde_json::{Map, Number, Value};
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, TableLike, value as toml_value};

pub fn parse(text: &str) -> Result<Value> {
    let doc: DocumentMut = text.parse().map_err(|e| explain(text, e))?;
    Ok(from_table(doc.as_table()))
}

/// The library's own message quotes the offending line, which may be a secret.
fn explain(text: &str, error: toml_edit::TomlError) -> anyhow::Error {
    let at = error.span().and_then(|s| text.get(..s.start));
    let place = at.map_or(String::new(), |t| format!("line {}: ", t.matches('\n').count() + 1));
    anyhow::anyhow!("{place}{}", error.message().replace('\n', ", "))
}

fn from_table(table: &dyn TableLike) -> Value {
    Value::Object(table.iter().map(|(k, item)| (k.to_string(), from_item(item))).collect::<Map<_, _>>())
}

fn from_item(item: &Item) -> Value {
    match item {
        Item::None => Value::Null,
        Item::Value(v) => from_value(v),
        Item::Table(t) => from_table(t),
        Item::ArrayOfTables(list) => Value::Array(list.iter().map(|t| from_table(t)).collect()),
    }
}

fn from_value(v: &toml_edit::Value) -> Value {
    use toml_edit::Value as T;
    match v {
        T::String(s) => Value::String(s.value().clone()),
        T::Integer(i) => Value::Number((*i.value()).into()),
        T::Float(f) => Number::from_f64(*f.value()).map_or_else(|| Value::String(f.value().to_string()), Value::Number),
        T::Boolean(b) => Value::Bool(*b.value()),
        T::Datetime(d) => Value::String(d.value().to_string()),
        T::Array(a) => Value::Array(a.iter().map(from_value).collect()),
        T::InlineTable(t) => from_table(t),
    }
}

fn to_value(value: &Value) -> Result<toml_edit::Value> {
    Ok(match value {
        Value::Null => bail!("TOML has no null value"),
        Value::Bool(b) => (*b).into(),
        Value::Number(n) => match (n.as_i64(), n.as_f64()) {
            (Some(i), _) => i.into(),
            (None, Some(f)) => f.into(),
            _ => bail!("number out of range"),
        },
        Value::String(s) => s.as_str().into(),
        Value::Array(items) => {
            let mut array = Array::new();
            for item in items {
                array.push(to_value(item)?);
            }
            array.into()
        }
        Value::Object(map) => {
            let mut table = InlineTable::new();
            for (k, v) in map {
                table.insert(k, to_value(v)?);
            }
            table.into()
        }
    })
}

/// Objects become `[section]` tables unless their parent is written inline.
fn to_item(value: &Value, inline: bool) -> Result<Item> {
    match value {
        Value::Object(map) if !inline => {
            let mut table = Table::new();
            for (k, v) in map {
                table.insert(k, to_item(v, false)?);
            }
            Ok(Item::Table(table))
        }
        other => Ok(toml_value(to_value(other)?)),
    }
}

pub fn edit(text: &str, edit: &Edit) -> Result<String> {
    let mut doc: DocumentMut = text.parse().map_err(|e| explain(text, e))?;
    let (last, parents) = edit.path().split_last().context("empty location")?;
    let create = !matches!(edit, Edit::Remove { .. });
    let mut item = doc.as_item_mut();
    for seg in parents {
        let inline = item.is_inline_table();
        let table = item.as_table_like_mut().with_context(|| format!("`{seg}` is not inside a table"))?;
        if table.get(seg).is_none() {
            if !create {
                bail!("`{seg}` does not exist");
            }
            let fresh = if inline {
                toml_value(InlineTable::new())
            } else {
                // Implicit: no empty `[mcp_servers]` header above `[mcp_servers.x]`.
                let mut section = Table::new();
                section.set_implicit(true);
                Item::Table(section)
            };
            table.insert(seg, fresh);
        }
        item = table.get_mut(seg).context("just inserted")?;
    }
    let inline = item.is_inline_table();
    let table = item.as_table_like_mut().context("the parent is not a table")?;
    match edit {
        Edit::Set { value, .. } => {
            let mut item = to_item(value, inline)?;
            // Keep a comment that trails the old value.
            if let (Some(old), Some(new)) = (table.get(last).and_then(Item::as_value), item.as_value_mut()) {
                *new.decor_mut() = old.decor().clone();
            }
            table.insert(last, item);
        }
        Edit::Push { value, .. } => {
            if table.get(last).is_none() {
                table.insert(last, toml_value(Array::new()));
            }
            let array =
                table.get_mut(last).and_then(Item::as_array_mut).with_context(|| format!("`{last}` is not a list"))?;
            array.push(to_value(value)?);
        }
        Edit::Remove { .. } => {
            table.remove(last).with_context(|| format!("`{last}` does not exist"))?;
            // An implicit table has no header of its own, so an empty one would
            // vanish from the text. Keep the section visible.
            if table.is_empty()
                && let Some(section) = item.as_table_mut()
            {
                section.set_implicit(false);
            }
        }
    }
    let out = doc.to_string();
    // A comment that opens the file belongs to the file, not to its first
    // setting, so it stays when that setting is removed.
    let opening = |l: &&str| l.trim().is_empty() || l.trim_start().starts_with('#');
    let header: String = text.split_inclusive('\n').take_while(opening).collect();
    Ok(if header.trim().is_empty() || out.starts_with(&header) { out } else { header + out.trim_start_matches('\n') })
}

#[cfg(test)]
mod tests {
    use crate::{Edit, Format, apply, parse};
    use serde_json::json;

    const ORIGINAL: &str = r#"# my codex config
model = "gpt-6.2-sol"  # favourite

[mcp_servers.one]  # first
command = "a"
args = ["x",
        "y"]

[mcp_servers.one.env]
A = "1"

[projects.'C:\work']
trust_level = "trusted"
"#;

    #[test]
    fn adding_a_server_is_a_pure_insertion() {
        let out = apply(
            ORIGINAL,
            Format::Toml,
            &[Edit::set(&["mcp_servers", "two"], json!({"command": "b", "env": {"K": "v"}}))],
        )
        .unwrap();
        for line in ORIGINAL.lines() {
            assert!(out.contains(line), "lost {line:?} in\n{out}");
        }
        assert!(out.contains("[mcp_servers.two]\ncommand = \"b\"") && out.contains("[mcp_servers.two.env]"), "{out}");
    }

    #[test]
    fn add_then_remove_is_the_identity() {
        let edits =
            [Edit::set(&["mcp_servers", "two"], json!({"command": "b"})), Edit::remove(&["mcp_servers", "two"])];
        assert_eq!(apply(ORIGINAL, Format::Toml, &edits).unwrap(), ORIGINAL);
    }

    #[test]
    fn comments_around_changed_settings_survive() {
        let out = apply(ORIGINAL, Format::Toml, &[Edit::set(&["model"], "other")]).unwrap();
        assert!(out.starts_with("# my codex config\nmodel = \"other\"  # favourite\n"), "{out}");
        let out = apply(ORIGINAL, Format::Toml, &[Edit::remove(&["model"])]).unwrap();
        assert!(out.starts_with("# my codex config\n[mcp_servers.one]  # first"), "{out}");
    }

    #[test]
    fn removing_the_last_entry_keeps_the_section() {
        let out = apply("[a.b]\nc = 1\n", Format::Toml, &[Edit::remove(&["a", "b"])]).unwrap();
        assert_eq!(parse(&out, Format::Toml).unwrap(), json!({"a": {}}));
    }

    #[test]
    fn inline_parents_stay_inline() {
        let out = apply(
            "mcp_servers = { a = { command = \"x\" } }\n",
            Format::Toml,
            &[Edit::set(&["mcp_servers", "b"], json!({"command": "y"}))],
        )
        .unwrap();
        assert_eq!(parse(&out, Format::Toml).unwrap()["mcp_servers"]["b"]["command"], "y");
    }

    #[test]
    fn arrays_of_tables_are_read() {
        let value = parse("[[skills.config]]\npath = \"p\"\nenabled = false\n", Format::Toml).unwrap();
        assert_eq!(value, json!({"skills": {"config": [{"path": "p", "enabled": false}]}}));
    }
}
