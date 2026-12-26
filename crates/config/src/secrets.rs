//! Finding literal secrets inside configuration, and swapping them for
//! placeholders so a copy of the file can be stored without them.

use crate::{Format, parse};
use agentdock_core::mask::{is_reference, is_secret_name, looks_like_secret, redact_url, secret_args};
use anyhow::{Result, ensure};
use serde_json::Value;

/// A literal secret and where it was found. No `Debug`.
#[derive(Clone, PartialEq, Eq)]
pub struct Found {
    pub pointer: Vec<String>,
    pub value: String,
}

/// Every string in the value that is a credential by name or by shape.
pub fn find(value: &Value) -> Vec<Found> {
    let mut out = vec![];
    walk(value, &mut vec![], false, &mut out);
    out
}

fn walk(node: &Value, path: &mut Vec<String>, secret: bool, out: &mut Vec<Found>) {
    match node {
        Value::String(text) => {
            let hit = secret || looks_like_secret(text) || redact_url(text) != *text;
            if hit && !text.is_empty() && !is_reference(text) {
                out.push(Found { pointer: path.clone(), value: text.clone() });
            } else if secret && let Some((_, default)) = text.split_once(":-") {
                // `${DB_PASSWORD:-hunter2}`
                let default = default.trim_end_matches('}');
                if !default.is_empty() && !is_reference(default) {
                    out.push(raw(default));
                }
            }
        }
        Value::Array(items) => {
            let texts: Vec<String> = items.iter().map(|i| i.as_str().unwrap_or("").to_string()).collect();
            for (i, (item, flagged)) in items.iter().zip(secret_args(&texts)).enumerate() {
                path.push(i.to_string());
                walk(item, path, secret || flagged, out);
                path.pop();
            }
        }
        Value::Object(map) => {
            for (key, child) in map {
                // These hold the *names* of variables (Codex, Goose).
                if key == "env_http_headers" || (matches!(key.as_str(), "env_vars" | "env_keys") && child.is_array()) {
                    continue;
                }
                path.push(key.clone());
                match child {
                    // An unquoted numeric password; other numbers are limits.
                    Value::Number(n) if key.to_lowercase().contains("passw") => {
                        out.push(Found { pointer: path.clone(), value: n.to_string() });
                    }
                    _ => walk(child, path, secret || is_secret_name(key), out),
                }
                path.pop();
            }
        }
        _ => {}
    }
}

/// Every literal secret in a file. Structure is used where the text parses;
/// comments, repeated dotenv keys, private keys and broken files are searched
/// line by line, because parsing does not show them.
pub fn scan(text: &str, format: Option<Format>) -> Vec<Found> {
    let parsed = format.map(|f| parse(text, f));
    let mut found = match &parsed {
        Some(Ok(value)) => find(value),
        _ => vec![],
    };
    if format.is_some() {
        let whole = format == Some(Format::Dotenv) || matches!(parsed, Some(Err(_)));
        let comment = |l: &str| l.trim_start().starts_with(['#', ';']) || l.trim_start().starts_with("//");
        for line in text.lines().filter(|l| whole || comment(l)) {
            assignments(line, !whole, &mut found);
        }
    }
    for token in text.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+' | '/' | '~'))) {
        let segments = token.split('/').filter(|s| *s != token);
        found.extend(std::iter::once(token).chain(segments).filter(|t| looks_like_secret(t)).map(raw));
    }
    private_keys(text, &mut found);
    found
}

/// Found in the text itself, so its spelling there is known.
fn raw(value: &str) -> Found {
    Found { pointer: vec![], value: value.into() }
}

/// `NAME = value` and `"name": "value"` pairs whose name marks a secret. Prose
/// such as "token: required" is only accepted outside comments.
fn assignments(line: &str, comment: bool, out: &mut Vec<Found>) {
    for (at, separator) in line.match_indices([':', '=']) {
        let left = line[..at].trim_end().trim_end_matches(['"', '\'']);
        let start = left
            .rfind(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')))
            .map_or(0, |i| i + left[i..].chars().next().map_or(1, char::len_utf8));
        if !is_secret_name(&left[start..]) {
            continue;
        }
        let right = line[at + 1..].trim_start();
        let quote = right.chars().next().filter(|c| matches!(c, '"' | '\''));
        let value = match quote {
            Some(quote) => {
                let mut escaped = false;
                let closing = |c: char| {
                    let stop = c == quote && !escaped;
                    escaped = c == '\\' && !escaped;
                    stop
                };
                &right[1..1 + right[1..].find(closing).unwrap_or(right.len() - 1)]
            }
            None => right.split_whitespace().next().unwrap_or("").trim_end_matches([',', ';', '}', ']']),
        };
        let prose = comment && quote.is_none() && separator == ":" && !value.contains(|c: char| c.is_ascii_digit());
        if value.len() >= 3 && !prose && !is_reference(value) {
            out.push(raw(value));
        }
    }
}

/// The body of PEM private keys, which span lines.
fn private_keys(text: &str, out: &mut Vec<Found>) {
    const MARK: &str = "PRIVATE KEY-----";
    let mut rest = text;
    while let Some(at) = rest.find(MARK) {
        let body = &rest[at + MARK.len()..];
        let end = body.find("-----END").unwrap_or(body.len());
        if !body[..end].trim().is_empty() {
            out.push(raw(body[..end].trim()));
        }
        // Continue behind the closing line, which has the same words.
        rest = body[end..].find(MARK).map_or("", |i| &body[end + i + MARK.len()..]);
    }
}

const MARK: &str = "__AGENTDOCK_SECRET_";

fn placeholder(index: usize) -> String {
    format!("{MARK}{index}__")
}

/// Text with holes. Holes are never searched again, so a short secret cannot
/// be "found" inside the placeholder of another.
enum Part {
    Text(String),
    Hole(usize),
}

fn cut(parts: Vec<Part>, needle: &str, hole: usize) -> Vec<Part> {
    let mut out = vec![];
    for part in parts {
        let Part::Text(text) = part else {
            out.push(part);
            continue;
        };
        for (i, piece) in text.split(needle).enumerate() {
            if i > 0 {
                out.push(Part::Hole(hole));
            }
            out.push(Part::Text(piece.into()));
        }
    }
    out
}

/// Take every secret out of `text`, leaving numbered placeholders that index
/// the returned list. Fails rather than returning text that still has one.
pub fn extract(text: &str, format: Option<Format>) -> Result<(String, Vec<Found>)> {
    let mut found = scan(text, format);
    if found.is_empty() {
        return Ok((text.into(), found));
    }
    ensure!(!text.contains(MARK), "the file already contains AgentDock placeholders");
    // Key bodies first, then longest first, so that a secret containing
    // another is taken out whole.
    let block = |f: &Found| f.pointer.is_empty() && f.value.contains('\n');
    found.sort_by_key(|f| (!block(f), std::cmp::Reverse(f.value.len())));
    let mut parts = vec![Part::Text(text.into())];
    let mut kept: Vec<Found> = vec![];
    for item in found {
        let json = Value::String(item.value.clone()).to_string();
        let forms = [item.value.as_str(), &json[1..json.len() - 1]];
        let present = |parts: &[Part], what: &str| parts.iter().any(|p| matches!(p, Part::Text(t) if t.contains(what)));
        if forms.iter().any(|f| present(&parts, f)) {
            for form in forms {
                parts = cut(parts, form, kept.len());
            }
            kept.push(item);
            continue;
        }
        let gone = item.pointer.is_empty()
            || kept.iter().any(|k| k.value.contains(&item.value))
            || (kept.iter().any(block)
                && item.value.lines().filter(|l| !l.contains("-----")).all(|l| !present(&parts, l.trim())));
        ensure!(
            gone,
            "the secret at {} is written in a form that cannot be separated from the file",
            agentdock_core::pointer(&item.pointer)
        );
    }
    let text = parts.into_iter().map(|p| match p {
        Part::Text(t) => t,
        Part::Hole(i) => placeholder(i),
    });
    Ok((text.collect(), kept))
}

/// The inverse of [`extract`]. Fails rather than returning a file whose secrets
/// are not what they were.
pub fn insert(text: &str, format: Option<Format>, secrets: &[Found]) -> Result<String> {
    let mut text = text.to_string();
    let holds = |text: &str, secret: &Found| {
        let value = format.and_then(|f| parse(text, f).ok());
        value.as_ref().and_then(|v| crate::get(v, &secret.pointer)).is_some_and(|v| match v {
            Value::String(s) => *s == secret.value,
            Value::Number(n) => n.to_string() == secret.value,
            _ => false,
        })
    };
    for (i, secret) in secrets.iter().enumerate() {
        let json = Value::String(secret.value.clone()).to_string();
        let escaped = text.replace(&placeholder(i), &json[1..json.len() - 1]);
        // Quoted formats need the escaped spelling; the file tells which it was.
        let quoted = !secret.pointer.is_empty() && holds(&escaped, secret);
        text = if quoted { escaped } else { text.replace(&placeholder(i), &secret.value) };
    }
    ensure!(!text.contains(MARK), "a secret of this file was not stored with it");
    for secret in secrets.iter().filter(|s| !s.pointer.is_empty()) {
        ensure!(
            holds(&text, secret),
            "the secret at {} could not be put back",
            agentdock_core::pointer(&secret.pointer)
        );
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const KEY: &str = "sk-ant-abcdefghijklmnopqrstuvwxyz";

    fn pointers(value: Value) -> Vec<String> {
        find(&value).iter().map(|f| agentdock_core::pointer(&f.pointer)).collect()
    }

    #[test]
    fn literals_are_found_and_references_are_not() {
        let config = json!({
            "env": {"GITHUB_TOKEN": "abc", "HOME": "/x", "REF_TOKEN": "${env:T}", "OTHER": KEY},
            "args": ["--api-key", "zzz", "-y"],
            "url": "https://h/?token=abc",
            "env_key": "OPENAI_API_KEY",
            "bearer_token_env_var": "TOK",
            "env_http_headers": {"Authorization": "TOK"},
            "api-key": ["openrouter=abc"],
        });
        assert_eq!(pointers(config), ["/env/GITHUB_TOKEN", "/env/OTHER", "/args/1", "/url", "/api-key/0"]);
    }

    #[test]
    fn extract_is_lossless_and_leaves_no_secret_behind() {
        let text = format!("{{\"a_token\": \"p\\\\w\\\"d\", \"env\": {{\"K\": \"{KEY}\"}}, \"again\": \"{KEY}\"}}");
        let (safe, secrets) = extract(&text, Some(Format::Json)).unwrap();
        assert!(!safe.contains("abcdefgh") && !safe.contains("p\\\\w"), "{safe}");
        assert_eq!(secrets.len(), 2);
        assert_eq!(insert(&safe, Some(Format::Json), &secrets).unwrap(), text);
    }

    #[test]
    fn unparseable_text_is_still_scrubbed_by_shape() {
        let (safe, secrets) = extract(&format!("#!/bin/sh\ncurl -H 'Authorization: Bearer {KEY}'\n"), None).unwrap();
        assert!(!safe.contains(KEY) && secrets.len() == 1);
    }

    /// Whatever the layout: nothing of `hunter` is left, and it all comes back.
    #[test]
    fn hiding_places_are_searched() {
        let pem = "-----BEGIN OPENSSH PRIVATE KEY-----\nhunterAAAA\nhunterBBBB\n-----END OPENSSH PRIVATE KEY-----";
        let cases: Vec<(String, Option<Format>)> = vec![
            ("# password = hunter2\na = 1\n".into(), Some(Format::Toml)),
            ("a = 1\ntoken = 'hun\\ter\"hunter'\nother_token = \"q\\\"hunter\"\n".into(), Some(Format::Toml)),
            ("password: 88881234\nname: hunter\ntoken: hunter\n".into(), Some(Format::Yaml)),
            ("password: |\n  hunter2\nother: 1\n".into(), Some(Format::Yaml)),
            (format!("private_key: |\n  {}\nb: 2\n", pem.replace('\n', "\n  ")), Some(Format::Yaml)),
            (json!({ "private_key": pem, "x": 1 }).to_string(), Some(Format::Json)),
            (format!("KEY=\"{pem}\"\n"), Some(Format::Dotenv)),
            (
                "A_TOKEN=hunter1\nA_TOKEN=hunter2,x\n# A_TOKEN=hunter3\nexport B_PASS='hunter 4'\n".into(),
                Some(Format::Dotenv),
            ),
            ("{\"env\":{\"A_TOKEN\":\"hunter,\\\"hunter\",\"b\":\"c\"".into(), Some(Format::Json)),
            ("[a\npassword = \"hunter\n".into(), Some(Format::Toml)),
            (
                json!({ "tokens": { "github": "hunter" }, "env_vars": { "API_KEY": "hunter" } }).to_string(),
                Some(Format::Json),
            ),
            ("{\"a_token\": \"${T:-hunter2}\"}".into(), Some(Format::Json)),
            (
                "{\"t_token\": \"0\", \"u_token\": \"SECRET\", \"w_token\": \"hunter0SECRET\"}".into(),
                Some(Format::Json),
            ),
            (format!("notes\n{pem}\nsee https://h.example/{KEY}/x\n"), None),
        ];
        for (text, format) in cases {
            let (safe, secrets) = extract(&text, format).unwrap_or_else(|e| panic!("{text}: {e:#}"));
            assert!(
                !secrets.is_empty() && !safe.contains("hunter") && !safe.contains("88881234") && !safe.contains(KEY),
                "{safe}"
            );
            assert_eq!(insert(&safe, format, &secrets).unwrap(), text);
        }
    }

    #[test]
    fn ordinary_comments_are_not_taken_for_secrets() {
        let text = "# token: required, see docs\n# the api_key comes from the environment\na = \"${API_KEY}\"\n";
        assert!(scan(text, Some(Format::Toml)).is_empty());
    }

    #[test]
    fn a_secret_that_cannot_be_put_back_is_an_error() {
        let (safe, _) = extract("{\"a_token\": \"hunter\"}", Some(Format::Json)).unwrap();
        assert!(insert(&safe, Some(Format::Json), &[]).is_err());
    }
}
