//! State, keys and background work.

use crate::sections::{Row, Section};
use crate::theme::{Theme, Tone};
use agentdock_audit::Finding;
use agentdock_backup::{Ctx, Line, LineKind, Manifest, Plan};
use agentdock_connections::Map;
use agentdock_core::{Env, Inventory};
use agentdock_credentials::{SecretStore, provider_account};
use agentdock_discovery::{Options, scan};
use agentdock_skills::Fetched;
use agentdock_storage::{Operation, ProviderRecord, Store};
use anyhow::Result;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};

pub type Do = Box<dyn FnOnce(&mut App)>;
/// What to do with an answer.
pub type Then<T> = Box<dyn FnOnce(&mut App, T)>;
pub type Text = Vec<(String, Tone)>;

pub struct Choice {
    pub id: String,
    pub label: String,
    pub on: bool,
    /// Why it cannot be chosen.
    pub blocked: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    One,
    AtLeastOne,
    Any,
}

pub enum Dialog {
    Menu { title: String, items: Vec<(String, Do)>, at: usize },
    Pick { title: String, options: Vec<Choice>, mode: Pick, at: usize, then: Then<Vec<String>> },
    Input { title: String, hint: String, text: String, secret: bool, then: Then<String> },
    Confirm { title: String, lines: Vec<String>, then: Do },
    Preview { plan: Box<Plan>, lines: Vec<Line>, scroll: usize },
    Message { title: String, lines: Text, scroll: usize },
    Help { scroll: usize },
}

/// What a background job sends back.
pub enum Msg {
    /// `partial`: versions are still being collected by the same job.
    Scanned {
        generation: u32,
        inventory: Box<Inventory>,
        partial: bool,
    },
    Report {
        title: String,
        lines: Text,
    },
    Fetched(Result<Fetched, String>),
    Planned(Result<Plan, String>),
}

pub struct App {
    pub env: Env,
    pub store: Store,
    pub secrets: Box<dyn SecretStore>,
    pub theme: Theme,

    pub inv: Inventory,
    pub map: Map,
    pub findings: Vec<Finding>,
    /// Problems of `inv.agents[i].mcp[j]`; finding them searches PATH, so it is
    /// done once per scan.
    pub mcp_problems: Vec<Vec<Vec<String>>>,
    pub backups: Vec<Manifest>,
    pub operations: Vec<Operation>,
    pub registered: Vec<(ProviderRecord, bool)>,
    pub links: bool,
    pub scanned: bool,

    pub section: Section,
    pub selected: usize,
    pub filter: String,
    pub typing: bool,
    pub sort: Option<(usize, bool)>,
    /// Show the detail panel instead of the list when there is no room for both.
    pub detail: bool,
    pub detail_scroll: usize,
    pub dialog: Option<Dialog>,
    pub toast: Option<(String, Tone)>,
    pub quit: bool,

    /// Results that arrived while a dialog was open or a filter was being
    /// typed. Opening a dialog under someone's fingers could make `y` approve
    /// the wrong thing.
    waiting: Vec<Msg>,
    /// Labels of running jobs.
    pub jobs: Vec<(u32, String)>,
    pub ticks: usize,
    /// Rows a page key moves by; set while drawing.
    pub page: usize,
    versions: bool,
    known_versions: HashMap<&'static str, String>,
    next_job: u32,
    generation: u32,
    send: Sender<(u32, Msg)>,
    receive: Receiver<(u32, Msg)>,
}

impl App {
    /// `versions`: ask each agent for its version, which starts it briefly.
    pub fn new(env: Env, store: Store, secrets: Box<dyn SecretStore>, theme: Theme, versions: bool) -> App {
        let (send, receive) = channel();
        App {
            links: agentdock_backup::can_link(&env.data_dir),
            inv: Inventory { home: env.home.clone(), project: env.project.clone(), ..Default::default() },
            env,
            store,
            secrets,
            theme,
            map: Map::default(),
            findings: vec![],
            mcp_problems: vec![],
            backups: vec![],
            operations: vec![],
            registered: vec![],
            scanned: false,
            section: Section::Overview,
            selected: 0,
            filter: String::new(),
            typing: false,
            sort: None,
            detail: false,
            detail_scroll: 0,
            dialog: None,
            toast: None,
            quit: false,
            waiting: vec![],
            jobs: vec![],
            ticks: 0,
            page: 10,
            versions,
            known_versions: HashMap::new(),
            next_job: 0,
            generation: 0,
            send,
            receive,
        }
    }

    pub fn ctx(&self) -> Ctx<'_> {
        Ctx { env: &self.env, store: &self.store, secrets: &*self.secrets }
    }

    // ---- background work ----

    /// Run `work` on another thread; its messages arrive through [`receive`].
    ///
    /// [`receive`]: App::receive
    pub fn job(&mut self, label: impl Into<String>, work: impl FnOnce(&dyn Fn(Msg)) -> Msg + Send + 'static) {
        self.next_job += 1;
        let (id, send, label) = (self.next_job, self.send.clone(), label.into());
        self.jobs.push((id, label.clone()));
        std::thread::spawn(move || {
            let work = || {
                work(&|msg| {
                    let _ = send.send((0, msg));
                })
            };
            // Without an answer the job would seem to run forever.
            let last = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).unwrap_or_else(|_| Msg::Report {
                title: "This did not work".into(),
                lines: vec![(format!("AgentDock made a mistake ({label}). Nothing was changed."), Tone::Bad)],
            });
            let _ = send.send((id, last));
        });
    }

    pub fn rescan(&mut self, versions: bool) {
        self.generation += 1;
        let (generation, env) = (self.generation, self.env.clone());
        let versions = versions && self.versions;
        self.job("Scanning", move |early| {
            // Configuration first; starting ten programs takes longer.
            let quick = Msg::Scanned {
                generation,
                inventory: Box::new(scan(&env, Options { versions: false })),
                partial: versions,
            };
            if !versions {
                return quick;
            }
            early(quick);
            Msg::Scanned { generation, inventory: Box::new(scan(&env, Options { versions: true })), partial: false }
        });
    }

    pub fn receive(&mut self) {
        self.ticks += 1;
        while let Ok(message) = self.receive.try_recv() {
            self.accept(message);
        }
        self.show_waiting();
    }

    fn show_waiting(&mut self) {
        if self.dialog.is_none() && !self.typing && !self.waiting.is_empty() {
            let message = self.waiting.remove(0);
            self.open(message);
        }
    }

    /// Wait for every job, for tests.
    #[cfg(test)]
    pub fn settle(&mut self) {
        while !self.jobs.is_empty() {
            let message = self.receive.recv_timeout(std::time::Duration::from_secs(60)).expect("a job never finished");
            self.accept(message);
        }
        self.show_waiting();
    }

    fn accept(&mut self, (id, message): (u32, Msg)) {
        self.jobs.retain(|(job, _)| *job != id);
        match message {
            Msg::Scanned { generation, inventory, partial } => {
                let found = inventory.agents.iter().filter_map(|a| Some((a.id, a.version.clone()?)));
                self.known_versions.extend(found);
                // A newer scan is on its way; this one may predate a change.
                if generation == self.generation {
                    self.adopt(*inventory, partial);
                }
                for agent in self.inv.agents.iter_mut().filter(|a| a.version.is_none()) {
                    agent.version = self.known_versions.get(agent.id).cloned();
                }
            }
            result => self.waiting.push(result),
        }
    }

    fn open(&mut self, message: Msg) {
        match message {
            Msg::Scanned { .. } => {}
            Msg::Report { title, lines } => self.dialog = Some(Dialog::Message { title, lines, scroll: 0 }),
            Msg::Fetched(Ok(fetched)) => self.choose_skill(fetched),
            Msg::Planned(Ok(plan)) => self.propose(Ok(plan)),
            Msg::Fetched(Err(e)) | Msg::Planned(Err(e)) => self.fail(&anyhow::anyhow!(e)),
        }
    }

    fn adopt(&mut self, inventory: Inventory, partial: bool) {
        self.inv = inventory;
        self.map = Map::build(&self.inv);
        self.mcp_problems =
            self.inv.agents.iter().map(|a| a.mcp.iter().map(|m| self.find_mcp_problems(a, m)).collect()).collect();
        self.scanned = true;
        if !partial {
            let _ = self.store.track(&self.inv);
        }
        if let Err(e) = self.reload() {
            self.say(format!("AgentDock's own records could not be read: {e:#}"), Tone::Bad);
        }
    }

    /// Re-read AgentDock's own records and re-run the rules.
    pub fn reload(&mut self) -> Result<()> {
        self.backups = agentdock_backup::list(&self.ctx())?.0;
        self.operations = self.store.operations(500)?;
        self.registered = self
            .store
            .providers()?
            .into_iter()
            .map(|p| {
                let stored = self.secrets.get(&provider_account(&p.id)).ok().flatten().is_some();
                (p, stored)
            })
            .collect();
        self.findings = agentdock_audit::audit(&self.env, &self.inv, &self.store)?;
        Ok(())
    }

    // ---- messages and changes ----

    pub fn fail(&mut self, error: &anyhow::Error) {
        let text = agentdock_core::mask::redact(&format!("{error:#}"));
        self.dialog =
            Some(Dialog::Message { title: "This did not work".into(), lines: vec![(text, Tone::Plain)], scroll: 0 });
    }

    pub fn say(&mut self, text: impl Into<String>, tone: Tone) {
        self.toast = Some((text.into(), tone));
    }

    /// The one way anything is changed: show the plan, wait for `y`.
    pub fn propose(&mut self, plan: Result<Plan>) {
        match plan {
            Err(e) => self.fail(&e),
            Ok(mut plan) => {
                plan.warn_lost(&self.ctx());
                let mut lines = plan.preview(&self.env.home);
                // Warnings first: nobody should have to scroll to meet them.
                lines.sort_by_key(|l| l.kind != LineKind::Warning);
                self.dialog = Some(if plan.is_empty() {
                    let mut text: Text = lines.into_iter().map(|l| (l.text, Tone::Plain)).collect();
                    if text.is_empty() {
                        text.push(("Everything is already as you asked.".into(), Tone::Plain));
                    }
                    Dialog::Message { title: "Nothing to change".into(), lines: text, scroll: 0 }
                } else {
                    Dialog::Preview { plan: Box::new(plan), lines, scroll: 0 }
                });
            }
        }
    }

    fn apply(&mut self, plan: Plan) {
        let title = plan.title.clone();
        match plan.apply(&self.ctx()) {
            Ok(done) => {
                let extra = done.warnings.first().map_or(String::new(), |w| format!(" ({w})"));
                self.say(format!("Done: {title}. Press u to undo.{extra}"), Tone::Good);
            }
            Err(e) => self.fail(&e),
        }
        self.rescan(false);
    }

    // ---- navigation ----

    pub fn go(&mut self, section: Section, filter: &str) {
        self.section = section;
        self.selected = 0;
        self.filter = filter.into();
        self.typing = false;
        self.sort = None;
        self.detail = false;
        self.detail_scroll = 0;
    }

    fn step_section(&mut self, by: isize) {
        let n = Section::ALL.len() as isize;
        let at = Section::ALL.iter().position(|s| *s == self.section).unwrap_or(0) as isize;
        self.go(Section::ALL[(at + by).rem_euclid(n) as usize], "");
    }

    /// Rows after filtering and sorting.
    pub fn rows(&self) -> Vec<Row> {
        let columns = self.section.columns();
        let mut rows = self.all_rows(self.section);
        for term in self.filter.to_lowercase().split_whitespace() {
            // `agent:codex` looks at one column only.
            let column = term.split_once(':').and_then(|(name, want)| {
                Some((columns.iter().position(|c| !name.is_empty() && c.0.to_lowercase().starts_with(name))?, want))
            });
            rows.retain(|r| match column {
                Some((i, want)) => r.cells[i].0.to_lowercase().contains(want),
                None => r.cells.iter().any(|c| c.0.to_lowercase().contains(term)),
            });
        }
        if let Some((i, down)) = self.sort {
            rows.sort_by(|a, b| {
                let (a, b) = (&a.cells[i].0, &b.cells[i].0);
                let order = match (a.parse::<u64>(), b.parse::<u64>()) {
                    (Ok(a), Ok(b)) => a.cmp(&b),
                    _ => a.to_lowercase().cmp(&b.to_lowercase()),
                };
                if down { order.reverse() } else { order }
            });
        }
        rows
    }

    fn select(&mut self, to: usize) {
        self.selected = to.min(self.rows().len().saturating_sub(1));
        self.detail_scroll = 0;
    }

    // ---- keys ----

    pub fn key(&mut self, key: KeyEvent) {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.quit = true;
            return;
        }
        self.toast = None;
        if let Some(dialog) = self.dialog.take() {
            return self.dialog_key(dialog, key.code);
        }
        if self.typing {
            match key.code {
                KeyCode::Esc => {
                    self.filter.clear();
                    self.typing = false;
                }
                KeyCode::Enter | KeyCode::Down => self.typing = false,
                KeyCode::Backspace => {
                    self.filter.pop();
                }
                KeyCode::Char(c) => self.filter.push(c),
                _ => {}
            }
            return self.select(0);
        }
        match key.code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Esc if self.detail => self.detail = false,
            KeyCode::Esc => {
                self.filter.clear();
                self.select(self.selected);
            }
            KeyCode::Tab | KeyCode::Right | KeyCode::Char('l') => self.step_section(1),
            KeyCode::BackTab | KeyCode::Left | KeyCode::Char('h') => self.step_section(-1),
            KeyCode::Down | KeyCode::Char('j') => self.select(self.selected + 1),
            KeyCode::Up | KeyCode::Char('k') => self.select(self.selected.saturating_sub(1)),
            KeyCode::PageDown => self.select(self.selected + self.page),
            KeyCode::PageUp => self.select(self.selected.saturating_sub(self.page)),
            KeyCode::Home | KeyCode::Char('g') => self.select(0),
            KeyCode::End | KeyCode::Char('G') => self.select(usize::MAX),
            KeyCode::Char('/') => self.typing = true,
            KeyCode::Char('s') => {
                self.sort = match self.sort {
                    None => Some((0, false)),
                    Some((i, _)) if i + 1 < self.section.columns().len() => Some((i + 1, false)),
                    Some(_) => None,
                };
                self.select(0);
            }
            KeyCode::Char('S') => {
                self.sort = self.sort.map_or(Some((0, true)), |(i, down)| Some((i, !down)));
                self.select(0);
            }
            KeyCode::Char(' ' | 'd') => self.detail = !self.detail,
            KeyCode::Char(']') => self.detail_scroll += 3,
            KeyCode::Char('[') => self.detail_scroll = self.detail_scroll.saturating_sub(3),
            KeyCode::Char('r') => self.rescan(true),
            KeyCode::Char('u') => self.undo(),
            KeyCode::Char('?') => self.dialog = Some(Dialog::Help { scroll: 0 }),
            KeyCode::Char(c) if Section::ALL.iter().any(|s| s.key() == c) => {
                let to = Section::ALL.into_iter().find(|s| s.key() == c);
                self.go(to.unwrap_or(self.section), "");
            }
            KeyCode::Enter => self.open_menu(),
            _ => {}
        }
    }

    fn open_menu(&mut self) {
        let rows = self.rows();
        let row = rows.get(self.selected);
        let title = row.map_or(self.section.name().to_string(), |r| r.cells[0].0.clone());
        let items = self.actions(row.map(|r| &r.item));
        if !items.is_empty() {
            self.dialog = Some(Dialog::Menu { title, items, at: 0 });
        }
    }

    /// The dialog was taken out of `self`; it only goes back if it stays open.
    fn dialog_key(&mut self, dialog: Dialog, key: KeyCode) {
        let step = |at: usize, len: usize| match key {
            KeyCode::Down | KeyCode::Char('j') => (at + 1) % len.max(1),
            KeyCode::Up | KeyCode::Char('k') => (at + len.max(1) - 1) % len.max(1),
            _ => at,
        };
        // Clamped to the text while drawing.
        let scrolled = |scroll: usize, page: usize| match key {
            KeyCode::Down | KeyCode::Char('j') => scroll + 1,
            KeyCode::Up | KeyCode::Char('k') => scroll.saturating_sub(1),
            KeyCode::PageDown | KeyCode::Char(' ') => scroll + page,
            KeyCode::PageUp => scroll.saturating_sub(page),
            KeyCode::Home => 0,
            KeyCode::End => usize::MAX / 2,
            _ => scroll,
        };
        match dialog {
            Dialog::Menu { title, mut items, at } => {
                let chosen = match key {
                    KeyCode::Esc | KeyCode::Char('q') => return,
                    KeyCode::Enter => Some(at),
                    KeyCode::Char(c @ '1'..='9') => Some(c as usize - '1' as usize),
                    _ => None,
                };
                match chosen.filter(|i| *i < items.len()) {
                    Some(i) => (items.swap_remove(i).1)(self),
                    None => self.dialog = Some(Dialog::Menu { at: step(at, items.len()), title, items }),
                }
            }
            Dialog::Pick { title, mut options, mode, at, then } => {
                match key {
                    KeyCode::Esc => return,
                    KeyCode::Char(' ') if mode != Pick::One && options[at].blocked.is_none() => {
                        options[at].on = !options[at].on
                    }
                    KeyCode::Enter => {
                        let mut ids: Vec<String> = options.iter().filter(|o| o.on).map(|o| o.id.clone()).collect();
                        // Nothing ticked: take the row under the cursor.
                        if ids.is_empty() && mode != Pick::Any && options[at].blocked.is_none() {
                            ids.push(options[at].id.clone());
                        }
                        if !ids.is_empty() || mode == Pick::Any {
                            return then(self, ids);
                        }
                    }
                    _ => {}
                }
                self.dialog = Some(Dialog::Pick { at: step(at, options.len()), title, options, mode, then });
            }
            Dialog::Input { title, hint, mut text, secret, then } => {
                match key {
                    KeyCode::Esc => return,
                    KeyCode::Enter => return then(self, text.trim().to_string()),
                    KeyCode::Backspace => {
                        text.pop();
                    }
                    KeyCode::Char(c) => text.push(c),
                    _ => {}
                }
                self.dialog = Some(Dialog::Input { title, hint, text, secret, then });
            }
            Dialog::Confirm { title, lines, then } => match key {
                KeyCode::Char('y' | 'Y') => then(self),
                KeyCode::Esc | KeyCode::Char('n' | 'q') => {}
                _ => self.dialog = Some(Dialog::Confirm { title, lines, then }),
            },
            Dialog::Preview { plan, lines, scroll } => match key {
                KeyCode::Char('y' | 'Y') => self.apply(*plan),
                KeyCode::Esc | KeyCode::Char('n' | 'q') => self.say("Cancelled, nothing was changed.", Tone::Muted),
                _ => self.dialog = Some(Dialog::Preview { plan, lines, scroll: scrolled(scroll, self.page) }),
            },
            Dialog::Message { title, lines, scroll } => {
                if !matches!(key, KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q')) {
                    self.dialog = Some(Dialog::Message { title, lines, scroll: scrolled(scroll, self.page) });
                }
            }
            Dialog::Help { scroll } => {
                if !matches!(key, KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q' | '?')) {
                    self.dialog = Some(Dialog::Help { scroll: scrolled(scroll, self.page) });
                }
            }
        }
    }
}
