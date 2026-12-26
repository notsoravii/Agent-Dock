# AgentDock

[![CI](https://github.com/notsoravii/Agent-Dock/actions/workflows/ci.yml/badge.svg)](https://github.com/notsoravii/Agent-Dock/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

One terminal. Every agent. Complete control.

AgentDock shows what your AI coding agents are configured with and lets you change it from one place: skills, MCP servers, API providers and the credentials they use. It reads and edits the agents' own configuration files on your computer. There is no account, no server and no telemetry.

It knows ten agents: Claude Code, OpenAI Codex CLI, OpenCode, Cursor, Windsurf, Cline, Continue, Gemini CLI, Aider and Goose. What it can do differs per agent; see [the table below](#supported-agents).

![The overview: agents, skills, MCP servers, providers and recommendations](docs/images/overview.svg)

Every change is shown before it is made:

![The preview of a change: the lines that will be added to Codex's configuration](docs/images/preview.svg)

## On the command line

The pictures above and the examples below are real output from synthetic home folders on Windows.

```console
$ agentdock status
AGENT             VERSION             SKILLS  MCP  PROVIDERS
Claude Code       2.1.277             1       2    0
OpenAI Codex CLI  0.98.0              1       1    1
OpenCode          1.3.2               2       0    1
Cursor            2026.12.10-a1b2c3d  2       1    0
Gemini CLI        0.42.0              1       0    0

Skills 2  ·  MCP servers 3  ·  Providers 1
Missing credentials 4
Broken configuration files 0
Duplicates 0
Findings: 0 high, 3 medium, 2 low (agentdock audit)
```

Give two more agents an MCP server that one of them already has. AgentDock writes each agent's own format and shows the change first:

```console
$ agentdock mcp connect docs --agent codex,gemini --dry-run
modify ~\.codex\config.toml
    env_vars = ["GITHUB_TOKEN"]
    startup_timeout_sec = 20
  +
  + [mcp_servers.docs]
  + url = "https://docs.example.com/mcp"
modify ~\.gemini\settings.json
  - {}
  + {
  +   "mcpServers": {
  +     "docs": {
  +       "httpUrl": "https://docs.example.com/mcp"
  +     }
  +   }
  + }
Dry run: nothing was changed.
```

Find problems:

```console
$ agentdock audit
MEDIUM · A secret of the MCP server linear is stored in plaintext in ~\.cursor\mcp.json
  evidence  LINEAR_API_KEY = lin_api_••••abcd
  affects   cursor
  file      ~\.cursor\mcp.json
  fix       Move the value to an environment variable and refer to it from the file.
  changes   nothing until you act
```

## Install

Download a binary for Windows, macOS or Linux from the [releases](https://github.com/notsoravii/Agent-Dock/releases), or let a script fetch the latest one and check it. On macOS and Linux, then on Windows:

```console
$ curl -fsSLO https://raw.githubusercontent.com/notsoravii/Agent-Dock/main/scripts/install.sh
$ AGENTDOCK_REPO=notsoravii/Agent-Dock sh install.sh
```

```powershell
Invoke-WebRequest https://raw.githubusercontent.com/notsoravii/Agent-Dock/main/scripts/install.ps1 -OutFile install.ps1
$env:AGENTDOCK_REPO = 'notsoravii/Agent-Dock'; powershell -ExecutionPolicy Bypass -File install.ps1
```

Or build it with Rust 1.89 or newer and a C compiler:

```console
$ cargo install --git https://github.com/notsoravii/Agent-Dock --locked agentdock-cli
```

Every push is built and tested on Windows, macOS and Linux. By hand it has been used on Windows 11 only, with synthetic configuration. Requirements, platform status and how to remove it: [docs/installation.md](docs/installation.md).

## Use

```console
$ agentdock                 # terminal interface
$ agentdock scan            # what is installed, and what changed since last time
$ agentdock map             # what is connected to what
$ agentdock doctor          # can AgentDock work properly here?
```

The terminal interface shows the same information and offers the same changes as the commands. When output is piped, `agentdock` without a command prints `status` instead.

Common tasks:

| Task | Command |
|---|---|
| Install a skill for two agents | `agentdock skills install owner/repo/folder --agent claude,codex` |
| Give an agent a skill you already have | `agentdock skills connect NAME --agent gemini` |
| Copy an MCP server to another agent | `agentdock mcp connect NAME --agent cursor` |
| Check MCP configuration without starting anything | `agentdock mcp validate` |
| Actually connect to an MCP server | `agentdock mcp test NAME` |
| Add a provider to an agent | `agentdock api connect openrouter --agent opencode` |
| See every key reference, masked | `agentdock credentials` |
| Start an agent with the keys you stored | `agentdock exec -- opencode` |
| Undo the last change | `agentdock restore --last` |

Every command is described in [docs/cli.md](docs/cli.md). Most accept `--json`, and every change accepts `--dry-run`.

## How changes are made

Every change to an agent's files goes through the same steps:

1. Show a preview, with secrets masked, and ask.
2. Check that the files have not changed since the preview.
3. Take a backup.
4. Edit only the affected lines. Comments, order and unrelated settings stay.
5. Read the result back and check it.
6. If any step fails, undo all of them.

Each change prints the command that undoes it. See [docs/backup.md](docs/backup.md).

## Secrets and network

- Keys are masked everywhere: `lin_api_••••abcd`.
- Keys are never stored in AgentDock's database. Keys you hand to AgentDock go to the OS credential store.
- Backups leave secrets out and keep them in the OS credential store, unless you ask for `--include-secrets`.
- A secret is never copied from one agent to another unless you pass `--copy-secrets`.
- Looking is not connecting. `scan`, `status`, `map`, `audit` and `mcp validate` read files and never start an MCP server or contact a provider.
- AgentDock uses the network only for: installing, searching (`--in`) or updating skills from Git; `mcp test`; `api test`.
- Commands that show versions run `<agent> --version` for each agent they find.

More in [docs/credentials.md](docs/credentials.md) and [SECURITY.md](SECURITY.md).

## Supported agents

From `agentdock agents matrix`:

| Agent | Detection | Version | Skills | MCP | Providers | Credentials |
|---|---|---|---|---|---|---|
| Claude Code | yes | yes | partial | partial | read-only | yes |
| OpenAI Codex CLI | yes | yes | partial | partial | partial | yes |
| OpenCode | yes | yes | partial | yes | yes | yes |
| Cursor | yes | yes | partial | partial | no | partial |
| Windsurf | yes | partial | yes | partial | no | partial |
| Cline | yes | partial | yes | partial | read-only | yes |
| Continue | yes | partial | yes | partial | partial | yes |
| Gemini CLI | yes | yes | partial | partial | read-only | yes |
| Aider | yes | yes | no | no | partial | yes |
| Goose | yes | yes | partial | partial | partial | partial |

What "partial" and "read-only" mean for each agent, with file paths and sources: [docs/agents.md](docs/agents.md).

## Documentation

- [Installation](docs/installation.md)
- [Commands](docs/cli.md)
- [Agents](docs/agents.md)
- [Skills](docs/skills.md)
- [MCP servers](docs/mcp.md)
- [Providers](docs/providers.md)
- [Credentials](docs/credentials.md)
- [Backups and restore](docs/backup.md)
- [Troubleshooting](docs/troubleshooting.md)
- [Architecture](docs/architecture.md)
- [Development log](docs/progress.md)

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Report security problems as described in [SECURITY.md](SECURITY.md).

## License

[MIT](LICENSE)
