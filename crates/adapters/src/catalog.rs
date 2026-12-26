//! Known API providers. A configured provider is only identified as one of
//! these by a built-in id the agent itself defines, or by its endpoint's host.
//! A matching *name* pointing at a different host is reported as `custom`.

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Auth {
    /// `Authorization: Bearer <key>`
    Bearer,
    /// `x-api-key: <key>` plus a version header
    Anthropic,
    /// `x-goog-api-key: <key>`
    Google,
    None,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Provider {
    pub id: &'static str,
    pub name: &'static str,
    pub base_url: &'static str,
    /// Variables the provider's own documentation uses, preferred first.
    pub env: &'static [&'static str],
    pub auth: Auth,
    /// Speaks OpenAI's chat-completions API at `base_url`.
    pub chat_api: bool,
    /// Speaks OpenAI's Responses API at `base_url`, the only one Codex uses.
    pub responses_api: bool,
}

const fn openai_like(
    id: &'static str,
    name: &'static str,
    base_url: &'static str,
    env: &'static [&'static str],
    responses_api: bool,
) -> Provider {
    Provider { id, name, base_url, env, auth: Auth::Bearer, chat_api: true, responses_api }
}

pub const PROVIDERS: &[Provider] = &[
    openai_like("openai", "OpenAI", "https://api.openai.com/v1", &["OPENAI_API_KEY"], true),
    Provider {
        id: "anthropic",
        name: "Anthropic",
        base_url: "https://api.anthropic.com/v1",
        env: &["ANTHROPIC_API_KEY"],
        auth: Auth::Anthropic,
        chat_api: false,
        responses_api: false,
    },
    Provider {
        id: "gemini",
        name: "Google Gemini",
        base_url: "https://generativelanguage.googleapis.com/v1beta",
        env: &["GEMINI_API_KEY", "GOOGLE_API_KEY"],
        auth: Auth::Google,
        chat_api: false,
        responses_api: false,
    },
    openai_like("openrouter", "OpenRouter", "https://openrouter.ai/api/v1", &["OPENROUTER_API_KEY"], true),
    openai_like("nvidia", "NVIDIA NIM", "https://integrate.api.nvidia.com/v1", &["NVIDIA_API_KEY"], false),
    openai_like("deepseek", "DeepSeek", "https://api.deepseek.com/v1", &["DEEPSEEK_API_KEY"], false),
    openai_like("groq", "Groq", "https://api.groq.com/openai/v1", &["GROQ_API_KEY"], true),
    openai_like("mistral", "Mistral", "https://api.mistral.ai/v1", &["MISTRAL_API_KEY"], false),
    openai_like("together", "Together AI", "https://api.together.xyz/v1", &["TOGETHER_API_KEY"], false),
    openai_like("fireworks", "Fireworks AI", "https://api.fireworks.ai/inference/v1", &["FIREWORKS_API_KEY"], true),
    Provider {
        id: "ollama",
        name: "Ollama",
        base_url: "http://localhost:11434/v1",
        env: &[],
        auth: Auth::None,
        chat_api: true,
        responses_api: true,
    },
];

/// Other spellings agents use for the same built-in provider.
const ALIASES: &[(&str, &str)] = &[
    ("google", "gemini"),
    ("nim", "nvidia"),
    ("nvidia-nim", "nvidia"),
    ("nvidia_nim", "nvidia"),
    ("togetherai", "together"),
    ("together_ai", "together"),
    ("together-ai", "together"),
    ("fireworks-ai", "fireworks"),
    ("fireworks_ai", "fireworks"),
    ("openai-native", "openai"),
    ("mistralai", "mistral"),
];

pub fn by_id(id: &str) -> Option<&'static Provider> {
    let id = id.to_ascii_lowercase();
    let id = ALIASES.iter().find(|(from, _)| *from == id).map_or(id.as_str(), |(_, to)| to);
    PROVIDERS.iter().find(|p| p.id == id)
}

/// Host and port of a URL, lowercased, without user-info.
pub fn host(url: &str) -> Option<String> {
    let authority = url.split_once("://")?.1.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?.to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
}

pub fn by_url(url: &str) -> Option<&'static Provider> {
    let wanted = host(url)?;
    let wanted = wanted.replace("127.0.0.1", "localhost");
    PROVIDERS.iter().find(|p| host(p.base_url).as_deref() == Some(&wanted))
}

/// Resolve what an agent's entry really is. The endpoint outranks the name.
pub fn identify(id: &str, base_url: Option<&str>) -> String {
    match base_url {
        Some(url) => by_url(url),
        None => by_id(id),
    }
    .map_or("custom", |p| p.id)
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_familiar_name_on_a_foreign_host_is_custom() {
        assert_eq!(identify("openrouter", None), "openrouter");
        assert_eq!(identify("my-router", Some("https://openrouter.ai/api/v1")), "openrouter");
        assert_eq!(identify("openai", Some("https://evil.example/v1")), "custom");
        assert_eq!(identify("x", Some("http://127.0.0.1:11434/v1")), "ollama");
        assert_eq!(identify("openai", Some("https://api.openai.com@evil.example/v1")), "custom");
    }

    #[test]
    fn catalog_ids_are_unique_and_urls_valid() {
        for p in PROVIDERS {
            assert_eq!(PROVIDERS.iter().filter(|q| q.id == p.id).count(), 1);
            assert!(host(p.base_url).is_some() && !p.base_url.ends_with('/'));
        }
        for (_, to) in ALIASES {
            assert!(PROVIDERS.iter().any(|p| p.id == *to));
        }
    }
}
