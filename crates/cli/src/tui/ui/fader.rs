use super::*;

/// Cyan → magenta: the crossfade gradient endpoints shared by the wordmark and
/// the fader track. Used in truecolor mode only — see `GradientMode` for how
/// other terminals degrade.
pub(super) const GRADIENT_FROM: (u8, u8, u8) = (0, 195, 255);
pub(super) const GRADIENT_TO: (u8, u8, u8) = (255, 60, 190);

/// How the crossfade gradients render, decided once from the environment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GradientMode {
    /// `NO_COLOR` is set (no-color.org): no fg color — bold text, the knob
    /// glyph, and position carry the meaning.
    NoColor,
    /// No advertised truecolor: a two-tone ANSI cyan/magenta crossfade. The
    /// intro fade is truecolor-only, so it is skipped in this mode.
    Ansi,
    /// `COLORTERM=truecolor|24bit`: the full RGB gradient with intro fade.
    Truecolor,
}

/// Decide the gradient mode once per process. `COLORTERM` is the only widely
/// honored truecolor signal (`crossterm::style::available_color_count` only
/// detects 256-color via `TERM`, never truecolor).
pub(super) fn gradient_mode() -> GradientMode {
    static MODE: OnceLock<GradientMode> = OnceLock::new();
    *MODE.get_or_init(|| {
        // no-color.org: present and non-empty suppresses color.
        let no_color = std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty());
        let truecolor = std::env::var("COLORTERM")
            .is_ok_and(|v| v.eq_ignore_ascii_case("truecolor") || v.eq_ignore_ascii_case("24bit"));
        detect_gradient_mode(no_color, truecolor)
    })
}

pub(super) fn detect_gradient_mode(no_color: bool, truecolor: bool) -> GradientMode {
    if no_color {
        GradientMode::NoColor
    } else if truecolor {
        GradientMode::Truecolor
    } else {
        GradientMode::Ansi
    }
}

/// Color at gradient position `t` (0 = cyan/local end, 1 = magenta/cloud
/// end), faded toward black by `progress` where the terminal supports it.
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
        GradientMode::Truecolor => {
            lerp_rgb(dim(GRADIENT_FROM, progress), dim(GRADIENT_TO, progress), t)
        }
    }
}

/// Interpolate between two RGB endpoints (t in 0..=1).
pub(super) fn lerp_rgb(from: (u8, u8, u8), to: (u8, u8, u8), t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
    Color::Rgb(mix(from.0, to.0), mix(from.1, to.1), mix(from.2, to.2))
}

/// Scale an RGB tuple toward black (0.0 = black, 1.0 = unchanged), used to
/// fade the header gradients in during the intro.
pub(super) fn dim((r, g, b): (u8, u8, u8), f: f32) -> (u8, u8, u8) {
    let f = f.clamp(0.0, 1.0);
    (
        (r as f32 * f) as u8,
        (g as f32 * f) as u8,
        (b as f32 * f) as u8,
    )
}

/// Header title: a crossfade wordmark — `◀ xfade ▶` with `xfade` rendered as
/// a cyan→magenta gradient, one span per character, plus the current tool
/// dimmed after it.
pub(super) fn title_line(
    tool: ToolKind,
    trust: xfade_core::security::TrustState,
    progress: f32,
) -> Line<'static> {
    let mut spans = vec![
        Span::raw(" "),
        Span::styled("◀ ", Style::default().fg(Color::Cyan)),
    ];
    let mode = gradient_mode();
    let word = "xfade";
    let n = word.chars().count();
    for (i, c) in word.chars().enumerate() {
        let t = if n <= 1 {
            0.0
        } else {
            i as f32 / (n - 1) as f32
        };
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

    let (trust_badge, trust_style) = match trust {
        xfade_core::security::TrustState::Guarded => (
            "[GUARDED]",
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        ),
        xfade_core::security::TrustState::Direct => (
            "[DIRECT]",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ),
        xfade_core::security::TrustState::Exposed => (
            "[EXPOSED]",
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        ),
    };
    spans.push(Span::styled(format!(" {trust_badge} "), trust_style));

    Line::from(spans)
}

/// The crossfader header: local ◀───[ ■ ]───▶ cloud, plus a status line with
/// route / latency / token usage for the active provider.
pub(super) fn draw_fader(f: &mut Frame, app: &App, stats: &[StatsRow], area: Rect) {
    let active = app.active_provider();
    let flash = app.flash_until.is_some();
    let progress = app.intro_progress();
    let fader = fader_line(area.width.saturating_sub(2), app.fader_pos, flash, progress);

    let status = match active {
        Some(p) => {
            let route_style = if flash {
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().add_modifier(Modifier::BOLD)
            };
            let mut spans = vec![
                Span::raw("Route: "),
                Span::styled(p.id.clone(), route_style),
                Span::raw("   Latency: "),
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
                spans.push(Span::styled("-", Style::default().fg(Color::DarkGray)));
            }
            let tokens = stats
                .iter()
                .find(|r| r.group == p.id)
                .map(|r| {
                    format_tokens(r.prompt_tokens.saturating_add(r.completion_tokens).max(0) as u64)
                })
                .unwrap_or_else(|| "-".into());
            spans.push(Span::raw(format!("   Tokens({STATS_DAYS}): ")));
            spans.push(Span::raw(tokens));
            Line::from(spans)
        }
        None => Line::from("Route: (none)"),
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .title(title_line(app.tool, app.trust, progress));
    let text = Paragraph::new(vec![tool_tabs(app), fader, status]).block(block);
    f.render_widget(text, area);
}

/// The crossfader track as a cyan→magenta gradient, one span per cell.
pub(super) fn gradient_track(cells: usize, progress: f32) -> Vec<Span<'static>> {
    let mode = gradient_mode();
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

/// The knob rides the gradient track in bold white; a switch flash inverts it.
pub(super) fn knob_style(flash: bool) -> Style {
    let mut style = Style::default()
        .fg(Color::White)
        .add_modifier(Modifier::BOLD);
    if flash {
        style = style.add_modifier(Modifier::REVERSED);
    }
    style
}

/// `local ◀─…─■─…─▶ cloud` with the knob at a continuous `pos` (0.0 = local
/// end, 1.0 = cloud end). The track is a continuous cyan→magenta gradient and
/// the knob sits on top of it, so the whole line reads as a crossfade.
pub(super) fn fader_line(width: u16, pos: f32, flash: bool, progress: f32) -> Line<'static> {
    let label_l = "local ";
    let label_r = " cloud";
    let track = (width as usize).saturating_sub(label_l.len() + label_r.len() + 2);
    let knob = ((pos.clamp(0.0, 1.0)) * track.saturating_sub(1) as f32).round() as usize;

    let mut spans = vec![
        Span::styled(label_l, Style::default().fg(Color::Cyan)),
        Span::raw("◀"),
    ];
    if track == 0 {
        // Keep the knob even when there is no room for a track.
        spans.push(Span::styled("■", knob_style(flash)));
    } else {
        for (i, cell) in gradient_track(track, progress).into_iter().enumerate() {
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
