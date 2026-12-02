//! Ratatui rendering for the TUI. All layout decisions live here; the state
//! being rendered lives in `app.rs`. Verified with `TestBackend` snapshots.

use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, List, ListItem, Paragraph, Wrap},
    Frame,
};
use std::sync::OnceLock;
use xfade_core::store::db::StatsRow;
use xfade_core::ToolKind;

use crate::tui::app::{
    AddField, App, ConfigField, EditField, ModelMapField, ModelProbeResult, ProbeResult,
    API_CHOICES, PROTOCOL_CHOICES, SECRETS_CHOICES, SPINNER,
};

/// Stats window shown in the header (e.g. `7d`), parsed by `crate::parse_since`.
pub const STATS_DAYS: &str = "7d";

/// Minimum terminal size for the full layout. Below this the header tabs and
/// provider list lose too much to stay usable, so a "too small" notice is
/// shown instead of a broken list.
const MIN_WIDTH: u16 = 30;
const MIN_HEIGHT: u16 = 13;

/// Minimum terminal width for the dual-pane layout. Below this the layout
/// degrades gracefully to a single list pane.
pub const DUAL_PANE_MIN_WIDTH: u16 = 70;
/// Minimum terminal height for the dual-pane layout. Below this the layout
/// avoids vertical sub-box collapse and renders as a single list pane.
pub const DUAL_PANE_MIN_HEIGHT: u16 = 18;

pub fn draw(f: &mut Frame, app: &App, stats: &[StatsRow]) {
    let area = f.area();
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        draw_too_small(f, area);
        return;
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .margin(1)
        .constraints([
            Constraint::Length(5),
            Constraint::Min(3),
            Constraint::Length(3),
        ])
        .split(area);

    draw_fader(f, app, stats, chunks[0]);

    if area.width >= DUAL_PANE_MIN_WIDTH && area.height >= DUAL_PANE_MIN_HEIGHT {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(38), Constraint::Percentage(62)])
            .split(chunks[1]);

        draw_list(f, app, stats, cols[0]);
        if app.is_input_mode() {
            draw_input(f, app, cols[1]);
        } else {
            let right_panes = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Percentage(52), Constraint::Percentage(48)])
                .split(cols[1]);
            draw_provider_details(f, app, right_panes[0]);
            draw_gateway_metrics(f, app, stats, right_panes[1]);
        }
    } else {
        if app.is_input_mode() {
            draw_input(f, app, chunks[1]);
        } else {
            draw_list(f, app, stats, chunks[1]);
        }
    }

    draw_footer(f, app, chunks[2]);

    if app.show_help {
        draw_help_overlay(f, area);
    }
}

/// Degraded layout below [`MIN_WIDTH`]×[`MIN_HEIGHT`]: name the requirement
/// instead of rendering a truncated list.
fn draw_too_small(f: &mut Frame, area: Rect) {
    let msg = format!(
        "terminal too small — need at least {MIN_WIDTH}×{MIN_HEIGHT} (now {}×{})",
        area.width, area.height
    );
    let paragraph = Paragraph::new(Span::styled(msg, Style::default().fg(Color::Yellow)))
        .alignment(Alignment::Center)
        .wrap(Wrap { trim: true });
    f.render_widget(paragraph, area);
}

/// Mini tab bar over all tools; the current one is inverted.
fn tool_tabs(app: &App) -> Line<'static> {
    let spans = ToolKind::ALL
        .iter()
        .map(|t| {
            let style = if *t == app.tool {
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::DarkGray)
            };
            Span::styled(format!(" {} ", t.as_str()), style)
        })
        .collect::<Vec<_>>();
    Line::from(spans)
}

mod dashboard;
mod fader;
mod forms;
mod routing;

use dashboard::*;
use fader::*;
use forms::*;
use routing::*;

fn keycap_line(pairs: &[(&str, &str)]) -> Line<'static> {
    let mode = gradient_mode();
    let total_keys: usize = pairs.iter().map(|(k, _)| k.split('/').count()).sum();
    let mut spans = Vec::with_capacity(pairs.len() * 4);
    let dim_style = Style::default().fg(Color::DarkGray);
    let mut key_idx = 0usize;

    for (i, (key, desc)) in pairs.iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw("  "));
        }
        for (j, part) in key.split('/').enumerate() {
            if j > 0 {
                spans.push(Span::styled("/", dim_style));
            }
            let t = if total_keys <= 1 {
                0.0
            } else {
                key_idx as f32 / (total_keys - 1) as f32
            };
            key_idx += 1;

            let is_single_lower = part.len() == 1 && part.chars().all(|c| c.is_ascii_lowercase());
            let mut style = Style::default()
                .fg(gradient_color(mode, t, 1.0))
                .add_modifier(Modifier::BOLD);
            if is_single_lower {
                style = style.add_modifier(Modifier::UNDERLINED);
            }
            spans.push(Span::styled(part.to_string(), style));
        }
        if !desc.is_empty() {
            spans.push(Span::styled(format!(" {desc}"), dim_style));
        }
    }
    Line::from(spans)
}

fn draw_footer(f: &mut Frame, app: &App, area: Rect) {
    let hint_line = if app.show_help {
        keycap_line(&[("?/Esc/q", "close help")])
    } else if app.delete_confirm.is_some() {
        keycap_line(&[("y", "confirm remove"), ("n/Esc", "cancel")])
    } else if let Some(mm) = app.model_map.as_ref() {
        if mm.editing.is_some() {
            keycap_line(&[
                ("Tab", "field"),
                ("←/→", "choose"),
                ("Enter", "save"),
                ("Esc", "back"),
            ])
        } else if let Some(tp) = mm.template_picker.as_ref() {
            if tp.selected_row.is_some() {
                keycap_line(&[
                    ("↑/↓", "row"),
                    ("←/→", "model"),
                    ("v", "prov"),
                    ("x", "clr"),
                    ("Space", "mode"),
                    ("Enter", "apply"),
                    ("Tab", "hdr"),
                ])
            } else {
                keycap_line(&[
                    ("↑/↓", "tpl"),
                    ("←/→", "prov"),
                    ("Tab", "edit"),
                    ("p", "prb"),
                    ("s", "sync"),
                    ("Space", "mode"),
                    ("Enter", "ok"),
                    ("Esc", "back"),
                ])
            }
        } else if mm.unmatched_overlay.is_some() {
            keycap_line(&[
                ("j/k", "row"),
                ("←/→", "model"),
                ("Tab", "prov"),
                ("Space", "tier/ov"),
                ("Enter", "apply"),
                ("Esc", "back"),
            ])
        } else if let Some(pp) = mm.profile_picker.as_ref() {
            if pp.saving_name.is_some() {
                keycap_line(&[("type", "name"), ("Enter", "save"), ("Esc", "cancel")])
            } else {
                keycap_line(&[
                    ("j/k", "move"),
                    ("Enter", "switch"),
                    ("s", "save"),
                    ("d", "del"),
                    ("Space", "mode"),
                    ("Esc", "back"),
                ])
            }
        } else if mm.explain_overlay.is_some() {
            keycap_line(&[("type", "model"), ("Backspace", "del"), ("Esc", "back")])
        } else if mm.suggest_overlay.is_some() {
            keycap_line(&[("Space", "strategy"), ("Enter", "commit"), ("Esc", "back")])
        } else {
            keycap_line(&[
                ("j/k", "mv"),
                ("a/e/d", "rule"),
                ("t", "tpl"),
                ("f", "fix"),
                ("p", "prof"),
                ("?", "exp"),
                ("g", "ai"),
                ("u", "undo"),
                ("c", "cat"),
                ("Esc", "back"),
            ])
        }
    } else if let Some(r) = app.routes_edit.as_ref() {
        if r.editing_model {
            keycap_line(&[("←/→", "probed"), ("type", "custom"), ("Enter/Esc", "done")])
        } else {
            keycap_line(&[
                ("j/k", "move"),
                ("Space", "toggle"),
                ("+/-", "order"),
                ("e", "model"),
                ("Enter", "save"),
                ("Esc", "cancel"),
            ])
        }
    } else if app.is_adding() || app.is_configuring() || app.is_editing() {
        keycap_line(&[
            ("Tab", "next field"),
            ("←/→ Space", "choose"),
            ("Enter", "save"),
            ("Esc", "cancel"),
        ])
    } else {
        keycap_line(&[
            ("Enter", "use"),
            ("a", "add"),
            ("e", "edit"),
            ("d", "del"),
            ("t/p", "probe"),
            ("m/r", "route"),
            ("g", "cfg"),
            ("?", "help"),
            ("q", "quit"),
        ])
    };
    let mut lines = vec![hint_line];
    if let Some(m) = &app.message {
        lines.push(Line::from(Span::styled(
            m.clone(),
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )));
    }
    f.render_widget(Paragraph::new(lines), area);
}

fn draw_help_overlay(f: &mut Frame, area: Rect) {
    let w = area.width.saturating_sub(6).min(68);
    let h = area.height.saturating_sub(4).min(20);
    let x = area.x + area.width.saturating_sub(w) / 2;
    let y = area.y + area.height.saturating_sub(h) / 2;
    let popup = Rect::new(x, y, w, h);

    let sec = |title: &str| {
        Line::from(Span::styled(
            title.to_string(),
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ))
    };
    let row = |key: &str, desc: &str| {
        Line::from(vec![
            Span::styled(
                format!("  {key:<16}"),
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(desc.to_string()),
        ])
    };

    let lines = vec![
        sec("Navigation"),
        row("j/k, ↑/↓", "Move provider selection"),
        row("Home / End, G", "Jump to first / last provider"),
        row("1-9, ←/→, h/l", "Switch tool tab (or Tab / Shift+Tab)"),
        Line::from(""),
        sec("Providers & Gateway"),
        row("Enter / Space", "Switch active provider for current tool"),
        row("a / e / d", "Add / Edit (incl. protocol) / Delete provider"),
        row("t / p", "Probe TCP latency / /v1/models catalog"),
        row("r / m", "Edit failover routes / model alias map"),
        row("g / R", "Global config (incl. TTFT) / Refresh"),
        row("? / q / Esc", "Toggle this help / Quit"),
    ];

    f.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Cyan))
        .title(" Keyboard Shortcuts (?) ");
    f.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        popup,
    );
}

/// Compact token count: 1234 -> "1.2k", 2_500_000 -> "2.5M".
fn format_tokens(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

#[cfg(test)]
mod tests;
