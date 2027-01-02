# Troubleshooting

Start with these two. `doctor` checks AgentDock itself, `audit` checks your agents.

```console
$ agentdock doctor
$ agentdock audit
```

## An agent is not found

`agentdock agents list` shows what was looked for. An agent counts as installed when its command is on the `PATH` of this terminal, or its application or editor extension is in the usual place ([agents.md](agents.md)). Configuration files left behind by an uninstalled agent do not count; `audit` reports them.

If you just installed the agent, open a new terminal.

## The version is empty or "unknown"

AgentDock runs `<agent> --version` and waits at most 6 seconds. Windsurf, Cline and Continue have a version only when their command is on `PATH`; the desktop application or editor extension alone does not tell.

## A server, skill or provider is missing

- Is it in a project? AgentDock looks at the Git repository around the current folder. Use `--project DIR` for another one.
- Does it come from a plugin, extension, marketplace or online account? Those are not listed. The limits of each agent are in [agents.md](agents.md).
- Is the file broken? See the next section.

`agentdock config files` lists every file AgentDock looks for and its state.

## A configuration file cannot be read

```console
$ agentdock config validate
AGENT     SCOPE    FILE                                 STATE
gemini    global   ~\.gemini\settings.json              malformed: Expected string for object property on line 1 column 19
```

AgentDock does not change a file it cannot parse:

```console
$ agentdock mcp connect github --agent gemini --yes
error: ~\.gemini\settings.json must be fixed first: Expected string for object property on line 1 column 19
```

Correct the file at that position, or restore an earlier version if AgentDock changed it before (`agentdock history`). Comments and trailing commas in JSON are accepted.

## "cannot change … safely in this file's layout"

AgentDock makes each edit twice, in the text and in the parsed data, and refuses if the results differ. It can expand an empty YAML section such as `extensions: {}`, even with a comment or spaces at the end of the line. For a nonempty section such as `extensions: { a: { … } }`, write the entries on separate lines and try again. A refused edit leaves the file unchanged.

## "… changed while you were deciding"

The agent or an editor wrote the file between the preview and your answer. Run the command again to see a new preview. Some agents rewrite their configuration while they run; close them first.

## "this needs confirmation; run it in a terminal or pass --yes"

Input or output is not a terminal, for example in a script. Pass `--yes`. Look at the change with `--dry-run` first.

Taking something away from several agents also needs `--shared`; `--yes` alone is not enough.

## A key is shown as missing although it is set

- Set the variable in the same terminal, or start a new one after changing your profile.
- `.env` files count only for agents that load them: Continue, Gemini CLI and Aider. Gemini CLI reads only the first one it finds, so a project `.env` hides the one in your home folder.
- The name must match exactly. Aider uses its own names; see [agents.md](agents.md#aider).
- A key stored with `api add --store-key` is not a variable. Start the agent with `agentdock exec -- AGENT`.

## An agent does not see its key

- Restart the agent after changing its configuration or environment.
- Applications started from the desktop do not get variables that are set only in a shell profile.
- Continue's editor extensions read `~/.continue/.env`, not the environment.

## An MCP server passes `validate` but does not work

`validate` only reads the configuration. Connect to the server:

```console
$ agentdock mcp test NAME
```

The first start of an `npx` or `uvx` server may download it. Allow more time with `--timeout 120`.

The test gives the server fewer variables than the agent does: those that look like secrets are passed on only if the server's configuration names them. If the test fails and the agent works, the server probably relies on a variable that its configuration does not mention.

## The credential store is limited or unavailable

On Linux, AgentDock needs a running Secret Service (GNOME Keyring, KWallet) in your session, which servers and containers usually lack. On every system, `AGENTDOCK_KEYCHAIN=off` turns the store off.

AgentDock works without it, but cannot store keys, and backups cannot keep secrets. Read [this](backup.md#without-a-credential-store) before you remove an entry that contains a plaintext key.

## A restore fails because a secret is missing

```text
error: … needs the secret at /mcpServers/linear/env/LINEAR_API_KEY, which is not in the OS credential store and no longer in the current file
```

The backup was made without a credential store, or its entry was deleted from the store. Put any value at that place in the current file and restore again; AgentDock reuses what it finds there. Then enter the correct key.

## Skills are copied instead of linked

- Only Claude Code, Codex and Gemini CLI get links. The other agents are not documented to follow them.
- Windows allows links only with Developer Mode turned on or as administrator. `agentdock doctor` shows `folder links`.

`agentdock skills update` brings the library and its copies up to date.

## Git cannot fetch a private repository

AgentDock uses your Git settings, but never lets Git ask for a password in the terminal. If `git clone` asks you for one, you can:

- set up a credential helper, for example `git config --global credential.helper manager`;
- use an SSH address with a key that is loaded in your agent;
- clone the repository yourself and install from the folder.

## TLS errors behind a company proxy

`mcp test` and `api test` trust the certificate authorities built into AgentDock, not those installed in the operating system. An address behind a proxy with its own certificate fails with a TLS error, although the agent itself may work.

## "another AgentDock is making changes"

Wait for the other one, or close it. The lock disappears with the program that holds it, also after a crash.

## A change was interrupted

If `doctor` or `audit` reports an interrupted change, look it up with `agentdock history`, compare with `agentdock restore ID --dry-run`, and restore it if needed.

## Reporting a problem

Include `agentdock --version`, your system, and the output of `agentdock doctor` and the failing command. Secrets are masked, but paths, server names and addresses are not, so read it before you post it.
