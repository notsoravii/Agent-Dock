# Security

AgentDock edits files that hold credentials, so problems here matter.

## Reporting a vulnerability

Please do not open a public issue with the details. Use the private vulnerability reporting of the site that hosts this repository (on GitHub: **Security → Report a vulnerability**). If that is not available, open an issue that only asks for a private contact.

Include the version (`agentdock --version`), your operating system and the steps. Do not include real keys.

Only the latest version receives fixes.

## What AgentDock promises

**Secrets**

- Output, previews, errors, JSON and exported reports show secrets masked: a known prefix and the last four characters, or nothing at all for values shorter than 20 characters.
- The SQLite database never holds a secret. It stores provider names, addresses and variable *names*.
- Keys given to `agentdock api add --store-key` are read from a hidden prompt or from standard input, never from an argument, and are kept in the OS credential store.
- Backups replace secrets by placeholders. The values go to the OS credential store, one entry per secret per backup. Only `agentdock backup --include-secrets` writes them in plaintext, after asking.
- Copying an MCP server that contains a plaintext secret to another agent is refused until you choose `--use-env` or `--copy-secrets`.

**Running programs**

- Scans, `mcp validate` and `audit` never start an MCP server.
- `scan`, `status`, `agents list`, `agents inspect`, `backup` and `config export` run `<agent> --version`, with a time limit of 6 seconds. No other agent code is run.
- `mcp test` runs the configured command, or contacts the configured address, after showing it and asking. The server gets your environment without variables that look like secrets, plus the ones its configuration names.
- `audit` runs `git ls-files` and `git check-ignore` to see whether a file with secrets would be published.
- `exec` runs the program you name.
- Skills are copied, never executed. Their scripts are counted and mentioned so you can read them first.

**Network**

Nothing is sent anywhere except by:

| Command | Contacts | Sends |
|---|---|---|
| `skills install`, `skills search --in`, `skills update` with a Git source | the Git server | what `git clone` sends |
| `mcp test` | the address in the configuration, or whatever the started command contacts | the MCP handshake, with the configured headers |
| `api test` | the provider's address | one GET request with the key |

`mcp test` and `api test` do not follow redirects, so a key cannot be forwarded to another host. Provider addresses must use https, except on this computer.

**Files**

- Writes are atomic and verified, and a failed change is rolled back.
- On macOS and Linux, AgentDock's data folder is readable only by you (mode 0700). On Windows it relies on the permissions of your user folder.
- Text from configuration files has control characters removed before it is shown.

## Limits

- An installed skill or MCP server runs with your permissions inside your agent. AgentDock cannot tell you whether it is safe.
- Secrets are recognised by the name of the setting and by well-known key formats. A secret in an unusual setting with an unusual format can be missed, and would then be shown and backed up like any other value. `audit` finding nothing is not a guarantee.
- Anyone who can use your account can read the OS credential store as you.
- `agentdock exec` puts keys into the environment of the program it starts. That program, and what it starts, can read them.
- If the OS credential store is not available, backups cannot keep secrets. See [docs/backup.md](docs/backup.md#without-a-credential-store) before removing something that holds the only copy of a key.
