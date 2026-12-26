//! Configuration strings that may point at environment variables. Each agent
//! writes those pointers differently (`${X}`, `{env:X}`, `$X`, …); [`Val`]
//! holds the meaning so a reference can be moved between agents without ever
//! resolving the secret behind it.

use crate::{Env, mask};
use anyhow::{Result, bail};

#[derive(Clone, PartialEq, Eq, Hash)]
pub enum Seg {
    Lit(String),
    Env { name: String, default: Option<String> },
}

#[derive(Clone, PartialEq, Eq, Hash, Default)]
pub struct Val(pub Vec<Seg>);

/// How an agent spells "the value of environment variable X".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnvSyntax {
    /// `${X}` and `${X:-default}` (Claude Code)
    Braces,
    /// `${env:X}` (Cursor, Windsurf, Cline)
    DollarEnv,
    /// `{env:X}` (OpenCode)
    BraceEnv,
    /// `$X` and `${X}` (Gemini CLI, Goose headers)
    Shell,
    /// `${{ secrets.X }}` (Continue)
    Secrets,
    /// The agent performs no interpolation: text is text.
    Literal,
}

impl Val {
    pub fn lit(text: impl Into<String>) -> Self {
        Val(vec![Seg::Lit(text.into())])
    }

    pub fn env(name: impl Into<String>) -> Self {
        Val(vec![Seg::Env { name: name.into(), default: None }])
    }

    pub fn parse(text: &str, syntax: EnvSyntax) -> Self {
        let (open, close) = match syntax {
            EnvSyntax::Literal => return Val::lit(text),
            EnvSyntax::Braces | EnvSyntax::Shell => ("${", "}"),
            EnvSyntax::DollarEnv => ("${env:", "}"),
            EnvSyntax::BraceEnv => ("{env:", "}"),
            EnvSyntax::Secrets => ("${{", "}}"),
        };
        let mut segs: Vec<Seg> = Vec::new();
        let push_lit = |segs: &mut Vec<Seg>, text: &str| match segs.last_mut() {
            _ if text.is_empty() => {}
            Some(Seg::Lit(prev)) => prev.push_str(text),
            _ => segs.push(Seg::Lit(text.into())),
        };
        let mut rest = text;
        while !rest.is_empty() {
            let braced = rest.find(open);
            let bare = (syntax == EnvSyntax::Shell).then(|| bare_var(rest)).flatten();
            if let Some((at, name)) = bare.filter(|(at, _)| braced.is_none_or(|b| *at < b)) {
                push_lit(&mut segs, &rest[..at]);
                segs.push(Seg::Env { name: name.into(), default: None });
                rest = &rest[at + 1 + name.len()..];
                continue;
            }
            let Some(at) = braced else { break };
            let body = &rest[at + open.len()..];
            let Some(end) = body.find(close) else { break };
            let inner = body[..end].trim();
            let (name, default) = match (syntax, inner.split_once(":-")) {
                (EnvSyntax::Braces, Some((n, d))) => (n, Some(d.to_string())),
                (EnvSyntax::Secrets, _) => (inner.strip_prefix("secrets.").unwrap_or(""), None),
                _ => (inner, None),
            };
            let consumed = at + open.len() + end + close.len();
            if is_var_name(name) {
                push_lit(&mut segs, &rest[..at]);
                segs.push(Seg::Env { name: name.into(), default });
            } else {
                // e.g. `${workspaceFolder}/x`: not an environment reference.
                push_lit(&mut segs, &rest[..consumed]);
            }
            rest = &rest[consumed..];
        }
        push_lit(&mut segs, rest);
        Val(segs)
    }

    /// Spell this value the way `syntax` expects, or explain why it cannot be.
    pub fn render(&self, syntax: EnvSyntax) -> Result<String> {
        let mut out = String::new();
        for seg in &self.0 {
            match seg {
                Seg::Lit(text) => out.push_str(text),
                Seg::Env { name, default: Some(_) } if syntax != EnvSyntax::Braces => {
                    bail!("the default value given for ${name} cannot be expressed by this agent")
                }
                Seg::Env { name, default } => match syntax {
                    EnvSyntax::Braces => match default {
                        Some(d) => out.push_str(&format!("${{{name}:-{d}}}")),
                        None => out.push_str(&format!("${{{name}}}")),
                    },
                    EnvSyntax::Shell => out.push_str(&format!("${{{name}}}")),
                    EnvSyntax::DollarEnv => out.push_str(&format!("${{env:{name}}}")),
                    EnvSyntax::BraceEnv => out.push_str(&format!("{{env:{name}}}")),
                    EnvSyntax::Secrets => out.push_str(&format!("${{{{ secrets.{name} }}}}")),
                    EnvSyntax::Literal => {
                        bail!("this agent cannot reference ${name} here; it only accepts literal text")
                    }
                },
            }
        }
        Ok(out)
    }

    pub fn env_names(&self) -> impl Iterator<Item = &str> {
        self.0.iter().filter_map(|s| match s {
            Seg::Env { name, .. } => Some(name.as_str()),
            Seg::Lit(_) => None,
        })
    }

    /// Variables that must exist for this value to work.
    pub fn required_env(&self) -> impl Iterator<Item = &str> {
        self.0.iter().filter_map(|s| match s {
            Seg::Env { name, default: None } => Some(name.as_str()),
            _ => None,
        })
    }

    /// The whole value when it contains no references.
    pub fn as_literal(&self) -> Option<&str> {
        match self.0.as_slice() {
            [] => Some(""),
            [Seg::Lit(text)] => Some(text),
            _ => None,
        }
    }

    /// The literal secret stored under `key`, if this is one.
    pub fn literal_secret(&self, key: &str) -> Option<&str> {
        let text = self.as_literal()?;
        (!text.is_empty() && (mask::is_secret_name(key) || mask::looks_like_secret(text))).then_some(text)
    }

    /// Safe to print: references by name, secrets masked.
    pub fn display(&self, key: &str) -> String {
        if let Some(secret) = self.literal_secret(key) {
            return mask::mask(secret);
        }
        self.0
            .iter()
            .map(|seg| match seg {
                Seg::Lit(text) => mask::redact(text),
                Seg::Env { name, .. } => format!("${name}"),
            })
            .collect()
    }

    /// Substitute variables. Only for explicit, authorised actions such as
    /// connection tests.
    pub fn resolve(&self, env: &Env) -> Result<String> {
        self.0
            .iter()
            .map(|seg| match seg {
                Seg::Lit(text) => Ok(text.clone()),
                Seg::Env { name, default } => match env.var(name).map(String::from).or(default.clone()) {
                    Some(value) => Ok(value),
                    None => bail!("environment variable {name} is not set"),
                },
            })
            .collect()
    }
}

// Not derived, so `{:?}` in a log line or a panic cannot leak a key.
impl std::fmt::Debug for Val {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Val({:?})", self.display(""))
    }
}

pub fn is_var_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// First `$NAME` (not `${`) in the text.
fn bare_var(text: &str) -> Option<(usize, &str)> {
    text.match_indices('$').find_map(|(at, _)| {
        let tail = &text[at + 1..];
        let len = tail.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(tail.len());
        is_var_name(&tail[..len]).then(|| (at, &tail[..len]))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Os;
    use EnvSyntax::*;

    #[test]
    fn a_reference_survives_translation_between_every_syntax() {
        for from in [Braces, DollarEnv, BraceEnv, Shell, Secrets] {
            let written = Val(vec![Seg::Lit("Bearer ".into()), Seg::Env { name: "TOK".into(), default: None }])
                .render(from)
                .unwrap();
            for to in [Braces, DollarEnv, BraceEnv, Shell, Secrets] {
                let moved = Val::parse(&written, from).render(to).unwrap();
                assert_eq!(Val::parse(&moved, to).env_names().collect::<Vec<_>>(), ["TOK"], "{written} -> {moved}");
            }
        }
    }

    #[test]
    fn shell_syntax_accepts_bare_and_braced_names() {
        let v = Val::parse("$A/${B}-$1 $", Shell);
        assert_eq!(v.env_names().collect::<Vec<_>>(), ["A", "B"]);
        assert_eq!(v.render(Shell).unwrap(), "${A}/${B}-$1 $");
    }

    #[test]
    fn placeholders_that_are_not_variables_stay_literal() {
        let text = "${workspaceFolder}/x";
        assert_eq!(Val::parse(text, DollarEnv).as_literal(), Some(text));
        assert_eq!(Val::parse("${unterminated", Braces).as_literal(), Some("${unterminated"));
        assert_eq!(Val::parse("${{ inputs.X }}", Secrets).as_literal(), Some("${{ inputs.X }}"));
    }

    #[test]
    fn defaults_only_render_where_supported() {
        let v = Val::parse("${PORT:-80}", Braces);
        assert_eq!(v.render(Braces).unwrap(), "${PORT:-80}");
        assert!(v.render(Shell).is_err());
        assert_eq!(v.required_env().count(), 0);
        assert_eq!(v.resolve(&Env::new(Os::Linux, "/")).unwrap(), "80");
    }

    #[test]
    fn literal_agents_refuse_references() {
        assert!(Val::env("X").render(Literal).is_err());
    }

    #[test]
    fn secrets_never_reach_debug_or_display() {
        let v = Val::lit("sk-abcdefghijklmnopqrstuvwxyz");
        assert!(!format!("{v:?}{}", v.display("X")).contains("abcdefgh"));
        assert!(!Val::lit("hunter2hunter2").display("DB_PASSWORD").contains("hunter"));
    }
}
