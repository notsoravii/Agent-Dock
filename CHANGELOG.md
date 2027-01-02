# Changelog

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Versions follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Fixed

- YAML edits now handle trailing spaces when expanding an empty section or removing its last entry. Inline comments stay in place.

## [0.1.0] - 2026-12-26

First version.

### Added

- Detection and configuration reading for Claude Code, OpenAI Codex CLI, OpenCode, Cursor, Windsurf, Cline, Continue, Gemini CLI, Aider and Goose. See [docs/agents.md](docs/agents.md) for what works with each.
- `scan`, `status`, `map`, `credentials`, `audit` and `doctor`.
- Skills: list, search, inspect, install from a folder or Git, connect, disconnect, remove, update.
- MCP servers: list, inspect, add, connect, disconnect, remove, validate, test, import, export.
- API providers: a built-in list and your own, connect, disconnect, test, and keys kept in the OS credential store.
- `exec`, which starts a program with those keys in its environment.
- Previews, automatic backups, rollback, `restore` and `history` for every change to agent files.
- Terminal interface.
- Install scripts for released binaries, and workflows that test every push and build a release from a version tag.
- `--json` output.
