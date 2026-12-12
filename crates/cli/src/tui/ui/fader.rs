use super::*;

pub(super) const GRADIENT_FROM: (u8, u8, u8) = (0, 195, 255);
pub(super) const GRADIENT_TO: (u8, u8, u8) = (255, 60, 190);

pub(super) fn gradient_color(mode: GradientMode, t: f32, progress: f32) -> Color {
    match mode {
        GradientMode::NoColor => Color::Reset,
        GradientMode::Ansi => {
            if t < 0.5 {
                Color::Cyan
            } else {
                Color::Magenta
            }
        }
        GradientMode::Indexed256 => {
            let Color::Rgb(r, g, b) = lerp_rgb(GRADIENT_FROM, GRADIENT_TO, t) else {
                unreachable!()
            };
            rgb_to_indexed(r, g, b)
        }
        GradientMode::Truecolor => lerp_rgb(
            dim(GRADIENT_FROM, 0.65 + 0.35 * progress.clamp(0.0, 1.0)),
            dim(GRADIENT_TO, 0.65 + 0.35 * progress.clamp(0.0, 1.0)),
            t,
        ),
    }
}

pub(super) fn lerp_rgb(from: (u8, u8, u8), to: (u8, u8, u8), t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
    Color::Rgb(mix(from.0, to.0), mix(from.1, to.1), mix(from.2, to.2))
}

pub(super) fn dim((r, g, b): (u8, u8, u8), f: f32) -> (u8, u8, u8) {
    let f = f.clamp(0.0, 1.0);
    (
        (r as f32 * f) as u8,
        (g as f32 * f) as u8,
        (b as f32 * f) as u8,
    )
}

pub(super) fn title_line(
    tool: ToolKind,
    trust: xfade_core::security::TrustState,
    progress: f32,
    mode: GradientMode,
) -> Line<'static> {
    let mut spans = vec![
        Span::raw(" "),
        Span::styled("◀ ", Style::default().fg(Color::Cyan)),
    ];
    let word = "xfade";
    let n = word.chars().count();
    for (i, c) in word.chars().enumerate() {
        let t = i as f32 / (n - 1) as f32;
        spans.push(Span::styled(
            c.to_string(),
            Style::default()
                .fg(gradient_color(mode, t, progress))
                .add_modifier(Modifier::BOLD),
        ));
    }
    spans.push(Span::styled(" ▶", Style::default().fg(Color::Magenta)));
    spans.push(Span::styled(
        format!(" · {} ", tool.as_str()),
        Style::default().fg(Color::DarkGray),
    ));
    let (badge, color) = match trust {
        xfade_core::security::TrustState::Guarded => ("[GUARDED]", Color::Green),
        xfade_core::security::TrustState::Direct => ("[DIRECT]", Color::Yellow),
        xfade_core::security::TrustState::Exposed => ("[EXPOSED]", Color::Red),
    };
    spans.push(Span::styled(
        format!(" {badge} "),
        Style::default().fg(color).add_modifier(Modifier::BOLD),
    ));
    Line::from(spans)
}

pub(super) fn draw_fader(
    f: &mut Frame,
    app: &App,
    stats: &[StatsRow],
    area: Rect,
    mode: GradientMode,
) {
    let active = app.active_provider();
    let flash = app.flash_until.is_some();
    let progress = app.intro_progress();
    let fader = fader_line(
        area.width.saturating_sub(2),
        app.fader_pos,
        flash,
        progress,
        mode,
    );
    let status = match active {
        Some(p) => {
            let route_style = if flash {
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().add_modifier(Modifier::BOLD)
            };
            let label = Style::default().fg(Color::DarkGray);
            let mut spans = vec![
                Span::styled("Route: ", label),
                Span::styled(p.id.clone(), route_style),
                Span::styled("   Latency: ", label),
            ];
            if app.probing.contains(p.id.as_str()) {
                spans.push(Span::styled(
                    app.spinner_glyph().to_string(),
                    Style::default().fg(Color::Cyan),
                ));
            } else if let Some(result) = app.probes.get(&p.id) {
                match result {
                    ProbeResult::Ms(ms) => spans.push(Span::styled(
                        format!("{ms}ms"),
                        Style::default().fg(latency_color(*ms)),
                    )),
                    ProbeResult::Failed => {
                        spans.push(Span::styled("✖ timeout", Style::default().fg(Color::Red)))
                    }
                }
            } else if let Some(row) = stats.iter().find(|r| r.group == p.id) {
                spans.push(Span::styled(
                    format!("avg {}ms", row.avg_duration_ms),
                    Style::default().fg(latency_color(row.avg_duration_ms.max(0) as u128)),
                ));
            } else {
                spans.push(Span::styled("-", label));
            }
            let tokens = stats
                .iter()
                .find(|r| r.group == p.id)
                .map(|r| {
                    format_tokens(r.prompt_tokens.saturating_add(r.completion_tokens).max(0) as u64)
                })
                .unwrap_or_else(|| "-".into());
            spans.push(Span::styled(format!("   Tokens({STATS_DAYS}): "), label));
            spans.push(Span::raw(tokens));
            Line::from(spans)
        }
        None => Line::from(Span::styled(
            "Route: (none)",
            Style::default().fg(Color::DarkGray),
        )),
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(BORDER_COLOR))
        .title(title_line(app.tool, app.trust, progress, mode));
    f.render_widget(
        Paragraph::new(vec![
            tool_tabs(app, area.width.saturating_sub(2)),
            fader,
            status,
        ])
        .block(block),
        area,
    );
}

pub(super) fn gradient_track(
    cells: usize,
    progress: f32,
    mode: GradientMode,
) -> Vec<Span<'static>> {
    (0..cells)
        .map(|i| {
            let t = if cells <= 1 {
                0.0
            } else {
                i as f32 / (cells - 1) as f32
            };
            Span::styled("─", Style::default().fg(gradient_color(mode, t, progress)))
        })
        .collect()
}

pub(super) fn knob_style(flash: bool) -> Style {
    let mut style = Style::default()
        .fg(Color::White)
        .add_modifier(Modifier::BOLD);
    if flash {
        style = style.add_modifier(Modifier::REVERSED);
    }
    style
}

pub(super) fn fader_line(
    width: u16,
    pos: f32,
    flash: bool,
    progress: f32,
    mode: GradientMode,
) -> Line<'static> {
    let label_l = "local ";
    let label_r = " cloud";
    let track = (width as usize)
        .saturating_sub(label_l.len() + label_r.len() + 2)
        .min(64);
    let knob = (pos.clamp(0.0, 1.0) * track.saturating_sub(1) as f32).round() as usize;
    let mut spans = vec![
        Span::styled(label_l, Style::default().fg(Color::Cyan)),
        Span::raw("◀"),
    ];
    if track == 0 {
        spans.push(Span::styled("■", knob_style(flash)));
    } else {
        for (i, cell) in gradient_track(track, progress, mode)
            .into_iter()
            .enumerate()
        {
            if i == knob {
                spans.push(Span::styled("■", knob_style(flash)));
            } else {
                spans.push(cell);
            }
        }
    }
    spans.push(Span::raw("▶"));
    spans.push(Span::styled(label_r, Style::default().fg(Color::Magenta)));
    Line::from(spans)
}
