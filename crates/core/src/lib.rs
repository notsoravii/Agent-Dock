//! Shared vocabulary for every AgentDock crate: where things live on disk
//! ([`Env`]), what was found there ([`model`]) and how secrets are kept out of
//! anything a human or a file gets to see ([`mask`], [`val`]).

pub mod env;
pub mod mask;
pub mod model;
pub mod val;

pub use env::{Env, Os};
pub use model::*;
pub use val::{EnvSyntax, Seg, Val};

/// Shorten a path under the home directory to `~/…` for display.
pub fn tilde(path: &std::path::Path, home: &std::path::Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display()),
        Err(_) => path.display().to_string(),
    }
}

/// Strip control characters so text from config files cannot drive the terminal.
pub fn printable(text: &str) -> String {
    text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn tilde_shortens_only_paths_under_home() {
        let home = Path::new("/home/me");
        assert_eq!(tilde(home, home), "~");
        assert!(tilde(Path::new("/home/me/x"), home).starts_with('~'));
        assert_eq!(tilde(Path::new("/etc/x"), home), Path::new("/etc/x").display().to_string());
    }

    #[test]
    fn printable_neutralises_escape_sequences() {
        assert_eq!(printable("a\x1b[31mb\nc"), "a [31mb c");
    }
}
