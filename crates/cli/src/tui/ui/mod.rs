//! Ratatui rendering for the TUI. All layout decisions live here; the state
//! being rendered lives in `app.rs`. Verified with `TestBackend` snapshots.

use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap},
    Frame,
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
use xfade_core::store::db::StatsRow;
use xfade_core::ToolKind;

use crate::tui::app::{
    AddField, App, ConfigField, EditField, ModelMapField, ModelProbeResult, PickerRow, ProbeResult,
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
    draw_with_theme(f, app, stats, gradient_mode());
}

fn draw_with_theme(f: &mut Frame, app: &App, stats: &[StatsRow], mode: GradientMode) {
    draw_content(f, app, stats, mode);
    apply_theme(f.buffer_mut(), mode);
}

fn draw_content(f: &mut Frame, app: &App, stats: &[StatsRow], mode: GradientMode) {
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

    draw_fader(f, app, stats, chunks[0], mode);

    if app.is_model_mapping() {
        draw_model_map(f, app, chunks[1], area.height);
    } else if area.width >= DUAL_PANE_MIN_WIDTH && area.height >= DUAL_PANE_MIN_HEIGHT {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Length((chunks[1].width as u32 * 38 / 100).clamp(30, 50) as u16),
                Constraint::Min(1),
            ])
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

    if app.backups_picker.is_some() {
        draw_backups_overlay(f, app, area);
    }

    if app.model_picker.is_some() {
        draw_model_picker(f, app, area);
    }

    if app.model_list.is_some() {
        draw_model_list(f, app, area);
    }

    if app.tool_picker.is_some() {
        draw_tool_picker(f, app, area);
    }

    if app.explain_overlay.is_some() {
        draw_explain_overlay(f, app, area);
    }

    if app.show_help {
        draw_help_overlay(f, app, area);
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

fn tool_tabs(app: &App, width: u16) -> Line<'static> {
    let tools = &app.visible_tools;
    let tab_width = |t: &ToolKind| display_width(t.as_str()) + 2;
    let total: usize = tools.iter().map(tab_width).sum();
    // Two columns are kept for the trailing `+` entry.
    let width = width.saturating_sub(2);
    let (mut start, mut end) = (0, tools.len());
    if total > width as usize {
        let selected = tools.iter().position(|t| *t == app.tool).unwrap_or(0);
        start = selected;
        end = selected + 1;
        let available = width.saturating_sub(4) as usize;
        let mut used = tab_width(&tools[selected]);
        while start > 0 && used + tab_width(&tools[start - 1]) <= available {
            start -= 1;
            used += tab_width(&tools[start]);
        }
        while end < tools.len() && used + tab_width(&tools[end]) <= available {
            used += tab_width(&tools[end]);
            end += 1;
        }
    }
    let mut spans = Vec::new();
    if start > 0 {
        spans.push(Span::styled("‹ ", Style::default().fg(Color::DarkGray)));
    }
    for t in &tools[start..end] {
        let style = if *t == app.tool {
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD | Modifier::REVERSED)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        spans.push(Span::styled(format!(" {} ", t.as_str()), style));
    }
    if end < tools.len() {
        spans.push(Span::styled(" ›", Style::default().fg(Color::DarkGray)));
    }
    spans.push(Span::styled(
        " +",
        Style::default().fg(if app.visible_tools.len() < ToolKind::ALL.len() {
            Color::Cyan
        } else {
            Color::DarkGray
        }),
    ));
    Line::from(spans)
}

mod dashboard;
mod explain_bar;
mod fader;
mod forms;
mod model_list;
mod picker;
mod routing;
mod theme;
mod tool_picker;

use dashboard::*;
use explain_bar::*;
use fader::*;
use forms::*;
use model_list::*;
use picker::*;
use routing::*;
use theme::*;
use tool_picker::*;

pub(crate) fn explain_bar_min_height() -> u16 {
    explain_bar::EXPLAIN_BAR_MIN_HEIGHT
}

fn keycap_item_spans(key: &str, desc: &str) -> Vec<Span<'static>> {
    let dim_style = Style::default().fg(Color::DarkGray);
    let mut spans = Vec::with_capacity(4);
    for (j, part) in key.split('/').enumerate() {
        if j > 0 {
            spans.push(Span::styled("/", dim_style));
        }
        let is_single_lower = part.len() == 1 && part.chars().all(|c| c.is_ascii_lowercase());
        let mut style = Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD);
        if is_single_lower {
            style = style.add_modifier(Modifier::UNDERLINED);
        }
        spans.push(Span::styled(part.to_string(), style));
    }
    if !desc.is_empty() {
        spans.push(Span::styled(format!(" {desc}"), dim_style));
    }
    spans
}

fn keycap_item_width(key: &str, desc: &str) -> usize {
    display_width(key)
        + if desc.is_empty() {
            0
        } else {
            1 + display_width(desc)
        }
}

fn keycap_line(pairs: &[(&str, &str)]) -> Line<'static> {
    let mut spans = Vec::with_capacity(pairs.len() * 4);
    for (i, (key, desc)) in pairs.iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw("  "));
        }
        spans.extend(keycap_item_spans(key, desc));
    }
    Line::from(spans)
}

/// Lay out `(key, desc)` pairs into at most `max_lines` lines without ever
/// splitting a pair across two lines. Uses a 2-space gap when everything fits
/// on one line, falls back to a 1-space gap to stay on one line in 80-column
/// terminals, wraps whole items when narrower, and omits middle items before
/// dropping trailing navigation/quit hints if `max_lines` is still exceeded.
fn pack_keycap_lines(
    pairs: &[(&str, &str)],
    max_width: usize,
    max_lines: usize,
    gap: usize,
) -> (Vec<Line<'static>>, bool) {
    let mut lines = Vec::new();
    let mut cur_spans: Vec<Span<'static>> = Vec::new();
    let mut cur_w = 0usize;
    let sep = " ".repeat(gap);
    let mut overflowed = false;

    for &(key, desc) in pairs {
        let item_w = keycap_item_width(key, desc);
        if cur_spans.is_empty() {
            cur_spans.extend(keycap_item_spans(key, desc));
            cur_w = item_w;
        } else if cur_w + gap + item_w <= max_width {
            cur_spans.push(Span::raw(sep.clone()));
            cur_spans.extend(keycap_item_spans(key, desc));
            cur_w += gap + item_w;
        } else if lines.len() + 1 < max_lines {
            lines.push(Line::from(cur_spans));
            cur_spans = keycap_item_spans(key, desc);
            cur_w = item_w;
        } else {
            overflowed = true;
            break;
        }
    }
    if !cur_spans.is_empty() {
        lines.push(Line::from(cur_spans));
    }
    (lines, overflowed)
}

fn keycap_lines(pairs: &[(&str, &str)], max_width: usize, max_lines: usize) -> Vec<Line<'static>> {
    if pairs.is_empty() || max_width == 0 || max_lines == 0 {
        return Vec::new();
    }
    let total_w = |gap: usize| -> usize {
        pairs
            .iter()
            .map(|(k, d)| keycap_item_width(k, d))
            .sum::<usize>()
            + gap * pairs.len().saturating_sub(1)
    };
    if total_w(2) <= max_width {
        return vec![keycap_line(pairs)];
    }
    if total_w(1) <= max_width {
        return pack_keycap_lines(pairs, max_width, 1, 1).0;
    }
    let (lines, overflowed) = pack_keycap_lines(pairs, max_width, max_lines, 2);
    if !overflowed {
        return lines;
    }
    let (lines1, overflowed1) = pack_keycap_lines(pairs, max_width, max_lines, 1);
    if !overflowed1 {
        return lines1;
    }
    // Preserve the trailing critical hints (e.g. `? help`, `q quit`, `Esc cancel`)
    // by omitting middle items until the remainder fits in `max_lines`.
    let mut kept: Vec<(&str, &str)> = pairs.to_vec();
    while kept.len() > 2 {
        let drop_idx = kept.len() - 3;
        kept.remove(drop_idx);
        let (candidate, over) = pack_keycap_lines(&kept, max_width, max_lines, 1);
        if !over {
            return candidate;
        }
    }
    pack_keycap_lines(&kept, max_width, max_lines, 1).0
}

fn draw_footer(f: &mut Frame, app: &App, area: Rect) {
    let pairs: &[(&str, &str)] = if app.active_screen() == crate::tui::app::ActiveScreen::Help {
        &[("?/Esc/q", "close help")]
    } else if app.is_picking_tools() {
        &[
            ("↑/↓", "move"),
            ("Space", "toggle"),
            ("a", "auto"),
            ("Enter", "save"),
            ("Esc/q", "cancel"),
        ]
    } else if app.is_model_listing() {
        &[
            ("type", "filter"),
            ("Space", "toggle"),
            ("Ctrl+A", "all"),
            ("Ctrl+N", "none"),
            ("Enter", "done"),
            ("Esc", "cancel"),
        ]
    } else if app.is_model_picking() {
        &[
            ("type", "filter"),
            ("↑/↓", "select"),
            ("Enter", "pick"),
            ("Esc", "cancel"),
        ]
    } else if app.delete_confirm.is_some() {
        &[("y", "confirm remove"), ("n/Esc", "cancel")]
    } else if app.direct_confirm.is_some() {
        &[("y", "confirm direct"), ("n/Esc", "cancel")]
    } else if let Some(bp) = app.backups_picker.as_ref() {
        if bp.confirm_restore {
            &[("y", "confirm restore"), ("n/Esc", "cancel")]
        } else {
            &[("j/k", "move"), ("Enter", "restore"), ("Esc/q", "close")]
        }
    } else if app.explain_overlay.is_some() {
        &[("type", "model"), ("Backspace", "del"), ("Esc", "back")]
    } else if let Some(mm) = app.model_map.as_ref() {
        if mm.actions_menu.is_some() {
            &[("↑/↓", "move"), ("Enter", "run"), ("Esc/x", "close")]
        } else if mm.explain_bar.focused {
            &[("type", "model"), ("Enter", "detail"), ("Esc", "done")]
        } else if mm.editing.is_some() {
            &[
                ("Tab", "field"),
                ("←/→", "choose"),
                ("Ctrl+P", "models"),
                ("Enter", "save"),
                ("Esc", "back"),
            ]
        } else if mm.unmatched_overlay.is_some() {
            &[
                ("j/k", "row"),
                ("Enter", "pick"),
                ("Tab", "prov"),
                ("Space", "tier/ov"),
                ("a", "apply"),
                ("Esc", "back"),
            ]
        } else if mm.suggest_overlay.is_some() {
            &[("Space", "strategy"), ("Enter", "commit"), ("Esc", "back")]
        } else {
            match mm.tab {
                crate::tui::app::ModelMapTab::Rules => &[
                    ("↑↓←→", "move"),
                    ("Enter", "pick"),
                    ("a", "add"),
                    ("d", "clear"),
                    ("/", "explain"),
                    ("f", "fix"),
                    ("Tab", "view"),
                    ("x", "actions"),
                    ("Esc", "back"),
                ],
                crate::tui::app::ModelMapTab::Templates => {
                    if mm
                        .template_picker
                        .as_ref()
                        .is_some_and(|tp| tp.focus == crate::tui::app::TemplateFocus::Rows)
                    {
                        &[
                            ("↑/↓", "row"),
                            ("Enter", "pick"),
                            ("←/→", "prov"),
                            ("d", "clr"),
                            ("Tab", "view"),
                            ("x", "actions"),
                            ("Esc", "back"),
                        ]
                    } else {
                        &[
                            ("↑/↓", "tpl"),
                            ("←/→", "prov"),
                            ("e", "edit"),
                            ("Enter", "apply"),
                            ("p", "probe"),
                            ("Tab", "view"),
                            ("x", "actions"),
                            ("Esc", "back"),
                        ]
                    }
                }
                crate::tui::app::ModelMapTab::Profiles => {
                    if mm
                        .profile_picker
                        .as_ref()
                        .is_some_and(|pp| pp.saving_name.is_some())
                    {
                        &[("type", "name"), ("Enter", "save"), ("Esc", "cancel")]
                    } else {
                        &[
                            ("↑/↓", "move"),
                            ("Enter", "switch"),
                            ("s", "save"),
                            ("d", "del"),
                            ("Tab", "view"),
                            ("x", "actions"),
                            ("Esc", "back"),
                        ]
                    }
                }
            }
        }
    } else if let Some(r) = app.routes_edit.as_ref() {
        if r.explain_bar.focused {
            &[("type", "model"), ("Enter", "detail"), ("Esc", "done")]
        } else if r.editing_model {
            &[
                ("←/→", "probed"),
                ("Ctrl+P", "models"),
                ("type", "custom"),
                ("Enter/Esc", "done"),
            ]
        } else {
            &[
                ("j/k", "move"),
                ("Space", "toggle"),
                ("+/-", "order"),
                ("e", "model"),
                ("/", "explain"),
                ("Enter", "save"),
                ("Esc", "cancel"),
            ]
        }
    } else if app.is_adding() || app.is_configuring() || app.is_editing() {
        &[
            ("Tab", "next field"),
            ("←/→ Space", "choose"),
            ("Ctrl+P", "models"),
            ("Enter", "save"),
            ("Esc", "cancel"),
        ]
    } else {
        &[
            ("Enter", "use"),
            ("a", "add"),
            ("e", "edit"),
            ("d", "del"),
            ("t/p", "probe"),
            ("m/r", "route"),
            ("T", "tools"),
            ("g", "cfg"),
            ("?", "help"),
            ("q", "quit"),
        ]
    };
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(0),
            Constraint::Length(u16::from(app.message.is_some())),
        ])
        .split(area);
    let hint_lines = keycap_lines(
        pairs,
        rows[0].width as usize,
        rows[0].height.max(1) as usize,
    );
    f.render_widget(Paragraph::new(hint_lines), rows[0]);
    if let Some(m) = &app.message {
        f.render_widget(
            Paragraph::new(Span::styled(
                m.clone(),
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            )),
            rows[1],
        );
    }
}

fn draw_backups_overlay(f: &mut Frame, app: &App, area: Rect) {
    let Some(bp) = app.backups_picker.as_ref() else {
        return;
    };
    let w = area.width.saturating_sub(6).min(72);
    let h = area.height.saturating_sub(4).min(18);
    let x = area.x + area.width.saturating_sub(w) / 2;
    let y = area.y + area.height.saturating_sub(h) / 2;
    let popup = Rect::new(x, y, w, h);

    let max_rows = h.saturating_sub(4) as usize;
    let total = bp.items.len();
    let start = if max_rows == 0 || total <= max_rows {
        0
    } else {
        bp.selected
            .saturating_sub(max_rows / 2)
            .min(total.saturating_sub(max_rows))
    };
    let end = (start + max_rows).min(total);

    let mut lines = Vec::new();
    for idx in start..end {
        let name = bp.items[idx]
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_string)
            .unwrap_or_else(|| bp.items[idx].display().to_string());
        let is_sel = idx == bp.selected;
        let prefix = if is_sel { "▸ " } else { "  " };
        let style = if is_sel {
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        };
        lines.push(Line::from(Span::styled(format!("{prefix}{name}"), style)));
    }
    if total > end || start > 0 {
        lines.push(Line::from(Span::styled(
            format!("  ({}/{total})", bp.selected + 1),
            Style::default().fg(Color::DarkGray),
        )));
    }

    f.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Cyan))
        .title(format!(" Backups for {} ", app.tool.as_str()));
    f.render_widget(Paragraph::new(lines).block(block), popup);
}

fn draw_help_overlay(f: &mut Frame, app: &App, area: Rect) {
    let w = area.width.saturating_sub(6).min(72);
    let h = area.height.saturating_sub(2).min(22);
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

    let mut lines = match app.underlying_screen() {
        crate::tui::app::ActiveScreen::Routes => vec![
            sec("Proxy Routes"),
            row("j/k, ↑/↓", "Select route entry"),
            row("Space", "Enable / disable provider in route"),
            row("+/K, -/J", "Move provider up / down in failover order"),
            row("e / m", "Edit per-route upstream model override"),
            row("/", "Focus live Explain bar (Enter for detail)"),
            row("Enter / Esc", "Save routes / Cancel"),
        ],
        crate::tui::app::ActiveScreen::Backups => vec![
            sec("Backups & Restore"),
            row("j/k, ↑/↓", "Select backup snapshot"),
            row("Enter", "Prompt to restore selected backup"),
            row("Esc / q", "Close backups overlay"),
        ],
        crate::tui::app::ActiveScreen::ModelMap
        | crate::tui::app::ActiveScreen::TemplatePicker
        | crate::tui::app::ActiveScreen::ProfilePicker
        | crate::tui::app::ActiveScreen::ActionsMenu => vec![
            sec("Model Map"),
            row("Tab / Shift+Tab", "Switch Rules / Templates / Profiles"),
            row("↑↓←→ / hjkl", "Navigate matrix cells, rows, or lists"),
            row("Enter", "Pick model / Apply template / Switch profile"),
            row("a / d", "Add override / Clear cell or delete item"),
            row("/ / f", "Focus live Explain bar / Fix unmatched (Rules)"),
            row("p", "Probe /v1/models catalog"),
            row("x", "Open Actions menu (explain, suggest, merge, undo…)"),
            row("? / Esc", "Toggle this help / Back"),
        ],
        _ => vec![
            sec("Navigation"),
            row("j/k, ↑/↓", "Move provider selection"),
            row("Home / End, G", "Jump to first / last provider"),
            row(
                "1-9, ←/→, h/l",
                "Switch shown tool tab (Nth shown, or Tab / Shift+Tab)",
            ),
            row("T", "Show / hide tool tabs (the + entry)"),
            Line::from(""),
            sec("Providers & Gateway"),
            row("Enter / Space", "Switch active provider for current tool"),
            row("D", "Switch in --direct mode (writes raw key)"),
            row("i / b", "Import current tool config / Backups & restore"),
            row("a / e / d", "Add / Edit (incl. protocol) / Delete provider"),
            row("t / p", "Probe TCP latency / /v1/models catalog"),
            row("r / m", "Edit failover routes / model alias map"),
            row("g / R", "Global config (incl. TTFT) / Refresh"),
            row("? / q / Esc", "Toggle this help / Quit"),
        ],
    };
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "  j/k scroll · ?/Esc/q close",
        Style::default().fg(Color::DarkGray),
    )));

    // Clamp the scroll offset to the wrapped content so j/k can't scroll past
    // the end into a blank overlay.
    let inner_h = h.saturating_sub(2) as usize;
    let inner_w = w.saturating_sub(2) as usize;
    let content_rows: usize = lines.iter().map(|l| forms::wrapped_rows(l, inner_w)).sum();
    let max_scroll = content_rows.saturating_sub(inner_h) as u16;
    let scroll = app.help_scroll.min(max_scroll);

    f.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Cyan))
        .title(" Keyboard Shortcuts (?) ");
    f.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0)),
        popup,
    );
}

/// Terminal display column width of a string (CJK/wide-aware).
pub(super) fn display_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

/// Truncate `text` so its display width is at most `max_cols`, appending `…`
/// when shortened.
pub(super) fn truncate_display(text: &str, max_cols: usize) -> String {
    if max_cols == 0 {
        return String::new();
    }
    if display_width(text) <= max_cols {
        return text.to_string();
    }
    if max_cols == 1 {
        return "…".to_string();
    }
    let limit = max_cols - 1;
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let cw = ch.width().unwrap_or(0);
        if used + cw > limit {
            break;
        }
        out.push(ch);
        used += cw;
    }
    out.push('…');
    out
}

/// Pad `text` on the right with spaces up to `width_cols` terminal columns.
pub(super) fn pad_right_display(text: &str, width_cols: usize) -> String {
    let w = display_width(text);
    if w >= width_cols {
        text.to_string()
    } else {
        format!("{text}{}", " ".repeat(width_cols - w))
    }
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
