use super::*;

/// Health color for a measured latency. Single source of truth for tiers —
/// both the status line and the list badges use it, so a given latency always
/// renders the same color everywhere.
pub(super) fn latency_color(ms: u128) -> Color {
    if ms <= 100 {
        Color::Cyan
    } else if ms <= 300 {
        Color::Green
    } else if ms <= 800 {
        Color::Yellow
    } else {
        Color::Red
    }
}

/// Per-row latency badge: ⚡ fast / ● tiered by threshold / ✖ timeout.
pub(super) fn latency_badge(result: &ProbeResult) -> (String, Color) {
    match *result {
        ProbeResult::Ms(ms) => (
            format!("{} {ms}ms", if ms <= 100 { "⚡" } else { "●" }),
            latency_color(ms),
        ),
        ProbeResult::Failed => ("✖ timeout".into(), Color::Red),
    }
}

pub(super) fn draw_list(f: &mut Frame, app: &App, stats: &[StatsRow], area: Rect) {
    let list_focused = !app.is_input_mode() && !app.show_help;
    let border_color = if list_focused {
        Color::Cyan
    } else {
        BORDER_COLOR
    };
    let list_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border_color))
        .title(format!(" Providers ({}) ", app.tool.as_str()));

    if app.providers.is_empty() {
        let lines = vec![
            Line::from(""),
            Line::from(format!(
                "No providers configured for {}.",
                app.tool.as_str()
            )),
            Line::from(""),
            Line::from(vec![
                Span::raw("Press "),
                Span::styled(
                    "[a]",
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(" to add a provider."),
            ]),
        ];
        let p = Paragraph::new(lines)
            .block(list_block)
            .alignment(Alignment::Center)
            .wrap(Wrap { trim: true });
        f.render_widget(p, area);
        return;
    }

    let items: Vec<ListItem> = app
        .providers
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let mark = if p.is_active { "*" } else { " " };
            let base = p.base_url.as_deref().unwrap_or("(official)");
            let mut spans = if area.width >= 55 {
                vec![Span::raw(format!("{mark} {:<12} {:<18} ", p.id, base))]
            } else {
                vec![Span::raw(format!("{mark} {:<13} ", p.id))]
            };
            if area.width >= 48 {
                let (proto_tag, proto_color) = match p.protocol {
                    xfade_core::ProviderProtocol::Messages => ("[msg] ", Color::Magenta),
                    xfade_core::ProviderProtocol::Responses => ("[resp]", Color::Blue),
                    xfade_core::ProviderProtocol::Chat => ("[chat]", Color::DarkGray),
                    xfade_core::ProviderProtocol::Gemini => ("[gem] ", Color::Green),
                };
                spans.push(Span::styled(
                    format!("{proto_tag} "),
                    Style::default().fg(proto_color),
                ));
            }
            if app.probing.contains(p.id.as_str()) {
                spans.push(Span::styled(
                    app.spinner_glyph().to_string(),
                    Style::default().fg(Color::Cyan),
                ));
            } else if let Some(result) = app.probes.get(&p.id) {
                let (badge, color) = latency_badge(result);
                spans.push(Span::styled(badge, Style::default().fg(color)));
            }
            if let Some(row) = stats.iter().find(|r| r.group == p.id && r.requests > 0) {
                let ok = 100.0 * (1.0 - row.errors as f64 / row.requests as f64);
                let color = if ok >= 95.0 {
                    Color::DarkGray
                } else {
                    Color::Red
                };
                spans.push(Span::styled(
                    format!("  {ok:.0}% ok"),
                    Style::default().fg(color),
                ));
            }
            if i == app.selected {
                for span in &mut spans {
                    span.style = span.style.fg(Color::Cyan);
                }
            }
            let line = Line::from(spans);
            let style = if i == app.selected {
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD | Modifier::REVERSED)
            } else if p.is_active {
                Style::default().fg(Color::Green)
            } else {
                Style::default()
            };
            ListItem::new(line).style(style)
        })
        .collect();
    let list = List::new(items).block(list_block);
    let mut state = ListState::default().with_selected(Some(app.selected));
    f.render_stateful_widget(list, area, &mut state);
}

pub(super) fn draw_provider_details(f: &mut Frame, app: &App, area: Rect) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(BORDER_COLOR))
        .title(Line::styled(
            match app.selected_provider() {
                Some(p) => format!(" Provider Details: {} ", p.id),
                None => " Provider Details ".to_string(),
            },
            Style::default()
                .fg(Color::Gray)
                .add_modifier(Modifier::BOLD),
        ));

    let Some(p) = app.selected_provider() else {
        let lines = vec![
            Line::from("Select a provider to inspect its connection."),
            Line::from(""),
            Line::from("Add with [a] or import your tool config with [i]."),
        ];
        f.render_widget(
            Paragraph::new(lines)
                .style(Style::default().fg(Color::DarkGray))
                .wrap(Wrap { trim: true })
                .block(block),
            area,
        );
        return;
    };

    let base_url = p.base_url.as_deref().unwrap_or("(official vendor login)");
    let protocol = match p.protocol {
        xfade_core::ProviderProtocol::Chat => "Chat (OpenAI-compatible)",
        xfade_core::ProviderProtocol::Messages => "Messages (Anthropic)",
        xfade_core::ProviderProtocol::Responses => "Responses (OpenAI v1/responses)",
        xfade_core::ProviderProtocol::Gemini => "Gemini (Google v1beta)",
    };
    let model = p
        .extra
        .get("model")
        .and_then(|v| v.as_str())
        .unwrap_or("(default model)");

    let mut lines = vec![
        Line::from(vec![
            Span::styled("  • Endpoint:   ", Style::default().fg(Color::DarkGray)),
            Span::styled(base_url, Style::default().add_modifier(Modifier::BOLD)),
        ]),
        Line::from(vec![
            Span::styled("  • Protocol:   ", Style::default().fg(Color::DarkGray)),
            Span::styled(protocol, Style::default().fg(Color::Cyan)),
        ]),
        Line::from(vec![
            Span::styled("  • Model:      ", Style::default().fg(Color::DarkGray)),
            Span::styled(model, Style::default().fg(Color::White)),
        ]),
    ];

    let catalog_span = if app.model_probing.contains(&p.id) {
        let spin = SPINNER[app.spinner_tick % SPINNER.len()];
        Span::styled(
            format!("{spin} probing /v1/models…"),
            Style::default().fg(Color::Yellow),
        )
    } else {
        match app.model_probes.get(&p.id) {
            Some(ModelProbeResult::Models(models)) if models.is_empty() => {
                Span::styled("0 models returned", Style::default().fg(Color::DarkGray))
            }
            Some(ModelProbeResult::Models(models)) => {
                let preview: Vec<&str> = models.iter().take(3).map(String::as_str).collect();
                let suffix = if models.len() > 3 { ", …" } else { "" };
                Span::styled(
                    format!("{} models ({}{})", models.len(), preview.join(", "), suffix),
                    Style::default().fg(Color::Green),
                )
            }
            Some(ModelProbeResult::Failed(err)) => {
                Span::styled(format!("failed ({err})"), Style::default().fg(Color::Red))
            }
            None => Span::styled(
                "(press p to probe /v1/models)",
                Style::default().fg(Color::DarkGray),
            ),
        }
    };
    lines.push(Line::from(vec![
        Span::styled("  • Catalog:    ", Style::default().fg(Color::DarkGray)),
        catalog_span,
    ]));

    // Optional slot overrides (e.g. for Claude Code)
    let opus = p.extra.get("opus_model").and_then(|v| v.as_str());
    let sonnet = p.extra.get("sonnet_model").and_then(|v| v.as_str());
    let haiku = p.extra.get("haiku_model").and_then(|v| v.as_str());
    if opus.is_some() || sonnet.is_some() || haiku.is_some() {
        let mut slot_parts = Vec::new();
        if let Some(s) = haiku {
            slot_parts.push(format!("haiku:{s}"));
        }
        if let Some(s) = sonnet {
            slot_parts.push(format!("sonnet:{s}"));
        }
        if let Some(s) = opus {
            slot_parts.push(format!("opus:{s}"));
        }
        lines.push(Line::from(vec![
            Span::styled("  • Slots:      ", Style::default().fg(Color::DarkGray)),
            Span::styled(slot_parts.join(" · "), Style::default().fg(Color::Yellow)),
        ]));
    }

    let status_str = if p.is_active {
        Span::styled(
            "ACTIVE (Serving tool)",
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled("STANDBY", Style::default().fg(Color::DarkGray))
    };
    lines.push(Line::from(vec![
        Span::styled("  • Status:     ", Style::default().fg(Color::DarkGray)),
        status_str,
    ]));

    let backend_label = match app.secrets_backend {
        xfade_core::SecretsBackend::Keyring => "OS Keychain",
        xfade_core::SecretsBackend::File => "Secrets file",
    };
    let key_ref = format!("{backend_label} [ref:{}]", p.key_ref);
    lines.push(Line::from(vec![
        Span::styled("  • Credential: ", Style::default().fg(Color::DarkGray)),
        Span::styled(key_ref, Style::default().fg(Color::DarkGray)),
    ]));

    let paragraph = Paragraph::new(lines).block(block);
    f.render_widget(paragraph, area);
}

pub(super) fn draw_gateway_metrics(f: &mut Frame, app: &App, stats: &[StatsRow], area: Rect) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(BORDER_COLOR))
        .title(Line::styled(
            " Gateway & Traffic Health ",
            Style::default()
                .fg(Color::Gray)
                .add_modifier(Modifier::BOLD),
        ));

    let mut lines = Vec::new();

    // Trust badge line
    let (trust_badge, trust_color) = match app.trust {
        xfade_core::security::TrustState::Guarded => {
            ("GUARDED (Zero raw keys on disk)", Color::Green)
        }
        xfade_core::security::TrustState::Direct => {
            ("DIRECT (Escape hatch enabled)", Color::Yellow)
        }
        xfade_core::security::TrustState::Exposed => {
            ("EXPOSED (Security review needed)", Color::Red)
        }
    };
    lines.push(Line::from(vec![
        Span::styled("  • Security:   ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            trust_badge,
            Style::default()
                .fg(trust_color)
                .add_modifier(Modifier::BOLD),
        ),
    ]));

    let Some(p) = app.selected_provider() else {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "  Traffic appears here after your first gateway request.",
            Style::default().fg(Color::DarkGray),
        )));
        f.render_widget(
            Paragraph::new(lines).wrap(Wrap { trim: true }).block(block),
            area,
        );
        return;
    };
    let maybe_stat = stats.iter().find(|r| r.group == p.id);
    let open_for_tool = app
        .runtime_snapshot
        .as_ref()
        .map(|snap| snap.open_circuits_for_tool(app.tool.as_str()));
    let is_circuit_open = open_for_tool
        .as_ref()
        .is_some_and(|open| open.contains(&p.id));
    let circuit_span = match &open_for_tool {
        Some(_) if is_circuit_open => Span::styled(
            "OPEN (Tripped / Cooling down)",
            Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
        ),
        Some(_) => Span::styled("CLOSED (Healthy)", Style::default().fg(Color::Green)),
        None => Span::styled(
            "Unknown (no live daemon snapshot)",
            Style::default().fg(Color::DarkGray),
        ),
    };

    if let Some(row) = maybe_stat {
        let ok = if row.requests > 0 {
            100.0 * (1.0 - row.errors as f64 / row.requests as f64)
        } else {
            100.0
        };
        let ok_color = if ok >= 95.0 { Color::Green } else { Color::Red };

        let mut req_spans = vec![
            Span::styled("  • Requests:   ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                format!("{} reqs", row.requests),
                Style::default().add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!(" ({ok:.1}% ok)"), Style::default().fg(ok_color)),
        ];
        if is_circuit_open {
            req_spans.push(Span::styled(
                " · CIRCUIT OPEN",
                Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
            ));
        }
        lines.push(Line::from(req_spans));

        lines.push(Line::from(vec![
            Span::styled("  • Latency:    ", Style::default().fg(Color::DarkGray)),
            Span::styled(format!("avg {}ms", row.avg_duration_ms), Style::default()),
            Span::styled(
                format!(
                    " · {} tokens",
                    format_tokens(
                        row.prompt_tokens
                            .saturating_add(row.completion_tokens)
                            .max(0) as u64
                    )
                ),
                Style::default().fg(Color::DarkGray),
            ),
        ]));

        let cost = row.cost_usd_micros as f64 / 1_000_000.0;
        lines.push(Line::from(vec![
            Span::styled("  • Est. Cost:  ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                format!("${cost:.4} (est)"),
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));

        if row.cached_prompt_tokens > 0 || row.cache_write_tokens > 0 {
            let total_in = row
                .prompt_tokens
                .saturating_add(row.cached_prompt_tokens)
                .max(1);
            let hit_pct = 100.0 * (row.cached_prompt_tokens.max(0) as f64 / total_in as f64);
            lines.push(Line::from(vec![
                Span::styled("  • Cache:      ", Style::default().fg(Color::DarkGray)),
                Span::styled(
                    format!(
                        "{} read ({hit_pct:.1}% hit)",
                        format_tokens(row.cached_prompt_tokens.max(0) as u64)
                    ),
                    Style::default().fg(Color::Green),
                ),
                Span::styled(
                    format!(
                        " · {} write",
                        format_tokens(row.cache_write_tokens.max(0) as u64)
                    ),
                    Style::default().fg(Color::DarkGray),
                ),
            ]));
        }

        lines.push(Line::from(vec![
            Span::styled("  • Circuit:    ", Style::default().fg(Color::DarkGray)),
            circuit_span,
        ]));
    } else {
        lines.push(Line::from(vec![
            Span::styled("  • Traffic:    ", Style::default().fg(Color::DarkGray)),
            Span::styled(
                "No proxy calls recorded in last 7d",
                Style::default().fg(Color::DarkGray),
            ),
        ]));
        lines.push(Line::from(vec![
            Span::styled("  • Circuit:    ", Style::default().fg(Color::DarkGray)),
            circuit_span,
        ]));
    }

    let paragraph = Paragraph::new(lines).block(block);
    f.render_widget(paragraph, area);
}
