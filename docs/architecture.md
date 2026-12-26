# Architecture

AgentDock is one program without a background service. Each command reads the current state from disk, and changes go through a single path.

## Crates

The workspace has 15 crates. Arrows in the last column mean "uses"; there are no cycles.

| Crate | Task | Uses |
|---|---|---|
| `core` | Shared types, the environment (`Env`), masking, values with variable references (`Val`) | |
| `config` | Parse and minimally edit JSON/JSONC, TOML, YAML and `.env`; find secrets in them | core |
| `storage` | SQLite: history, installed skills, registered providers, last scan | core |
| `credentials` | OS credential store; the table of masked credentials | core |
| `adapters` | Everything specific to an agent, and the provider catalog | core, config |
| `backup` | `Plan`: preview, backup, write, verify, roll back, restore | core, config, credentials, storage |
| `skills` | Read, validate, fetch, install, connect and update skills | core, config, adapters, backup, storage |
| `discovery` | Run all adapters and collect one `Inventory` | core, config, adapters, credentials, skills |
| `mcp` | Plans for MCP servers; validation; connection test | core, config, adapters, backup |
| `providers` | Plans for providers; connection test; `exec` keys | core, config, adapters, backup, credentials, storage |
| `connections` | The map: what is connected to what, shared, duplicate or unused | core |
| `audit` | Rules that turn the inventory into findings | core, adapters, connections, mcp, storage |
| `tui` | Terminal interface | the crates above |
| `cli` | The `agentdock` program: arguments and output | the crates above, tui |
| `testing` | Synthetic home folders for tests | core |

## Reading

```text
files on disk → adapters → discovery → Inventory → skills, mcp, providers, connections, audit → cli, tui
```

`discovery::scan` runs one thread per agent. Each adapter says which files its agent uses; the files are parsed once and given back to it to interpret. The result is an `Inventory` of agents, skills, MCP servers, providers and credentials, in a common form.

A scan starts no agent code except `<agent> --version`, and only for commands that show versions. It never starts MCP servers and never uses the network. The one command that stores a scan is `scan` itself, so that it can report what changed since the last one.

## Changing

Features never write to agent files. They build a `backup::Plan`, a list of steps (write, link, copy a folder, remove), and hand it over:

```text
plan → preview (masked) → confirm → lock → unchanged? → back up → write atomically → read back → record
                                                                        └ on failure: undo all steps
```

So preview, confirmation, backup and rollback work the same everywhere, and restoring a backup is just another plan. Details: [backup.md](backup.md).

### Editing without damage

Agents and people keep comments and unrelated settings in these files. `config::apply` therefore performs each edit twice, on the text and on the parsed value, parses the new text, and refuses the edit if the two disagree.

JSON is edited through a syntax tree that keeps comments and layout, TOML through `toml_edit`. For YAML no writer was found that could be trusted with other people's comments, so blocks of lines are replaced; layouts that this cannot handle are refused.

### Translating MCP servers

Agents write "take this from the environment" in different ways: `${VAR}`, `${env:VAR}`, `{env:VAR}`, `${{ secrets.VAR }}`, or a list of names. `Val` holds a value as a series of literal and variable parts, and each adapter renders it in its own notation. If an agent cannot express something, the adapter returns an error. Nothing is dropped silently.

## Agents

An agent is one file in `crates/adapters/src` that implements `Adapter`: where its files and skill folders are, how to read servers and providers, how to write them, and what it can do (`capabilities`). Seven agents share a `Dialect` for the common `mcpServers` form.

Capabilities are part of the program, so `agents matrix`, error messages and the tables in [agents.md](agents.md) say the same.

## Identity

Things are matched by what they are, not by name:

- MCP servers by their command or address,
- providers by the host of their address,
- skills by their contents and real folder,
- keys by the variable, or by comparing the values in memory.

Two servers that are both called `docs` but point to different addresses are therefore different servers.

## Secrets

Types that can hold a secret do not implement `Debug`, so they cannot end up in a log by accident. Values are masked before they reach output, JSON or the database. `SecretStore` has three implementations: the OS store, one that stores nothing (`AGENTDOCK_KEYCHAIN=off`), and one in memory for tests. See [credentials.md](credentials.md).

## Data

The SQLite file has four tables: `operations` (history), `skills` (origin and content hash), `providers` (id, name, address, variable name, model) and `inventory` (names from the last scan). Agent configuration is never cached; the agents' files are the truth.

## Tests

Tests use `testing::Sandbox`, a temporary home folder with configuration for all ten agents. The operating system is a value in `Env`, so the paths of Windows, macOS and Linux are checked on any of them. This does not replace running AgentDock on those systems.

## Choices

| Choice | Reason |
|---|---|
| Threads, no async runtime | The program waits for a few files and processes. Threads do that with less code and fewer dependencies. |
| `rusqlite`, not SQLx | One local file, used synchronously. SQLite is compiled in. |
| `ureq` with `rustls` and `ring` | Small blocking HTTP client. The alternative to `ring`, `aws-lc-rs`, needs a slow C build: a trial build took about 9 minutes on Windows. |
| `git` program, not a library | Uses your keys and settings, and is needed only for skills from repositories |
| Links only where documented | An agent that ignores links would silently miss the skill |
| `unsafe` forbidden | Set for the whole workspace |
