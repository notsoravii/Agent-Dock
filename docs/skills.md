# Skills

A skill is a folder with a `SKILL.md` file that an agent loads when it needs it. Nine of the ten supported agents use the same format; Aider has no skills.

## How it works

Skills you install globally are kept once, in AgentDock's **library** at `~/.agentdock/skills/<name>`. Connecting a skill to an agent makes it appear in the folder that agent reads:

- as a **link** to the library, for Claude Code, Codex and Gemini CLI, when the system allows links;
- as a **copy**, for every other agent, or when links are not allowed.

With `--local` a skill goes into the current project instead, always as real files, so it can be committed.

### Shared folders

Several agents read the same folders. `~/.agents/skills` is read by Codex, OpenCode, Cursor, Windsurf, Cline, Gemini CLI and Goose; `~/.claude/skills` also by OpenCode, Cursor and Goose. A skill put there for one agent is loaded by the others too. AgentDock says so before you agree, and refuses to take a skill away from the others unless you pass `--shared`.

[agents.md](agents.md) lists the folders of each agent.

## See what is there

```console
$ agentdock skills list
SKILL          SCOPE   STATE  AGENTS                           PLACE
code-review    global  ok     claude, opencode, cursor         ~\.claude\skills\code-review
release-notes  global  ok     codex, opencode, cursor, gemini  ~\.agents\skills\release-notes
```

- One line per place, so a linked skill appears twice: once in the library and once where the agent finds it. The library line names no agents, but says `not connected` only when no agent uses a link to it or a copy of it.
- `--agent NAME` shows one agent's skills, `--unused` those that no agent loads.
- `skills search WORD` looks through the skills you have. `skills inspect NAME` shows every place and which agents could use it.

## Install

```console
$ agentdock skills install ./pdf-tools --agent claude --dry-run
copy C:\work\pdf-tools → ~\.agentdock\skills\pdf-tools
  + SKILL.md
  + scripts/extract.py
link ~\.claude\skills\pdf-tools → ~\.agentdock\skills\pdf-tools
note: ~\.claude\skills is shared: OpenCode, Cursor will also load this skill.
warning: contains 1 script(s) that an agent may run; read them before you trust this skill
Dry run: nothing was changed.
```

Sources:

| Source | Example |
|---|---|
| Folder | `./pdf-tools` |
| Git address | `https://example.com/team/skills.git`, `ssh://…`, `git@…`, `file://…` |
| GitHub folder link | `https://github.com/owner/repo/tree/main/skills/pdf` |
| GitHub short form | `owner/repo`, `owner/repo/folder` |

Add `#branch` or `#tag` to a Git address or short form to choose a version. There is no skill registry; only folders and Git repositories are supported.

If a source holds several skills, name one with `--skill`. To look first:

```console
$ agentdock skills search pdf --in ./pdf-tools
SKILL      DESCRIPTION
pdf-tools  Extracts text and tables from PDF files.
 Install with: agentdock skills install ./pdf-tools --skill pdf-tools
```

Without `--agent` the skill is only put in the library.

**What happens with a Git source.** AgentDock runs `git clone --depth 1` into a temporary folder, without hooks, submodules, symbolic links or password prompts, copies the skill and deletes the folder. Nothing from the repository is executed. Your Git settings, such as proxies and logins, apply. A download that stalls for 30 seconds or takes more than 5 minutes is stopped. For private repositories see [troubleshooting](troubleshooting.md#git-cannot-fetch-a-private-repository).

A skill can still tell your agent to do anything you allow it to do. Read it before you install it.

## Connect and disconnect

```console
$ agentdock skills connect pdf-tools --agent codex --yes
link ~\.agents\skills\pdf-tools → ~\.agentdock\skills\pdf-tools
note: ~\.agents\skills is shared: OpenCode, Cursor, Gemini CLI will also load this skill.
Done: connect skill pdf-tools.
Undo with: agentdock restore 20261224-170949-1
```

`connect` works for any skill on your computer, also ones AgentDock did not install.

```console
$ agentdock skills disconnect pdf-tools --agent codex --yes
error: ~\.agents\skills\pdf-tools is in a directory that opencode, cursor, gemini also load; pass --shared to disconnect all of them
```

If you disconnect the last copy of a skill, AgentDock moves it to the library first, so it is not lost.

## Remove

`skills remove NAME` deletes the skill everywhere: the library, links and copies. If two or more agents use it, you must confirm that or pass `--shared`; `--yes` alone is not enough.

```console
$ agentdock skills remove code-review --yes
error: code-review is used by claude, opencode, cursor; pass --shared to remove it from all of them
```

A backup is taken first, so `agentdock restore --last` brings it back.

## Update

AgentDock remembers where it installed a skill from.

```console
$ agentdock skills update --check
SKILL      STATE             PLACE
changelog  update available  ~\.agentdock\skills\changelog
pdf-tools  current           ~\.agentdock\skills\pdf-tools
```

- `--check` only looks. For skills from Git it contacts the repository.
- `skills update` updates all skills, `skills update NAME` one of them. Contents are compared, not version numbers.
- If you edited an installed skill, the preview warns that your edits will be replaced.
- Linked agents get the update with the library. Copies made from the library are updated in the same run.
- Skills that AgentDock did not install cannot be updated, because their origin is unknown.

## What counts as valid

AgentDock checks skills against the [Agent Skills](https://agentskills.io) format and reports problems in `skills list` and `audit`:

- The file is called exactly `SKILL.md`. Windows and macOS would also open `skill.md`; Linux would not.
- It starts with a `---` block of valid YAML.
- `name` has 1 to 64 lowercase letters, digits and single hyphens, and equals the folder name.
- `description` is present and at most 1024 characters long.

A skill folder may hold at most 10,000 files and 100 MB. `.git` folders are skipped, and links inside a skill are not followed.
