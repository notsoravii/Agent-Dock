# MCP servers

Each agent stores MCP servers in its own file and format. AgentDock reads all of them, and translates a server when you connect it to another agent.

## Inspecting is not connecting

| Command | Reads files | Starts a program or uses the network |
|---|---|---|
| `mcp list`, `mcp inspect`, `mcp validate`, `map`, `audit` | yes | **no** |
| `mcp add`, `connect`, `disconnect`, `remove`, `import`, `export` | yes | **no** |
| `mcp test` | yes | **yes**, after showing what and asking |

A server that `mcp validate` calls `ok` has a sound configuration. Only `mcp test` shows whether it works.

## See what is there

```console
$ agentdock mcp list
SERVER  AGENT   SCOPE   TRANSPORT  STATE    ENDPOINT                                    FILE
github  claude  global  stdio      enabled  npx -y @modelcontextprotocol/server-github  ~\.claude.json
docs    claude  global  http       enabled  https://docs.example.com/mcp                ~\.claude.json
github  codex   global  stdio      enabled  npx -y @modelcontextprotocol/server-github  ~\.codex\config.toml
linear  cursor  global  stdio      enabled  npx -y linear-mcp                           ~\.cursor\mcp.json
```

`mcp inspect NAME` shows its variables and headers, masked, and any settings that only this agent understands.

## Check the configuration

```console
$ agentdock mcp validate
SERVER  AGENT   CONFIGURATION
github  claude  not set: GITHUB_TOKEN
docs    claude  ok
github  codex   not set: GITHUB_TOKEN
linear  cursor  ok
 Only configuration was checked. `agentdock mcp test NAME` connects to a server.
```

It checks that the command exists, that arguments are not packed into the command, that the address is valid, that credentials are not sent over unencrypted http, and that the variables are set. It exits with 1 when it finds something.

## Connect to a server

```console
$ agentdock mcp test time --yes
As configured in claude, AgentDock will run this command:
  uvx mcp-server-time
connected, 2 tool(s)
  mcp-time 1.4.0, protocol 2025-06-18, 1170 ms
  tools: get_current_time, convert_time
```

(In this example `uvx` was a stand-in that answers like a real server.)

- `mcp test` performs the MCP handshake and asks for the list of tools. It never calls a tool.
- For a stdio server it **runs the configured command** with your permissions. The program gets your environment without variables that look like secrets, plus the variables its configuration names. It is ended afterwards, with the programs it started.
- For a remote server it contacts the address with the configured headers. Redirects are not followed.
- For the older SSE transport it only checks that the event stream opens; tools are not listed.
- `--timeout` sets the seconds to wait (default 30). The first start of an `npx` or `uvx` server may download it, which can take longer.
- `--dry-run` shows what would be run or contacted, and stops.

## Add a server

```console
$ agentdock mcp add time --agent cursor -e TZ_TOKEN -e LEVEL=info --dry-run -- uvx mcp-server-time
modify ~\.cursor\mcp.json
          "args": ["-y", "linear-mcp"],
          "env": { "LINEAR_API_KEY": "lin_api_••••abcd" }
  +     },
  +     "time": {
  +       "type": "stdio",
  +       "command": "uvx",
  +       "args": ["mcp-server-time"],
  +       "env": {
  +         "TZ_TOKEN": "${env:TZ_TOKEN}",
  +         "LEVEL": "info"
  +       }
        }
      }
warning: Cursor needs TZ_TOKEN, which is not set
warning: the command `uvx` was not found
Dry run: nothing was changed.
```

- The name may contain letters, digits, `-` and `_`, so that every agent accepts it.
- Everything after `--` is the command.
- `-e NAME` passes a variable on. `-e NAME=VALUE` sets a value.
- Remote servers: `--url https://…`, headers with `-H 'Name: value'`, and `--transport sse` for the older transport.
- Write `${VAR}` in a value to refer to a variable, in single quotes so that your shell leaves it alone. AgentDock translates it to each agent's own notation:

```console
$ agentdock mcp add remote --agent codex --url https://t.example.com/mcp -H 'Authorization: Bearer ${T_TOKEN}' --dry-run
modify ~\.codex\config.toml
    [mcp_servers.docs]
    url = "https://docs.example.com/mcp"
  +
  + [mcp_servers.remote]
  + url = "https://t.example.com/mcp"
  + bearer_token_env_var = "T_TOKEN"
warning: OpenAI Codex CLI needs T_TOKEN, which is not set
Dry run: nothing was changed.
```

- `--local` writes to the project's configuration instead of yours.

## Give a server to another agent

`agentdock mcp connect NAME --agent codex,gemini` copies a server you already have.

- If agents have different servers under the same name, choose with `--from AGENT`.
- If the target already has another server with that name, choose a new name with `--as NAME`.
- Settings that only the first agent understands are not carried over; the preview lists them.
- If the target cannot express the server, AgentDock refuses and says why:

```console
$ agentdock mcp add sse1 --agent codex --url https://search.example.com/sse --transport sse
error: Codex supports stdio and streamable HTTP servers, not SSE
```

### Secrets are not copied silently

```console
$ agentdock mcp connect linear --agent claude --yes
error: `linear` contains a plaintext secret (LINEAR_API_KEY). Use --use-env to write an environment variable reference instead, or --copy-secrets to store the secret in the new file too
```

With `--use-env` the new entry refers to a variable, and you set that variable yourself. The original file keeps its plaintext value. With `--copy-secrets` the value is written into the new file too. `add` and `import` follow the same rule.

## Disconnect and remove

- `mcp disconnect NAME --agent AGENT` removes the server from one agent, in your own configuration. With `--local` it is removed from the project's configuration instead. If the agent still has it in the other place, AgentDock says so.
- `mcp remove NAME` removes it from every agent. If two or more use it, you must confirm that or pass `--shared`.
- When it was the last definition, the preview says that only the backup will remember it.

## Import and export

```console
$ agentdock mcp export github linear
{
  "mcpServers": {
    "github": {
      "type": "stdio",
      "command": "npx",
      "args": [
        "-y",
        "@modelcontextprotocol/server-github"
      ],
      "env": {
        "GITHUB_TOKEN": "${GITHUB_TOKEN}"
      }
    },
    "linear": {
      "type": "stdio",
      "command": "npx",
      "args": [
        "-y",
        "linear-mcp"
      ],
      "env": {
        "LINEAR_API_KEY": "${LINEAR_API_KEY}"
      }
    }
  }
}
```

The export never contains secrets: `linear` has a plaintext key in Cursor's file, and the export refers to a variable instead. A working directory is left out, because it is specific to your computer.

`mcp import FILE --agent …` reads that format, `servers` as in VS Code's `mcp.json`, or a plain list of servers by name. `--name` picks one.

## Transports and variables per agent

| Agent | stdio | HTTP | SSE | Working directory | Variable notation | Project file |
|---|---|---|---|---|---|---|
| Claude Code | yes | yes | yes | no | `${VAR}` | yes |
| Codex | yes | yes | no | yes | by name only | yes |
| OpenCode | yes | yes | no | yes | `{env:VAR}` | yes |
| Cursor | yes | yes | yes, not told apart from HTTP | no | `${env:VAR}` | yes |
| Windsurf | yes | yes | yes, not told apart from HTTP | no | `${env:VAR}` | yes |
| Cline | yes | yes | yes | yes | `${env:VAR}` | no |
| Continue | yes | yes | yes | yes | `${{ secrets.VAR }}` | yes |
| Gemini CLI | yes | yes | yes | yes | `${VAR}` | yes |
| Goose | yes | yes | no | yes | by name only | no |

A server that needs something its new agent cannot express is refused, not changed.

Aider does not use MCP. Details: [agents.md](agents.md).
