//! Synthetic machines for tests. A [`Sandbox`] is a temporary home directory
//! and project; nothing here ever reads the developer's real configuration.

use agentdock_core::{Env, Os};
use std::path::{Path, PathBuf};
use tempfile::TempDir;

/// Shaped like a real key so masking and detection treat it as one. Any test
/// output containing `FAKE_KEY_BODY` is a leak.
pub const FAKE_KEY: &str = "sk-or-v1-FAKEfakeFAKEfake0123456789abcd";
pub const FAKE_KEY_BODY: &str = "FAKEfakeFAKEfake";

pub const ALL_OS: [Os; 3] = [Os::Windows, Os::MacOs, Os::Linux];

pub struct Sandbox {
    _dir: TempDir,
    pub env: Env,
}

impl Sandbox {
    /// An empty home and an empty Git project.
    pub fn new(os: Os) -> Sandbox {
        let dir = tempfile::Builder::new().prefix("agentdock-test-").tempdir().expect("temp dir");
        // Canonical, so paths compare equal on macOS where /tmp is a link.
        let base = strip_verbatim(dir.path().canonicalize().expect("canonical temp dir"));
        let (home, project) = (base.join("home"), base.join("work").join("app"));
        std::fs::create_dir_all(project.join(".git")).unwrap();
        std::fs::create_dir_all(home.join("bin")).unwrap();
        let env = Env::new(os, &home).with_project(project).with_var("PATH", &home.join("bin").to_string_lossy());
        Sandbox { _dir: dir, env }
    }

    pub fn var(mut self, key: &str, value: &str) -> Sandbox {
        self.env = self.env.with_var(key, value);
        self
    }

    pub fn home(&self, relative: &str) -> PathBuf {
        native(&self.env.home, relative)
    }

    pub fn project(&self, relative: &str) -> PathBuf {
        native(self.env.project.as_ref().unwrap(), relative)
    }

    pub fn write(&self, path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    pub fn read(&self, path: &Path) -> String {
        std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    /// Put an executable that prints `<name> 1.2.3` on the sandbox PATH.
    pub fn binary(&self, name: &str) {
        let path = if self.env.os == Os::Windows {
            self.home("bin").join(format!("{name}.cmd"))
        } else {
            self.home("bin").join(name)
        };
        let text =
            if cfg!(windows) { format!("@echo {name} 1.2.3\r\n") } else { format!("#!/bin/sh\necho {name} 1.2.3\n") };
        self.write(&path, &text);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    /// Create a valid skill folder and return its path.
    pub fn skill(&self, dir: &Path, name: &str) -> PathBuf {
        let folder = dir.join(name);
        self.write(
            &folder.join("SKILL.md"),
            &format!("---\nname: {name}\ndescription: Does {name} things when asked.\n---\n\n# {name}\n"),
        );
        folder
    }

    /// Where Goose keeps its configuration on this sandbox's OS.
    pub fn goose_dir(&self) -> PathBuf {
        match self.env.os {
            Os::Windows => self.home("AppData/Roaming/Block/goose/config"),
            _ => self.home(".config/goose"),
        }
    }

    pub fn windsurf_dir(&self) -> PathBuf {
        match self.env.os {
            Os::Windows => self.home("AppData/Roaming/devin"),
            _ => self.home(".config/devin"),
        }
    }

    /// All ten agents installed and configured, each with a `github` MCP server
    /// where the agent supports them.
    pub fn full(os: Os) -> Sandbox {
        let s = Sandbox::new(os);
        for name in
            ["claude", "codex", "opencode", "cursor-agent", "windsurf", "cline", "cn", "gemini", "aider", "goose"]
        {
            s.binary(name);
        }
        let project = s.env.project.as_ref().unwrap().to_string_lossy().replace('\\', "/");
        s.write(
            &s.home(".claude.json"),
            &format!(
                r#"{{
  "numStartups": 12,
  "mcpServers": {{
    "github": {{
      "type": "stdio",
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-github"],
      "env": {{ "GITHUB_TOKEN": "${{GITHUB_TOKEN}}" }}
    }},
    "docs": {{ "type": "http", "url": "https://docs.example.com/mcp" }}
  }},
  "projects": {{
    "{project}": {{ "mcpServers": {{ "local-db": {{ "command": "db-server", "args": [] }} }} }}
  }}
}}
"#
            ),
        );
        s.write(
            &s.home(".claude/settings.json"),
            &format!("{{\n  \"model\": \"opus\",\n  \"env\": {{ \"ANTHROPIC_API_KEY\": \"{FAKE_KEY}\" }}\n}}\n"),
        );
        s.write(
            &s.home(".codex/config.toml"),
            r#"# Codex
model = "openai/gpt-oss-120b"
model_provider = "openrouter"

[model_providers.openrouter]
name = "OpenRouter"
base_url = "https://openrouter.ai/api/v1"
env_key = "OPENROUTER_API_KEY"

[mcp_servers.github]
command = "npx"
args = ["-y", "@modelcontextprotocol/server-github"]
env_vars = ["GITHUB_TOKEN"]
startup_timeout_sec = 20
"#,
        );
        s.write(
            &s.home(".config/opencode/opencode.jsonc"),
            r#"{
  "$schema": "https://opencode.ai/config.json",
  // daily driver
  "model": "openrouter/some-model",
  "provider": {
    "openrouter": { "options": { "apiKey": "{env:OPENROUTER_API_KEY}" } },
  },
  "mcp": {
    "github": {
      "type": "local",
      "command": ["npx", "-y", "@modelcontextprotocol/server-github"],
      "environment": { "GITHUB_TOKEN": "{env:GITHUB_TOKEN}" },
      "enabled": true,
    },
  },
}
"#,
        );
        let server = format!(
            r#"{{
  "mcpServers": {{
    "github": {{
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-github"],
      "env": {{ "GITHUB_TOKEN": "{FAKE_KEY}" }}
    }}
  }}
}}
"#
        );
        s.write(&s.home(".cursor/mcp.json"), &server.replace(FAKE_KEY, "${env:GITHUB_TOKEN}"));
        s.write(&s.windsurf_dir().join("mcp_config.json"), &server);
        s.write(
            &s.home(".cline/data/settings/cline_mcp_settings.json"),
            &server.replace(FAKE_KEY, "${env:GITHUB_TOKEN}"),
        );
        s.write(
            &s.home(".cline/data/settings/providers.json"),
            &format!(
                r#"{{"version":1,"lastUsedProvider":"openrouter","providers":{{"openrouter":{{"settings":{{"provider":"openrouter","apiKey":"{FAKE_KEY}","model":"some-model"}},"updatedAt":"2026-01-01T00:00:00.000Z","tokenSource":"manual"}}}}}}"#
            ),
        );
        s.write(
            &s.home(".continue/config.yaml"),
            r#"name: Local Config
version: 0.0.1
schema: v1
models:
  - name: Router  # default
    provider: openrouter
    model: some-model
    apiKey: ${{ secrets.OPENROUTER_API_KEY }}
mcpServers:
  - name: github
    command: npx
    args:
      - "-y"
      - "@modelcontextprotocol/server-github"
    env:
      GITHUB_TOKEN: ${{ secrets.GITHUB_TOKEN }}
"#,
        );
        s.write(&s.home(".continue/.env"), &format!("OPENROUTER_API_KEY={FAKE_KEY}\n"));
        s.write(&s.home(".gemini/settings.json"), &server.replace(FAKE_KEY, "$GITHUB_TOKEN"));
        s.write(&s.home(".gemini/.env"), &format!("GEMINI_API_KEY={FAKE_KEY}\n"));
        s.write(&s.home(".aider.conf.yml"), "# aider\nmodel: openrouter/some-model\n");
        s.write(
            &s.goose_dir().join("config.yaml"),
            r#"active_provider: openrouter
providers:
  openrouter:
    enabled: true
    model: some-model
extensions:
  developer:
    enabled: true
    type: builtin
    name: developer
  github:
    enabled: true
    type: stdio
    name: github
    cmd: npx
    args: ["-y", "@modelcontextprotocol/server-github"]
    envs: {}
    env_keys: ["GITHUB_TOKEN"]
    timeout: 300
"#,
        );
        s.skill(&s.home(".claude/skills"), "review");
        s.skill(&s.home(".agents/skills"), "research");
        s
    }
}

fn native(base: &Path, relative: &str) -> PathBuf {
    relative.split('/').fold(base.to_path_buf(), |p, seg| p.join(seg))
}

/// `canonicalize` on Windows returns `\\?\C:\…`, which nothing else produces.
fn strip_verbatim(path: PathBuf) -> PathBuf {
    path.to_string_lossy().strip_prefix(r"\\?\").map(PathBuf::from).unwrap_or(path)
}
