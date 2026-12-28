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
    let hint = if bar.focused {
        if width >= 56 {
            "  [Enter detail · Esc done]"
        } else if width >= 42 {
            "  [Enter · Esc]"
        } else {
            ""
        }
    } else if width >= 44 {
        "  [/ explain]"
    } else if width >= 32 {
        "  [/]"
    } else {
        ""
    };
    let max_q = width
        .saturating_sub(display_width(prompt_label) + display_width(hint))
        .max(1);
    let q_disp = if bar.focused {
        window_around_cursor(&bar.query, cursor, max_q)
    } else {
        truncate_display(&bar.query, max_q)
    };
    let mut prompt_spans = vec![
        Span::styled(prompt_label, border_style.add_modifier(Modifier::BOLD)),
        Span::styled(
            q_disp,
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(if bar.focused {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                }),
        ),
    ];
    if !hint.is_empty() {
        prompt_spans.push(Span::styled(hint, Style::default().fg(Color::DarkGray)));
    }
    lines.push(Line::from(prompt_spans));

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
        .map(|line| truncate_line_spans(line, inner_w))
        .collect();
    f.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Cyan))
        .title(" Route Explain · Live Resolver ");
    f.render_widget(Paragraph::new(clamped_lines).block(block), popup);
}

/// Format `query` with a `|` caret at `cursor`, keeping a horizontal window
/// around the caret when the text exceeds `max_cols` so the user never types
/// blind in narrow panes (such as dual-pane Proxy Routes).
fn window_around_cursor(query: &str, cursor: usize, max_cols: usize) -> String {
    let chars: Vec<char> = query.chars().collect();
    let idx = cursor.min(chars.len());
    let mut with_caret: Vec<char> = Vec::with_capacity(chars.len() + 1);
    with_caret.extend_from_slice(&chars[..idx]);
    with_caret.push('|');
    with_caret.extend_from_slice(&chars[idx..]);
    let full: String = with_caret.iter().collect();
    if max_cols == 0 {
        return String::new();
    }
    if display_width(&full) <= max_cols {
        return full;
    }
    if max_cols == 1 {
        return "|".to_string();
    }

    let char_w = |c: char| unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
    // Keep at least the caret (`idx`), expanding left then right within budget.
    let mut start = idx;
    let mut end = idx + 1;
    let mut used = char_w('|');
    loop {
        let mut grew = false;
        if start > 0 {
            let need_left_ell = usize::from(start - 1 > 0);
            let need_right_ell = usize::from(end < with_caret.len());
            let w = char_w(with_caret[start - 1]);
            if used + w + need_left_ell + need_right_ell <= max_cols {
                start -= 1;
                used += w;
                grew = true;
            }
        }
        if end < with_caret.len() {
            let need_left_ell = usize::from(start > 0);
            let need_right_ell = usize::from(end + 1 < with_caret.len());
            let w = char_w(with_caret[end]);
            if used + w + need_left_ell + need_right_ell <= max_cols {
                end += 1;
                used += w;
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    for &c in &with_caret[start..end] {
        out.push(c);
    }
    if end < with_caret.len() {
        out.push('…');
    }
    out
}

/// Clamp a multi-span `Line` to `max_cols` display columns while preserving
/// each span's individual style.
fn truncate_line_spans<'a>(line: Line<'a>, max_cols: usize) -> Line<'a> {
    let total: usize = line.spans.iter().map(|s| display_width(&s.content)).sum();
    if total <= max_cols {
        return line;
    }
    if max_cols == 0 {
        return Line::from("");
    }
    let limit = max_cols.saturating_sub(1);
    let mut used = 0usize;
    let mut out: Vec<Span<'a>> = Vec::with_capacity(line.spans.len() + 1);
    let mut last_style = Style::default();
    for span in line.spans {
        last_style = span.style;
        let sw = display_width(&span.content);
        if used + sw <= limit {
            used += sw;
            out.push(span);
        } else {
            let rem = limit.saturating_sub(used);
            if rem > 0 {
                let mut part = String::new();
                let mut pw = 0usize;
                for ch in span.content.chars() {
                    let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(0);
                    if pw + cw > rem {
                        break;
                    }
                    part.push(ch);
                    pw += cw;
                }
                if !part.is_empty() {
                    out.push(Span::styled(part, span.style));
                }
            }
            break;
        }
    }
    out.push(Span::styled("…", last_style));
    Line::from(out)
}
