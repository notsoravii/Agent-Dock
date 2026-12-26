# Contributing

## Setup

You need Rust 1.89 or newer and a C compiler; see [docs/installation.md](docs/installation.md#requirements).

```console
$ cargo build
$ cargo test --workspace
$ cargo clippy --workspace --all-targets
$ cargo fmt --check
```

The code layout is described in [docs/architecture.md](docs/architecture.md).

## Never touch real configuration

Tests and manual runs must not read or change the agents on your own computer.

- In tests, use `agentdock_testing::Sandbox`. It creates a temporary home folder and project. `Sandbox::full` fills them with configuration for all ten agents.
- By hand, set both variables:

  ```console
  $ export AGENTDOCK_HOME=/tmp/fake-home
  $ export AGENTDOCK_KEYCHAIN=off
  $ cargo run -p agentdock-cli -- status
  ```

  With `AGENTDOCK_HOME` set, AgentDock looks for every agent below that folder and ignores variables such as `CODEX_HOME` that would point elsewhere. Agent programs on your `PATH` are still found, and `--version` is still run on them.

Never put a real key in a test, an issue or an example. `agentdock_testing::FAKE_KEY` has the right shape.

## Rules

- **Changes go through `Plan`** (`crates/backup`). It provides the preview, backup, atomic write, check and rollback. Do not write agent files any other way.
- **Agent knowledge stays in `crates/adapters`.** Other crates must not contain an agent's paths or formats.
- **Do not claim what is not there.** If an agent's format is undocumented or cannot be written safely, declare the capability partial or read-only with a reason.
- **No secret in output.** Types that hold secrets do not implement `Debug`. Mask with `agentdock_core::mask`.
- **No network and no agent code during a scan**, apart from `--version`.
- `unsafe` is forbidden in the whole workspace.

## Adding or changing an agent

1. Find the format in the agent's own documentation or source. Add the link to [docs/agents.md](docs/agents.md).
2. Implement `Adapter` in a new file in `crates/adapters/src` and list it in `all()`.
3. Declare honest `capabilities()`. The notes are shown to users.
4. Add the agent to `Sandbox::full` in `crates/testing`, and to the tests in `crates/adapters/src/tests.rs`.
5. Update [docs/agents.md](docs/agents.md) and the table in the README.

## Pull requests

Keep them to one subject. Include a test for new behaviour and for each fixed bug. Update the documentation and `CHANGELOG.md` when users will notice the change. Say which operating systems you ran it on.

Security problems: see [SECURITY.md](SECURITY.md).
