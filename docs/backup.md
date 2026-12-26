# Backups and restore

## Every change is backed up

Before AgentDock changes an agent's file or a skill, it takes a backup of exactly what it is about to touch. If the backup fails, nothing is changed. Afterwards it prints how to undo the change:

```console
$ agentdock mcp remove docs --shared --yes
…
Done: remove MCP server docs.
Undo with: agentdock restore 20261224-170953
```

A change goes through these steps:

1. **Lock.** Only one AgentDock changes things at a time.
2. **Check.** If a file is different from what the preview showed, AgentDock stops and asks you to run the command again.
3. **Back up.**
4. **Write.** The new text goes to a temporary file, which then replaces the old one, so a crash cannot leave half a file. A configuration file that is a link stays a link. Read-only files are refused.
5. **Check again.** The file is read back and parsed.
6. **Record** the change in the history.

If a step fails, all finished steps are undone. The message says `rolled back`. In the rare case that undoing fails too, it says so and names the backup to restore. If AgentDock is killed halfway, `doctor` and `audit` report an interrupted change.

## Restore

```console
$ agentdock restore --last --dry-run
modify ~\.codex\config.toml
    env_vars = ["GITHUB_TOKEN"]
    startup_timeout_sec = 20
  +
  + [mcp_servers.docs]
  + url = "https://docs.example.com/mcp"
…
Dry run: nothing was changed.
```

- `restore ID` returns everything in that backup to its state at that time. Files that did not exist then are removed.
- `restore --last` undoes the most recent change. A restore is a change too, so running it twice brings you back to where you started.
- `--agent NAME` and `--path PATH` limit it to some of the files.
- Whole files are restored. Edits made to those files after the backup are lost; the preview shows them. The restore takes its own backup first.
- The backup is checked against its checksums before anything is written.

## Make a backup yourself

```console
$ agentdock backup --mcp --agent codex
Backup 20261224-172213 created: MCP servers of OpenAI Codex CLI, 1 item(s).
```

Without options it covers the configuration files and skills of all agents, and the skill library. `--skills`, `--mcp`, `--providers` and `--agent` narrow it down. `--dry-run` lists what would be included.

Files that only hold credentials, such as `~/.codex/auth.json`, are left out unless you add `--credential-files`.

A manual backup also contains a masked report of everything that was found, as in `config export`.

## Manage backups

```console
$ agentdock backup list
ID                 CREATED               KIND       ITEMS  TITLE
20261224-171021    2026-12-24T17:10:21Z  manual     1      MCP servers of Cursor
20261224-171020    2026-12-24T17:10:20Z  manual     14     everything
20261224-171018    2026-12-24T17:10:18Z  operation  1      disconnect provider groq from OpenAI Codex CLI
```

- `operation` backups were made by a change, `manual` ones by you. Times are in UTC.
- `backup show ID` lists the contents. `backup verify` compares all backups with their checksums.
- `backup delete ID` and `backup prune --keep COUNT` also delete the secrets kept for those backups. Backups are never deleted automatically.

```console
$ agentdock history --limit 3
WHEN                  STATUS   CHANGE                   BACKUP
2026-12-24T17:14:12Z  applied  connect MCP server both  20261224-171412-1
2026-12-24T17:14:12Z  applied  connect MCP server both  20261224-171412
2026-12-24T17:13:27Z  applied  update skills            20261224-171327
```

## Secrets in backups

A backup never contains a recognised secret in plaintext, unless you ask for it. The value is replaced by a placeholder:

```json
{
  "mcpServers": {
    "linear": {
      "command": "npx",
      "args": ["-y", "linear-mcp"],
      "env": { "LINEAR_API_KEY": "__AGENTDOCK_SECRET_0__" }
    }
  }
}
```

The real value goes to the OS credential store, one entry per secret per backup. A restore puts it back.

So a backup folder alone is not enough to restore secrets on another computer. For that there is `agentdock backup --include-secrets`, which writes them in plaintext after asking. Keep such a backup as safe as the keys themselves.

### Without a credential store

When the OS credential store is not available (common on Linux servers without a desktop session) or turned off with `AGENTDOCK_KEYCHAIN=off`, the secrets of a backup are **not saved anywhere**. AgentDock reports it after the change:

```text
1 secret(s) were left out and could not be saved in the OS credential store; restoring this backup will reuse the ones in your current files
```

A restore then looks for each secret in the current file: at the same place, or anywhere else if its masked form fits one value only. In a list that has changed since, it takes nothing by position. If a secret is not found, the restore stops without changing anything:

```text
error: ~\.cursor\mcp.json needs the secret at /mcpServers/linear/env/LINEAR_API_KEY, which is not in the OS credential store and no longer in the current file
```

**So removing an entry with a plaintext key cannot be undone in this situation.** The preview of such a change warns you and names the place of each secret that would be lost. Copy the key first, or make a backup with `--include-secrets`.

## On disk

```text
~/.agentdock/backups/20261224-171020/
  manifest.json      what was backed up, with a SHA-256 checksum per file
  manifest.sha256    the checksum of the manifest
  0001, 0002, …      the files
```

Checksums find damage and accidental edits. They do not protect against someone who can write to the folder. Links inside a skill are not followed, and `.git` folders are skipped. One skill folder may hold at most 10,000 files and 100 MB.
