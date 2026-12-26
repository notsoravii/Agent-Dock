//! The terminal interface. [`App`] holds state and reacts to keys, [`view`]
//! draws it; neither touches a real terminal, so both are tested in memory.

mod actions;
mod app;
mod sections;
mod theme;
mod view;

use agentdock_core::Env;
use agentdock_credentials::SecretStore;
use agentdock_storage::Store;
use anyhow::{Result, bail};
use app::App;
use ratatui::crossterm::{
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    terminal,
};
use std::io::Write;
use std::time::Duration;
use theme::Theme;

/// Whether escape codes can be printed. On Windows this also switches them on.
pub fn ansi_supported() -> bool {
    #[cfg(windows)]
    return ratatui::crossterm::ansi_support::supports_ansi();
    #[cfg(not(windows))]
    std::env::var("TERM").map_or(true, |term| term != "dumb")
}

/// Read a line without showing it.
pub fn read_hidden(prompt: &str) -> Result<String> {
    struct Raw;
    impl Drop for Raw {
        fn drop(&mut self) {
            let _ = terminal::disable_raw_mode();
            eprintln!();
        }
    }
    eprint!("{prompt}");
    std::io::stderr().flush()?;
    terminal::enable_raw_mode()?;
    let _raw = Raw;
    let mut text = String::new();
    loop {
        let Event::Key(key) = event::read()? else { continue };
        if key.kind == KeyEventKind::Release {
            continue;
        }
        match key.code {
            KeyCode::Enter => return Ok(text),
            KeyCode::Esc => bail!("cancelled, nothing was stored"),
            KeyCode::Char('c' | 'd') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                bail!("cancelled, nothing was stored")
            }
            KeyCode::Backspace => {
                text.pop();
            }
            KeyCode::Char(c) => text.push(c),
            _ => {}
        }
    }
}

/// Open the interface and return when the user quits.
pub fn run(env: Env, store: Store, secrets: Box<dyn SecretStore>, color: bool) -> Result<()> {
    let theme = Theme::new(&env, color);
    let mut app = App::new(env, store, secrets, theme, true);
    app.rescan(true);
    let mut terminal = ratatui::try_init()?;
    // ratatui hands the terminal back when anything panics, which would wreck
    // the screen of an interface that goes on: jobs report their own failure.
    let (hook, interface) = (std::panic::take_hook(), std::thread::current().id());
    std::panic::set_hook(Box::new(move |info| {
        if std::thread::current().id() == interface {
            hook(info);
        }
    }));
    let mut run = || -> Result<()> {
        while !app.quit {
            terminal.draw(|frame| view::draw(frame, &mut app))?;
            // Shorter while something runs, so the indicator keeps moving.
            let wait = if app.jobs.is_empty() { 400 } else { 100 };
            if event::poll(Duration::from_millis(wait))?
                && let Event::Key(key) = event::read()?
                && key.kind != KeyEventKind::Release
            {
                app.key(key);
            }
            app.receive();
        }
        Ok(())
    };
    let result = run();
    ratatui::restore();
    result
}

#[cfg(test)]
mod tests;
