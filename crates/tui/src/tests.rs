use crate::app::{App, Dialog, Msg};
use crate::sections::Section;
use crate::theme::{Theme, Tone};
use crate::{actions::split_command, view};
use agentdock_core::{Env, Os};
use agentdock_credentials::{MemoryStore, SecretStore, provider_account};
use agentdock_storage::Store;
use agentdock_testing::{FAKE_KEY, FAKE_KEY_BODY, Sandbox};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// Shares one memory store between the app and the test.
struct Shared(std::rc::Rc<MemoryStore>);

impl SecretStore for Shared {
    fn set(&self, a: &str, s: &str) -> anyhow::Result<()> {
        self.0.set(a, s)
    }
    fn get(&self, a: &str) -> anyhow::Result<Option<String>> {
        self.0.get(a)
    }
    fn delete(&self, a: &str) -> anyhow::Result<()> {
        self.0.delete(a)
    }
    fn name(&self) -> &'static str {
        "memory"
    }
}

struct Ui {
    s: Sandbox,
    app: App,
    secrets: std::rc::Rc<MemoryStore>,
}

impl Ui {
    fn new(s: Sandbox) -> Ui {
        Ui::start(s, false)
    }

    fn start(s: Sandbox, versions: bool) -> Ui {
        let secrets = std::rc::Rc::new(MemoryStore::default());
        let theme = Theme::new(&Env::new(Os::Linux, "/").with_var("COLORTERM", "truecolor"), true);
        let mut app =
            App::new(s.env.clone(), Store::in_memory().unwrap(), Box::new(Shared(secrets.clone())), theme, versions);
        app.rescan(true);
        app.settle();
        Ui { s, app, secrets }
    }

    fn full() -> Ui {
        Ui::new(Sandbox::full(Os::current()))
    }

    fn press(&mut self, code: KeyCode) -> &mut Ui {
        self.app.key(KeyEvent::new(code, KeyModifiers::NONE));
        self.app.settle();
        self
    }

    fn text(&mut self, text: &str) -> &mut Ui {
        for c in text.chars() {
            self.press(KeyCode::Char(c));
        }
        self
    }

    /// Draw, check for leaks, and return the screen as text.
    fn screen(&mut self, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| view::draw(f, &mut self.app)).unwrap();
        let buffer = terminal.backend().buffer();
        let lines: Vec<String> = (0..height)
            .map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect::<String>().trim_end().to_string())
            .collect();
        let text = lines.join("\n");
        assert!(!text.contains(FAKE_KEY_BODY), "leak:\n{text}");
        text
    }

    /// Select the first row whose cells contain all the words, open its menu
    /// and choose the entry starting with `action`.
    fn act(&mut self, words: &[&str], action: &str) -> &mut Ui {
        let rows = self.app.rows();
        let at = rows.iter().position(|r| words.iter().all(|w| r.cells.iter().any(|c| c.0 == *w)));
        self.app.selected = at.unwrap_or_else(|| panic!("no row with {words:?}"));
        self.press(KeyCode::Enter).menu(action)
    }

    fn menu(&mut self, action: &str) -> &mut Ui {
        let Some(Dialog::Menu { items, at, .. }) = &mut self.app.dialog else {
            panic!("no menu:\n{}", self.screen(120, 40))
        };
        *at = items.iter().position(|(l, _)| l.starts_with(action)).unwrap_or_else(|| panic!("no `{action}`"));
        self.press(KeyCode::Enter)
    }

    fn tick(&mut self, ids: &[&str]) -> &mut Ui {
        let Some(Dialog::Pick { options, .. }) = &mut self.app.dialog else {
            panic!("no choice:\n{}", self.screen(120, 40))
        };
        for id in ids {
            let o = options.iter_mut().find(|o| o.id == *id).unwrap();
            assert!(o.blocked.is_none(), "{id}: {:?}", o.blocked);
            o.on = true;
        }
        self.press(KeyCode::Enter)
    }

    fn agents_with(&self, skill: &str) -> Vec<&'static str> {
        self.app.inv.skills.iter().filter(|s| s.name == skill).flat_map(|s| s.agents.clone()).collect()
    }
}

#[test]
fn every_section_draws_at_every_size() {
    let mut ui = Ui::full();
    for section in Section::ALL {
        ui.press(KeyCode::Char(section.key()));
        assert_eq!(ui.app.section, section);
        for (w, h) in [(40, 12), (80, 24), (140, 40)] {
            let screen = ui.screen(w, h);
            assert!(
                screen.contains("AGENTDOCK") && screen.contains(section.name()),
                "{section:?} at {w}x{h}\n{screen}"
            );
            // Every row's details and menu.
            for _ in 0..ui.app.rows().len().min(12) {
                ui.press(KeyCode::Char(' '));
                ui.screen(w, h);
                ui.press(KeyCode::Char(' ')).press(KeyCode::Enter);
                ui.screen(w, h);
                ui.press(KeyCode::Esc).press(KeyCode::Down);
            }
        }
    }
    ui.press(KeyCode::Char('?'));
    assert!(ui.screen(100, 40).contains("the only key that applies a change"));
    ui.screen(40, 12);
}

#[test]
fn tiny_and_odd_windows_are_survived() {
    let mut ui = Ui::full();
    assert!(ui.screen(20, 5).contains("larger window"));
    ui.press(KeyCode::Char('3')).press(KeyCode::Enter);
    for (w, h) in [(1, 1), (36, 8), (37, 9), (95, 8), (96, 8), (300, 9), (36, 60), (200, 70)] {
        ui.screen(w, h);
    }
}

#[test]
fn an_empty_machine_is_explained() {
    let mut ui = Ui::new(Sandbox::new(Os::current()));
    assert!(ui.screen(100, 30).contains("No supported agent is installed."));
    ui.press(KeyCode::Char('3'));
    assert!(ui.screen(100, 30).contains("Press Enter to install one"));
    ui.press(KeyCode::Enter);
    assert!(ui.screen(100, 30).contains("Install a skill…"));
}

#[test]
fn colors_can_be_turned_off() {
    let mut ui = Ui::full();
    ui.app.theme = Theme::new(&ui.s.env, false);
    let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
    terminal.draw(|f| view::draw(f, &mut ui.app)).unwrap();
    use ratatui::style::Color::Reset;
    assert!(terminal.backend().buffer().content().iter().all(|c| c.fg == Reset && c.bg == Reset));
}

#[test]
fn navigation_filter_and_sort() {
    let mut ui = Ui::full();
    ui.press(KeyCode::BackTab);
    assert_eq!(ui.app.section, Section::Settings);
    ui.press(KeyCode::Tab).press(KeyCode::Right);
    assert_eq!(ui.app.section, Section::Agents);

    ui.press(KeyCode::Char('6')).press(KeyCode::Char('/')).text("agent:claude");
    assert!(ui.app.rows().iter().all(|r| r.cells[1].0 == "claude") && ui.app.rows().len() == 3);
    assert!(ui.screen(120, 30).contains("/agent:claude"));
    ui.press(KeyCode::Enter).press(KeyCode::Esc);
    assert!(ui.app.rows().len() > 9);
    // `q` is text while typing.
    ui.press(KeyCode::Char('/')).text("zq");
    assert!(!ui.app.quit && ui.app.rows().is_empty() && ui.screen(120, 30).contains("Nothing matches"));
    ui.press(KeyCode::Esc);

    ui.press(KeyCode::Char('s'));
    let names = |ui: &Ui| ui.app.rows().iter().map(|r| r.cells[0].0.to_lowercase()).collect::<Vec<_>>();
    assert!(names(&ui).is_sorted());
    ui.press(KeyCode::Char('S'));
    assert!(names(&ui).iter().rev().is_sorted());
    ui.press(KeyCode::End);
    assert_eq!(ui.app.selected, ui.app.rows().len() - 1);
    ui.press(KeyCode::Down).press(KeyCode::Home);
    assert_eq!(ui.app.selected, 0);
    ui.press(KeyCode::Char('q'));
    assert!(ui.app.quit);
}

#[test]
fn a_skill_is_connected_only_after_y() {
    let mut ui = Ui::full();
    ui.press(KeyCode::Char('3')).act(&["review"], "Connect to agents").tick(&["codex"]);
    let screen = ui.screen(120, 40);
    assert!(
        screen.contains("connect skill review") && screen.contains("y apply") && screen.contains("is shared"),
        "{screen}"
    );
    let target = ui.s.home(".agents/skills/review");
    // Enter must not apply: it was pressed twice to get here.
    ui.press(KeyCode::Enter);
    assert!(!target.exists());
    ui.press(KeyCode::Esc);
    assert!(!target.exists() && ui.app.dialog.is_none() && ui.app.store.operations(5).unwrap().is_empty());

    ui.act(&["review"], "Connect to agents").tick(&["codex"]).press(KeyCode::Char('y'));
    assert!(target.join("SKILL.md").is_file());
    assert!(ui.agents_with("review").contains(&"codex"));
    assert!(ui.app.toast.as_ref().unwrap().0.starts_with("Done"));

    // u: preview of the undo, then y.
    ui.press(KeyCode::Char('u'));
    assert!(target.exists() && matches!(ui.app.dialog, Some(Dialog::Preview { .. })));
    ui.press(KeyCode::Char('y'));
    assert!(!target.exists() && !ui.agents_with("review").contains(&"codex"));
}

#[test]
fn removing_a_shared_skill_names_everyone_affected() {
    let mut ui = Ui::full();
    ui.press(KeyCode::Char('3')).act(&["research"], "Remove");
    let screen = ui.screen(140, 40);
    let users = ui.agents_with("research");
    assert!(users.len() > 3);
    for id in users {
        let name = ui.app.inv.agent(id).unwrap().name;
        let Some(Dialog::Preview { lines, .. }) = &ui.app.dialog else { panic!() };
        assert!(
            lines.iter().any(|l| l.text.contains("will lose this skill") && l.text.contains(name)),
            "{name} missing"
        );
    }
    assert!(screen.contains("will lose this skill") && screen.contains("SKILL.md"), "{screen}");
    // Even in a small window the warning is visible without scrolling.
    assert!(ui.screen(50, 12).contains("will lose this"));
    ui.press(KeyCode::Char('n'));
    assert!(ui.s.home(".agents/skills/research").exists());
}

#[test]
fn a_literal_secret_needs_a_decision_and_is_never_shown() {
    let mut ui = Ui::full();
    let target = ui.s.home(".claude.json");
    // Free the name in Claude first, so it can be connected again.
    ui.press(KeyCode::Char('6')).act(&["github", "claude"], "Disconnect").press(KeyCode::Char('y'));
    assert!(!ui.s.read(&target).contains("server-github"));
    ui.act(&["github", "windsurf"], "Connect to agents").tick(&["claude"]);
    let screen = ui.screen(120, 40);
    assert!(
        screen.contains("plaintext secret (GITHUB_TOKEN)") && screen.contains("environment variable reference"),
        "{screen}"
    );
    ui.menu("Copy the secret");
    let screen = ui.screen(120, 40);
    assert!(screen.contains("will be written in plaintext"), "{screen}");
    ui.press(KeyCode::Esc);
    ui.act(&["github", "windsurf"], "Connect to agents").tick(&["claude"]).menu("Write an environment");
    ui.screen(120, 40);
    ui.press(KeyCode::Char('y'));
    let text = ui.s.read(&target);
    assert!(text.contains("${GITHUB_TOKEN}") && !text.contains(FAKE_KEY_BODY));
}

#[test]
fn servers_are_added_from_a_command_line() {
    let mut ui = Ui::full();
    ui.press(KeyCode::Char('6')).press(KeyCode::Enter).menu("Add a server").text("time").press(KeyCode::Enter);
    ui.text("TIME_TOKEN=${TIME_TOKEN} uvx mcp-time \"--tz=Asia/Kolkata\"")
        .press(KeyCode::Enter)
        .tick(&["codex"])
        .press(KeyCode::Char('y'));
    let text = ui.s.read(&ui.s.home(".codex/config.toml"));
    assert!(
        text.contains("[mcp_servers.time]")
            && text.contains("--tz=Asia/Kolkata")
            && text.contains("env_vars = [\"TIME_TOKEN\"]"),
        "{text}"
    );
    ui.press(KeyCode::Enter).menu("Add a server").text("bad name").press(KeyCode::Enter);
    assert!(matches!(ui.app.dialog, Some(Dialog::Message { .. })));
}

#[test]
fn a_provider_is_connected_with_a_model() {
    let mut ui = Ui::full();
    ui.press(KeyCode::Char('4')).press(KeyCode::Enter).menu("Connect a provider").menu("Groq");
    let screen = ui.screen(120, 40);
    assert!(screen.contains("Connect Groq to") && screen.contains("Aider"), "{screen}");
    ui.tick(&["opencode"]).text("some/model").press(KeyCode::Enter).press(KeyCode::Char('y'));
    let text = ui.s.read(&ui.s.home(".config/opencode/opencode.jsonc"));
    assert!(text.contains("groq") && text.contains("// daily driver"), "{text}");
    assert!(ui.app.rows().iter().any(|r| r.cells[0].0 == "groq" && r.cells[1].0 == "opencode"));
}

#[test]
fn backups_are_created_restored_and_deleted() {
    let mut ui = Ui::full();
    ui.press(KeyCode::Char('0')).press(KeyCode::Enter).menu("Back up everything");
    assert_eq!(ui.app.backups.len(), 1);
    let (codex, cursor) = (ui.s.home(".codex/config.toml"), ui.s.home(".cursor/mcp.json"));
    let before = (ui.s.read(&codex), ui.s.read(&cursor));
    ui.s.write(&codex, "model = \"changed\"\n");
    ui.s.write(&cursor, "{}");

    // Only one of the two.
    ui.press(KeyCode::Enter).menu("Restore selected").tick(&[&codex.to_string_lossy()]).press(KeyCode::Char('y'));
    assert_eq!((ui.s.read(&codex), ui.s.read(&cursor)), (before.0.clone(), "{}".into()));
    ui.app.selected = ui.app.rows().iter().position(|r| r.cells[2].0 == "manual").unwrap();
    ui.press(KeyCode::Enter).menu("Restore everything").press(KeyCode::Char('y'));
    assert_eq!((ui.s.read(&codex), ui.s.read(&cursor)), before);

    let count = ui.app.backups.len();
    ui.press(KeyCode::Enter).menu("Delete").press(KeyCode::Esc);
    assert_eq!(ui.app.backups.len(), count);
    ui.press(KeyCode::Enter).menu("Delete").press(KeyCode::Char('y'));
    assert_eq!(ui.app.backups.len(), count - 1);
}

#[test]
fn tests_ask_first() {
    let mut ui = Ui::full();
    // Would leave a file behind if it ever ran.
    let trace = ui.s.home("ran");
    let command = ui.s.home("bin").join(if cfg!(windows) { "npx.cmd" } else { "npx" });
    ui.s.write(
        &command,
        &if cfg!(windows) {
            format!("@echo x> \"{}\"\r\n", trace.display())
        } else {
            format!("#!/bin/sh\necho x > '{}'\n", trace.display())
        },
    );
    ui.press(KeyCode::Char('6')).act(&["github", "claude"], "Test connection");
    let screen = ui.screen(120, 40);
    assert!(screen.contains("This runs the command:") && screen.contains("npx -y"), "{screen}");
    ui.press(KeyCode::Enter).press(KeyCode::Esc);
    assert!(ui.app.dialog.is_none() && ui.app.jobs.is_empty() && !trace.exists());

    ui.press(KeyCode::Char('4')).act(&["anthropic", "claude"], "Test key");
    let screen = ui.screen(120, 40);
    assert!(screen.contains("https://api.anthropic.com/v1/models") && screen.contains("plaintext in file"), "{screen}");
    ui.press(KeyCode::Esc);
    assert!(ui.app.dialog.is_none() && ui.app.jobs.is_empty());
}

#[test]
fn a_typed_key_is_stored_but_never_drawn() {
    let mut ui = Ui::full();
    ui.press(KeyCode::Char('4')).act(&["openrouter", "codex"], "Store a key").text(FAKE_KEY);
    let screen = ui.screen(120, 40);
    assert!(screen.contains("••••••••") && !screen.contains("sk-or"), "{screen}");
    ui.press(KeyCode::Enter);
    ui.screen(120, 40);
    assert_eq!(ui.secrets.get(&provider_account("openrouter")).unwrap().as_deref(), Some(FAKE_KEY));
    ui.act(&["openrouter", "AgentDock"], "Unregister").press(KeyCode::Char('y'));
    assert_eq!(ui.secrets.get(&provider_account("openrouter")).unwrap(), None);
}

#[test]
fn recommendations_lead_to_their_action() {
    let mut ui = Ui::full();
    ui.press(KeyCode::Char('9'));
    ui.app.selected =
        ui.app.rows().iter().position(|r| r.cells[1].0.contains("skill review is not connected")).unwrap();
    ui.press(KeyCode::Enter).menu("Connect it to agents").tick(&["codex"]);
    assert!(matches!(ui.app.dialog, Some(Dialog::Preview { .. })));
    ui.press(KeyCode::Esc);

    // One in the project's configuration.
    let file = ui.s.project(".cursor/mcp.json");
    ui.s.write(&file, r#"{"mcpServers": {"off": {"command": "x", "disabled": true}}}"#);
    ui.press(KeyCode::Char('r'));
    ui.app.selected = ui.app.rows().iter().position(|r| r.cells[1].0.contains("off but it is disabled")).unwrap();
    ui.press(KeyCode::Enter).menu("Disconnect it").press(KeyCode::Char('y'));
    assert!(!ui.s.read(&file).contains("off"));
}

#[test]
fn a_crashed_job_ends_in_a_message() {
    let mut ui = Ui::full();
    ui.app.job("Pretending", |_| panic!("on purpose"));
    ui.app.settle();
    assert!(ui.app.jobs.is_empty() && ui.screen(100, 30).contains("AgentDock made a mistake (Pretending)"));
}

#[test]
fn space_goes_where_it_is_needed() {
    let mut ui = Ui::full();
    // Every section with a list says how long it is.
    let screen = ui.screen(140, 40);
    for section in [Section::Skills, Section::Providers, Section::Connections] {
        let line = screen.lines().find(|l| l.contains(section.name())).unwrap();
        let n = ui.app.all_rows(section).len().to_string();
        assert!(n != "0" && line.split_whitespace().any(|w| w == n), "{section:?}: {line}");
    }
    // Stacked: the list first, and the details right below a short one.
    ui.press(KeyCode::Char('3'));
    let screen = ui.screen(90, 40);
    let rule = screen.lines().position(|l| l.contains("────")).unwrap();
    assert!(rule < ui.app.rows().len() + 8 && screen.contains("Places"), "{screen}");
    ui.press(KeyCode::Char('7'));
    let screen = ui.screen(90, 40);
    assert!(screen.lines().position(|l| l.contains("────")).is_some_and(|rule| (25..=30).contains(&rule)), "{screen}");
}

#[test]
fn results_wait_until_the_open_dialog_is_closed() {
    let mut ui = Ui::full();
    ui.press(KeyCode::Char('3')).act(&["review"], "Connect to agents").tick(&["codex"]);
    ui.app.job("x", |_| Msg::Report { title: "Late news".into(), lines: vec![("arrived".into(), Tone::Plain)] });
    ui.app.settle();
    assert!(matches!(ui.app.dialog, Some(Dialog::Preview { .. })));
    ui.press(KeyCode::Esc);
    ui.app.receive();
    assert!(ui.screen(100, 30).contains("arrived"));
}

#[test]
fn a_plan_that_arrives_while_a_filter_is_typed_cannot_be_approved_by_it() {
    let mut ui = Ui::full();
    let codex = agentdock_adapters::find("codex").unwrap();
    let plan =
        agentdock_skills::plan_connect(&ui.app.ctx(), &ui.app.inv, "review", &[codex], agentdock_core::Scope::Global);
    let target = ui.s.home(".agents/skills/review");
    ui.press(KeyCode::Char('3')).press(KeyCode::Char('/'));
    ui.app.job("x", move |_| Msg::Planned(plan.map_err(|e| format!("{e:#}"))));
    ui.app.settle();
    ui.app.receive();
    ui.text("py");
    assert!(ui.app.dialog.is_none() && ui.app.typing && ui.app.filter == "py");
    assert!(!target.exists() && ui.app.store.operations(5).unwrap().is_empty());

    ui.press(KeyCode::Enter);
    assert!(matches!(ui.app.dialog, Some(Dialog::Preview { .. })) && !target.exists());
    ui.press(KeyCode::Char('y'));
    assert!(target.join("SKILL.md").is_file());
}

#[test]
fn versions_survive_a_change_made_while_they_are_collected() {
    let s = Sandbox::full(Os::current());
    let mut ui = Ui::start(s, true);
    ui.app.inv.agents.iter_mut().for_each(|a| a.version = None);
    ui.app.rescan(true);
    ui.app.rescan(false);
    ui.app.settle();
    assert!(ui.app.inv.installed().all(|a| a.version.is_some()));
}

#[test]
fn a_stale_scan_does_not_replace_a_newer_one() {
    let mut ui = Ui::full();
    ui.app.rescan(false);
    ui.s.skill(&ui.s.home(".claude/skills"), "late");
    ui.app.rescan(false);
    ui.app.settle();
    assert!(!ui.agents_with("late").is_empty());
}

#[test]
fn command_lines_are_split_like_a_shell_would() {
    assert_eq!(split_command(r#"a "C:\x y\z" --f='q r' "" b"#), ["a", r"C:\x y\z", "--f=q r", "", "b"]);
    assert!(split_command("  ").is_empty());
}

/// Real screens for the documentation.
#[test]
fn snapshots() {
    let Some(dir) = std::env::var_os("AGENTDOCK_SNAPSHOT_DIR").map(std::path::PathBuf::from) else { return };
    let s = Sandbox::full(Os::current());
    s.binary("npx");
    s.binary("db-server");
    let mut ui = Ui::start(s, true);
    ui.app.env.project = Some(ui.s.home("work/app")); // a stable path in the header
    let save =
        |ui: &mut Ui, name: &str| std::fs::write(dir.join(format!("{name}.txt")), ui.screen(110, 32) + "\n").unwrap();
    save(&mut ui, "overview");
    ui.press(KeyCode::Char('3'));
    save(&mut ui, "skills");
    ui.press(KeyCode::Char('6'));
    save(&mut ui, "mcp");
    ui.press(KeyCode::Char('3')).act(&["review"], "Connect to agents").tick(&["codex", "gemini"]);
    save(&mut ui, "preview");
}
