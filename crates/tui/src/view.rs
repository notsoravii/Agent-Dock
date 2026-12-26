//! Drawing. Reads [`App`], decides nothing except what fits.

use crate::app::{App, Dialog, Pick};
use crate::sections::{Info, Row, Section};
use crate::theme::Tone;
use agentdock_audit::Risk;
use agentdock_backup::LineKind;
use agentdock_core::{CredStatus, FileStatus, printable};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Margin, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Table, TableState, Wrap};

/// Cut to `width` terminal columns. Also the point where control characters
/// from file names and descriptions are neutralised.
fn clip(text: &str, width: usize) -> String {
    let text = printable(text).replace('\n', " ");
    if Span::raw(&text).width() <= width {
        return text;
    }
    let (mut out, mut used) = (String::new(), 0);
    for c in text.chars() {
        used += Span::raw(c.to_string()).width();
        if used >= width {
            break;
        }
        out.push(c);
    }
    if width > 0 {
        out.push('…');
    }
    out
}

impl App {
    fn span<'a>(&self, text: &str, tone: Tone) -> Span<'a> {
        Span::styled(printable(text), self.theme.style(tone))
    }
}

pub fn draw(frame: &mut Frame, app: &mut App) {
    let area = frame.area();
    frame.render_widget(Block::new().style(app.theme.base), area);
    if area.width < 36 || area.height < 8 {
        frame.render_widget(Paragraph::new("AgentDock needs a larger window.").wrap(Wrap { trim: true }), area);
        return;
    }
    let [top, body, bottom] =
        Layout::vertical([Constraint::Length(2), Constraint::Fill(1), Constraint::Length(1)]).areas(area);
    header(frame, app, top);
    let wide = area.width >= 96;
    let main = if wide {
        let [side, main] = Layout::horizontal([Constraint::Length(25), Constraint::Fill(1)]).areas(body);
        sidebar(frame, app, side);
        main
    } else {
        body
    };
    section(frame, app, main.inner(Margin::new(1, 0)), wide);
    footer(frame, app, bottom);
    // Drawn from a taken value, so the drawing code can still read `app`.
    if let Some(mut open) = app.dialog.take() {
        dialog(frame, app, &mut open, area);
        app.dialog = Some(open);
    }
}

fn header(frame: &mut Frame, app: &App, area: Rect) {
    let mut left = vec![Span::styled(" AGENTDOCK", app.theme.style(Tone::Accent).add_modifier(Modifier::BOLD))];
    if area.width >= 80 {
        left.push(app.span("  Universal AI Agent Management", Tone::Muted));
    }
    let right = match app.jobs.last() {
        Some((_, label)) => format!("{} {label} ", ["⠋", "⠙", "⠸", "⠴", "⠦", "⠇"][app.ticks % 6]),
        None => app.env.project.as_ref().map_or("no project ".into(), |p| format!("{} ", app.inv.show(p))),
    };
    let line = Rect { height: 1, ..area };
    let left = Line::from(left);
    let room = (area.width as usize).saturating_sub(left.width() + 2);
    frame.render_widget(left, line);
    frame.render_widget(
        Line::from(app.span(&clip(&right, room), if app.jobs.is_empty() { Tone::Muted } else { Tone::Accent }))
            .right_aligned(),
        line,
    );
}

fn sidebar(frame: &mut Frame, app: &App, area: Rect) {
    let count = |s: Section| match s {
        Section::Agents => app.inv.installed().count(),
        Section::Mcp => app.inv.mcp().count(),
        Section::Credentials => app.inv.credentials.len(),
        Section::Files => app.inv.files().len(),
        Section::Audit => app.findings.len(),
        Section::Backups => app.backups.len(),
        Section::Connections => app.map.edges.len(),
        Section::Skills | Section::Providers => app.all_rows(s).len(),
        Section::Overview | Section::Settings => 0,
    };
    let lines: Vec<Line> = Section::ALL
        .into_iter()
        .map(|s| {
            let here = s == app.section;
            let mark = if here { "▌" } else { " " };
            let n = count(s);
            let n = if n == 0 { String::new() } else { n.to_string() };
            let mut line = Line::from(vec![
                app.span(mark, Tone::Accent),
                app.span(&format!("{:<19}", s.name()), if here { Tone::Strong } else { Tone::Muted }),
                app.span(&format!("{n:>3} "), Tone::Muted),
            ]);
            if here {
                line = line.style(app.theme.selected);
            }
            line
        })
        .collect();
    let [list, rule] = Layout::horizontal([Constraint::Fill(1), Constraint::Length(1)]).areas(area);
    frame.render_widget(Paragraph::new(lines), list);
    frame.render_widget(Paragraph::new(vec![Line::styled("│", app.theme.line); area.height as usize]), rule);
}

fn section(frame: &mut Frame, app: &mut App, area: Rect, wide: bool) {
    let rows = app.rows();
    app.selected = app.selected.min(rows.len().saturating_sub(1));

    // Title: where we are, and how the list is narrowed or ordered.
    let mut title = vec![app.span(app.section.name(), Tone::Strong)];
    if !wide {
        title.push(app.span(
            &format!(
                "  {}/{}",
                Section::ALL.iter().position(|s| *s == app.section).unwrap_or(0) + 1,
                Section::ALL.len()
            ),
            Tone::Muted,
        ));
    }
    if app.typing || !app.filter.is_empty() {
        title.push(app.span(&format!("  /{}{}", app.filter, if app.typing { "▏" } else { "" }), Tone::Accent));
        title.push(app.span(&format!("  {} found", rows.len()), Tone::Muted));
    }
    if let Some((i, down)) = app.sort {
        title.push(app.span(
            &format!("  by {} {}", app.section.columns()[i].0.to_lowercase(), if down { "↓" } else { "↑" }),
            Tone::Muted,
        ));
    }
    frame.render_widget(Line::from(title), Rect { height: 1, ..area });
    let mut body = Rect { y: area.y + 2, height: area.height.saturating_sub(2), ..area };
    if area.height < 12 {
        body = Rect { y: area.y + 1, height: area.height.saturating_sub(1), ..area };
    }

    if app.section == Section::Overview && !app.detail {
        return overview(frame, app, body, &rows);
    }
    let info = rows.get(app.selected).map(|r| app.details(&r.item)).unwrap_or_default();
    // List and details together where both fit, otherwise one at a time.
    if body.width >= 104 {
        let [list, gap, side] =
            Layout::horizontal([Constraint::Percentage(58), Constraint::Length(3), Constraint::Fill(1)]).areas(body);
        table(frame, app, list, &rows);
        frame.render_widget(Paragraph::new(vec![Line::styled(" │", app.theme.line); gap.height as usize]), gap);
        details(frame, app, side, &info);
    } else if body.height >= 22 {
        // The list takes what its rows need, the details the rest.
        let need = (rows.len().max(1) + 2).min(body.height as usize - 10) as u16;
        let [list, side] = Layout::vertical([Constraint::Length(need), Constraint::Fill(1)]).areas(body);
        table(frame, app, list, &rows);
        frame.render_widget(Line::styled("─".repeat(side.width as usize), app.theme.line), Rect { height: 1, ..side });
        details(frame, app, Rect { y: side.y + 1, height: side.height - 1, ..side }, &info);
    } else if app.detail {
        details(frame, app, body, &info);
    } else {
        table(frame, app, body, &rows);
    }
}

fn table(frame: &mut Frame, app: &mut App, area: Rect, rows: &[Row]) {
    app.page = area.height.saturating_sub(2).max(1) as usize;
    if rows.is_empty() {
        let text = match (app.scanned, app.filter.is_empty()) {
            (false, _) => "Scanning this computer…",
            (true, false) => "Nothing matches. Esc clears the filter.",
            (true, true) => app.section.empty(),
        };
        frame.render_widget(Paragraph::new(app.span(text, Tone::Muted)).wrap(Wrap { trim: true }), area);
        return;
    }
    let columns = app.section.columns();
    let natural: Vec<usize> = (0..columns.len())
        .map(|i| rows.iter().map(|r| Span::raw(&r.cells[i].0).width()).chain([columns[i].0.len()]).max().unwrap_or(0))
        .collect();
    let (shown, widths) = fit(columns, &natural, area.width as usize);

    let header =
        ratatui::widgets::Row::new(shown.iter().map(|i| Span::styled(columns[*i].0, app.theme.style(Tone::Muted))));
    let lines = rows.iter().map(|r| {
        ratatui::widgets::Row::new(
            shown
                .iter()
                .zip(&widths)
                .map(|(i, w)| Span::styled(clip(&r.cells[*i].0, *w), app.theme.style(r.cells[*i].1))),
        )
    });
    let table = Table::new(lines, widths.iter().map(|w| Constraint::Length(*w as u16)))
        .header(header)
        .column_spacing(2)
        .row_highlight_style(app.theme.selected);
    let mut state = TableState::default().with_selected(app.selected);
    frame.render_stateful_widget(table, area, &mut state);
}

/// Choose columns and widths: drop the least important until the rest is
/// readable, then let the widest give way.
fn fit(columns: &[(&str, u8)], natural: &[usize], room: usize) -> (Vec<usize>, Vec<usize>) {
    const READABLE: usize = 22;
    let mut shown: Vec<usize> = (0..columns.len()).collect();
    let need =
        |shown: &[usize], cap: usize| shown.iter().map(|i| natural[*i].min(cap) + 2).sum::<usize>().saturating_sub(2);
    while shown.len() > 1 && need(&shown, READABLE) > room {
        let least = shown.iter().enumerate().min_by_key(|(_, i)| columns[**i].1).map_or(0, |(at, _)| at);
        shown.remove(least);
    }
    let mut widths: Vec<usize> = shown.iter().map(|i| natural[*i]).collect();
    let mut over = need(&shown, usize::MAX).saturating_sub(room);
    while over > 0 {
        let Some(widest) = widths.iter_mut().max_by_key(|w| **w).filter(|w| **w > 1) else { break };
        *widest -= 1;
        over -= 1;
    }
    (shown, widths)
}

fn details(frame: &mut Frame, app: &mut App, area: Rect, info: &[Info]) {
    let lines: Vec<Line> = info
        .iter()
        .map(|(label, value, tone)| match (label.is_empty(), value.is_empty()) {
            (true, _) => Line::from(app.span(value, *tone)),
            (_, true) => Line::from(app.span(label, Tone::Accent)),
            _ => Line::from(vec![app.span(&format!("{label}  "), Tone::Muted), app.span(value, *tone)]),
        })
        .collect();
    app.detail_scroll = scrolled(frame, area, lines, app.detail_scroll);
}

/// Draw wrapped text, keeping the scroll position within it.
fn scrolled(frame: &mut Frame, area: Rect, lines: Vec<Line>, scroll: usize) -> usize {
    let scroll = scroll.min(rows_of(&lines, area.width).saturating_sub(area.height as usize));
    frame.render_widget(
        Paragraph::new(lines).wrap(Wrap { trim: false }).scroll((scroll.min(u16::MAX as usize) as u16, 0)),
        area,
    );
    scroll
}

fn overview(frame: &mut Frame, app: &mut App, area: Rect, rows: &[Row]) {
    let inv = &app.inv;
    let mut skills: Vec<_> = inv.skills.iter().map(|s| &s.real_path).collect();
    skills.sort();
    skills.dedup();
    let mut providers: Vec<&str> =
        inv.providers().map(|p| if p.kind == "custom" { p.id.as_str() } else { p.kind.as_str() }).collect();
    providers.sort();
    providers.dedup();
    let missing = inv.credentials.iter().filter(|c| c.status == CredStatus::Missing).count();
    let broken = inv.files().iter().filter(|f| f.status != FileStatus::Ok).count();
    let doubles = agentdock_connections::duplicates(inv).len();

    let have = [
        (inv.installed().count(), "agent"),
        (skills.len(), "skill"),
        (agentdock_connections::groups(inv).len(), "MCP server"),
        (providers.len(), "provider"),
    ];
    let need = [
        (missing, "missing credential"),
        (broken, "broken file"),
        (doubles, "duplicate"),
        (app.findings.len(), "recommendation"),
    ];
    let strip = |items: &[(usize, &str)], alert: bool| {
        let mut spans = vec![];
        for (n, what) in items {
            let tone = match (alert, *n) {
                (_, 0) => Tone::Muted,
                (true, _) => Tone::Warn,
                _ => Tone::Strong,
            };
            spans.push(app.span(&n.to_string(), tone));
            spans.push(app.span(&format!(" {what}{}   ", if *n == 1 { "" } else { "s" }), Tone::Muted));
        }
        Line::from(spans)
    };
    // The recommendations get what the agents leave over, and at least a few
    // lines of a window that has them.
    let small = area.height < 14;
    let agents = (rows.len() as u16 + 2).min(if small { area.height } else { area.height.saturating_sub(8) }).max(3);
    let [numbers, list, advice] = Layout::vertical([
        Constraint::Length(if small { 2 } else { 3 }),
        Constraint::Length(agents),
        Constraint::Fill(1),
    ])
    .areas(area);
    frame.render_widget(Paragraph::new(vec![strip(&have, false), strip(&need, true)]), numbers);

    let urgent = |r: Risk| match r {
        Risk::High => Tone::Bad,
        Risk::Medium => Tone::Warn,
        Risk::Low => Tone::Muted,
    };
    let width = area.width as usize;
    let mut lines = vec![];
    if advice.height >= 2 && app.scanned {
        lines.push(Line::from(app.span("Recommendations", Tone::Accent)));
        if app.findings.is_empty() {
            lines.push(Line::from(app.span("Nothing needs attention.", Tone::Good)));
        }
        let room = advice.height as usize - 1;
        let shown = if app.findings.len() > room { room.saturating_sub(1) } else { room };
        for f in app.findings.iter().take(shown) {
            lines.push(Line::from(vec![
                app.span(&format!("{:<8}", f.risk.to_string()), urgent(f.risk)),
                app.span(&clip(&f.problem, width.saturating_sub(8)), Tone::Plain),
            ]));
        }
        if app.findings.len() > shown {
            lines.push(Line::from(
                app.span(&format!("{} more in Audit & Diagnostics (9)", app.findings.len() - shown), Tone::Muted),
            ));
        }
    }
    frame.render_widget(Paragraph::new(lines), advice);
    table(frame, app, list, rows);
}

fn footer(frame: &mut Frame, app: &App, area: Rect) {
    let width = area.width as usize - 2;
    let line = match &app.toast {
        Some((text, tone)) => Line::from(app.span(&format!(" {}", clip(text, width)), *tone)),
        None => {
            let keys: &[(&str, &str)] = if app.typing {
                &[("Enter", "keep"), ("Esc", "clear"), ("agent:codex", "one column")]
            } else {
                &[
                    ("Enter", "actions"),
                    ("?", "help"),
                    ("Tab", "section"),
                    ("/", "filter"),
                    ("s", "sort"),
                    ("Space", "details"),
                    ("r", "rescan"),
                    ("u", "undo"),
                    ("q", "quit"),
                ]
            };
            let mut spans = vec![Span::raw(" ")];
            for (key, what) in keys {
                let next = [app.span(key, Tone::Accent), app.span(&format!(" {what}   "), Tone::Muted)];
                if Line::from(spans.clone()).width() + next.iter().map(Span::width).sum::<usize>() > width + 2 {
                    break;
                }
                spans.extend(next);
            }
            Line::from(spans)
        }
    };
    frame.render_widget(line, area);
}

/// A panel wide enough for wrapped text, as tall as it needs to be.
fn text_panel(frame: &mut Frame, app: &App, area: Rect, title: &str, hint: &str, width: u16, text: &[Line]) -> Rect {
    let width = width.min(area.width.saturating_sub(2));
    let rows = rows_of(text, width.saturating_sub(4)).min(area.height as usize) as u16;
    panel(frame, app, area, title, hint, width, rows)
}

/// A centered panel; returns the space inside.
fn panel(frame: &mut Frame, app: &App, area: Rect, title: &str, hint: &str, width: u16, height: u16) -> Rect {
    let width = width.min(area.width.saturating_sub(2)).max(20);
    let height = (height + 2).min(area.height);
    let spot = Rect { x: area.x + (area.width - width) / 2, y: area.y + (area.height - height) / 2, width, height };
    frame.render_widget(Clear, spot);
    let room = width as usize - 4;
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(app.theme.line)
        .style(app.theme.base)
        .title_top(app.span(&format!(" {} ", clip(title, room)), Tone::Strong))
        .title_bottom(app.span(&format!(" {} ", clip(hint, room)), Tone::Muted));
    let inside = block.inner(spot).inner(Margin::new(1, 0));
    frame.render_widget(block, spot);
    inside
}

/// The part of a list that keeps row `at` visible.
fn window(len: usize, at: usize, height: usize) -> std::ops::Range<usize> {
    let start = (at + 1).saturating_sub(height.max(1));
    start..len.min(start + height)
}

fn dialog(frame: &mut Frame, app: &mut App, dialog: &mut Dialog, area: Rect) {
    let large = (area.width * 4 / 5).max(60);
    match dialog {
        Dialog::Menu { title, items, at } => {
            let widest =
                items.iter().map(|(l, _)| Span::raw(l.as_str()).width()).max().unwrap_or(0).max(title.len()) as u16;
            let inside = panel(
                frame,
                app,
                area,
                title,
                "Enter choose · Esc close",
                (widest + 10).clamp(34, 90),
                items.len() as u16,
            );
            let range = window(items.len(), *at, inside.height as usize);
            let lines: Vec<Line> = range
                .map(|i| {
                    let number = if i < 9 { format!("{} ", i + 1) } else { "  ".into() };
                    let line = Line::from(vec![
                        app.span(&number, Tone::Muted),
                        app.span(&clip(&items[i].0, inside.width as usize - 2), Tone::Plain),
                    ]);
                    if i == *at { line.style(app.theme.selected) } else { line }
                })
                .collect();
            frame.render_widget(Paragraph::new(lines), inside);
        }
        Dialog::Pick { title, options, mode, at, .. } => {
            let hint = if *mode == Pick::One {
                "Enter choose · Esc cancel"
            } else {
                "Space tick · Enter continue · Esc cancel"
            };
            let inside = panel(frame, app, area, title, hint, 78, options.len() as u16);
            let widest = options.iter().map(|o| Span::raw(o.label.as_str()).width()).max().unwrap_or(0);
            let lines: Vec<Line> = window(options.len(), *at, inside.height as usize)
                .map(|i| {
                    let o = &options[i];
                    let tick = match (&o.blocked, *mode, o.on) {
                        (Some(_), ..) => "  – ",
                        (None, Pick::One, _) => "  ",
                        (None, _, true) => "[x] ",
                        (None, _, false) => "[ ] ",
                    };
                    let mut spans = vec![app.span(tick, if o.on { Tone::Accent } else { Tone::Muted })];
                    let label = clip(&o.label, inside.width as usize - 4);
                    match &o.blocked {
                        None => spans.push(app.span(&label, Tone::Plain)),
                        Some(why) => {
                            spans.push(app.span(&format!("{label:<widest$}  "), Tone::Muted));
                            spans.push(
                                app.span(&clip(why, (inside.width as usize).saturating_sub(widest + 6)), Tone::Muted),
                            );
                        }
                    }
                    let line = Line::from(spans);
                    if i == *at { line.style(app.theme.selected) } else { line }
                })
                .collect();
            frame.render_widget(Paragraph::new(lines), inside);
        }
        Dialog::Input { title, hint, text, secret, .. } => {
            let inside = panel(frame, app, area, title, "Enter continue · Esc cancel", 78, 3);
            // Only the length of a secret is shown.
            let shown = if *secret { "•".repeat(text.chars().count()) } else { printable(text) };
            let room = inside.width as usize - 3;
            let tail: String = shown.chars().skip(shown.chars().count().saturating_sub(room)).collect();
            let lines = vec![
                Line::from(vec![
                    app.span("› ", Tone::Accent),
                    app.span(&tail, Tone::Plain),
                    app.span("▏", Tone::Accent),
                ]),
                Line::default(),
                Line::from(app.span(&clip(hint, room + 3), Tone::Muted)),
            ];
            frame.render_widget(Paragraph::new(lines), inside);
        }
        Dialog::Confirm { title, lines, .. } => {
            let text: Vec<Line> = lines.iter().map(|l| Line::from(app.span(l, Tone::Plain))).collect();
            let inside = text_panel(frame, app, area, title, "y continue · Esc cancel", 78, &text);
            frame.render_widget(Paragraph::new(text).wrap(Wrap { trim: false }), inside);
        }
        Dialog::Preview { plan, lines, scroll } => {
            let text: Vec<Line> = lines
                .iter()
                .map(|l| {
                    let (mark, tone) = match l.kind {
                        LineKind::Header => ("", Tone::Strong),
                        LineKind::Context => ("    ", Tone::Muted),
                        LineKind::Added => ("  + ", Tone::Good),
                        LineKind::Removed => ("  - ", Tone::Bad),
                        LineKind::Note => ("note: ", Tone::Plain),
                        LineKind::Warning => ("warning: ", Tone::Warn),
                    };
                    Line::from(app.span(&format!("{mark}{}", l.text), tone))
                })
                .collect();
            let inside = text_panel(frame, app, area, &plan.title, "y apply · Esc cancel · ↑↓ scroll", large, &text);
            app.page = inside.height.max(1) as usize;
            *scroll = scrolled(frame, inside, text, *scroll);
        }
        Dialog::Message { title, lines, scroll } => {
            let text: Vec<Line> = lines.iter().map(|(l, tone)| Line::from(app.span(l, *tone))).collect();
            let inside = text_panel(frame, app, area, title, "Esc close", large.min(90), &text);
            app.page = inside.height.max(1) as usize;
            *scroll = scrolled(frame, inside, text, *scroll);
        }
        Dialog::Help { scroll } => {
            let text: Vec<Line> = HELP
                .iter()
                .map(|(key, what)| {
                    if what.is_empty() {
                        Line::from(app.span(key, Tone::Accent))
                    } else {
                        Line::from(vec![app.span(&format!("{key:<14}"), Tone::Strong), app.span(what, Tone::Plain)])
                    }
                })
                .collect();
            let inside = text_panel(frame, app, area, "Keys", "Esc close", 74, &text);
            app.page = inside.height.max(1) as usize;
            *scroll = scrolled(frame, inside, text, *scroll);
        }
    }
}

/// Rows the text needs when wrapped at words.
fn rows_of(lines: &[Line], width: u16) -> usize {
    let width = width.max(1) as usize;
    let rows = |line: &Line| {
        let (mut rows, mut used) = (1, 0);
        for word in line.to_string().split_inclusive(' ') {
            let (whole, bare) = (Span::raw(word).width(), Span::raw(word.trim_end()).width());
            if used > 0 && used + bare > width {
                rows += 1;
                used = 0;
            }
            // A word longer than the line is broken at the edge.
            rows += bare.saturating_sub(1) / width;
            used = if bare > width { bare % width } else { used + whole };
        }
        rows
    };
    lines.iter().map(rows).sum()
}

const HELP: &[(&str, &str)] = &[
    ("Moving", ""),
    ("Tab, ← →", "next or previous section"),
    ("1 … 9, 0, -", "go to a section"),
    ("↑ ↓, j k", "move in the list"),
    ("PgUp PgDn", "a page at a time; Home and End for the ends"),
    ("Space, d", "details, where the window has no room for both"),
    ("[ ]", "scroll the details"),
    ("Working", ""),
    ("Enter", "actions for the row and the section"),
    ("/", "filter; agent:codex looks in one column"),
    ("s, S", "sort by the next column, reverse"),
    ("r", "scan again"),
    ("u", "undo the last change, after a preview"),
    ("q, Ctrl+C", "quit"),
    ("Safety", ""),
    ("y", "the only key that applies a change"),
    ("Esc", "always cancels"),
];
