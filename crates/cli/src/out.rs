//! Terminal output: aligned tables, restrained color, JSON.

use agentdock_backup::{Line, LineKind};
use agentdock_core::printable;
use std::io::{IsTerminal, Write};

pub struct Out {
    pub json: bool,
    pub color: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Tone {
    Plain,
    Strong,
    Dim,
    Good,
    Warn,
    Bad,
}

pub struct Cell(pub String, pub Tone);

impl<T: Into<String>> From<T> for Cell {
    fn from(text: T) -> Cell {
        Cell(text.into(), Tone::Plain)
    }
}

pub fn dim(text: impl Into<String>) -> Cell {
    Cell(text.into(), Tone::Dim)
}

/// Print, and end quietly when the reader has gone away (`agentdock … | head`).
fn put(text: &str) {
    if writeln!(std::io::stdout(), "{text}").is_err() {
        std::process::exit(0);
    }
}

impl Out {
    pub fn new(json: bool, no_color: bool) -> Out {
        let color = !json
            && !no_color
            && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
            && std::io::stdout().is_terminal()
            && agentdock_tui::ansi_supported();
        Out { json, color }
    }

    pub fn paint(&self, text: &str, tone: Tone) -> String {
        let code = match tone {
            Tone::Plain => return text.into(),
            _ if !self.color => return text.into(),
            Tone::Strong => "1",
            Tone::Dim => "2",
            Tone::Good => "32",
            Tone::Warn => "33",
            Tone::Bad => "31",
        };
        format!("\x1b[{code}m{text}\x1b[0m")
    }

    /// Text for people; silent in JSON mode. Everything shown passes through
    /// `printable`, since names and paths come from files we do not control.
    pub fn say(&self, text: impl AsRef<str>) {
        self.tone(text, Tone::Plain);
    }

    pub fn tone(&self, text: impl AsRef<str>, tone: Tone) {
        if !self.json {
            put(&self.paint(&printable(text.as_ref()), tone));
        }
    }

    pub fn heading(&self, text: &str) {
        self.say("");
        self.tone(text, Tone::Strong);
    }

    pub fn value(&self, value: &impl serde::Serialize) -> anyhow::Result<()> {
        put(&serde_json::to_string_pretty(value)?);
        Ok(())
    }

    pub fn table<const N: usize>(&self, header: [&str; N], rows: Vec<[Cell; N]>) {
        if self.json {
            return;
        }
        if rows.is_empty() {
            return self.tone("none", Tone::Dim);
        }
        let rows: Vec<[Cell; N]> = rows.into_iter().map(|r| r.map(|c| Cell(printable(&c.0), c.1))).collect();
        let width = |i: usize| rows.iter().map(|r| r[i].0.chars().count()).chain([header[i].len()]).max().unwrap_or(0);
        let widths: [usize; N] = std::array::from_fn(width);
        let line = |cells: Vec<(&str, Tone)>| {
            let mut out = String::new();
            for (i, (text, tone)) in cells.iter().enumerate() {
                out += &self.paint(text, *tone);
                if i + 1 < N {
                    out += &" ".repeat(widths[i] - text.chars().count() + 2);
                }
            }
            put(out.trim_end());
        };
        line(header.iter().map(|h| (*h, Tone::Dim)).collect());
        for row in &rows {
            line(row.iter().map(|c| (c.0.as_str(), c.1)).collect());
        }
    }

    pub fn preview(&self, lines: &[Line]) {
        for l in lines {
            let (mark, tone) = match l.kind {
                LineKind::Header => ("", Tone::Strong),
                LineKind::Context => ("    ", Tone::Dim),
                LineKind::Added => ("  + ", Tone::Good),
                LineKind::Removed => ("  - ", Tone::Bad),
                LineKind::Note => ("note: ", Tone::Plain),
                LineKind::Warning => ("warning: ", Tone::Warn),
            };
            self.tone(format!("{mark}{}", l.text), tone);
        }
    }
}

/// Ask a yes/no question on the terminal. Only an explicit yes counts.
pub fn confirm(question: &str) -> bool {
    eprint!("{question} [y/N] ");
    let _ = std::io::stderr().flush();
    let mut answer = String::new();
    std::io::stdin().read_line(&mut answer).is_ok() && matches!(answer.trim().to_lowercase().as_str(), "y" | "yes")
}

pub fn interactive() -> bool {
    std::io::stdin().is_terminal() && std::io::stderr().is_terminal()
}
