use crate::Edit;
use anyhow::{Context, Result, bail};
use jsonc_parser::cst::{CstInputValue, CstNode, CstRootNode};
use jsonc_parser::{ParseOptions, parse_to_serde_value};
use serde_json::Value;

/// Comments and trailing commas are normal in agent configs. Anything looser
/// is rejected: the agent itself would fail to read it.
fn options() -> ParseOptions {
    ParseOptions {
        allow_comments: true,
        allow_trailing_commas: true,
        allow_loose_object_property_names: false,
        allow_missing_commas: false,
        allow_single_quoted_strings: false,
        allow_hexadecimal_numbers: false,
        allow_unary_plus_numbers: false,
        allow_bare_decimal_point_numbers: false,
        allow_extended_string_escapes: false,
        allow_non_finite_numbers: false,
    }
}

pub fn parse(text: &str) -> Result<Value> {
    let value: Option<Value> = parse_to_serde_value(text, &options()).map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(value.unwrap_or(Value::Null))
}

fn input(value: &Value) -> CstInputValue {
    match value {
        Value::Null => CstInputValue::Null,
        Value::Bool(b) => CstInputValue::Bool(*b),
        Value::Number(n) => CstInputValue::Number(n.to_string()),
        Value::String(s) => CstInputValue::String(s.clone()),
        Value::Array(items) => CstInputValue::Array(items.iter().map(input).collect()),
        Value::Object(map) => CstInputValue::Object(map.iter().map(|(k, v)| (k.clone(), input(v))).collect()),
    }
}

/// Step into a child, creating it as an empty object when `create` is set.
fn child(node: &CstNode, seg: &str, create: bool) -> Result<CstNode> {
    if let Some(array) = node.as_array() {
        let index: usize = seg.parse().context("list entries are addressed by number")?;
        return array.elements().into_iter().nth(index).context("no such list entry");
    }
    let object = node.as_object().with_context(|| format!("cannot look up `{seg}` inside a plain value"))?;
    let empty = || CstInputValue::Object(vec![]);
    let prop = match object.get(seg) {
        Some(prop) => {
            if create && prop.value().is_some_and(|v| v.as_null_keyword().is_some()) {
                prop.set_value(empty());
            }
            prop
        }
        None if create => object.append(seg, empty()),
        None => bail!("`{seg}` does not exist"),
    };
    prop.value().context("property without a value")
}

pub fn edit(text: &str, edit: &Edit) -> Result<String> {
    let blank = text.trim().is_empty();
    let root = CstRootNode::parse(if blank { "{}\n" } else { text }, &options()).map_err(|e| anyhow::anyhow!("{e}"))?;
    let object = root.object_value_or_create().context("the top level is not an object")?;
    let (last, parents) = edit.path().split_last().context("empty location")?;
    let create = !matches!(edit, Edit::Remove { .. });
    let mut node = CstNode::from(jsonc_parser::cst::CstContainerNode::Object(object));
    for seg in parents {
        node = child(&node, seg, create)?;
    }
    match edit {
        Edit::Set { value, .. } => match (node.as_object(), node.as_array()) {
            (Some(object), _) => match object.get(last) {
                Some(prop) => prop.set_value(input(value)),
                None => {
                    object.append(last, input(value));
                }
            },
            (_, Some(array)) => {
                let index: usize = last.parse()?;
                let old = array.elements().into_iter().nth(index).context("no such list entry")?;
                old.remove();
                array.insert(index, input(value));
            }
            _ => bail!("`{last}` cannot be set inside a plain value"),
        },
        Edit::Push { value, .. } => {
            let object = node.as_object().context("not an object")?;
            object.array_value_or_create(last).with_context(|| format!("`{last}` is not a list"))?.append(input(value));
        }
        Edit::Remove { .. } => match node.as_object() {
            Some(object) => object.get(last).with_context(|| format!("`{last}` does not exist"))?.remove(),
            None => child(&node, last, false)?.remove(),
        },
    }
    Ok(root.to_string())
}

#[cfg(test)]
mod tests {
    use crate::{Edit, Format, apply};
    use serde_json::json;

    const ORIGINAL: &str = r#"{
  // keep me
  "theme": "dark",   /* and me */
  "mcpServers": {
    "one": { "command": "a", "args": ["x"] },
    // about two
    "two": {
      "command": "b",
    },
  },
  "last": [1, 2,   3]
}
"#;

    #[test]
    fn adding_a_server_leaves_every_other_line_alone() {
        let out =
            apply(ORIGINAL, Format::Json, &[Edit::set(&["mcpServers", "three"], json!({"command": "c"}))]).unwrap();
        for line in ORIGINAL.lines().filter(|l| l.trim() != "}," && l.trim() != "}") {
            assert!(out.contains(line), "lost {line:?} in\n{out}");
        }
        assert!(out.contains("\"three\""));
    }

    #[test]
    fn add_then_remove_restores_the_value() {
        let edits =
            [Edit::set(&["mcpServers", "three"], json!({"command": "c"})), Edit::remove(&["mcpServers", "three"])];
        let out = apply(ORIGINAL, Format::Json, &edits).unwrap();
        assert!(out.contains("// keep me") && out.contains("// about two") && !out.contains("three"), "{out}");
    }

    #[test]
    fn list_entries_can_be_pushed_replaced_and_removed() {
        let edits = [
            Edit::push(&["last"], 4),
            Edit::set(&["last", "0"], 9),
            Edit::remove(&["last", "1"]),
            Edit::push(&["fresh"], "v"),
        ];
        let out = apply(ORIGINAL, Format::Json, &edits).unwrap();
        let value = crate::parse(&out, Format::Json).unwrap();
        assert_eq!(value["last"], json!([9, 3, 4]));
        assert_eq!(value["fresh"], json!(["v"]));
    }

    #[test]
    fn duplicate_keys_are_refused_rather_than_guessed() {
        let text = "{\"s\": {\"a\": 1}, \"s\": {\"a\": 2}}";
        assert!(apply(text, Format::Json, &[Edit::set(&["s", "a"], 3)]).is_err());
    }
}
