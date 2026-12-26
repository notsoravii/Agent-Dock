mod agents;
mod api;
mod backup;
mod map;
mod mcp;
mod overview;
mod skills;

use crate::args::{Cli, Command, Config, Global};
use crate::out::{Out, Tone, confirm, interactive};
use agentdock_adapters::Adapter;
use agentdock_backup::{Ctx, Plan};
use agentdock_core::{Env, Inventory};
use agentdock_credentials::{SecretStore, store_for};
use agentdock_discovery::{Options, scan};
use agentdock_storage::Store;
use anyhow::{Context, Result, bail};
use serde_json::json;
use std::io::IsTerminal;
use std::process::ExitCode;

/// What every command works with.
pub struct App {
    pub env: Env,
    pub store: Store,
    pub secrets: Box<dyn SecretStore>,
    pub out: Out,
    pub global: Global,
}

impl App {
    pub fn ctx(&self) -> Ctx<'_> {
        Ctx { env: &self.env, store: &self.store, secrets: &*self.secrets }
    }

    /// Read configuration. Starting every agent for its version is slow, so
    /// only commands that show versions ask for it.
    pub fn scan(&self, versions: bool) -> Inventory {
        scan(&self.env, Options { versions })
    }

    /// The one place changes are agreed to: preview, confirm, apply, report.
    pub fn apply(&self, mut plan: Plan) -> Result<ExitCode> {
        plan.warn_lost(&self.ctx());
        let title = plan.title.clone();
        let preview = plan.preview(&self.env.home);
        let mut report = json!({
            "title": title,
            "applied": false,
            "files": plan.changes.iter().map(|c| c.path()).collect::<Vec<_>>(),
            "notes": plan.notes,
            "warnings": plan.warnings,
            "preview": preview.iter().map(|l| format!("{:?}: {}", l.kind, l.text)).collect::<Vec<_>>(),
        });
        let empty = plan.is_empty();
        self.out.preview(&preview);
        if empty {
            self.out.say("Nothing to change.");
        } else if self.global.dry_run {
            self.out.tone("Dry run: nothing was changed.", Tone::Dim);
        } else {
            self.agree(&format!("{title}?"))?;
            let done = plan.apply(&self.ctx())?;
            self.out.tone(format!("Done: {title}."), Tone::Good);
            for w in &done.warnings {
                self.out.say(format!("  {w}"));
            }
            self.out.tone(format!("Undo with: agentdock restore {}", done.backup), Tone::Dim);
            report["applied"] = true.into();
            report["operation"] = done.operation.into();
            report["backup"] = done.backup.into();
        }
        if self.out.json {
            self.out.value(&report)?;
        }
        Ok(ExitCode::SUCCESS)
    }

    /// Require a yes, from `--yes` or from a person.
    pub fn agree(&self, question: &str) -> Result<()> {
        if self.global.yes {
            return Ok(());
        }
        // JSON mode prints no preview, so there would be nothing to agree to.
        if self.out.json || !interactive() {
            bail!("this needs confirmation; run it in a terminal without --json, or pass --yes");
        }
        if !confirm(question) {
            bail!("cancelled, nothing was changed");
        }
        Ok(())
    }

    /// `--yes` answers "apply this?", not "take it from the others too?".
    pub fn agree_shared(&self, agents: &[&str], shared: bool, what: &str) -> Result<()> {
        if agents.len() < 2 || shared || self.global.dry_run {
            return Ok(());
        }
        let names = agents.join(", ");
        if self.global.yes || self.out.json || !interactive() {
            bail!("{what} is used by {names}; pass --shared to remove it from all of them");
        }
        if !confirm(&format!("{what} is used by {names}. Remove it from all of them?")) {
            bail!("cancelled, nothing was changed");
        }
        Ok(())
    }
}

pub fn find_all(names: &[String]) -> Result<Vec<&'static dyn Adapter>> {
    let mut out: Vec<&'static dyn Adapter> = vec![];
    for name in names {
        let adapter = agentdock_adapters::find(name.trim())?;
        if !out.iter().any(|a| a.id() == adapter.id()) {
            out.push(adapter);
        }
    }
    Ok(out)
}

pub fn run(cli: Cli, env: Env) -> Result<ExitCode> {
    let store = Store::open(&env.data_dir)?;
    let secrets = store_for(&env);
    let out = Out::new(cli.global.json, cli.global.no_color);
    let Some(command) = cli.command else {
        if cli.global.json || !std::io::stdout().is_terminal() || !std::io::stdin().is_terminal() {
            return overview::status(&App { env, store, secrets, out, global: cli.global });
        }
        agentdock_tui::run(env, store, secrets, out.color)?;
        return Ok(ExitCode::SUCCESS);
    };
    let mut app = App { env, store, secrets, out, global: cli.global };
    match command {
        Command::Scan => overview::scan(&mut app),
        Command::Status => overview::status(&app),
        Command::Doctor => overview::doctor(&app),
        Command::Map(args) => map::run(&app, args),
        Command::Agents(cmd) => agents::run(&app, cmd),
        Command::Skills(cmd) => skills::run(&app, cmd),
        Command::Api(cmd) => api::run(&app, cmd),
        Command::Mcp(cmd) => mcp::run(&app, cmd),
        Command::Credentials => api::credentials(&app),
        Command::Audit => overview::audit(&app),
        Command::Backup(args) => backup::run(&app, args),
        Command::Restore(args) => backup::restore(&app, args),
        Command::History { limit } => backup::history(&app, limit),
        Command::Config(Config::Files) => agents::files(&app),
        Command::Config(Config::Validate) => agents::validate(&app),
        Command::Config(Config::Export { output }) => agents::export(&app, output),
        Command::Exec { command } => exec(&app, command),
    }
}

/// Start a program with stored keys added to its environment. Nothing is
/// written to disk and variables that are already set are left alone.
fn exec(app: &App, command: Vec<String>) -> Result<ExitCode> {
    let (program, args) = command.split_first().context("no command given")?;
    let path = app.env.find_binary(program).with_context(|| format!("`{program}` was not found"))?;
    let added = agentdock_providers::stored_env(&app.ctx())?;
    let names: Vec<&str> = added.iter().map(|(k, _)| k.as_str()).collect();
    let adding = if names.is_empty() {
        "no stored keys to add (see `agentdock api add --store-key`)".into()
    } else {
        format!("adding {}", names.join(", "))
    };
    if app.global.dry_run {
        if app.out.json {
            app.out.value(&json!({ "started": false, "program": path, "adds": names }))?;
        }
        app.out.say(format!("Would start {}: {adding}", path.display()));
        app.out.tone("Dry run: nothing was started.", Tone::Dim);
        return Ok(ExitCode::SUCCESS);
    }
    eprintln!("agentdock: {adding}");
    let status =
        std::process::Command::new(path).args(args).envs(added).status().context("the program could not be started")?;
    // `ExitCode` holds one byte, in which a crashed Windows program looks like a success.
    std::process::exit(status.code().unwrap_or(1))
}
