# Commands

This page follows the output of `--help`; every command prints its own with `agentdock COMMAND --help`. Examples come from a synthetic home folder on Windows. Long folder names outside the home folder are shortened.

## Terminal interface

`agentdock` without a command opens the terminal interface. It is for looking around and making changes without knowing the commands. If input or output is not a terminal, or with `--json`, it prints `status` instead.

![The skills section with the details of one skill](images/skills.svg)

The sections, with the key that opens each: `1` Overview, `2` Agents, `3` Skills, `4` API Providers, `5` Credentials, `6` MCP Servers, `7` Connections, `8` Configuration Files, `9` Audit & Diagnostics, `0` Backup & Restore, `-` Settings.

| Key | Effect |
|---|---|
| `Tab`, `←` `→` | next or previous section |
| `↑` `↓`, `j` `k`, `PgUp` `PgDn`, `Home` `End` | move in the list |
| `Space`, `d` | details, where the window has no room for both |
| `[` `]` | scroll the details |
| `Enter` | actions for the row and the section |
| `/` | filter; `agent:codex` looks in one column only |
| `s`, `S` | sort by the next column; reverse |
| `r` | scan again |
| `u` | undo the last change, after a preview |
| `?` | this list |
| `q`, `Ctrl+C` | quit |

Changes work as on the command line: a preview first, and `y` is the only key that applies it. `Esc` always cancels.

## Options for all commands

| Option | Effect |
|---|---|
| `--json` | Print machine-readable JSON |
| `--project <DIR>` | Use this project instead of the current directory |
| `-y`, `--yes` | Apply changes without asking |
| `--dry-run` | Show what would change and stop |
| `--no-color` | Disable colors (also: `NO_COLOR`) |
| `-h`, `--help` | Print help |
| `-V`, `--version` | Print version |

They are left out of the command descriptions below.

- `--agent` takes an id from `agentdock agents list` or an alias. Commands that say so accept several, separated by commas.
- `--local` means the project instead of your own configuration. The project is the Git repository around the current folder, or that folder itself.
- Without a terminal, commands that change something need `--yes`. Taking something away from several agents also needs `--shared`.

**Exit codes.** 0 means success, 1 an error or a failed check (`config validate`, `mcp validate`, `mcp test`, `api test`, `backup verify`, `doctor`), 2 a mistake in the command line. `exec` passes on the exit code of the program it starts.

**Output.** Results go to standard output, errors to standard error. With `--json`, errors are JSON as well: `{"error": "…"}`. Changes with `--json` report `applied`, `files`, `preview`, `notes`, `warnings` and the `backup` id. Mistakes in the command line are always plain text.

## Overview

| Command | |
|---|---|
| [`scan`](#scan) | Look for agents, skills, servers and credentials, and report what changed |
| [`status`](#status) | One-screen summary |
| [`doctor`](#doctor) | Check that AgentDock itself can work here |
| [`map`](#map) | Show how agents, skills, servers, providers and credentials connect |
| [`agents`](#agents) | Inspect AI agents |
| [`skills`](#skills) | Manage skills |
| [`api`](#api) | Manage API providers and their keys |
| [`mcp`](#mcp) | Manage MCP servers |
| [`credentials`](#credentials) | List every credential reference, masked |
| [`audit`](#audit) | List problems and recommendations |
| [`backup`](#backup) | Create and manage backups |
| [`restore`](#restore) | Restore files from a backup |
| [`history`](#history) | List past changes |
| [`config`](#config) | Work with agent configuration files |
| [`exec`](#exec) | Run a program with keys from the OS credential store in its environment |

## scan

Look for agents, skills, servers and credentials, and report what changed

```text
Usage: agentdock scan [OPTIONS]
```

Runs `<agent> --version` for each installed agent. Remembers the result and lists what is new or gone since the last scan.

```console
$ agentdock scan
AGENT             VERSION             SKILLS  MCP  PROVIDERS
Claude Code       2.1.277             2       4    0
OpenAI Codex CLI  0.98.0              1       2    1
OpenCode          1.3.2               3       0    1
Cursor            2026.12.10-a1b2c3d  3       0    0
Gemini CLI        0.42.0              1       0    0

New since the last scan
  + mcp server docs in codex
  + mcp server linear in claude
  + mcp server time in claude
  + skill pdf-tools at ~\.agentdock\skills\pdf-tools
  + skill pdf-tools at ~\.claude\skills\pdf-tools

Gone since the last scan
  - mcp server linear in cursor
```

## status

One-screen summary

```text
Usage: agentdock status [OPTIONS]
```

The same table with totals. Also what `agentdock` prints without a command when the output is not a terminal. Example in the [README](../README.md#what-it-looks-like).

## doctor

Check that AgentDock itself can work here

```text
Usage: agentdock doctor [OPTIONS]
```

Checks the data folder, the history database, the credential store, Git, folder links, the backups, interrupted changes and the agents' files. `limited` is a restriction, `problem` makes it exit with 1. To test the credential store it stores a harmless value and deletes it. Example in [installation.md](installation.md#check).

## map

Show how agents, skills, servers, providers and credentials connect

```text
Usage: agentdock map [OPTIONS] [NAME]

Arguments:
  [NAME]  Only connections of this agent, skill, server, provider or variable

Options:
      --broken      Only connections that do not work
      --shared      Only MCP servers used by several agents
      --duplicates  Only things one agent sees twice
      --removable   Only things nothing uses
```

`NAME` can be an agent, a skill, a server, a provider or a variable. For a skill it also names the installed agents that do not have it.

```console
$ agentdock map GITHUB_TOKEN
SOURCE  RELATION                      TARGET         DEFINED IN
github  authenticates with (not set)  $GITHUB_TOKEN  ~\.claude.json
github  authenticates with (not set)  $GITHUB_TOKEN  ~\.codex\config.toml
$ agentdock map --shared
SERVER  AGENT   FILE
github  claude  ~\.claude.json
github  codex   ~\.codex\config.toml
```

"Do not work" is judged from files alone: an unset variable, a provider without a key, a configuration file that cannot be read, an invalid skill. Nothing is contacted.

## agents

Inspect AI agents

```text
Usage: agentdock agents [OPTIONS] <COMMAND>

Commands:
  list     List supported agents and which are installed
  inspect  Everything about one agent
  matrix   What AgentDock can do with each agent
```

### agents list

List supported agents and which are installed

```text
Usage: agentdock agents list [OPTIONS]
```

All ten agents, with what they were recognised by. Runs `<agent> --version`.

### agents inspect

Everything about one agent

```text
Usage: agentdock agents inspect [OPTIONS] <AGENT>

Arguments:
  <AGENT>
```

Configuration files, skill folders, servers and providers of one agent, and where new ones would go. Accepts an id or alias. Runs `<agent> --version`.

### agents matrix

What AgentDock can do with each agent

```text
Usage: agentdock agents matrix [OPTIONS]
```

Explained in [agents.md](agents.md).

## skills

Manage skills

```text
Usage: agentdock skills [OPTIONS] <COMMAND>

Commands:
  list        List installed skills
  search      Search names and descriptions
  inspect     Details of one skill
  install     Install from a folder, a Git URL or owner/repo[/folder][#branch]
  connect     Make an installed skill available to more agents
  disconnect  Stop one agent from loading a skill
  remove      Delete a skill everywhere it is installed
  update      Update skills from where they were installed
```

Guide: [skills.md](skills.md).

### skills list

List installed skills

```text
Usage: agentdock skills list [OPTIONS]

Options:
  -a, --agent <AGENT>  Only skills this agent loads
      --unused         Only skills no agent loads
```

### skills search

Search names and descriptions

```text
Usage: agentdock skills search [OPTIONS] <QUERY>

Arguments:
  <QUERY>

Options:
      --in <SOURCE>  Search a folder or Git repository instead of installed skills
```

Without `--in` it searches the skills on this computer. With `--in` it reads a folder or Git repository and uses the network for the latter.

### skills inspect

Details of one skill

```text
Usage: agentdock skills inspect [OPTIONS] <NAME>

Arguments:
  <NAME>
```

### skills install

Install from a folder, a Git URL or owner/repo[/folder][#branch]

```text
Usage: agentdock skills install [OPTIONS] <SOURCE>

Arguments:
  <SOURCE>  Folder, Git URL or owner/repo

Options:
      --skill <SKILL>  Which skill, when the source has several
  -a, --agent <AGENT>  Agent, or several separated by commas
  -l, --local          Use the project's configuration instead of the user's
```

A Git source uses the network. Details in [skills.md](skills.md#install).

### skills connect

Make an installed skill available to more agents

```text
Usage: agentdock skills connect [OPTIONS] <NAME>

Arguments:
  <NAME>  Name, or full path when several skills share it

Options:
  -a, --agent <AGENT>  Agent, or several separated by commas
  -l, --local          Use the project's configuration instead of the user's
```

Links or copies the skill, depending on the agent. See [skills.md](skills.md#how-it-works).

### skills disconnect

Stop one agent from loading a skill

```text
Usage: agentdock skills disconnect [OPTIONS] --agent <AGENT> <NAME>

Arguments:
  <NAME>

Options:
  -a, --agent <AGENT>
      --shared         Agree that other agents sharing the folder lose it too
```

`--shared` is needed when the folder is read by other agents as well.

### skills remove

Delete a skill everywhere it is installed

```text
Usage: agentdock skills remove [OPTIONS] <NAME>

Arguments:
  <NAME>

Options:
      --shared   Agree that every agent using it loses it
```

Deletes the skill everywhere. `--yes` does not replace `--shared`.

### skills update

Update skills from where they were installed

```text
Usage: agentdock skills update [OPTIONS] [NAME]

Arguments:
  [NAME]

Options:
      --check    Only look for updates
```

Contacts the repositories of skills that came from Git, also with `--check`. See [skills.md](skills.md#update).

## api

Manage API providers and their keys

```text
Usage: agentdock api [OPTIONS] <COMMAND>

Commands:
  list        List providers, the agents that use them and their credentials
  inspect     Details and agent compatibility of one provider
  add         Register a provider, optionally with a key in the OS credential store
  remove      Unregister a provider and delete its stored key
  connect     Write a provider into agents' configuration
  disconnect  Remove a provider from an agent's configuration
  test        Check a key with the provider (sends the key to that provider)
```

Guide: [providers.md](providers.md).

### api list

List providers, the agents that use them and their credentials

```text
Usage: agentdock api list [OPTIONS]
```

Providers of all agents, then the ones registered with AgentDock.

### api inspect

Details and agent compatibility of one provider

```text
Usage: agentdock api inspect [OPTIONS] <PROVIDER>

Arguments:
  <PROVIDER>
```

Address, variable, and which agents can use the provider.

### api add

Register a provider, optionally with a key in the OS credential store

```text
Usage: agentdock api add [OPTIONS] <ID>

Arguments:
  <ID>  A built-in id such as openrouter, or a new one with --base-url

Options:
      --name <NAME>
      --base-url <URL>
      --env <NAME>      Environment variable that holds the key (its name, not the key)
      --model <MODEL>   Default model for new connections
      --store-key       Ask for the key and keep it in the OS credential store
```

Changes no agent. `--store-key` reads the key from a hidden prompt or from standard input and stores it in the OS credential store.

### api remove

Unregister a provider and delete its stored key

```text
Usage: agentdock api remove [OPTIONS] <ID>

Arguments:
  <ID>
```

Also deletes the stored key. Agents keep their configuration.

### api connect

Write a provider into agents' configuration

```text
Usage: agentdock api connect [OPTIONS] <ID>

Arguments:
  <ID>

Options:
  -a, --agent <AGENT>  Agent, or several separated by commas
  -l, --local          Use the project's configuration instead of the user's
      --model <MODEL>  Model to select
```

Writes the name of the variable, never the key. Which agents need `--model`: [providers.md](providers.md#connect-to-an-agent).

### api disconnect

Remove a provider from an agent's configuration, yours and the project's

```text
Usage: agentdock api disconnect [OPTIONS] --agent <AGENT> <ID>

Arguments:
  <ID>

Options:
  -a, --agent <AGENT>
```

### api test

Check a key with the provider (sends the key to that provider)

```text
Usage: agentdock api test [OPTIONS] <ID>

Arguments:
  <ID>

Options:
  -a, --agent <AGENT>  Test the address and key this agent is configured with
      --models         List the models
```

**Uses the network**: sends one request with the key, after showing the address and asking. Exits with 1 if it fails. See [providers.md](providers.md#check-a-key).

## mcp

Manage MCP servers

```text
Usage: agentdock mcp [OPTIONS] <COMMAND>

Commands:
  list        List configured servers
  inspect     Details of one server
  add         Add a new server: `mcp add NAME --agent A -- COMMAND ARGS` or `--url URL`
  connect     Copy a server to more agents
  disconnect  Remove a server from one agent
  remove      Remove a server from every agent
  validate    Check configuration without starting anything
  test        Start or contact a server and perform the MCP handshake
  export      Print servers as a shareable document without secrets
  import      Add servers from an exported file or .mcp.json
```

Guide: [mcp.md](mcp.md).

### mcp list

List configured servers

```text
Usage: agentdock mcp list [OPTIONS]

Options:
  -a, --agent <AGENT>
```

### mcp inspect

Details of one server

```text
Usage: agentdock mcp inspect [OPTIONS] <NAME>

Arguments:
  <NAME>
```

### mcp add

Add a new server: `mcp add NAME --agent A -- COMMAND ARGS` or `--url URL`

```text
Usage: agentdock mcp add [OPTIONS] <NAME> [-- <COMMAND>...]

Arguments:
  <NAME>        Name the agents will show
  [COMMAND]...  Program and arguments of a local server

Options:
  -a, --agent <AGENT>          Agent, or several separated by commas
  -l, --local                  Use the project's configuration instead of the user's
      --url <URL>              Address of a remote server
      --transport <TRANSPORT>  [default: http] [possible values: http, sse]
  -e, --env <NAME[=VALUE]>     NAME to pass through, or NAME=VALUE; ${VAR} refers to a variable
  -H, --header <HEADER>        "Name: value"; ${VAR} refers to a variable
      --use-env                Replace literal secrets by environment variable references
      --copy-secrets           Write literal secrets into the new file as well
```

Examples in [mcp.md](mcp.md#add-a-server).

### mcp connect

Copy a server to more agents

```text
Usage: agentdock mcp connect [OPTIONS] <NAME>

Arguments:
  <NAME>

Options:
  -a, --agent <AGENT>  Agent, or several separated by commas
  -l, --local          Use the project's configuration instead of the user's
      --from <FROM>    Agent to copy from, when definitions differ
      --as <NAME>      Name to use for the copy
      --use-env        Replace literal secrets by environment variable references
      --copy-secrets   Write literal secrets into the new file as well
```

Copies a server you already have, translated for the other agent. See [mcp.md](mcp.md#give-a-server-to-another-agent).

### mcp disconnect

Remove a server from one agent

```text
Usage: agentdock mcp disconnect [OPTIONS] --agent <AGENT> <NAME>

Arguments:
  <NAME>

Options:
  -a, --agent <AGENT>
  -l, --local          Use the project's configuration instead of the user's
```

Without `--local` the server is removed from your own configuration, with `--local` from the project's. The other one stays, and the preview says so.

### mcp remove

Remove a server from every agent

```text
Usage: agentdock mcp remove [OPTIONS] <NAME>

Arguments:
  <NAME>

Options:
      --shared   Agree that every agent using it loses it
```

`--yes` does not replace `--shared`.

### mcp validate

Check configuration without starting anything

```text
Usage: agentdock mcp validate [OPTIONS] [NAME]

Arguments:
  [NAME]
```

Reads files only. Exits with 1 if there is a problem.

### mcp test

Start or contact a server and perform the MCP handshake

```text
Usage: agentdock mcp test [OPTIONS] <NAME>

Arguments:
  <NAME>

Options:
  -a, --agent <AGENT>      Test this agent's definition
      --timeout <TIMEOUT>  Seconds to wait [default: 30]
```

**Runs the configured command or uses the network**, after showing it and asking. Exits with 1 if it fails. See [mcp.md](mcp.md#connect-to-a-server).

### mcp export

Print servers as a shareable document without secrets

```text
Usage: agentdock mcp export [OPTIONS] [NAMES]...

Arguments:
  [NAMES]...
```

Prints JSON to standard output. Without names it exports all servers. Secrets are replaced by variables.

### mcp import

Add servers from an exported file or .mcp.json

```text
Usage: agentdock mcp import [OPTIONS] <FILE>

Arguments:
  <FILE>

Options:
      --name <NAME>    Only this server
  -a, --agent <AGENT>  Agent, or several separated by commas
  -l, --local          Use the project's configuration instead of the user's
      --use-env        Replace literal secrets by environment variable references
      --copy-secrets   Write literal secrets into the new file as well
```

Reads `mcpServers`, `servers` (VS Code) or a plain list of servers by name.

## credentials

List every credential reference, masked

```text
Usage: agentdock credentials [OPTIONS]
```

Explained in [credentials.md](credentials.md).

## audit

List problems and recommendations

```text
Usage: agentdock audit [OPTIONS]
```

Works offline and changes nothing. Each finding has the evidence, a fix, what the fix would change and, if AgentDock can do it, the command. Finding something does not change the exit code.

```console
$ agentdock audit
LOW · The skill code-review is not connected to OpenAI Codex CLI and Gemini CLI
  evidence  loaded by Claude Code, OpenCode and Cursor
  affects   codex, gemini
  file      ~\.claude\skills\code-review
  fix       Connect it if those agents should have it too.
  changes   adds the skill to those agents' skill folders
  run       agentdock skills connect code-review --agent codex,gemini
```

`--json` gives each finding a stable `rule` name:

| Rule | Risk | Found when |
|---|---|---|
| `malformed-config` | high | a configuration file cannot be parsed |
| `unreadable-config` | medium | a configuration file cannot be read |
| `leftover-config` | low | configuration exists for an agent that is not installed |
| `plaintext-secret` | medium; high if Git tracks the file or does not ignore it | a key is written in a configuration file |
| `env-file-in-git` | high | a `.env` file with keys is tracked by Git or not ignored |
| `missing-variable` | medium | an agent refers to a variable that is not set |
| `provider-without-key` | medium | a provider has no key |
| `broken-server` | medium; high for credentials over unencrypted http | an MCP server cannot work as configured |
| `disabled-server` | low | an MCP server is configured but turned off |
| `duplicate-server` | medium | one agent runs the same MCP server twice |
| `invalid-skill` | medium | a skill breaks the format |
| `conflicting-skill` | medium | one agent sees different skills with the same name |
| `duplicate-skill` | low | one agent sees two equal copies of a skill |
| `unconnected-skill` | low | some installed agents do not have a skill that others have |
| `unused-skill` | low | no agent loads a skill |
| `outdated-skill` | low | the last `skills update --check` found a newer version |
| `conflicting-provider` | medium | the same provider name points to different addresses |
| `different-keys` | low | agents use different keys for the same provider |
| `unused-provider` | low | a registered provider is not connected to any agent |
| `interrupted-change` | high | AgentDock was stopped during a change |

## backup

Create and manage backups

```text
Usage: agentdock backup [OPTIONS] [COMMAND]

Commands:
  list    List backups
  show    Contents of a backup
  verify  Check backups against their checksums
  delete  Delete a backup and its stored secrets
  prune   Delete all but the newest backups

Options:
  -a, --agent <AGENT>     Only what this agent uses
      --skills            Skills
      --mcp               Files that define MCP servers
      --providers         Files that define providers
      --credential-files  Also back up files that only hold credentials
      --include-secrets   Store secrets in plaintext in the backup
```

Without a subcommand it creates a backup. Details in [backup.md](backup.md).

### backup list

List backups

```text
Usage: agentdock backup list [OPTIONS]
```

### backup show

Contents of a backup

```text
Usage: agentdock backup show [OPTIONS] <ID>

Arguments:
  <ID>
```

### backup verify

Check backups against their checksums

```text
Usage: agentdock backup verify [OPTIONS] [ID]

Arguments:
  [ID]
```

Without an id it checks all backups. Exits with 1 if one is damaged.

### backup delete

Delete a backup and its stored secrets

```text
Usage: agentdock backup delete [OPTIONS] <ID>

Arguments:
  <ID>
```

### backup prune

Delete all but the newest backups

```text
Usage: agentdock backup prune [OPTIONS] --keep <COUNT>

Options:
      --keep <COUNT>
```

`--keep 0` deletes all.

## restore

Restore files from a backup

```text
Usage: agentdock restore [OPTIONS] [ID]

Arguments:
  [ID]  Backup id, see `agentdock backup list`

Options:
      --last           Undo the most recent change
  -a, --agent <AGENT>  Only files of this agent
      --path <PATH>    Only this file or folder
```

Give an id or `--last`. Restores whole files. See [backup.md](backup.md#restore).

## history

List past changes

```text
Usage: agentdock history [OPTIONS]

Options:
      --limit <LIMIT>  Number of entries [default: 20]
```

Changes made by AgentDock, newest first, with the backup taken before each.

## config

Work with agent configuration files

```text
Usage: agentdock config [OPTIONS] <COMMAND>

Commands:
  files     List the configuration files of every agent
  validate  Check that every configuration file can be parsed
  export    Write the masked inventory as JSON
```

### config files

List the configuration files of every agent

```text
Usage: agentdock config files [OPTIONS]
```

Every file AgentDock looks for, for all agents, with its state.

### config validate

Check that every configuration file can be parsed

```text
Usage: agentdock config validate [OPTIONS]
```

Parses the files that exist. Exits with 1 if one is broken. This checks the syntax, not whether the agent accepts the settings.

### config export

Write the masked inventory as JSON

```text
Usage: agentdock config export [OPTIONS]

Options:
  -o, --output <OUTPUT>  File to write; prints when omitted
```

A JSON report of everything that was found, with secrets masked. It contains paths, server names and addresses. Existing files are not overwritten, and `--dry-run` writes nothing. Runs `<agent> --version`.

## exec

Run a program with keys from the OS credential store in its environment

```text
Usage: agentdock exec [OPTIONS] <COMMAND>...

Arguments:
  <COMMAND>...
```

Put `--` before the program so that its options are not taken for AgentDock's. Prints the names of the added variables, and exits with the program's exit code. `--dry-run` names the program and the variables without starting it. See [credentials.md](credentials.md#agentdock-exec).

```console
$ agentdock exec -- claude --version
agentdock: no stored keys to add (see `agentdock api add --store-key`)
2.1.277 (Claude Code)
```
