//! The context menus. Every change ends in [`App::propose`], which shows the
//! plan before anything is written.

use crate::app::{App, Choice, Dialog, Do, Msg, Pick, Text};
use crate::sections::{Item, Section};
use crate::theme::Tone;
use agentdock_adapters::{Adapter, catalog, find, write_blockers};
use agentdock_backup::{Ctx, Request, Selection};
use agentdock_core::*;
use agentdock_credentials::{provider_account, store_for};
use agentdock_mcp::Secrets;
use agentdock_skills::{Fetched, Source};
use agentdock_storage::{ProviderRecord, Store};
use anyhow::{Context, Result, ensure};
use std::rc::Rc;
use std::time::Duration;

type Menu = Vec<(String, Do)>;

fn item(menu: &mut Menu, label: impl Into<String>, action: impl FnOnce(&mut App) + 'static) {
    menu.push((label.into(), Box::new(action)));
}

fn adapters(ids: &[String]) -> Result<Vec<&'static dyn Adapter>> {
    ids.iter().map(|id| find(id)).collect()
}

/// Split a command line the way a shell would, without treating `\` as
/// special: Windows paths contain it.
pub fn split_command(text: &str) -> Vec<String> {
    let (mut out, mut word, mut quote) = (vec![], None::<String>, None);
    for c in text.chars() {
        match (quote, c) {
            (Some(q), _) if c == q => quote = None,
            (Some(_), _) => word.get_or_insert_default().push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (None, _) if c.is_whitespace() => out.extend(word.take()),
            (None, _) => word.get_or_insert_default().push(c),
        }
    }
    out.extend(word);
    out
}

/// `KEY=${KEY} command args…` or an address.
fn parse_server(text: &str) -> Result<Transport> {
    let val = |t: &str| Val::parse(t, EnvSyntax::Braces);
    if text.starts_with("https://") || text.starts_with("http://") {
        return Ok(Transport::Http { url: val(text), headers: vec![] });
    }
    let words = split_command(text);
    let is_env = |w: &&String| w.split_once('=').is_some_and(|(k, _)| val::is_var_name(k));
    let env: Vec<(String, Val)> = words
        .iter()
        .take_while(is_env)
        .filter_map(|w| w.split_once('='))
        .map(|(k, v)| (k.to_string(), val(v)))
        .collect();
    let (command, args) = words[env.len()..].split_first().context("type a command or an address")?;
    Ok(Transport::Stdio { command: val(command), args: args.iter().map(|a| val(a)).collect(), cwd: None, env })
}

impl App {
    /// What can be done with a row, then what can be done in this section.
    pub fn actions(&self, row: Option<&Item>) -> Menu {
        let mut m: Menu = vec![];
        if let Some(row) = row {
            self.row_actions(row, &mut m);
        }
        match self.section {
            Section::Overview => {
                if !self.findings.is_empty() {
                    item(&mut m, format!("Review {} recommendation(s)", self.findings.len()), |a| {
                        a.go(Section::Audit, "")
                    });
                }
            }
            Section::Skills => {
                item(&mut m, "Install a skill…", App::skill_install);
                item(&mut m, "Look for updates", App::skill_check);
            }
            Section::Providers => {
                item(&mut m, "Connect a provider…", App::provider_menu);
                item(&mut m, "Register another provider…", App::provider_register);
            }
            Section::Mcp => item(&mut m, "Add a server…", App::mcp_add),
            Section::Backups => {
                item(&mut m, "Back up everything", |a| a.backup(None));
                item(&mut m, "Undo the last change", App::undo);
            }
            _ => {}
        }
        m
    }

    fn row_actions(&self, row: &Item, m: &mut Menu) {
        match row {
            Item::Agent(id) => {
                let id = *id;
                for (what, section) in [
                    ("skills", Section::Skills),
                    ("MCP servers", Section::Mcp),
                    ("providers", Section::Providers),
                    ("configuration files", Section::Files),
                ] {
                    item(m, format!("Show its {what}"), move |a| a.go(section, &format!("agent:{id}")));
                }
                item(m, "Back up this agent", move |a| a.backup(Some(id)));
            }
            Item::Skill(i) => {
                let Some(s) = self.inv.skills.get(*i) else { return };
                let key = self.skill_key(s);
                let global = key.clone();
                item(m, "Connect to agents…", move |a| a.skill_connect(global, Scope::Global));
                if self.env.project.is_some() {
                    let key = key.clone();
                    item(m, "Add to this project…", move |a| a.skill_connect(key, Scope::Project));
                }
                if !self.users_of(s).is_empty() {
                    let key = key.clone();
                    item(m, "Disconnect from an agent…", move |a| a.skill_disconnect(key));
                }
                if self.store.skills().is_ok_and(|r| r.iter().any(|r| r.name == s.name)) {
                    let name = s.name.clone();
                    item(m, "Update", move |a| a.skill_update(name));
                }
                item(m, "Remove…", move |a| a.skill_remove(key));
            }
            Item::Mcp { agent, at } => {
                let Some(s) = self.inv.agents.get(*agent).and_then(|a| a.mcp.get(*at)) else { return };
                let (name, from) = (s.name.clone(), s.agent);
                let n = name.clone();
                item(m, "Connect to agents…", move |a| a.mcp_connect(n, from));
                let n = name.clone();
                item(m, "Test connection…", move |a| a.mcp_test(n, from));
                let (n, scope) = (name.clone(), s.scope);
                item(m, format!("Disconnect from {}", self.agent_name(from)), move |a| {
                    let plan = agentdock_mcp::plan_remove(&a.inv, &n, Some(from), Some(scope)).map(|(p, _)| p);
                    a.propose(plan);
                });
                item(m, "Remove from every agent…", move |a| a.mcp_remove(name));
            }
            Item::Provider { id, agent, .. } => {
                let connect = id.clone();
                item(m, "Connect to agents…", move |a| a.provider_connect(connect));
                let (test, from) = (id.clone(), *agent);
                item(m, "Test key…", move |a| a.provider_test(test, from));
                match *agent {
                    Some(agent) => {
                        let id = id.clone();
                        item(m, format!("Disconnect from {}", self.agent_name(agent)), move |a| {
                            let plan = find(agent)
                                .and_then(|x| agentdock_providers::plan_disconnect(&a.ctx(), &a.inv, &id, x));
                            a.propose(plan);
                        });
                    }
                    None => {
                        let id = id.clone();
                        item(m, "Unregister…", move |a| a.provider_forget(id));
                    }
                }
                let id = id.clone();
                item(m, "Store a key…", move |a| a.provider_key(id));
            }
            Item::Credential(i) => {
                let Some(c) = self.inv.credentials.get(*i) else { return };
                let (name, agent) = (c.name.clone(), c.agent);
                let owner = c.owner.clone();
                item(m, "Show where it is used", move |a| a.go(Section::Connections, &format!("target:{name}")));
                match owner.strip_prefix("mcp:").map(String::from) {
                    Some(server) => item(m, "Go to the MCP server", move |a| {
                        a.go(Section::Mcp, &format!("server:{server} agent:{agent}"))
                    }),
                    None => item(m, "Go to the provider", move |a| a.go(Section::Providers, &format!("agent:{agent}"))),
                }
            }
            Item::Edge(i) => {
                let Some(e) = self.map.edges.get(*i) else { return };
                for label in [self.map.label(&e.from), self.map.label(&e.to)] {
                    let text = label.to_string();
                    item(m, format!("Everything connected to {label}"), move |a| a.go(Section::Connections, &text));
                }
            }
            Item::File(path) => {
                let shown = self.inv.show(path);
                item(m, "Show what it defines", move |a| a.go(Section::Connections, &format!("defined:{shown}")));
            }
            Item::Finding(i) => {
                let Some(f) = self.findings.get(*i) else { return };
                if let Some((label, action)) = f.command.as_deref().and_then(command_action) {
                    m.push((label, action));
                }
                if let Some(agent) = f.agents.first().copied() {
                    let name = self.agent_name(agent);
                    item(m, format!("Show {name}"), move |a| a.go(Section::Agents, &name));
                }
                if let Some(file) = f.file.as_ref().map(|p| self.inv.show(p)) {
                    item(m, "Show the file's connections", move |a| {
                        a.go(Section::Connections, &format!("defined:{file}"))
                    });
                }
            }
            Item::Backup(i) => {
                let Some(b) = self.backups.get(*i) else { return };
                let id = b.id.clone();
                item(m, "Restore everything in it…", move |a| a.restore(id, None));
                let id = b.id.clone();
                item(m, "Restore selected items…", move |a| a.restore_some(id));
                let id = b.id.clone();
                item(m, "Verify", move |a| match agentdock_backup::verify(&a.ctx(), &id) {
                    Ok(()) => a.say("The backup is intact.", Tone::Good),
                    Err(e) => a.fail(&e),
                });
                let id = b.id.clone();
                item(m, "Delete…", move |a| a.backup_delete(id));
            }
            Item::Setting(_) => {}
        }
    }

    fn agent_name(&self, id: &str) -> String {
        self.inv.agent(id).map_or(id, |a| a.name).to_string()
    }

    /// Installed agents, some of them unavailable with a reason.
    fn choices(&self, blocked: impl Fn(&Agent, &'static dyn Adapter) -> Option<String>) -> Vec<Choice> {
        self.inv
            .installed()
            .filter_map(|a| {
                Some(Choice { id: a.id.into(), label: a.name.into(), on: false, blocked: blocked(a, find(a.id).ok()?) })
            })
            .collect()
    }

    fn pick(
        &mut self,
        title: String,
        options: Vec<Choice>,
        mode: Pick,
        then: impl FnOnce(&mut App, Vec<String>) + 'static,
    ) {
        if options.is_empty() {
            return self.say("There is nothing to choose from.", Tone::Warn);
        }
        // Start on something that can be chosen.
        let at = options.iter().position(|o| o.blocked.is_none()).unwrap_or(0);
        self.dialog = Some(Dialog::Pick { title, options, mode, at, then: Box::new(then) });
    }

    fn input(
        &mut self,
        title: impl Into<String>,
        hint: impl Into<String>,
        secret: bool,
        then: impl FnOnce(&mut App, String) + 'static,
    ) {
        self.dialog = Some(Dialog::Input {
            title: title.into(),
            hint: hint.into(),
            text: String::new(),
            secret,
            then: Box::new(then),
        });
    }

    fn confirm(&mut self, title: impl Into<String>, lines: Vec<String>, then: impl FnOnce(&mut App) + 'static) {
        self.dialog = Some(Dialog::Confirm { title: title.into(), lines, then: Box::new(then) });
    }

    /// Report a failure in a dialog instead of returning it.
    fn attempt(&mut self, work: impl FnOnce(&mut App) -> Result<()>) {
        if let Err(e) = work(self) {
            self.fail(&e);
        }
    }

    // ---- skills ----

    /// The name, or the path when the name alone would be ambiguous.
    fn skill_key(&self, s: &Skill) -> String {
        let same = self.same_skill(s).len();
        if self.inv.skills.iter().filter(|o| o.name == s.name).count() == same {
            s.name.clone()
        } else {
            s.path.to_string_lossy().into_owned()
        }
    }

    fn skill(&self, key: &str) -> Option<&Skill> {
        self.inv.skills.iter().find(|s| s.name == key || s.path.to_string_lossy() == key)
    }

    fn skill_connect(&mut self, key: String, scope: Scope) {
        let Some(skill) = self.skill(&key).cloned() else { return };
        let users: Vec<&'static str> =
            self.same_skill(&skill).iter().filter(|s| s.scope == scope).flat_map(|s| s.agents.clone()).collect();
        let options = self.choices(|a, x| {
            if users.contains(&a.id) {
                Some("already connected".into())
            } else {
                agentdock_skills::usable_by(x, &skill).err()
            }
        });
        self.pick(format!("Connect {} to", skill.name), options, Pick::AtLeastOne, move |app, ids| {
            let plan =
                adapters(&ids).and_then(|x| agentdock_skills::plan_connect(&app.ctx(), &app.inv, &key, &x, scope));
            app.propose(plan);
        });
    }

    fn skill_disconnect(&mut self, key: String) {
        let Some(skill) = self.skill(&key) else { return };
        let (name, users) = (skill.name.clone(), self.users_of(skill));
        let options = users
            .iter()
            .map(|id| Choice { id: id.to_string(), label: self.agent_name(id), on: false, blocked: None })
            .collect();
        self.pick(format!("Disconnect {name} from"), options, Pick::One, move |app, ids| {
            // The preview names every other agent that shares the folder.
            let plan =
                find(&ids[0]).and_then(|x| agentdock_skills::plan_disconnect(&app.ctx(), &app.inv, &key, x, true));
            app.propose(plan);
        });
    }

    fn skill_remove(&mut self, key: String) {
        let plan = agentdock_skills::plan_remove(&self.inv, &key).map(|mut removal| {
            if !removal.agents.is_empty() {
                removal.plan.warnings.push(self.losers("skill", &removal.agents));
            }
            removal.plan
        });
        self.propose(plan);
    }

    fn losers(&self, what: &str, agents: &[&'static str]) -> String {
        let names: Vec<String> = agents.iter().map(|a| self.agent_name(a)).collect();
        format!("{} agent(s) will lose this {what}: {}", names.len(), names.join(", "))
    }

    fn skill_install(&mut self) {
        self.input("Install a skill", "A folder, a Git address, or owner/repo[/folder]", false, |app, text| {
            app.attempt(|app| {
                let source = Source::parse(&text)?;
                app.job("Fetching the skill", move |_| {
                    Msg::Fetched(agentdock_skills::fetch(&source).map_err(|e| format!("{e:#}")))
                });
                Ok(())
            });
        });
    }

    pub fn choose_skill(&mut self, fetched: Fetched) {
        let fetched = Rc::new(fetched);
        if fetched.candidates.len() == 1 {
            return self.install(fetched, 0);
        }
        let items = fetched
            .candidates
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let fetched = fetched.clone();
                (format!("{}  {}", c.name, c.description), Box::new(move |a: &mut App| a.install(fetched, i)) as Do)
            })
            .collect();
        self.dialog = Some(Dialog::Menu { title: "Which skill?".into(), items, at: 0 });
    }

    fn install(&mut self, fetched: Rc<Fetched>, which: usize) {
        let options = self.choices(|_, x| {
            let cap = x.capabilities().skills;
            (cap.support == Support::Unsupported).then(|| cap.note.into())
        });
        self.pick(
            format!("Install {} for (none = keep in the library)", fetched.candidates[which].name),
            options,
            Pick::Any,
            move |app, ids| {
                let plan = adapters(&ids).and_then(|x| {
                    agentdock_skills::plan_install(
                        &app.ctx(),
                        &app.inv,
                        &fetched,
                        &fetched.candidates[which],
                        &x,
                        Scope::Global,
                    )
                });
                app.propose(plan);
            },
        );
    }

    fn skill_check(&mut self) {
        let env = self.env.clone();
        self.job("Looking for updates", move |_| {
            let work = || -> Result<Text> {
                let (store, secrets) = (Store::open(&env.data_dir)?, store_for(&env));
                let found =
                    agentdock_skills::check_updates(&Ctx { env: &env, store: &store, secrets: &*secrets }, None)?;
                let mut lines: Text = found
                    .into_iter()
                    .map(|(r, state)| match state {
                        Ok(true) => (format!("{}: update available", r.name), Tone::Warn),
                        Ok(false) => (format!("{}: current", r.name), Tone::Good),
                        Err(e) => (format!("{}: unknown, {e}", r.name), Tone::Bad),
                    })
                    .collect();
                if lines.is_empty() {
                    lines.push(("No skill was installed with AgentDock yet.".into(), Tone::Plain));
                }
                Ok(lines)
            };
            Msg::Report {
                title: "Skill updates".into(),
                lines: work().unwrap_or_else(|e| vec![(format!("{e:#}"), Tone::Bad)]),
            }
        });
    }

    fn skill_update(&mut self, name: String) {
        let (env, inv) = (self.env.clone(), self.inv.clone());
        self.job("Fetching the update", move |_| {
            let work = || {
                let (store, secrets) = (Store::open(&env.data_dir)?, store_for(&env));
                agentdock_skills::plan_update(&Ctx { env: &env, store: &store, secrets: &*secrets }, &inv, Some(&name))
            };
            Msg::Planned(work().map_err(|e| format!("{e:#}")))
        });
    }

    // ---- MCP ----

    fn mcp_connect(&mut self, name: String, from: &'static str) {
        let options = self.choices(|a, x| {
            let cap = x.capabilities().mcp;
            if cap.support == Support::Unsupported {
                return Some(cap.note.into());
            }
            a.mcp.iter().any(|m| m.name == name && m.scope == Scope::Global).then(|| "already has it".into())
        });
        self.pick(format!("Connect {name} to"), options, Pick::AtLeastOne, move |app, ids| {
            app.attempt(|app| {
                let server = agentdock_mcp::pick(&app.inv, &name, Some(from))?;
                let (transport, extras) = (server.transport.clone(), server.extras.clone());
                app.mcp_write(name, transport, ids, extras);
                Ok(())
            });
        });
    }

    /// Plan the change; a literal secret needs a decision first.
    fn mcp_write(&mut self, name: String, server: Transport, ids: Vec<String>, extras: Vec<String>) {
        let write = move |secrets: Secrets, name: String, server: Transport, ids: Vec<String>, extras: Vec<String>| {
            move |app: &mut App| {
                let plan = adapters(&ids)
                    .and_then(|x| {
                        agentdock_mcp::plan_add(&app.env, &app.inv, &name, &server, &x, Scope::Global, secrets)
                    })
                    .map(|mut plan| {
                        if !extras.is_empty() && !plan.is_empty() {
                            plan.notes.push(format!(
                                "Settings only the original agent understands are not carried over: {}",
                                extras.join(", ")
                            ));
                        }
                        plan
                    });
                app.propose(plan);
            }
        };
        let literal = write_blockers(&server);
        if literal.is_empty() {
            return write(Secrets::Refuse, name, server, ids, extras)(self);
        }
        let mut items: Menu = vec![];
        item(
            &mut items,
            "Write an environment variable reference instead",
            write(Secrets::Reference, name.clone(), server.clone(), ids.clone(), extras.clone()),
        );
        item(&mut items, "Copy the secret in plaintext", write(Secrets::Copy, name, server, ids, extras));
        self.dialog = Some(Dialog::Menu {
            title: format!("It contains a plaintext secret ({})", literal.join(", ")),
            items,
            at: 0,
        });
    }

    fn mcp_remove(&mut self, name: String) {
        let plan = agentdock_mcp::plan_remove(&self.inv, &name, None, None).map(|(mut plan, agents)| {
            plan.warnings.push(self.losers("server", &agents));
            plan
        });
        self.propose(plan);
    }

    fn mcp_add(&mut self) {
        self.input("Add an MCP server: name", "Letters, digits, - and _", false, |app, name| {
            if let Err(e) = agentdock_mcp::check_name(&name) {
                return app.fail(&e);
            }
            app.input(
                format!("Add {name}: command or address"),
                "TOKEN=${TOKEN} npx -y package   or   https://example.com/mcp",
                false,
                |app, text| {
                    app.attempt(|app| {
                        let server = parse_server(&text)?;
                        let options = app.choices(|_, x| {
                            let cap = x.capabilities().mcp;
                            (cap.support == Support::Unsupported).then(|| cap.note.into())
                        });
                        app.pick(format!("Add {name} to"), options, Pick::AtLeastOne, move |app, ids| {
                            app.mcp_write(name, server, ids, vec![])
                        });
                        Ok(())
                    });
                },
            );
        });
    }

    fn mcp_test(&mut self, name: String, agent: &'static str) {
        self.attempt(|app| {
            let server = agentdock_mcp::pick(&app.inv, &name, Some(agent))?.transport.clone();
            let action = if server.kind() == "stdio" { "This runs the command:" } else { "This connects to:" };
            let env = app.inv.agent(agent).map_or(app.env.clone(), |a| a.environment(&app.env));
            app.confirm(format!("Test {name}"), vec![action.into(), format!("  {}", server.summary())], move |app| {
                app.job(format!("Testing {name}"), move |_| {
                    let r = agentdock_mcp::probe::test(&env, &server, Duration::from_secs(30));
                    let mut lines = vec![(r.detail, if r.ok { Tone::Good } else { Tone::Bad })];
                    lines.extend(r.server.map(|s| {
                        (format!("{s}, protocol {}, {} ms", r.protocol.unwrap_or_default(), r.millis), Tone::Plain)
                    }));
                    lines.extend(r.tools.into_iter().map(|t| (format!("  {t}"), Tone::Plain)));
                    Msg::Report { title: format!("Test of {name}"), lines }
                });
            });
            Ok(())
        });
    }

    // ---- providers ----

    fn provider_menu(&mut self) {
        let mut names: Vec<(String, String)> =
            catalog::PROVIDERS.iter().map(|p| (p.id.to_string(), p.name.to_string())).collect();
        names.extend(
            self.registered
                .iter()
                .filter(|(p, _)| catalog::by_id(&p.id).is_none())
                .map(|(p, _)| (p.id.clone(), p.name.clone())),
        );
        let mut items: Menu = vec![];
        for (id, name) in names {
            item(&mut items, name, move |a| a.provider_connect(id));
        }
        self.dialog = Some(Dialog::Menu { title: "Connect which provider?".into(), items, at: 0 });
    }

    fn provider_connect(&mut self, id: String) {
        self.attempt(|app| {
            let p = agentdock_providers::lookup(&app.ctx(), &id)?;
            let options = app.choices(|a, x| {
                if a.providers.iter().any(|q| q.id == p.id && q.scope == Scope::Global && q.file.is_file()) {
                    return Some("already connected".into());
                }
                agentdock_providers::compatible(&app.env, x, &p).err()
            });
            app.pick(format!("Connect {} to", p.name), options, Pick::AtLeastOne, move |app, ids| {
                let hint =
                    p.model.clone().map_or("Leave empty to choose later".into(), |m| format!("Leave empty for {m}"));
                app.input(format!("Model for {}", p.name), hint, false, move |app, model| {
                    let model = Some(model.as_str()).filter(|m| !m.is_empty());
                    let plan = adapters(&ids).and_then(|x| {
                        agentdock_providers::plan_connect(&app.ctx(), &app.inv, &p, model, &x, Scope::Global)
                    });
                    app.propose(plan);
                });
            });
            Ok(())
        });
    }

    fn provider_register(&mut self) {
        self.input("Register a provider: id", "Lowercase letters, digits, - and _", false, |app, id| {
            if catalog::by_id(&id).is_some() {
                return app.say(format!("{id} is built in; connect it directly."), Tone::Warn);
            }
            app.input(
                format!("Address of {id}"),
                "https://api.example.com/v1 (OpenAI-compatible)",
                false,
                |app, url| {
                    app.input(
                        format!("Variable that holds the {id} key"),
                        "Its name, not the key. Leave empty if none is needed",
                        false,
                        move |app, var| {
                            app.attempt(|app| {
                                let p = ProviderRecord {
                                    name: id.clone(),
                                    id,
                                    base_url: url.trim_end_matches('/').into(),
                                    env_key: Some(var).filter(|v| !v.is_empty()),
                                    model: None,
                                };
                                agentdock_providers::check(&p)?;
                                app.store.put_provider(&p)?;
                                app.say(format!("Registered {}. Press Enter to connect it.", p.id), Tone::Good);
                                app.reload()
                            });
                        },
                    );
                },
            );
        });
    }

    fn provider_key(&mut self, id: String) {
        self.attempt(|app| {
            let p = agentdock_providers::lookup(&app.ctx(), &id)?;
            let var = p.env_key.clone().with_context(|| format!("{} needs no key", p.name))?;
            app.input(
                format!("Key for {} (${var})", p.name),
                format!("Kept in the {}", app.secrets.name()),
                true,
                move |app, key| {
                    app.attempt(|app| {
                        ensure!(
                            !key.is_empty() && !key.contains(char::is_whitespace),
                            "that is not a key; nothing was stored"
                        );
                        app.secrets.set(&provider_account(&p.id), &key)?;
                        app.store.put_provider(&p)?;
                        app.say(format!("Stored {} in the {}.", mask::mask(&key), app.secrets.name()), Tone::Good);
                        app.reload()
                    });
                },
            );
            Ok(())
        });
    }

    fn provider_forget(&mut self, id: String) {
        self.confirm(
            format!("Unregister {id}"),
            vec!["Its stored key is deleted too. Agents stay as they are.".into()],
            move |app| {
                app.attempt(|app| {
                    app.secrets.delete(&provider_account(&id))?;
                    app.store.remove_provider(&id)?;
                    app.say(format!("Removed {id}."), Tone::Good);
                    app.reload()
                });
            },
        );
    }

    fn provider_test(&mut self, id: String, agent: Option<&'static str>) {
        self.attempt(|app| {
            let trial = agentdock_providers::plan_test(&app.ctx(), &app.inv, &id, agent)?;
            let lines = vec![
                format!("This sends one request to {}", trial.url),
                format!("using the key from: {}", trial.key_source),
            ];
            app.confirm(format!("Test {id}"), lines, move |app| {
                app.job(format!("Testing {id}"), move |_| {
                    let r = agentdock_providers::test(&trial, Duration::from_secs(20));
                    let mut lines =
                        vec![(format!("{} ({} ms)", r.detail, r.millis), if r.ok { Tone::Good } else { Tone::Bad })];
                    lines.extend(r.models.into_iter().map(|m| (format!("  {m}"), Tone::Plain)));
                    Msg::Report { title: format!("Test of {id}"), lines }
                });
            });
            Ok(())
        });
    }

    // ---- backups ----

    // shortcut: runs on the interface thread, so very large skill collections
    // pause drawing; move to a job if that is ever noticeable.
    fn backup(&mut self, agent: Option<&'static str>) {
        self.attempt(|app| {
            let paths = agentdock_backup::select(&app.env, &app.inv, Selection { agent, ..Default::default() });
            ensure!(!paths.is_empty(), "there is nothing to back up");
            let title = agent.map_or("everything".into(), |a| format!("everything of {}", app.agent_name(a)));
            let request = Request {
                kind: "manual",
                title: &title,
                paths: &paths,
                inventory: Some(app.inv.to_json()),
                include_secrets: false,
            };
            let (made, messages) = agentdock_backup::create(&app.ctx(), request)?;
            let extra = messages.first().map_or(String::new(), |m| format!(" ({m})"));
            app.say(format!("Backed up {} item(s) as {}.{extra}", made.entries.len(), made.id), Tone::Good);
            app.reload()
        });
    }

    fn restore(&mut self, id: String, only: Option<Vec<String>>) {
        let select = |p: &std::path::Path| only.as_ref().is_none_or(|w| w.iter().any(|w| p == std::path::Path::new(w)));
        let plan = agentdock_backup::plan_restore(&self.ctx(), &id, &select);
        self.propose(plan);
    }

    fn restore_some(&mut self, id: String) {
        let Some(b) = self.backups.iter().find(|b| b.id == id) else { return };
        let inside = |p: &std::path::Path| {
            b.entries.iter().any(|d| d.what == agentdock_backup::What::Dir && d.path != p && p.starts_with(&d.path))
        };
        let options = b
            .entries
            .iter()
            .filter(|e| !inside(&e.path))
            .map(|e| Choice {
                id: e.path.to_string_lossy().into_owned(),
                label: self.inv.show(&e.path),
                on: false,
                blocked: None,
            })
            .collect();
        self.pick("Restore which items?".into(), options, Pick::AtLeastOne, move |app, paths| {
            app.restore(id, Some(paths))
        });
    }

    fn backup_delete(&mut self, id: String) {
        self.confirm(
            "Delete this backup",
            vec![format!("{id} and the secrets stored for it are deleted for good.")],
            move |app| {
                app.attempt(|app| {
                    agentdock_backup::delete(&app.ctx(), &id)?;
                    app.say("Backup deleted.", Tone::Good);
                    app.reload()
                });
            },
        );
    }

    pub fn undo(&mut self) {
        let last = self.operations.iter().find(|o| o.status == "applied").and_then(|o| o.backup.clone());
        match last {
            Some(id) => self.restore(id, None),
            None => self.say("There is no change to undo.", Tone::Muted),
        }
    }
}

/// Turn a recommendation's command into the same action in this interface.
fn command_action(command: &str) -> Option<(String, Do)> {
    let words = split_command(command);
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let (label, action): (&str, Do) = match words.as_slice() {
        ["agentdock", "skills", "connect", name, ..] => {
            let name = name.to_string();
            ("Connect it to agents…", Box::new(move |a| a.skill_connect(name, Scope::Global)))
        }
        ["agentdock", "skills", "remove", name] => {
            let name = name.to_string();
            ("Remove it…", Box::new(move |a| a.skill_remove(name)))
        }
        ["agentdock", "skills", "update", name] => {
            let name = name.to_string();
            ("Update it", Box::new(move |a| a.skill_update(name)))
        }
        ["agentdock", "mcp", "disconnect", name, "--agent", agent, local @ ..] => {
            let (name, agent) = (name.to_string(), agent.to_string());
            let scope = if local == ["--local"] { Scope::Project } else { Scope::Global };
            (
                "Disconnect it",
                Box::new(move |a| {
                    a.propose(agentdock_mcp::plan_remove(&a.inv, &name, Some(&agent), Some(scope)).map(|(p, _)| p))
                }),
            )
        }
        ["agentdock", "api", "connect", id, ..] => {
            let id = id.to_string();
            ("Connect it to agents…", Box::new(move |a| a.provider_connect(id)))
        }
        ["agentdock", "restore", id] => {
            let id = id.to_string();
            ("Restore the backup…", Box::new(move |a| a.restore(id, None)))
        }
        _ => return None,
    };
    Some((label.into(), action))
}
