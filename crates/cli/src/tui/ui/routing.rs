use super::*;

pub(super) fn draw_model_map(f: &mut Frame, app: &App, area: Rect) {
    let Some(mm) = app.model_map.as_ref() else {
        return;
    };

    if let Some(tp) = mm.template_picker.as_ref() {
        let tpl = tp.templates.get(tp.template_idx);
        let tpl_name = tpl.map(|t| t.name.as_str()).unwrap_or("-");
        let tpl_desc = tpl.map(|t| t.description.as_str()).unwrap_or("");
        let prov = mm
            .provider_choices
            .get(tp.provider_idx)
            .map(String::as_str)
            .unwrap_or("*");
        let mode_str = if tp.merge {
            "Merge (keep existing)"
        } else {
            "Replace (overwrite all)"
        };
        let mut lines = vec![
            Line::from(vec![
                Span::styled("  Template: ", Style::default().fg(Color::DarkGray)),
                Span::styled(
                    tpl_name,
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("  ({}/{})", tp.template_idx + 1, tp.templates.len()),
                    Style::default().fg(Color::DarkGray),
                ),
            ]),
            Line::from(vec![
                Span::styled("  Provider: ", Style::default().fg(Color::DarkGray)),
                Span::styled(prov, Style::default().fg(Color::Cyan)),
                Span::styled("   Mode: ", Style::default().fg(Color::DarkGray)),
                Span::styled(mode_str, Style::default().fg(Color::Green)),
            ]),
            Line::from(Span::styled(
                format!("  {tpl_desc}"),
                Style::default().fg(Color::DarkGray),
            )),
            Line::from(""),
        ];
        let has_probe_cache = prov != "*"
            && app.model_probes.get(prov).is_some_and(
                |p| matches!(p, crate::tui::app::ModelProbeResult::Models(m) if !m.is_empty()),
            );
        for r in &tp.preview {
            let (src_label, src_color) = match r.match_source {
                xfade_core::model_map_templates::MatchSource::ProbeExact => ("probe", Color::Green),
                xfade_core::model_map_templates::MatchSource::ProbeTier => ("tier", Color::Cyan),
                xfade_core::model_map_templates::MatchSource::Fallback => {
                    ("fallback", Color::DarkGray)
                }
                xfade_core::model_map_templates::MatchSource::Unmatched => {
                    if prov != "*" && !has_probe_cache {
                        ("not probed", Color::Yellow)
                    } else {
                        ("unmatched", Color::Red)
                    }
                }
            };
            let upstream = if r.upstream_model.is_empty() {
                if prov != "*" && !has_probe_cache {
                    "(not probed — press p)"
                } else {
                    "(unmatched)"
                }
            } else {
                r.upstream_model.as_str()
            };
            lines.push(Line::from(vec![
                Span::raw(format!("  {:<26} ->  {:<26} ", r.client_alias, upstream)),
                Span::styled(format!("[{src_label}]"), Style::default().fg(src_color)),
            ]));
        }
        let block = Block::default()
            .borders(Borders::ALL)
            .title(" Model Map · Apply Template ");
        f.render_widget(Paragraph::new(lines).block(block), area);
        return;
    }

    if let Some(pp) = mm.profile_picker.as_ref() {
        let mode_str = if pp.merge { "Merge" } else { "Replace" };
        let mut lines = vec![Line::from(vec![
            Span::styled("  Switch mode: ", Style::default().fg(Color::DarkGray)),
            Span::styled(mode_str, Style::default().fg(Color::Green)),
        ])];
        if let Some(name) = pp.saving_name.as_ref() {
            lines.push(Line::from(""));
            lines.push(input_line("Save as:", name.clone(), true, false, false));
        }
        lines.push(Line::from(""));
        if pp.profiles.is_empty() {
            lines.push(Line::from(Span::styled(
                "  (no saved profiles; press [s] to save current rules)",
                Style::default().fg(Color::DarkGray),
            )));
        } else {
            for (idx, p) in pp.profiles.iter().enumerate() {
                let selected = idx == pp.selected;
                let style = if selected {
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD | Modifier::REVERSED)
                } else {
                    Style::default()
                };
                let mark = if p.is_active { "*" } else { " " };
                let prefix = if selected { "▸" } else { " " };
                let count: usize = p.mappings.values().map(|m| m.len()).sum();
                lines.push(Line::from(Span::styled(
                    format!(
                        "{prefix}{mark} {:<20} ({count} rules)  {}",
                        p.name, p.description
                    ),
                    style,
                )));
            }
        }
        let block = Block::default()
            .borders(Borders::ALL)
            .title(" Model Map · Profiles ");
        f.render_widget(Paragraph::new(lines).block(block), area);
        return;
    }

    if let Some(ex) = mm.explain_overlay.as_ref() {
        let mut lines = vec![
            input_line("Explain model:", ex.query.clone(), true, false, false),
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
        let block = Block::default()
            .borders(Borders::ALL)
            .title(" Route Explain · Live Resolver ");
        f.render_widget(Paragraph::new(lines).block(block), area);
        return;
    }

    if let Some(sg) = mm.suggest_overlay.as_ref() {
        let strat = sg
            .strategies
            .get(sg.strategy_idx)
            .map(|s| s.as_str())
            .unwrap_or("cost_first");
        let mut lines = vec![
            Line::from(vec![
                Span::styled("  Strategy: ", Style::default().fg(Color::DarkGray)),
                Span::styled(
                    strat,
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled("  (Space to switch)", Style::default().fg(Color::DarkGray)),
            ]),
            Line::from(""),
        ];
        if let Some(prev) = sg.preview.as_ref() {
            if let Some(imp) = prev.impact.as_ref() {
                lines.push(Line::from(Span::styled(
                    format!(
                        "  Impact ({}d): {} reqs | unmatched {} -> {} | est ${:.2} -> ${:.2}",
                        imp.window_days,
                        imp.replayed_requests,
                        imp.unmatched_before,
                        imp.unmatched_after,
                        imp.estimated_cost_usd_before,
                        imp.estimated_cost_usd_after
                    ),
                    Style::default().fg(Color::Cyan),
                )));
                lines.push(Line::from(""));
            }
        }
        if let Some(plan) = sg.plan.as_ref() {
            if plan.rationale.is_empty() {
                lines.push(Line::from(Span::styled(
                    "  (no catalog models available; press Esc then c to refresh catalog)",
                    Style::default().fg(Color::Yellow),
                )));
            } else {
                for r in &plan.rationale {
                    lines.push(Line::from(format!(
                        "  * {:<22} ({:.0}%)  {}",
                        r.target,
                        r.confidence * 100.0,
                        r.reason
                    )));
                }
            }
        }
        let block = Block::default()
            .borders(Borders::ALL)
            .title(" L1 Route Suggest · Press Enter to Commit ");
        f.render_widget(Paragraph::new(lines).block(block), area);
        return;
    }

    if let Some(ed) = mm.editing.as_ref() {
        let mut lines = vec![
            input_line(
                "Alias:",
                ed.alias.clone(),
                ed.field == ModelMapField::Alias,
                false,
                false,
            ),
            input_line(
                "Provider:",
                ed.provider_id.clone(),
                ed.field == ModelMapField::Provider,
                false,
                false,
            ),
            input_line(
                "Upstream:",
                ed.upstream_model.clone(),
                ed.field == ModelMapField::UpstreamModel,
                false,
                false,
            ),
        ];
        let (focus, hint) = match ed.field {
            ModelMapField::Alias => (
                0,
                "Client model alias (e.g. sonnet, haiku, opus, or custom name).",
            ),
            ModelMapField::Provider => (
                1,
                "←/→ cycle providers or * (wildcard fallback for unmapped providers).",
            ),
            ModelMapField::UpstreamModel => (
                2,
                if ed.available_models.is_empty() {
                    "Model ID sent upstream (press p in list view to probe models)."
                } else {
                    "←/→ pick from probed models, or type custom upstream model ID."
                },
            ),
        };
        lines.extend(hint_lines(hint));
        render_form(
            f,
            area,
            " Model Map · alias -> provider=upstream ".to_string(),
            lines,
            focus,
        );
        return;
    }

    let merge_badge = if mm.models_merge {
        Span::styled(
            "ON (aggregated /v1/models)",
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled(
            "OFF (first-success passthrough)",
            Style::default().fg(Color::DarkGray),
        )
    };
    let mut lines = vec![Line::from(vec![
        Span::styled("  models-merge: ", Style::default().fg(Color::DarkGray)),
        merge_badge,
    ])];
    if let Some(view) = mm.matrix.as_ref() {
        let unmatched_cnt: u64 = view.recent_unmatched.iter().map(|u| u.count).sum();
        let cat_label = if view.catalog_fetched_at.is_some() {
            "cached"
        } else {
            "none (press c)"
        };
        lines.push(Line::from(Span::styled(
            format!(
                "  7d unmatched: {} | catalog: {} | overrides: {} (redundant: {})",
                unmatched_cnt,
                cat_label,
                view.override_count,
                view.redundant_overrides.len()
            ),
            Style::default().fg(Color::DarkGray),
        )));
        lines.push(Line::from(""));

        if !view.cells.is_empty() {
            let provs: Vec<String> = view.provider_order.iter().take(3).cloned().collect();
            if area.width >= 110 && !provs.is_empty() && view.provider_order.len() <= 3 {
                let mut header = format!("  {:<10}", "TIER");
                for p in &provs {
                    header.push_str(&format!(" {:<28}", p));
                }
                lines.push(Line::from(Span::styled(
                    header,
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                )));
                for tier in xfade_core::model_alias::Tier::ALL {
                    let mut row_str = format!("  {:<10}", tier.as_str());
                    for p in &provs {
                        let cell_txt = view
                            .cells
                            .iter()
                            .find(|c| c.tier == tier && &c.provider_id == p)
                            .map(|c| {
                                let src = match c.source {
                                    xfade_core::model_alias::RouteSource::Manual => "M",
                                    xfade_core::model_alias::RouteSource::Preset => "P",
                                    xfade_core::model_alias::RouteSource::Probe => "R",
                                    xfade_core::model_alias::RouteSource::Ai => "A",
                                };
                                format!("{} [{}]", c.upstream_model, src)
                            })
                            .unwrap_or_else(|| "—".into());
                        row_str.push_str(&format!(" {:<28}", cell_txt));
                    }
                    lines.push(Line::from(row_str));
                }
            } else {
                for tier in xfade_core::model_alias::Tier::ALL {
                    let matching: Vec<_> = view.cells.iter().filter(|c| c.tier == tier).collect();
                    if let Some(first) = matching.first() {
                        let extra = if matching.len() > 1 {
                            format!(" (+{} fallbacks)", matching.len() - 1)
                        } else {
                            String::new()
                        };
                        lines.push(Line::from(format!(
                            "  {:<9} -> {}/{}{}",
                            tier.as_str(),
                            first.provider_id,
                            first.upstream_model,
                            extra
                        )));
                    }
                }
            }
            lines.push(Line::from(""));
        }
    } else {
        lines.push(Line::from(""));
    }
    if mm.rows.is_empty() {
        lines.push(Line::from(Span::styled(
            "  (no model mappings configured; press [a] to add)",
            Style::default().fg(Color::DarkGray),
        )));
    } else {
        for (idx, (alias, prov, upstream)) in mm.rows.iter().enumerate() {
            let selected = idx == mm.selected_row;
            let style = if selected {
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD | Modifier::REVERSED)
            } else {
                Style::default()
            };
            let prefix = if selected { "▸ " } else { "  " };
            lines.push(Line::from(Span::styled(
                format!("{prefix}{alias}  ->  {prov}={upstream}"),
                style,
            )));
        }
    }
    let rule_count = mm.rows.len();
    let rule_label = if rule_count == 1 { "rule" } else { "rules" };
    let block = Block::default()
        .borders(Borders::ALL)
        .title(format!(" Model Map ({rule_count} {rule_label}) "));
    f.render_widget(Paragraph::new(lines).block(block), area);
}

pub(super) fn draw_routes(f: &mut Frame, app: &App, area: Rect) {
    let Some(r) = app.routes_edit.as_ref() else {
        return;
    };

    if r.editing_model {
        if let Some(entry) = r.entries.get(r.selected_row) {
            let mut lines = vec![
                Line::from(vec![
                    Span::raw(format!("{:<12}", "Route:")),
                    Span::styled(
                        entry.provider_id.clone(),
                        Style::default().add_modifier(Modifier::BOLD),
                    ),
                ]),
                input_line("Model:", entry.model.clone(), true, false, false),
            ];
            let hint = if entry.available_models.is_empty() {
                "Fixed upstream model for this route (blank = use provider/mapping default)."
            } else {
                "←/→ pick from probed models, or type custom. Blank = default."
            };
            lines.extend(hint_lines(hint));
            render_form(
                f,
                area,
                format!(" Route Model: {} ", entry.provider_id),
                lines,
                1,
            );
            return;
        }
    }

    let mut lines = vec![
        Line::from(Span::styled(
            format!(
                "  protocol: {}   (Space toggle · +/- reorder · e model)",
                r.target_protocol
            ),
            Style::default().fg(Color::DarkGray),
        )),
        Line::from(""),
    ];
    if r.entries.is_empty() {
        lines.push(Line::from(Span::styled(
            "  (no providers configured for this tool)",
            Style::default().fg(Color::DarkGray),
        )));
    } else {
        for (idx, entry) in r.entries.iter().enumerate() {
            let selected = idx == r.selected_row;
            let mark = if entry.enabled { "[x]" } else { "[ ]" };
            let model_suffix = if entry.model.trim().is_empty() {
                "(default)".to_string()
            } else {
                entry.model.clone()
            };
            let style = if selected {
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD | Modifier::REVERSED)
            } else if entry.enabled {
                Style::default().fg(Color::Green)
            } else {
                Style::default().fg(Color::DarkGray)
            };
            let prefix = if selected { "▸ " } else { "  " };
            lines.push(Line::from(Span::styled(
                format!("{prefix}{mark} {}  ->  {model_suffix}", entry.provider_id),
                style,
            )));
        }
    }
    let enabled_count = r.entries.iter().filter(|e| e.enabled).count();
    let block = Block::default()
        .borders(Borders::ALL)
        .title(format!(" Proxy Routes ({enabled_count} active) "));
    f.render_widget(Paragraph::new(lines).block(block), area);
}
