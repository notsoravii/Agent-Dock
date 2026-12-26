# Credentials

AgentDock shows where every key is used without showing the key.

```console
$ agentdock credentials
PROVIDER    AGENT     CREDENTIAL SOURCE        MASKED            STATUS     FILE
openrouter  codex     env $OPENROUTER_API_KEY  —                 missing    ~\.codex\config.toml
openrouter  opencode  env $OPENROUTER_API_KEY  —                 missing    ~\.config\opencode\opencode.jsonc
mcp:github  claude    env $GITHUB_TOKEN        —                 missing    ~\.claude.json
mcp:github  codex     env $GITHUB_TOKEN        —                 missing    ~\.codex\config.toml
mcp:linear  cursor    plaintext in file        lin_api_••••abcd  plaintext  ~\.cursor\mcp.json
```

`mcp:NAME` is a key used by an MCP server. `agentdock map VARIABLE` shows everything that depends on one variable.

## Status

| Status | Meaning |
|---|---|
| `present` | The variable is set, in your environment or in a `.env` file that this agent loads |
| `missing` | The agent refers to a variable that is not set, or has no key at all |
| `plaintext` | The key itself is written in the configuration file |
| `unverified` | The agent keeps the key in its own login or store; AgentDock does not look inside |

None of these says that a key **works**. Only `agentdock api test` finds that out, because it has to contact the provider. See [providers.md](providers.md#check-a-key).

AgentDock sees the environment of the terminal it runs in. An agent started from the desktop or an editor may see other variables.

`.env` files are read for the agents that load them: Continue, Gemini CLI and Aider. Gemini CLI uses only the first one it finds; [agents.md](agents.md#gemini-cli) has the order.

## Masking

- Keys of 20 characters or more show a well-known prefix, if there is one, and the last four characters: `sk-••••9f3a`.
- Shorter ones show nothing: `••••••`.
- This applies to tables, previews, errors, JSON, `config export` and the output of tested servers. No option shows a whole key.

A value is treated as a secret when its name says so (`apiKey`, `Authorization`, `…_TOKEN`), when it has a well-known format (`sk-`, `ghp_`, `AIza` and others), or when it is embedded in an address. A secret with an unusual name and an unusual format can be missed.

## Where secrets are kept

| Place | What it holds |
|---|---|
| The agents' own files | Whatever you or the agent put there. AgentDock only writes a secret into them when you pass `--copy-secrets` or a literal value together with it, or when a restore puts it back. |
| OS credential store, service `agentdock` | Keys you gave to `api add --store-key` (`provider/<id>`), and the secrets of backups (`backup/<backup id>/<number>`) |
| `agentdock.db` | **No secrets.** Provider ids, names, addresses, variable names and models |
| Backup folders | Placeholders instead of secrets, unless you asked for `--include-secrets` |

The OS credential store is Windows Credential Manager, the macOS Keychain or the Linux Secret Service. It protects keys from other users and from being read off the disk. Programs that run as you can usually still ask for them.

`AGENTDOCK_KEYCHAIN=off` turns it off. Keys then cannot be stored, and backups cannot keep secrets. Read [what that means for restoring](backup.md#without-a-credential-store) first.

## agentdock exec

Agents read keys from variables, not from the OS credential store. `exec` connects the two:

```console
$ agentdock api add openrouter --store-key
$ agentdock exec -- opencode
```

It starts the program with the stored key of every registered provider added to its environment, and prints the names of the variables it adds. Nothing is written to disk. Variables that are already set are left alone.

- The program, and everything it starts, can read those keys.
- All stored keys are added, not only those the program needs.
- Aider uses other variable names for some providers; see [agents.md](agents.md#aider). Register such a provider with `--env` and the name Aider expects.
- `agentdock --dry-run exec -- opencode` names the program and the variables without starting anything.

## Moving a key out of a file

1. Choose a variable name, for example `LINEAR_API_KEY`.
2. Set it in your environment, or store the key with AgentDock if it belongs to a provider.
3. Replace the value in the file by the agent's notation for variables; [mcp.md](mcp.md#transports-and-variables-per-agent) lists them.
4. Run `agentdock mcp validate` and `agentdock credentials`.

If the file was ever committed to Git, replace the key at its provider. Removing it from the file does not remove it from the history. `agentdock audit` checks for files with keys that Git tracks or does not ignore.
