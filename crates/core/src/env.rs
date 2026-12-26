//! The machine AgentDock is looking at. Every path and environment lookup goes
//! through [`Env`], so tests can describe a Windows, macOS or Linux machine
//! without touching the real one.

use anyhow::{Context, Result};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Os {
    Windows,
    MacOs,
    Linux,
}

impl Os {
    pub fn current() -> Self {
        if cfg!(windows) {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::MacOs
        } else {
            Os::Linux
        }
    }
}

/// Variables that relocate an agent's configuration. When `AGENTDOCK_HOME`
/// points somewhere else these must not leak in from the real session, or a
/// sandboxed run would read (and could write) the real files.
const LOCATION_VARS: &[&str] = &[
    "APPDATA",
    "LOCALAPPDATA",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "OPENCODE_CONFIG",
    "OPENCODE_CONFIG_DIR",
    "CLINE_DIR",
    "CLINE_DATA_DIR",
    "CLINE_MCP_SETTINGS_PATH",
    "CONTINUE_GLOBAL_DIR",
    "GEMINI_CLI_HOME",
    "GOOSE_PATH_ROOT",
];

#[derive(Clone)]
pub struct Env {
    pub os: Os,
    pub home: PathBuf,
    pub project: Option<PathBuf>,
    pub data_dir: PathBuf,
    /// `/` on a real machine; inside the home directory for described ones, so
    /// a test never sees applications installed on the developer's computer.
    system_root: PathBuf,
    vars: BTreeMap<String, String>,
}

// Not derived: `vars` holds the whole environment, secrets included.
impl std::fmt::Debug for Env {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Env")
            .field("os", &self.os)
            .field("home", &self.home)
            .field("project", &self.project)
            .finish_non_exhaustive()
    }
}

impl Env {
    /// Describe a machine explicitly. Nothing is read from the real session.
    pub fn new(os: Os, home: impl Into<PathBuf>) -> Self {
        let home = home.into();
        Env {
            os,
            data_dir: home.join(".agentdock"),
            system_root: home.join(".system"),
            home,
            project: None,
            vars: BTreeMap::new(),
        }
    }

    pub fn from_system(project: Option<PathBuf>) -> Result<Self> {
        // vars_os: a non-UTF-8 variable must not abort the program.
        let mut vars: BTreeMap<String, String> =
            std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?))).collect();
        let home = match vars.get("AGENTDOCK_HOME").filter(|h| !h.is_empty()).cloned() {
            Some(custom) => {
                let relocated =
                    |k: &str| LOCATION_VARS.iter().chain(&["HOME", "USERPROFILE"]).any(|l| l.eq_ignore_ascii_case(k));
                vars.retain(|k, _| !relocated(k));
                let home = std::path::absolute(custom)?;
                // Programs we start must see the same home we do.
                for key in ["HOME", "USERPROFILE"] {
                    vars.insert(key.into(), home.to_string_lossy().into_owned());
                }
                home
            }
            None => std::env::home_dir().context("cannot determine your home directory")?,
        };
        let sandboxed = vars.get("AGENTDOCK_HOME").is_some_and(|h| !h.is_empty());
        let mut env = Env::new(Os::current(), home);
        if !sandboxed {
            env.system_root = PathBuf::from("/");
        }
        env.vars = vars;
        if let Some(dir) = env.var("AGENTDOCK_DATA_DIR") {
            env.data_dir = std::path::absolute(dir)?;
        }
        let start = match project {
            Some(p) => {
                let p = std::path::absolute(&p)?;
                anyhow::ensure!(p.is_dir(), "project directory {} does not exist", p.display());
                Some(p)
            }
            None => std::env::current_dir().ok(),
        };
        env.project = start.and_then(|dir| project_root(&dir, &env.home));
        Ok(env)
    }

    pub fn with_var(mut self, key: &str, value: &str) -> Self {
        self.vars.insert(key.into(), value.into());
        self
    }

    pub fn with_project(mut self, project: impl Into<PathBuf>) -> Self {
        self.project = Some(project.into());
        self
    }

    /// A non-empty environment variable. Names are case-insensitive on Windows.
    pub fn var(&self, name: &str) -> Option<&str> {
        let hit = self.vars.get(name).or_else(|| {
            (self.os == Os::Windows)
                .then(|| self.vars.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)))
                .flatten()
                .map(|(_, v)| v)
        });
        hit.map(String::as_str).filter(|v| !v.is_empty())
    }

    /// Variables that hold no secret, for programs started on the user's behalf.
    pub fn public_vars(&self) -> impl Iterator<Item = (&String, &String)> {
        self.vars.iter().filter(|(k, v)| !crate::mask::is_secret_name(k) && crate::mask::redact(v) == **v)
    }

    /// A directory from an environment variable, or `default` when unset.
    pub fn dir_var(&self, name: &str, default: PathBuf) -> PathBuf {
        self.var(name).map(PathBuf::from).unwrap_or(default)
    }

    pub fn appdata(&self) -> PathBuf {
        self.dir_var("APPDATA", self.home.join("AppData").join("Roaming"))
    }

    pub fn local_appdata(&self) -> PathBuf {
        self.dir_var("LOCALAPPDATA", self.home.join("AppData").join("Local"))
    }

    /// A machine-wide location such as `Applications/Cursor.app`.
    pub fn system(&self, relative: &str) -> PathBuf {
        self.system_root.join(relative)
    }

    /// `$XDG_CONFIG_HOME` or `~/.config`, the convention most terminal agents
    /// follow on macOS and Linux.
    pub fn xdg_config(&self) -> PathBuf {
        self.dir_var("XDG_CONFIG_HOME", self.home.join(".config"))
    }

    pub fn xdg_data(&self) -> PathBuf {
        self.dir_var("XDG_DATA_HOME", self.home.join(".local").join("share"))
    }

    /// VS Code's per-user directory for this OS.
    pub fn vscode_user(&self) -> PathBuf {
        match self.os {
            Os::Windows => self.appdata().join("Code").join("User"),
            Os::MacOs => self.home.join("Library/Application Support/Code/User"),
            Os::Linux => self.xdg_config().join("Code").join("User"),
        }
    }

    /// Find an executable on PATH without running anything.
    pub fn find_binary(&self, name: &str) -> Option<PathBuf> {
        let candidate = Path::new(name);
        if candidate.components().count() > 1 {
            return candidate.is_file().then(|| candidate.to_path_buf());
        }
        let path = self.var("PATH")?;
        let suffixes: Vec<String> = if self.os == Os::Windows {
            let exts = self.var("PATHEXT").unwrap_or(".COM;.EXE;.BAT;.CMD");
            let has_ext = candidate.extension().is_some_and(|e| {
                exts.split(';').any(|x| x.trim_start_matches('.').eq_ignore_ascii_case(&e.to_string_lossy()))
            });
            if has_ext { vec![String::new()] } else { exts.split(';').map(str::to_lowercase).collect() }
        } else {
            vec![String::new()]
        };
        std::env::split_paths(path)
            // An empty or relative PATH entry means "current directory": never
            // resolve an agent binary from whatever folder we were started in.
            .filter(|dir| dir.is_absolute())
            .flat_map(|dir| suffixes.iter().map(move |s| dir.join(format!("{name}{s}"))))
            .find(|p| is_executable(p))
    }
}

/// The enclosing Git repository, or the directory itself. The home directory is
/// never a project: its dot-folders are the global configuration.
fn project_root(start: &Path, home: &Path) -> Option<PathBuf> {
    let root = start.ancestors().take_while(|dir| *dir != home).find(|dir| dir.join(".git").exists()).unwrap_or(start);
    (root != home && !home.starts_with(root)).then(|| root.to_path_buf())
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_directories_follow_each_os() {
        let win = Env::new(Os::Windows, "/u").with_var("AppData", "/roam");
        assert_eq!(win.appdata(), PathBuf::from("/roam"));
        assert_eq!(win.vscode_user(), PathBuf::from("/roam").join("Code").join("User"));
        let mac = Env::new(Os::MacOs, "/u");
        assert!(mac.vscode_user().starts_with("/u/Library/Application Support"));
        let linux = Env::new(Os::Linux, "/u").with_var("XDG_CONFIG_HOME", "/x");
        assert_eq!(linux.xdg_config(), PathBuf::from("/x"));
    }

    #[test]
    fn empty_variables_count_as_unset() {
        let env = Env::new(Os::Linux, "/u").with_var("OPENAI_API_KEY", "");
        assert_eq!(env.var("OPENAI_API_KEY"), None);
    }

    #[test]
    fn variable_names_are_case_sensitive_off_windows() {
        let env = Env::new(Os::Linux, "/u").with_var("Path", "/bin");
        assert_eq!(env.var("PATH"), None);
    }

    #[test]
    fn home_is_never_a_project() {
        let home = Path::new("/home/me");
        assert_eq!(project_root(home, home), None);
        assert_eq!(project_root(Path::new("/"), home), None);
        assert_eq!(project_root(Path::new("/home/me/app"), home), Some("/home/me/app".into()));
    }

    #[test]
    fn debug_output_never_contains_variables() {
        let env = Env::new(Os::Linux, "/u").with_var("OPENAI_API_KEY", "sk-supersecretvalue");
        assert!(!format!("{env:?}").contains("supersecret"));
    }
}
