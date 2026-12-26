# API providers

A provider is an address that serves models, together with the variable that holds its key. AgentDock shows which provider each agent uses, adds providers to agents that allow it, and can check a key when you ask.

## Built-in providers

| Id | Address | Variable | Codex can use it |
|---|---|---|---|
| `openai` | `https://api.openai.com/v1` | `OPENAI_API_KEY` | built into Codex |
| `anthropic` | `https://api.anthropic.com/v1` | `ANTHROPIC_API_KEY` | no |
| `gemini` | `https://generativelanguage.googleapis.com/v1beta` | `GEMINI_API_KEY` or `GOOGLE_API_KEY` | no |
| `openrouter` | `https://openrouter.ai/api/v1` | `OPENROUTER_API_KEY` | yes |
| `nvidia` | `https://integrate.api.nvidia.com/v1` | `NVIDIA_API_KEY` | no |
| `deepseek` | `https://api.deepseek.com/v1` | `DEEPSEEK_API_KEY` | no |
| `groq` | `https://api.groq.com/openai/v1` | `GROQ_API_KEY` | yes |
| `mistral` | `https://api.mistral.ai/v1` | `MISTRAL_API_KEY` | no |
| `together` | `https://api.together.xyz/v1` | `TOGETHER_API_KEY` | no |
| `fireworks` | `https://api.fireworks.ai/inference/v1` | `FIREWORKS_API_KEY` | yes |
| `ollama` | `http://localhost:11434/v1` | none | built into Codex |

Any other OpenAI-compatible endpoint can be added under an id of your own.

AgentDock recognises a provider by its address, not by the name an agent gives it. An entry called `openai` that points somewhere else is shown as `custom`.

## See what is connected

```console
$ agentdock api list
PROVIDER    AGENT     CREDENTIAL SOURCE        MASKED  STATUS   FILE
openrouter  codex     env $OPENROUTER_API_KEY  —       missing  ~\.codex\config.toml
openrouter  opencode  env $OPENROUTER_API_KEY  —       missing  ~\.config\opencode\opencode.jsonc
```

This reads files only. `present` means that a key was found, not that it works. The meaning of each status is in [credentials.md](credentials.md#status).

`api inspect ID` also says which agents can use a provider, and why others cannot:

```console
$ agentdock api inspect deepseek
DeepSeek
  address   https://api.deepseek.com/v1
  variable  DEEPSEEK_API_KEY (not set)

Connected
AGENT  CREDENTIAL  MODELS  DEFINED IN

Compatibility
AGENT
claude    Claude Code: Claude Code manages its own login; API settings are shown, not written
codex     Codex only speaks OpenAI's Responses API, which DeepSeek is not known to offer
opencode  can be connected
cursor    Cursor: Cursor keeps API keys and models in its private application database
windsurf  Windsurf: Windsurf manages models and keys through its own account
cline     Cline: Cline stores providers together with their keys in providers.json
continue  can be connected
gemini    Gemini CLI: Gemini CLI only talks to Google and reads its key from the environment or its login
aider     can be connected
goose     can be connected
```

## Register your own

```console
$ agentdock api add acme --name Acme --base-url https://llm.acme.example/v1 --env ACME_API_KEY --model acme-large
Registered acme.
Next: agentdock api connect acme --agent <agent>
```

Registering stores the id, name, address, variable name and default model in AgentDock's database. No key is stored and no agent is changed. Built-in providers work without registering; register one to store its key or a default model.

- The address must use https, except on this computer, and must not contain credentials or parameters.
- A built-in id cannot get another address. Use an id of your own.

### Store the key

`--store-key` asks for the key without showing it, or reads it from standard input, and puts it in the OS credential store. Agents do not read that store. Start them with [`agentdock exec`](credentials.md#agentdock-exec) to pass the key on, or set the variable yourself.

## Connect to an agent

```console
$ agentdock api connect groq --agent codex --yes
modify ~\.codex\config.toml
    env_key = "OPENROUTER_API_KEY"

  + [model_providers.groq]
  + name = "Groq"
  + base_url = "https://api.groq.com/openai/v1"
  + env_key = "GROQ_API_KEY"
  + wire_api = "responses"
  +
    [mcp_servers.github]
    command = "npx"
note: Added but not selected. Use --model, or run `codex -c model_provider=groq`.
warning: OpenAI Codex CLI reads the key from $GROQ_API_KEY, which is not set; set it before starting the agent
Done: connect provider groq.
Undo with: agentdock restore 20261224-171016
```

AgentDock writes the **name** of the variable, never the key.

| Agent | What is written | `--model` |
|---|---|---|
| Codex | an entry under `model_providers` | optional; also selects the provider |
| OpenCode | an entry under `provider` | needed for providers outside OpenCode's catalog; also selects the model |
| Continue | an entry in the `models` list | needed |
| Aider | `model`, and `openai-api-base` for your own endpoint | needed |
| Goose | a file in `custom_providers` | needed; select it with `goose configure` |

A default model given to `api add` is used when `--model` is missing. **For Codex, OpenCode and Aider, a model also changes the agent's selected model**; the preview shows it.

Claude Code, Cline and Gemini CLI are read-only here, and Cursor and Windsurf keep providers out of reach. The reasons are in [agents.md](agents.md).

`--local` writes to the project's configuration. Only OpenCode and Aider have provider settings there.

`api disconnect ID --agent AGENT` removes the entry. If the agent only sees the provider because its variable is set, there is nothing to remove, and AgentDock says so.

## Check a key

```console
$ agentdock api test acme-local --models
This sends one request to http://localhost:18799/v1/models using the key from env $ACME_LOCAL_KEY.
connected, 2 model(s) (2426 ms)
  acme-small
  acme-large
```

(This example talked to a stand-in on the same computer.)

- `api test` is the only command that sends a key anywhere. It shows the address and where the key comes from, and asks first. `--dry-run` stops there.
- It sends one GET request, to `/models`, or to `/key` for OpenRouter, whose model list is public. No text is generated.
- NVIDIA answers that request without checking the key. AgentDock says so: a successful test only means that the address is reachable.
- Redirects are not followed, so the key stays with the host you were shown. The time limit is 20 seconds.
- Without `--agent` it uses the registered or built-in address, and the key from the variable or the credential store. With `--agent` it uses exactly the address and key of that agent.
- Keys that an agent manages itself, such as logins, cannot be tested.

A rejected key looks like this, and the command exits with 1:

```console
$ agentdock api test acme-local --yes
This sends one request to http://localhost:18799/v1/models using the key from env $ACME_LOCAL_KEY.
reachable, but the key was rejected (HTTP 401) (2091 ms)
```

## Unregister

`agentdock api remove ID` deletes the registration and the stored key. Agents that use the provider keep their configuration, and are listed so that you can disconnect them.
