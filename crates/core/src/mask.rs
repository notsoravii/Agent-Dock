//! Recognising and hiding secrets. Two signals are used: the *name* a value is
//! stored under (`API_KEY`, `Authorization`) and the *shape* of the value
//! (`sk-…`, `ghp_…`). Either one is enough to hide it.

/// Prefixes that identify real-world credentials regardless of their key name.
const PREFIXES: &[&str] = &[
    "sk-",
    "sk_live_",
    "sk_test_",
    "rk_live_",
    "pk_live_",
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "glpat-",
    "xoxb-",
    "xoxp-",
    "xoxa-",
    "xapp-",
    "AIza",
    "nvapi-",
    "gsk_",
    "tgp_",
    "fw_",
    "AKIA",
    "ASIA",
    "hf_",
    "npm_",
    "sbp_",
    "dop_v1_",
    "ya29.",
    "eyJ",
    "lin_api_",
    "ntn_",
    "secret_",
    "figd_",
    "ctx7sk-",
    "tvly-",
    "pplx-",
    "xai-",
    "AQ.",
];

/// Shortest token we treat as a credential on shape alone.
const MIN_SHAPED: usize = 16;

/// `sk-…9f3a` for long values, `••••••` for anything short enough that showing
/// four characters would give a meaningful part of it away.
pub fn mask(secret: &str) -> String {
    let chars: Vec<char> = secret.chars().collect();
    if chars.len() < 20 {
        return "••••••".into();
    }
    let tail: String = chars[chars.len() - 4..].iter().collect();
    let head = PREFIXES.iter().find(|p| secret.starts_with(**p)).copied().unwrap_or("");
    format!("{head}••••{tail}")
}

/// Does this key name normally hold a secret *value* (not a path or a name)?
pub fn is_secret_name(name: &str) -> bool {
    let n = name.to_ascii_lowercase().replace(['-', '.', ' '], "_");
    const NOT_VALUES: &[&str] = &[
        "_file",
        "_path",
        "_url",
        "_uri",
        "_name",
        "_env",
        "_env_var",
        "_type",
        "_id",
        "_command",
        "_helper",
        "_store",
        "_count",
        "_limit",
        "_expiry",
        "_expires",
        "max_tokens",
    ];
    if NOT_VALUES.iter().any(|s| n.ends_with(s)) || n.starts_with("max_") || n == "env_key" {
        return false;
    }
    const WORDS: &[&str] = &[
        "apikey",
        "api_key",
        "token",
        "secret",
        "password",
        "passwd",
        "passphrase",
        "credential",
        "authorization",
        "private_key",
        "access_key",
        "auth_key",
        "bearer",
        "cookie",
    ];
    WORDS.iter().any(|w| n.contains(w))
        || n == "key"
        || ["_key", "_pat", "_pass", "_pwd", "_auth"].iter().any(|s| n.ends_with(s))
}

/// Does the value itself look like a credential?
pub fn looks_like_secret(value: &str) -> bool {
    let v = value.strip_prefix("Bearer ").or_else(|| value.strip_prefix("Basic ")).unwrap_or(value);
    v.len() >= MIN_SHAPED
        && v.chars().all(is_token_char)
        && (PREFIXES.iter().any(|p| v.starts_with(p)) || v.len() != value.len())
}

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+' | '/' | '=' | '~')
}

/// Hide credentials embedded in free text (error messages, command output).
pub fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut token = String::new();
    let flush = |token: &mut String, out: &mut String| {
        // `KEY=sk-…` is one token because '=' may be base64 padding.
        match token.split_once('=') {
            Some((k, v)) if !v.is_empty() && (is_secret_name(k) || looks_like_secret(v)) => {
                out.push_str(&format!("{k}={}", mask(v)))
            }
            _ if looks_like_secret(token) => out.push_str(&mask(token)),
            // Any segment of a URL's path can be the secret.
            _ => out.push_str(&mask_segments(token, looks_like_secret)),
        }
        token.clear();
    };
    for c in text.chars() {
        if is_token_char(c) {
            token.push(c);
        } else {
            flush(&mut token, &mut out);
            out.push(c);
        }
    }
    flush(&mut token, &mut out);
    out
}

fn mask_segments(path: &str, secret: impl Fn(&str) -> bool) -> String {
    path.split('/').map(|s| if secret(s) { mask(s) } else { s.into() }).collect::<Vec<_>>().join("/")
}

/// A long random path segment usually *is* the credential: hosted MCP servers
/// and webhooks hand out addresses instead of keys.
fn is_opaque(segment: &str) -> bool {
    // Hyphenated names are long and mixed too, but their words are short.
    let random = |run: &str| {
        run.len() >= 12
            && run.contains(|c: char| c.is_ascii_digit())
            && run.contains(|c: char| c.is_ascii_uppercase())
            && run.contains(|c: char| c.is_ascii_lowercase())
    };
    segment.len() >= 24
        && segment.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '='))
        && segment.split(['-', '_', '=']).any(random)
}

/// Hide user-info, secret path segments and secret parameters in a URL.
pub fn redact_url(url: &str) -> String {
    let (base, params) = url.split_at(url.find(['?', '#']).unwrap_or(url.len()));
    let mut out = match base.split_once("://") {
        Some((scheme, rest)) => {
            let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
            let host = authority.rsplit_once('@').map_or(authority.to_string(), |(_, host)| format!("••••@{host}"));
            redact(&format!("{scheme}://{host}{}", mask_segments(path, is_opaque)))
        }
        None => redact(base),
    };
    for part in params.split_inclusive(['?', '#', '&']) {
        let pair = part.trim_end_matches(['?', '#', '&']);
        match pair.split_once('=') {
            Some((k, v)) if (is_secret_name(k) || looks_like_secret(v)) && !is_reference(v) => {
                out.push_str(&format!("{k}={}{}", mask(v), &part[pair.len()..]))
            }
            _ => out.push_str(part),
        }
    }
    out
}

/// Which arguments of a command line hold secrets: `--api-key X`,
/// `--token=X`, `-H "Authorization: Bearer X"`, or anything shaped like a key.
pub fn secret_args(args: &[String]) -> Vec<bool> {
    let mut hide_next = false;
    args.iter()
        .map(|arg| {
            let after_flag = std::mem::take(&mut hide_next);
            if is_reference(arg) {
                return false;
            }
            if arg.starts_with('-') && !arg.contains('=') {
                hide_next = is_secret_name(arg.trim_start_matches('-'));
                return false;
            }
            let named = |sep: char| {
                arg.split_once(sep).is_some_and(|(k, v)| {
                    let v = v.trim();
                    !v.is_empty()
                        && !k.contains("://")
                        && is_secret_name(k.trim().trim_start_matches('-'))
                        && !is_reference(v)
                })
            };
            // `sh -c "tool --token X"` hides a command line in one argument.
            let words = || arg.split_whitespace().map(String::from).collect::<Vec<_>>();
            let nested = || arg.contains(char::is_whitespace) && secret_args(&words()).contains(&true);
            after_flag || named('=') || named(':') || redact_url(arg) != *arg || nested()
        })
        .collect()
}

pub fn redact_args(args: &[String]) -> Vec<String> {
    args.iter()
        .zip(secret_args(args))
        .map(|(arg, secret)| match (secret, arg.find(['=', ':'])) {
            (false, _) => arg.clone(),
            (true, _) if arg.contains("://") => redact_url(arg),
            // Only a single word before the separator is certain to be a name.
            (true, Some(i)) if !arg[..i].contains(char::is_whitespace) => {
                format!("{}{}", &arg[..=i], mask(arg[i + 1..].trim()))
            }
            (true, _) => mask(arg),
        })
        .collect()
}

/// `$X`, `${X}`, `${env:X}`, `{env:X}`, `${{ secrets.X }}`: a pointer to a
/// secret, not the secret.
pub fn is_reference(value: &str) -> bool {
    value.contains("${") || value.contains("{env:") || value.contains("{file:") || {
        value
            .strip_prefix('$')
            .is_some_and(|r| !r.is_empty() && r.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "sk-proj-abcdefghijklmnopqrstuvwxyz9f3a";

    #[test]
    fn mask_shows_at_most_prefix_and_last_four() {
        assert_eq!(mask(KEY), "sk-••••9f3a");
        assert_eq!(mask("hunter2"), "••••••");
        assert_eq!(mask(""), "••••••");
        assert_eq!(mask("ünïcödé-ünïcödé-ünïcödé"), "••••cödé");
    }

    #[test]
    fn secret_names_are_told_apart_from_pointers_to_secrets() {
        for yes in ["OPENAI_API_KEY", "apiKey", "Authorization", "GITHUB_PAT", "x-api-key", "client_secret"] {
            assert!(is_secret_name(yes), "{yes}");
        }
        for no in ["env_key", "bearer_token_env_var", "token_file", "max_tokens", "model", "accountId", "KEYBOARD"] {
            assert!(!is_secret_name(no), "{no}");
        }
    }

    #[test]
    fn redact_hides_keys_inside_free_text() {
        let text = format!("401 for {KEY}, header Bearer {KEY}; KEY={KEY} https://h/{KEY}");
        let out = redact(&text);
        assert!(!out.contains("abcdefghijkl"), "{out}");
        assert!(out.contains("401 for sk-••••9f3a"));
        assert_eq!(redact("plain text, nothing to hide"), "plain text, nothing to hide");
    }

    #[test]
    fn url_secrets_are_hidden_but_references_survive() {
        assert_eq!(redact_url("https://user:pw@h.io/p"), "https://••••@h.io/p");
        assert_eq!(redact_url("https://h.io/p?a=1&api_key=abc"), "https://h.io/p?a=1&api_key=••••••");
        assert_eq!(redact_url("https://h.io/?token=${T}"), "https://h.io/?token=${T}");
    }

    #[test]
    fn argument_secrets_are_hidden() {
        let args: Vec<String> = [
            "-y",
            "pkg",
            "--api-key",
            "abc123",
            "--token=xyz",
            "-H",
            "Authorization: Bearer q",
            "--api-key",
            "$KEY",
            "C:\\dir",
        ]
        .map(String::from)
        .to_vec();
        let shown = redact_args(&args).join(" ");
        for leaked in ["abc123", "xyz", "Bearer q"] {
            assert!(!shown.contains(leaked), "{shown}");
        }
        assert!(shown.contains("-y pkg --api-key") && shown.contains("$KEY") && shown.contains("C:\\dir"));
    }

    #[test]
    fn a_secret_anywhere_in_an_address_is_hidden() {
        for url in [
            format!("https://actions.example/mcp/{KEY}/sse"),
            "https://hooks.example/s/T0AbCdEfGh1234567890XyZw/mcp".into(),
            "https://h.example/mcp#access_token=T0AbCdEfGh".into(),
        ] {
            let out = redact_url(&url);
            assert!(!out.contains("AbCdEfGh") && !out.contains("abcdefghij") && out.contains(".example/"), "{out}");
        }
        for plain in [
            "https://docs.example.com/mcp/v1?x=1#top",
            "https://h/3f2b8a7c-1d2e-4f5a-9b8c-7d6e5f4a3b2c/mcp",
            "https://h/My-Awesome-Server-Collection-2024/mcp",
        ] {
            assert_eq!(redact_url(plain), plain);
        }
    }

    #[test]
    fn secrets_inside_a_shell_command_argument_are_hidden() {
        let args: Vec<String> = ["-c", "run --token hunter2 --mode=fast", "say hello", "export API_KEY=hunter2; x"]
            .map(String::from)
            .to_vec();
        assert_eq!(secret_args(&args), [false, true, false, true]);
        assert!(!redact_args(&args).join(" ").contains("hunter2"), "{:?}", redact_args(&args));
    }
}
