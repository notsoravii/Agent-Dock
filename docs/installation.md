# Installation

Use a [released binary](#release-binaries) or build AgentDock from source. There is no package in any registry (crates.io, Homebrew, winget and so on) yet.

## Requirements

To build it:

- Rust 1.89 or newer, with Cargo
- A C compiler, for the bundled SQLite and the cryptography library (`gcc`, `clang` or Microsoft's build tools, matching your Rust toolchain)
- Git, to fetch the source; AgentDock itself uses it only to install skills from repositories and to check whether files with secrets are ignored

For storing keys and the secrets of backups, AgentDock uses what the system provides:

| System | Credential store |
|---|---|
| Windows | Windows Credential Manager |
| macOS | Keychain |
| Linux | a Secret Service, such as GNOME Keyring or KWallet, in a running session |

Without one, AgentDock still works, with limits: see [backup.md](backup.md#without-a-credential-store).

## Build

```console
$ cargo install --git https://github.com/notsoravii/Agent-Dock --locked agentdock-cli
```

This puts `agentdock` in Cargo's `bin` folder. To build without installing:

```console
$ git clone https://github.com/notsoravii/Agent-Dock
$ cd Agent-Dock
$ cargo build --release --locked
```

The program is then `target/release/agentdock` (`agentdock.exe` on Windows). It is a single file without other parts.

## Check

```console
$ agentdock --version
agentdock 0.1.0
$ agentdock doctor
CHECK                STATE    DETAIL
data folder          ok       C:\Users\you\.agentdock
history database     ok       readable
credential store     limited  the OS credential store is turned off (AGENTDOCK_KEYCHAIN=off); keys cannot be stored and backups omit secrets
git                  ok       C:\Program Files\Git\mingw64\bin\git.exe
folder links         ok       available
backups              ok       0 intact
past changes         ok       all completed
agent configuration  ok       5 file(s) readable
```

This example ran with the credential store turned off. `limited` means that something works with restrictions; `problem` means that it needs fixing, and makes the command exit with 1.

To test the credential store, `doctor` stores the word `probe`, reads it back and deletes it.

## Platforms

| Platform | Status |
|---|---|
| Windows, x86_64 | built and tested on every push (MSVC); used by hand on Windows 11 (GNU toolchain) |
| macOS, Apple silicon | built and tested on every push; not used by hand yet |
| Linux, x86_64 | built and tested on every push; not used by hand yet |
| macOS, x86_64, and Linux, aarch64 | built and tested for each release; not used by hand yet |

The tests use synthetic configuration. Whether the installed agents accept what AgentDock writes is based on their documentation.

## Release binaries

Each [release](https://github.com/notsoravii/Agent-Dock/releases) has binaries for Windows x86_64, macOS x86_64 and aarch64, and Linux x86_64 and aarch64, with their checksums. They are not signed, so Windows and macOS may warn about a file that you downloaded with a browser.

These scripts install the latest release and check its checksum first:

```console
$ curl -fsSLO https://raw.githubusercontent.com/notsoravii/Agent-Dock/main/scripts/install.sh
$ AGENTDOCK_REPO=notsoravii/Agent-Dock sh install.sh
```

```powershell
Invoke-WebRequest https://raw.githubusercontent.com/notsoravii/Agent-Dock/main/scripts/install.ps1 -OutFile install.ps1
$env:AGENTDOCK_REPO = 'notsoravii/Agent-Dock'; powershell -ExecutionPolicy Bypass -File install.ps1
```

## On Windows: links

Global skills are linked rather than copied into agents that follow links. Windows allows this only with Developer Mode turned on or as administrator. Otherwise AgentDock copies the skill, and `doctor` reports `folder links` as limited.

## Where AgentDock keeps its data

Everything is in `~/.agentdock`:

| | |
|---|---|
| `agentdock.db` | SQLite: history of changes, where skills came from, registered providers, the last scan. No secrets. |
| `skills/` | the skill library |
| `backups/` | one folder per backup |
| `lock` | keeps two changes from running at once |

Keys and the secrets of backups are in the OS credential store under the service name `agentdock`.

## Variables

| Variable | Effect |
|---|---|
| `AGENTDOCK_DATA_DIR` | Use this folder instead of `~/.agentdock` |
| `AGENTDOCK_HOME` | Treat this folder as the home folder, for trying things out. Variables that move an agent's configuration, such as `CODEX_HOME`, are ignored, and programs that AgentDock starts get this folder as their home folder. |
| `AGENTDOCK_KEYCHAIN=off` | Never use the OS credential store |
| `NO_COLOR` | No colors |

To look around without any risk to your own configuration:

```console
$ export AGENTDOCK_HOME=/tmp/fake-home AGENTDOCK_KEYCHAIN=off
$ agentdock status
```

Agents on your `PATH` are still found, and asked for their version.

## Remove

1. Delete AgentDock's entries in the credential store while it still works: `agentdock backup prune --keep 0`, and `agentdock api remove ID` for each registered provider. This deletes all backups for good.
2. Skills that are linked point into `~/.agentdock/skills`. Disconnect them, or replace the links by copies, before deleting that folder.
3. Delete `~/.agentdock` and run `cargo uninstall agentdock-cli`.

The agents keep their configuration as it is.
