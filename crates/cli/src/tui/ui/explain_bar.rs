use super::*;

/// Minimum terminal height required to keep the persistent inline Explain bar
/// visible under Rules or Routes. Below this, `/` opens the full Explain overlay.
pub(super) const EXPLAIN_BAR_MIN_HEIGHT: u16 = 22;

/// Render the compact persistent Explain bar (3 rows tall: dashed top rule,
/// `/ Explain: <query>` input row, and single-line `→ 1.prov/model ... [Layer]`
/// result row).
pub(super) fn draw_explain_bar(
    f: &mut Frame,
    area: Rect,
    bar: &crate::tui::app::ExplainBarState,
    cursor: usize,
) {
    if area.height == 0 || area.width == 0 {
        return;
    }
    let width = area.width as usize;
    let border_style = if bar.focused {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default().fg(Color::DarkGray)
    };
    let rule = "─".repeat(width.saturating_sub(2));
    let mut lines = Vec::with_capacity(area.height as usize);
    if area.height >= 3 {
        lines.push(Line::from(Span::styled(format!(" {rule} "), border_style)));
    }

    let prompt_label = if bar.focused {
        "/ Explain: "
    } else {
        "  Explain: "
    };
    let q_disp = if bar.focused {
        let len = bar.query.chars().count();
        let idx = cursor.min(len);
        let byte = bar
            .query
            .char_indices()
            .nth(idx)
            .map(|(b, _)| b)
            .unwrap_or(bar.query.len());
        let (left, right) = bar.query.split_at(byte);
        format!("{left}|{right}")
    } else {
        bar.query.clone()
    };
    let hint = if bar.focused {
        "  [Enter detail · Esc done]"
    } else {
        "  [/ edit · Enter detail]"
    };
    let max_q = width
        .saturating_sub(display_width(prompt_label) + display_width(hint) + 1)
        .max(8);
    lines.push(Line::from(vec![
        Span::styled(prompt_label, border_style.add_modifier(Modifier::BOLD)),
        Span::styled(
            truncate_display(&q_disp, max_q),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(if bar.focused {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                }),
        ),
        Span::styled(hint, Style::default().fg(Color::DarkGray)),
    ]));

    if area.height >= 2 {
        let summary = format_explain_summary(bar.result.as_ref());
        let color = match bar.result.as_ref() {
            Some(r) if !r.entries.is_empty() => Color::Green,
            Some(_) => Color::Yellow,
            None => Color::DarkGray,
        };
        lines.push(Line::from(Span::styled(
            truncate_display(&format!("    → {summary}"), width),
            Style::default().fg(color),
        )));
    }

    f.render_widget(Paragraph::new(lines), area);
}

fn format_explain_summary(res: Option<&xfade_core::router::execution::ExplainResult>) -> String {
    let Some(res) = res else {
        return "(type a model name to test route resolution)".to_string();
    };
    if res.entries.is_empty() {
        return if !res.excluded.is_empty() {
            format!("no active candidates ({} excluded)", res.excluded.len())
        } else {
            "no candidates matched (passthrough)".to_string()
        };
    }
    let mut parts: Vec<String> = res
        .entries
        .iter()
        .take(3)
        .enumerate()
        .map(|(i, e)| {
            let model = e.model_override.as_deref().unwrap_or("passthrough");
            format!("{}.{}/{}", i + 1, e.route_id, model)
        })
        .collect();
    if res.entries.len() > 3 {
        parts.push(format!("(+{})", res.entries.len() - 3));
    }
    let layer = res
        .resolved
        .as_ref()
        .map(|r| format!("  [{}]", r.matched_layer.label()))
        .unwrap_or_default();
    format!("{}{layer}", parts.join("  "))
}

/// Shared full-detail Explain overlay modal used by both Model Map and Routes.
pub(super) fn draw_explain_overlay(f: &mut Frame, app: &App, area: Rect) {
    let Some(ex) = app.explain_overlay.as_ref() else {
        return;
    };
    let w = area.width.saturating_sub(4).min(86);
    let h = area.height.saturating_sub(2).min(24);
    let x = area.x + area.width.saturating_sub(w) / 2;
    let y = area.y + area.height.saturating_sub(h) / 2;
    let popup = Rect::new(x, y, w, h);

    let mut lines = vec![
        input_line(
            "Explain model:",
            ex.query.clone(),
            true,
            false,
            false,
            Some(app.text_cursor),
        ),
        Line::from(""),
    ];
    if let Some(res) = ex.result.as_ref() {
        if let Some(resolved) = res.resolved.as_ref() {
            lines.push(Line::from(vec![
                Span::styled("  Canonical: ", Style::default().fg(Color::DarkGray)),
                Span::styled(
                    &resolved.normalized.canonical,
                    Style::default().fg(Color::Cyan),
                ),
                Span::styled(
                    format!(
                        "   Layer: {}   Mode: {:?}",
                        resolved.matched_layer.label(),
                        res.mode
                    ),
                    Style::default().fg(Color::Green),
                ),
            ]));
            lines.push(Line::from(""));
        }
        if res.entries.is_empty() {
            lines.push(Line::from(Span::styled(
                "  (no candidates matched; request passes through)",
                Style::default().fg(Color::Yellow),
            )));
        } else {
            for (i, e) in res.entries.iter().enumerate() {
                lines.push(Line::from(format!(
                    "  {}. {:<14} -> {}",
                    i + 1,
                    e.route_id,
                    e.model_override.as_deref().unwrap_or("(passthrough)")
                )));
            }
        }
        for ex_route in &res.excluded {
            lines.push(Line::from(Span::styled(
                format!(
                    "  [excluded] {}: {:?}",
                    ex_route.provider_id, ex_route.reason
                ),
                Style::default().fg(Color::Yellow),
            )));
        }
        if let Some(resolved) = res.resolved.as_ref() {
            lines.push(Line::from(""));
            for step in &resolved.trace {
                lines.push(Line::from(Span::styled(
                    format!("  [{:?}] {}", step.stage, step.detail),
                    Style::default().fg(Color::DarkGray),
                )));
            }
        }
    }
    let inner_w = w.saturating_sub(2) as usize;
    let clamped_lines: Vec<Line<'_>> = lines
        .into_iter()
        .map(|line| {
            let raw: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
            if display_width(&raw) <= inner_w {
                line
            } else {
                let first_style = line.spans.first().map(|s| s.style).unwrap_or_default();
                Line::from(Span::styled(truncate_display(&raw, inner_w), first_style))
            }
        })
        .collect();
    f.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Cyan))
        .title(" Route Explain · Live Resolver ");
    f.render_widget(Paragraph::new(clamped_lines).block(block), popup);
}
