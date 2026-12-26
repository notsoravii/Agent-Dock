# Supported agents

What AgentDock reads and writes for each agent, what it cannot do, and where the information comes from. `agentdock agents matrix` prints the first table and the limitations from the program itself; `agentdock agents inspect <agent>` lists the exact files on your computer.

The formats were taken from each agent's documentation or source code in December 2026. AgentDock was tested with synthetic configuration files, not with installed copies of these agents.

## Matrix

| Agent | Id | Detection | Version | Skills | MCP | Providers | Credentials |
|---|---|---|---|---|---|---|---|
| Claude Code | `claude` | supported | supported | partial | partial | read-only | supported |
| OpenAI Codex CLI | `codex` | supported | supported | partial | partial | partial | supported |
| OpenCode | `opencode` | supported | supported | partial | supported | supported | supported |
| Cursor | `cursor` | supported | supported | partial | partial | not supported | partial |
| Windsurf | `windsurf` | supported | partial | supported | partial | not supported | partial |
| Cline | `cline` | supported | partial | supported | partial | read-only | supported |
| Continue | `continue` | supported | partial | supported | partial | partial | supported |
| Gemini CLI | `gemini` | supported | supported | partial | partial | read-only | supported |
| Aider | `aider` | supported | supported | not supported | not supported | partial | supported |
| Goose | `goose` | supported | supported | partial | partial | partial | partial |

- **supported**: AgentDock reads it and, where that makes sense, changes it.
- **partial**: works with the limits listed under the agent.
- **read-only**: shown, never changed.
- **not supported**: the agent has no such thing, or keeps it where AgentDock does not go.

## How to read this page

- `~` is your home folder and `<project>` the project folder. The project is the Git repository around the current folder, or the folder itself outside a repository; `--project DIR` overrides it. Your home folder is never treated as a project.
- `$NAME` after a path is a variable that moves it. AgentDock honours the same variable. With `AGENTDOCK_HOME` set, all of them are ignored.
- On Windows `%APPDATA%` is usually `~\AppData\Roaming` and `%LOCALAPPDATA%` is `~\AppData\Local`.
- `~/.config` follows `$XDG_CONFIG_HOME` and `~/.local/share` follows `$XDG_DATA_HOME` when set.
- An agent counts as installed when its command is on `PATH`, or its application or editor extension is in the usual place. Leftover configuration files alone do not count.
- "Installs to" is the folder that receives new skills. The other folders are read, because the agent loads them too.
- Global skills are **linked** into Claude Code, Codex and Gemini CLI, which are documented to follow links. All other agents get a **copy**.

## Claude Code

Id `claude`, also `claude-code`. Command: `claude`.

| | Global | Project |
|---|---|---|
| Configuration | `~/.claude.json`, `~/.claude/settings.json` (`$CLAUDE_CONFIG_DIR`) | `.mcp.json`, `.claude/settings.json`, `.claude/settings.local.json` |
| Login | `~/.claude/.credentials.json` | |
| Skills | `~/.claude/skills` | `.claude/skills` |
| MCP servers written to | `~/.claude.json`, `mcpServers` | `.mcp.json`, `mcpServers` |

- With `CLAUDE_CONFIG_DIR` set, `.claude.json` is looked for inside that folder.
- Servers with Claude's "local" scope (stored under `projects` in `~/.claude.json`) are shown for the current project, as project servers. AgentDock writes project servers to `.mcp.json`.
- Variables are written as `${VAR}`; `${VAR:-default}` is understood. Transports: stdio, `http`, `sse`.
- Providers are **read-only**: AgentDock shows `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN` and `ANTHROPIC_BASE_URL` from the settings files or your environment, `apiKeyHelper`, or the login.
- Servers in `disabledMcpServers` (local scope) or in `disabledMcpjsonServers` of any settings file (for `.mcp.json`) are shown as disabled. A user server that you switched off for one project only is still shown as enabled.
- A server that needs a working directory is refused; Claude Code has no setting for it.
- Not listed: skills and servers that come from plugins, and claude.ai servers.

Sources: [skills](https://code.claude.com/docs/en/skills.md), [MCP](https://code.claude.com/docs/en/mcp.md).

## OpenAI Codex CLI

Id `codex`, also `codex-cli`, `openai-codex`. Command: `codex`.

| | Global | Project |
|---|---|---|
| Configuration | `~/.codex/config.toml` (`$CODEX_HOME`) | `.codex/config.toml` |
| Login | `~/.codex/auth.json` | |
| Skills | installs to `~/.agents/skills`; also reads `/etc/codex/skills` (not on Windows) | `.agents/skills` |
| MCP servers written to | `config.toml`, `[mcp_servers.<name>]` | `.codex/config.toml` |
| Providers written to | `config.toml`, `[model_providers.<id>]` | not possible: Codex ignores them there |

- `~/.agents/skills` is shared. A skill installed for Codex is also loaded by OpenCode, Cursor, Windsurf, Cline, Gemini CLI and Goose if they are installed. AgentDock says so before you agree.
- Transports: stdio and streamable HTTP. Codex has no SSE support, so SSE servers are refused.
- Codex does not replace variables inside strings. A variable is passed on under its own name (`env_vars`), used as a header value (`env_http_headers`) or as a bearer token (`bearer_token_env_var`). Anything else, such as `API_KEY` taken from `$OTHER_KEY`, is refused with an explanation.
- Codex only speaks OpenAI's Responses API. Providers not known to offer it (Anthropic, Gemini, DeepSeek, NVIDIA, Mistral, Together) are refused. For an address AgentDock does not know, it warns that it cannot tell.
- `openai`, `ollama` and `lmstudio` are built into Codex and cannot be redefined. `api connect` with `--model` selects them.
- Without `--model` a provider is added but not selected. Disconnecting the selected provider also clears `model_provider` and `model`.
- Not listed: bundled skills, and servers from plugins.

Sources: [skills](https://developers.openai.com/codex/skills.md), [MCP](https://developers.openai.com/codex/mcp.md), [configuration reference](https://developers.openai.com/codex/config-reference.md).

## OpenCode

Id `opencode`. Command: `opencode`.

| | Global | Project |
|---|---|---|
| Configuration | `~/.config/opencode/opencode.json` or `.jsonc`, on Windows too (`$OPENCODE_CONFIG_DIR`, `$OPENCODE_CONFIG`) | `opencode.json`, `opencode.jsonc`, `.opencode/opencode.json`, `.opencode/opencode.jsonc` |
| Login | `~/.local/share/opencode/auth.json` | |
| Skills | installs to `~/.config/opencode/skills`; also reads `~/.claude/skills`, `~/.agents/skills` | installs to `.opencode/skills`; also reads `.claude/skills`, `.agents/skills` |
| MCP servers and providers written to | the existing `opencode.jsonc` or `opencode.json` | the same in the project folder |

- Both configuration layouts are read: V1 (`mcp.<name>`, `provider`) and V2 (`mcp.servers`, `providers`). AgentDock writes V1, which V2 still reads, unless the file already uses V2 keys.
- Transports: `local` and `remote` (streamable HTTP). SSE is refused.
- Variables are written as `{env:VAR}`.
- For providers in OpenCode's own catalog only the key reference is written. Others need `--model` and are added as an OpenAI-compatible endpoint.
- A provider you logged in to with OpenCode is shown but not removed; use `opencode auth logout`.
- Not scanned: extra folders and HTTP catalogs from the `skills` setting.

Sources, V2: [config](https://opencode.ai/docs/config.md), [MCP](https://opencode.ai/docs/mcp-servers.md), [skills](https://opencode.ai/docs/skills.md), [providers](https://opencode.ai/docs/providers.md). V1: [config](https://opencode.ai/v1/docs/config.md), [MCP](https://opencode.ai/v1/docs/mcp-servers.md), [skills](https://opencode.ai/v1/docs/skills.md), [providers](https://opencode.ai/v1/docs/providers.md). [Schema](https://opencode.ai/config.json).

## Cursor

Id `cursor`, also `cursor-agent`. Commands: `cursor-agent`, `cursor`. Application: `%LOCALAPPDATA%\Programs\cursor`, `/Applications/Cursor.app`, `/usr/share/cursor`.

| | Global | Project |
|---|---|---|
| MCP servers | `~/.cursor/mcp.json` | `.cursor/mcp.json` |
| Skills | installs to `~/.cursor/skills`; also reads `~/.agents/skills`, `~/.claude/skills`, `~/.codex/skills` | installs to `.cursor/skills`; also reads `.agents/skills`, `.claude/skills`, `.codex/skills` |

- Variables are written as `${env:VAR}`.
- Remote servers are written with a `url`. Cursor's file does not say whether that is HTTP or SSE.
- A server that needs a working directory is refused, because Cursor's documentation lists no such field.
- Providers are **not supported**: Cursor keeps keys and models in its private application database. For the same reason only credentials used by MCP servers are shown.
- Not listed: marketplace plugins, and skills in nested sub-directories of a project.

Sources: [skills](https://cursor.com/docs/skills.md), [MCP](https://cursor.com/docs/mcp.md).

## Windsurf

Id `windsurf`, also `devin`, `cascade`. Command: `windsurf`. Application: `%LOCALAPPDATA%\Programs\Windsurf`, `/Applications/Windsurf.app`, `/usr/share/windsurf`.

Windsurf is now documented as Devin Desktop, and its configuration moved.

| | Global | Project |
|---|---|---|
| MCP servers | `~/.config/devin/mcp_config.json`, on Windows `%APPDATA%\devin\mcp_config.json`; older: `~/.codeium/windsurf/mcp_config.json` | `.devin/mcp_config.json`, `.devin/mcp_config.local.json` |
| Skills, macOS and Linux | installs to `~/.config/devin/skills`; also reads `~/.agents/skills` | installs to `.devin/skills`; also reads `.agents/skills`, `.windsurf/skills` |
| Skills, Windows | installs to `~/.agents/skills`; also reads `%APPDATA%\devin\skills` | the same |

- The older MCP file is written only when it is the only one that exists.
- On Windows the documentation names no folder for Windsurf's own global skills, so AgentDock installs to the shared folder that is documented for every system.
- Variables are written as `${env:VAR}`. Remote servers use `serverUrl`. A server that needs a working directory is refused.
- The version is known only when the `windsurf` command is on `PATH`.
- Providers are **not supported**: Windsurf manages models and keys through its own account. Only credentials used by MCP servers are shown.
- Not listed: servers added from the marketplace.

Sources: [MCP](https://docs.devin.ai/desktop/cascade/mcp.md), [skills](https://docs.devin.ai/desktop/cascade/skills.md), [older MCP page](https://docs.devin.ai/windsurf/plugins/cascade/mcp).

## Cline

Id `cline`. Command: `cline`, or the VS Code extension `saoudrizwan.claude-dev`.

| | Global | Project |
|---|---|---|
| MCP servers | `~/.cline/data/settings/cline_mcp_settings.json` (`$CLINE_DIR`, `$CLINE_DATA_DIR`, `$CLINE_MCP_SETTINGS_PATH`) | none: Cline has no such file |
| Providers and keys | `~/.cline/data/settings/providers.json` | |
| Skills | installs to `~/.cline/skills`; also reads `~/.agents/skills` | installs to `.cline/skills`; also reads `.clinerules/skills`, `.claude/skills`, `.agents/skills` |

- Older extension versions kept MCP servers in VS Code's storage. That file is read only when the new one does not exist.
- Variables are written as `${env:VAR}`. Remote servers get `type: streamableHttp` or `sse`; a remote entry without a type is SSE.
- Providers are **read-only**: Cline keeps them in one file together with the keys. Those keys are reported as managed by Cline and are never shown, copied or tested.
- The version is known only when the `cline` command is on `PATH`.

Sources: [skills](https://docs.cline.bot/customization/skills.md), [configuration](https://docs.cline.bot/getting-started/config.md), [MCP](https://docs.cline.bot/mcp/adding-and-configuring-servers.md), and the [source](https://github.com/cline/cline): `sdk/packages/core/src/types/provider-settings.ts`, `services/storage/provider-settings-manager.ts`, `services/skills-cli.ts`, `apps/vscode/src/services/mcp/McpHub.ts`.

## Continue

Id `continue`, also `cn`, `continue.dev`. Command: `cn`, or the VS Code extension `continue.continue`.

| | Global | Project |
|---|---|---|
| Configuration | `~/.continue/config.yaml` (`$CONTINUE_GLOBAL_DIR`) | `.continue/mcpServers/*` |
| Variables | `~/.continue/.env` | `.env`, `.continue/.env` |
| Skills | `~/.continue/skills` | installs to `.continue/skills`; also reads `.claude/skills` |
| MCP servers written to | `config.yaml`, `mcpServers` list | `.continue/mcpServers/agentdock.yaml` |
| Providers written to | `config.yaml`, `models` list | not supported |

- Variables are written as `${{ secrets.VAR }}`. The editor extensions read them from `~/.continue/.env`, not from your shell.
- Remote servers get `type: streamable-http` or `sse`.
- Continue configures models, not providers, so `api connect` needs `--model`.
- The version is known only when the `cn` command is on `PATH`.
- Not read: the older `config.json`, and assistants from the Continue Hub.

Sources: [configuration reference](https://docs.continue.dev/reference), [MCP](https://docs.continue.dev/customize/deep-dives/mcp), and the [source](https://github.com/continuedev/continue): `docs/reference.mdx`, `docs/faqs.mdx`, `core/util/paths.ts`, `core/config/markdown/loadMarkdownSkills.ts`, `extensions/cli/src/util/loadMarkdownSkills.ts`.

## Gemini CLI

Id `gemini`, also `gemini-cli`. Command: `gemini`.

| | Global | Project |
|---|---|---|
| Configuration | `~/.gemini/settings.json` (`$GEMINI_CLI_HOME/.gemini`) | `.gemini/settings.json` |
| Variables, only the first file that exists | 3. `~/.gemini/.env`, 4. `~/.env` | 1. `.gemini/.env`, 2. `.env` |
| Login | `~/.gemini/oauth_creds.json` | |
| Skills | installs to `~/.gemini/skills`; also reads `~/.agents/skills` | installs to `.gemini/skills`; also reads `.agents/skills` |
| MCP servers written to | `settings.json`, `mcpServers` | `.gemini/settings.json` |

- `httpUrl` is streamable HTTP and `url` is SSE. Variables: `$VAR` and `${VAR}`.
- Gemini CLI loads the first `.env` file it finds and ignores the others, so AgentDock does too. A project `.env` without a key therefore hides the key in `~/.gemini/.env`.
- Servers listed in `mcp.excluded` are shown as disabled.
- Providers are **read-only**: Gemini CLI only talks to Google. AgentDock shows whether it uses `GEMINI_API_KEY`, `GOOGLE_API_KEY` or the Google login.
- Not listed: skills and servers that come from extensions.

Sources: [skills](https://geminicli.com/docs/cli/skills.md), [MCP](https://geminicli.com/docs/tools/mcp-server.md), [configuration](https://geminicli.com/docs/reference/configuration.md).

## Aider

Id `aider`. Command: `aider`.

| | Global | Project |
|---|---|---|
| Configuration | `~/.aider.conf.yml` | `.aider.conf.yml` |
| Variables | `~/.env` | `.env` |

- Skills and MCP are **not supported**, because Aider has neither.
- Read: `model`, `openai-api-key`, `anthropic-api-key`, `api-key`, `openai-api-base`, and provider variables in your environment or the `.env` files.
- `api connect` needs `--model`. It writes `model: <prefix>/<model>`, and `openai-api-base` for an address outside the built-in list. It never writes a key.
- Aider's variable names are fixed. Three differ from the ones AgentDock uses for other agents: `NVIDIA_NIM_API_KEY`, `TOGETHERAI_API_KEY` and `FIREWORKS_AI_API_KEY`. An endpoint of your own is read from `OPENAI_API_KEY`. AgentDock prints the name to set.

Sources: [configuration file](https://aider.chat/docs/config/aider_conf.html), [.env](https://aider.chat/docs/config/dotenv.html).

## Goose

Id `goose`. Command: `goose`.

| | Global | Project |
|---|---|---|
| Configuration | `~/.config/goose/config.yaml`, on Windows `%APPDATA%\Block\goose\config\config.yaml` (`$GOOSE_PATH_ROOT/config`) | none |
| Custom providers | `custom_providers/*.json` next to it | |
| Keys | `secrets.yaml` next to it, or Goose's keyring | |
| Skills | installs to `~/.agents/skills`; also reads `skills` next to `config.yaml`, `~/.claude/skills`, `~/.config/agents/skills` | installs to `.agents/skills`; also reads `.goose/skills`, `.claude/skills` |
| MCP servers written to | `config.yaml`, `extensions` | not possible |

- Transports: stdio and streamable HTTP. SSE servers are refused.
- Goose stores a server under its name in lower case. AgentDock does the same, and afterwards shows it under that name: `GitHub` becomes `github`.
- A variable can only be passed on under its own name.
- `api connect` writes a file for an OpenAI-compatible endpoint and needs `--model`. The context limit is set to 128000 tokens; change it if your model differs. Select the provider with `goose configure` or `GOOSE_PROVIDER`. An existing file of the same name is not overwritten.
- Anthropic and Gemini are built into Goose and refused; use `goose configure`. The active provider cannot be removed until you select another.
- Keys in Goose's keyring are reported as managed by Goose. AgentDock does not read or verify them.
- Built-in extensions are not listed as MCP servers. Skills bundled in plugins are not listed.

Sources: [configuration files](https://goose-docs.ai/docs/guides/config-files), [skills](https://goose-docs.ai/docs/guides/context-engineering/using-skills), [providers](https://goose-docs.ai/docs/getting-started/providers), and the [source](https://github.com/block/goose): `crates/goose/src/config/paths.rs`, `skills/mod.rs`, `agents/extension.rs`, `config/declarative_providers.rs`.
