//! One accent, three states, and nothing that only color can tell.

use agentdock_core::Env;
use ratatui::style::{Color, Modifier, Style};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Plain,
    Strong,
    Muted,
    Accent,
    Good,
    Warn,
    Bad,
}

pub struct Theme {
    pub base: Style,
    pub selected: Style,
    pub line: Style,
    muted: Style,
    accent: Style,
    good: Style,
    warn: Style,
    bad: Style,
}

impl Theme {
    pub fn new(env: &Env, color: bool) -> Theme {
        // Windows Terminal supports 24-bit color without announcing it.
        let rich =
            env.var("COLORTERM").is_some_and(|v| v == "truecolor" || v == "24bit") || env.var("WT_SESSION").is_some();
        let plain = Style::new();
        if !color {
            let dim = plain.add_modifier(Modifier::DIM);
            let bold = plain.add_modifier(Modifier::BOLD);
            return Theme {
                base: plain,
                selected: plain.add_modifier(Modifier::REVERSED),
                line: dim,
                muted: dim,
                accent: bold,
                good: plain,
                warn: bold,
                bad: bold,
            };
        }
        if !rich {
            let fg = |c| plain.fg(c);
            return Theme {
                base: plain,
                selected: plain.add_modifier(Modifier::REVERSED),
                line: fg(Color::DarkGray),
                muted: fg(Color::DarkGray),
                accent: fg(Color::Cyan),
                good: fg(Color::Green),
                warn: fg(Color::Yellow),
                bad: fg(Color::Red),
            };
        }
        let fg = |r, g, b| plain.fg(Color::Rgb(r, g, b));
        Theme {
            base: fg(214, 215, 210).bg(Color::Rgb(17, 19, 21)),
            selected: plain.bg(Color::Rgb(36, 44, 46)),
            line: fg(52, 57, 60),
            muted: fg(134, 140, 140),
            accent: fg(116, 199, 184),
            good: fg(140, 182, 128),
            warn: fg(222, 176, 104),
            bad: fg(226, 118, 108),
        }
    }

    pub fn style(&self, tone: Tone) -> Style {
        match tone {
            Tone::Plain => Style::new(),
            Tone::Strong => Style::new().add_modifier(Modifier::BOLD),
            Tone::Muted => self.muted,
            Tone::Accent => self.accent,
            Tone::Good => self.good,
            Tone::Warn => self.warn,
            Tone::Bad => self.bad,
        }
    }
}
