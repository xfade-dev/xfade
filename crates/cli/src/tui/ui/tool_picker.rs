use super::*;

/// Overlay behind the `+` tab: one `[x]` row per agent tool. Ticked tools get
/// a tab on the home screen; the current tool is always shown.
pub(super) fn draw_tool_picker(f: &mut Frame, app: &App, area: Rect) {
    let Some(p) = app.tool_picker.as_ref() else {
        return;
    };
    let w = area.width.saturating_sub(6).min(56);
    // Border (2) + one row per tool (10) + blank (1) + hint (1).
    let h = (ToolKind::ALL.len() as u16 + 4).min(area.height.saturating_sub(2));
    let popup = Rect::new(
        area.x + area.width.saturating_sub(w) / 2,
        area.y + area.height.saturating_sub(h) / 2,
        w,
        h,
    );

    let mut lines = vec![Line::from(Span::styled(
        "  Which agent tools get a tab?".to_string(),
        Style::default().fg(Color::DarkGray),
    ))];
    for (idx, tool) in ToolKind::ALL.iter().enumerate() {
        let selected = idx == p.selected;
        let ticked = p.ticked.get(idx).copied().unwrap_or(false);
        let mark = if ticked { "[x]" } else { "[ ]" };
        let row = format!(" {}  {:<14} {}", mark, tool.as_str(), tool.label());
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
    lines.push(Line::from(Span::styled(
        "  Unticked tools keep working; they just have no tab here.",
        Style::default().fg(Color::DarkGray),
    )));

    f.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Cyan))
        .title(" Show tools ");
    f.render_widget(Paragraph::new(lines).block(block), popup);
}
