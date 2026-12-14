use super::*;

/// Multi-select model list overlay (Ctrl+L from the add/edit form). Ticked
/// ids become `extra.model_list`; the form's single `Model` field stays the
/// default.
pub(super) fn draw_model_list(f: &mut Frame, app: &App, area: Rect) {
    let Some(l) = app.model_list.as_ref() else {
        return;
    };
    let rows = l.rows();
    let total = rows.len();
    let w = area.width.saturating_sub(6).min(78);
    // Border (2) + filter (1) + blank (1) + blank (1) + footer (1).
    let chrome = 6u16;
    let max_h = area.height.saturating_sub(2).max(chrome + 1);
    let list_rows = if total == 0 {
        2
    } else {
        total.min(max_h.saturating_sub(chrome) as usize).max(1)
    };
    let h = (list_rows as u16 + chrome).min(max_h);
    let x = area.x + area.width.saturating_sub(w) / 2;
    let y = area.y + area.height.saturating_sub(h) / 2;
    let popup = Rect::new(x, y, w, h);
    let usable_w = w.saturating_sub(3) as usize;

    let mut lines = vec![input_line(
        "Filter:",
        l.query.clone(),
        true,
        false,
        false,
        Some(l.query.chars().count()),
    )];
    lines.push(Line::from(""));

    let avail = (h as usize).saturating_sub(chrome as usize).max(1);
    let focus = l.selected.min(total.saturating_sub(1));
    let start = if total <= avail {
        0
    } else {
        focus.saturating_sub(avail / 2).min(total - avail)
    };
    let end = (start + avail).min(total);

    if total == 0 {
        for text in [
            "  (no catalog yet — press Esc, then p on the provider list to",
            "   probe /v1/models, or type a custom model id)",
        ] {
            lines.push(Line::from(Span::styled(
                text.to_string(),
                Style::default().fg(Color::DarkGray),
            )));
        }
    }
    for (idx, row) in rows.iter().enumerate().take(end).skip(start) {
        let selected = idx == focus;
        let style = if selected {
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        };
        let prefix = if selected { "▸ " } else { "  " };
        let (label, meta) = match row {
            PickerRow::Candidate(i) => {
                let c = &l.candidates[*i];
                (
                    c.id.clone(),
                    candidate_meta(c.context_window, c.source.label()),
                )
            }
            PickerRow::Custom(s) => (format!("Use custom: {s}"), String::new()),
        };
        let mark = if l.is_chosen(&row_id(row, l)) {
            "[x] "
        } else {
            "[ ] "
        };
        let meta_w = display_width(&meta);
        let label_budget = usable_w.saturating_sub(meta_w + 3 + mark.len()).max(8);
        let label = truncate_display(&label, label_budget);
        let pad = usable_w
            .saturating_sub(display_width(&label) + meta_w + 2 + mark.len())
            .max(1);
        lines.push(Line::from(Span::styled(
            format!("{prefix}{mark}{label}{}{meta}", " ".repeat(pad)),
            style,
        )));
    }

    lines.push(Line::from(""));
    let pos = if total == 0 {
        format!("0/{}", l.candidates.len())
    } else {
        format!(
            "{}/{} · {} candidates · {} selected",
            focus + 1,
            total,
            l.candidates.len(),
            l.chosen.len()
        )
    };
    lines.push(Line::from(vec![
        Span::styled(
            "  Space toggle · Ctrl+A all · Ctrl+N none · Enter done · Esc cancel",
            Style::default().fg(Color::DarkGray),
        ),
        Span::styled(format!("  {pos}"), Style::default().fg(Color::DarkGray)),
    ]));

    f.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Cyan))
        .title(format!(" {} ", l.title));
    f.render_widget(Paragraph::new(lines).block(block), popup);
}

fn row_id(row: &PickerRow, l: &crate::tui::app::ModelListState) -> String {
    match row {
        PickerRow::Candidate(i) => l.candidates[*i].id.clone(),
        PickerRow::Custom(s) => s.clone(),
    }
}
