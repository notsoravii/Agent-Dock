# Development log

What was built, in which order, why, and what has really been tested. Newest results are at the end.

State on 26 December 2026: version 0.1.0, source published, no release yet.

## Phase 1: research

The configuration formats of all ten agents were taken from their own documentation, or from their source where the documentation is incomplete. Links are in [agents.md](agents.md). Findings that shaped the design:

- Several agents read each other's skill folders, so "installed for one agent" is often not true. AgentDock names the other agents.
- Only Claude Code, Codex and Gemini CLI are documented to follow links to skills. The rest get copies.
- Codex speaks only the Responses API and cannot replace variables inside strings. Some servers and providers therefore cannot be connected to it.
- OpenCode has two configuration layouts. V2 reads V1, but not the reverse, so V1 is written unless a file already uses V2.
- Windsurf is now documented as Devin Desktop, with new paths. The old file is still read.
- Cursor, Windsurf, Cline, Claude Code and Gemini CLI keep provider settings where they cannot be written safely. They are read-only or not supported instead of guessed at.

## Phase 2: foundation

`core`, `config`, `storage`, `credentials`.

- Masking recognises secrets by name and by format.
- Every edit is made twice and compared, so that unrelated settings cannot be damaged.
- Dropped from the original plan: Tokio and SQLx. Reasons are in [architecture.md](architecture.md#choices).

## Phase 3: adapters

One file per agent behind one trait, with declared capabilities. All ten are read; what can be written differs.

## Phase 4: safe changes

`backup`: plan, preview, backup, atomic write, verification, rollback, restore.

- Backups do not contain secrets. They are kept in the OS credential store, one entry per secret and backup.
- Without that store, restoring reuses the secret in the current file.

## Phase 5: features

`skills`, `discovery`, `mcp`, `providers`, `connections`, `audit`.

- Copying a server with a plaintext secret is refused until the user chooses how to handle it.
- `mcp test` and `api test` are the only commands that connect to a server or provider, and they ask first.
- There is no skill registry support. Skills come from folders and Git repositories.

## Phase 6: command line

All commands in [cli.md](cli.md), with `--json`, `--dry-run` and `--yes`.

## Phase 7: terminal interface, CI, documentation

Eleven sections over the same plans as the commands, so a change in the interface has the same preview, backup and rollback. The CI builds, lints and tests on Windows, macOS and Linux and checks the dependencies; a second workflow builds binaries when a version tag is pushed. The documentation was written from the source code, and its examples and pictures come from running the program on a synthetic home folder.

## Test results

Windows 11 x86_64, Rust 1.99.1, GNU toolchain, debug build. The CI runs the same tests on all three systems.

| Crate | Tests passed |
|---|---|
| core | 22 |
| config | 32 |
| storage | 5 |
| credentials | 2 |
| adapters | 19 |
| backup | 18 |
| skills | 13 |
| discovery | 5 |
| mcp | 14 |
| providers | 9 |
| connections | 4 |
| audit | 5 |
| tui | 22 |
| cli, the real program | 25 |
| **Total** | **195 passed, 0 failed** |

Checked by hand on synthetic configuration: every command group, the terminal interface in a Windows pseudo-terminal, an MCP handshake with a stand-in server, `api test` against a stand-in on the same computer, installing and updating a skill from a local Git repository, and searching a public GitHub repository for skills.

Not done yet:

- Use by hand on macOS or Linux.
- Any run against installed copies of the ten agents. Whether they accept what AgentDock writes is based on their documentation.
- Storing keys and backup secrets in a real OS credential store. All runs so far used `AGENTDOCK_KEYCHAIN=off` or a store in memory.
- `api test` with a real provider and a real key.
- A release. The release workflow and the install scripts have not run against a real one.

## Bugs found and fixed

- A restore could create a link before the folder it points to existed.
- Removing the first key of a TOML file lost the comment at the top. Changing a value lost the comment behind it. Emptying a section removed it.
- The settings `env_http_headers`, `env_vars` and `env_keys` hold names of variables, but were treated as secrets.
- Without a credential store, a change that loses a secret for good was announced only afterwards, and a restore could put secrets into the wrong entries of a changed list.
- Two servers whose names Goose treats as equal could replace each other within one change.
- `mcp disconnect` also removed the server from the project, `exec` ignored `--dry-run`, and `skills update` had to run twice to reach copies.
- When a provider was connected to Aider, one message named the wrong variable.
- A Git server that stopped answering blocked `skills install` forever.
- Every start wrote to the history database, so programs started at the same moment could fail with "database is locked". The CI found this one.

## Known problems

- Without a credential store, secrets in comments, in files that cannot be parsed, and short ones in changed lists cannot be restored. See [backup.md](backup.md#without-a-credential-store).
- Replacing a file on Windows gives it the folder's permissions and ends hard links to it.
- The checksums of a backup find damage, not deliberate changes.
- With a `git@…` address, SSH itself may still ask for a passphrase in the terminal.
