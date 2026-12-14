use super::*;

/// Overlay behind the `+` tab: one `[x]` row per agent tool. Ticked tools get
/// a tab on the home screen; the current tool is always shown.
pub(super) fn draw_tool_picker(f: &mut Frame, app: &App, area: Rect) {
    let Some(p) = app.tool_picker.as_ref() else {
        return;
    };
    let w = area.width.saturating_sub(6).min(64);
    // Border (2) + prompt (1) + one row per tool (10) + blank (1) + hint (1).
    let chrome = 5u16;
    let h = (ToolKind::ALL.len() as u16 + chrome).min(area.height.saturating_sub(2));
    let popup = Rect::new(
        area.x + area.width.saturating_sub(w) / 2,
        area.y + area.height.saturating_sub(h) / 2,
        w,
        h,
    );
    let inner_w = w.saturating_sub(2) as usize;

    let mut lines = vec![Line::from(Span::styled(
        truncate_display("  Which agent tools get a tab?", inner_w),
        Style::default().fg(Color::DarkGray),
    ))];

    let total = ToolKind::ALL.len();
    let avail = (h as usize).saturating_sub(chrome as usize).max(1);
    let focus = p.selected.min(total.saturating_sub(1));
    let start = if total <= avail {
        0
    } else {
        focus.saturating_sub(avail / 2).min(total - avail)
    };
    let end = (start + avail).min(total);

    for idx in start..end {
        let tool = &ToolKind::ALL[idx];
        let selected = idx == focus;
        let ticked = p.ticked.get(idx).copied().unwrap_or(false);
        let mark = if ticked { "[x]" } else { "[ ]" };
        let current_tag = if *tool == app.tool { " (current)" } else { "" };
        let row = truncate_display(
            &format!(
                " {}  {:<12} {}{}",
                mark,
                tool.as_str(),
                tool.label(),
                current_tag
            ),
            inner_w,
        );
        let style = if selected {
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else if ticked {
            Style::default()
        } else {
            Style::default().fg(Color::DarkGray)
        };
        lines.push(Line::from(Span::styled(row, style)));
    }
    lines.push(Line::from(""));
    let hint = if inner_w >= 58 {
        "  Unticked tools keep working; they just have no tab here."
    } else if inner_w >= 34 {
        "  Unticked tools keep working."
    } else {
        "  Unticked still work."
    };
    lines.push(Line::from(Span::styled(
        truncate_display(hint, inner_w),
        Style::default().fg(Color::DarkGray),
    )));

    f.render_widget(Clear, popup);
    let title = if total > avail {
        format!(" Show tools ({}/{total}) ", focus + 1)
    } else {
        " Show tools ".to_string()
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Cyan))
        .title(title);
    f.render_widget(Paragraph::new(lines).block(block), popup);
}
