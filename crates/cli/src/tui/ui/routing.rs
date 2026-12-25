use super::*;

pub(super) fn draw_model_map(f: &mut Frame, app: &App, area: Rect) {
    let Some(mm) = app.model_map.as_ref() else {
        return;
    };

    let rule_count = mm.rows.len();
    let rule_label = if rule_count == 1 { "rule" } else { "rules" };
    let outer = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Cyan))
        .title(format!(
            " Model Map · {} ({rule_count} {rule_label}) ",
            app.tool.as_str()
        ));
    let inner = outer.inner(area);
    f.render_widget(outer, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(1)])
        .split(inner);

    draw_model_map_tab_bar(f, mm, chunks[0]);
    let body = chunks[1];

    draw_model_map_body(f, app, mm, body);

    if mm.actions_menu.is_some() {
        draw_actions_menu_overlay(f, app, area);
    }
}

fn draw_model_map_tab_bar(f: &mut Frame, mm: &crate::tui::app::ModelMapState, area: Rect) {
    let mut left_spans = vec![Span::raw(" ")];
    for (idx, tab) in crate::tui::app::ModelMapTab::ALL.iter().enumerate() {
        if idx > 0 {
            left_spans.push(Span::raw("  "));
        }
        let style = if mm.tab == *tab {
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD | Modifier::REVERSED)
        } else {
            Style::default().fg(Color::DarkGray)
        };
        left_spans.push(Span::styled(format!(" {} ", tab.label()), style));
    }
    let merge_txt = if mm.models_merge {
        "models-merge: ON"
    } else {
        "models-merge: OFF"
    };
    let merge_style = if mm.models_merge {
        Style::default()
            .fg(Color::Green)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::DarkGray)
    };
    let left_w: usize = left_spans.iter().map(|s| display_width(&s.content)).sum();
    let right_w = display_width(merge_txt) + 1;
    let gap = (area.width as usize).saturating_sub(left_w + right_w);
    if gap > 0 {
        left_spans.push(Span::raw(" ".repeat(gap)));
    } else {
        left_spans.push(Span::raw(" "));
    }
    left_spans.push(Span::styled(merge_txt, merge_style));
    f.render_widget(Paragraph::new(Line::from(left_spans)), area);
}

fn draw_actions_menu_overlay(f: &mut Frame, app: &App, area: Rect) {
    let Some(menu) = app.model_map.as_ref().and_then(|mm| mm.actions_menu.as_ref()) else {
        return;
    };
    let items = app.model_map_actions_items();
    let w = area.width.saturating_sub(6).min(52);
    let h = (items.len() as u16 + 4).min(area.height.saturating_sub(2)).max(6);
    let x = area.x + area.width.saturating_sub(w) / 2;
    let y = area.y + area.height.saturating_sub(h) / 2;
    let popup = Rect::new(x, y, w, h);
    let inner_w = w.saturating_sub(4) as usize;

    let mut lines = Vec::new();
    for (idx, (_, label)) in items.iter().enumerate() {
        let sel = idx == menu.selected;
        let prefix = if sel { "▸ " } else { "  " };
        let style = if sel {
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD | Modifier::REVERSED)
        } else {
            Style::default()
        };
        let txt = truncate_display(&format!("{prefix}{label}"), inner_w.max(4));
        lines.push(Line::from(Span::styled(txt, style)));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "  ↑/↓ move · Enter run · Esc/x close",
        Style::default().fg(Color::DarkGray),
    )));

    f.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Cyan))
        .title(" Actions (x) ");
    f.render_widget(Paragraph::new(lines).block(block), popup);
}

fn draw_model_map_body(
    f: &mut Frame,
    app: &App,
    mm: &crate::tui::app::ModelMapState,
    area: Rect,
) {
    let truncate_ellipsis =
        |text: &str, max_cols: usize| -> String { truncate_display(text, max_cols) };

    let inner_h = area.height.saturating_sub(2) as usize;
    let usable_w = area.width.saturating_sub(3) as usize;

    if let Some(tp) = mm.template_picker.as_ref() {
        let tpl = tp.templates.get(tp.template_idx);
        let tpl_name = tpl.map(|t| t.name.as_str()).unwrap_or("-");
        let tpl_desc = tpl.map(|t| t.description.as_str()).unwrap_or("");
        let is_recommended = tpl.and_then(|t| t.client_tool) == Some(app.tool);
        let prov = mm
            .provider_choices
            .get(tp.provider_idx)
            .map(String::as_str)
            .unwrap_or("*");
        let mode_str = if tp.merge {
            "Merge (keep existing)"
        } else {
            "Replace (scoped)"
        };

        let is_probing_prov = if prov == "*" {
            !app.model_probing.is_empty()
        } else {
            app.model_probing.contains(prov)
        };
        let probed_count = if prov == "*" {
            app.model_probes
                .values()
                .filter_map(|p| match p {
                    crate::tui::app::ModelProbeResult::Models(m) => Some(m.len()),
                    _ => None,
                })
                .sum::<usize>()
        } else {
            match app.model_probes.get(prov) {
                Some(crate::tui::app::ModelProbeResult::Models(m)) => m.len(),
                _ => 0,
            }
        };
        let history_count = if prov == "*" {
            mm.history_models.values().map(Vec::len).sum()
        } else {
            mm.history_models.get(prov).map(Vec::len).unwrap_or(0)
        };

        let prov_meta = if prov == "*" {
            if is_probing_prov {
                "Auto-Mix (probing…)".to_string()
            } else if probed_count > 0 {
                format!("Auto-Mix ({probed_count} models)")
            } else {
                "Auto-Mix".to_string()
            }
        } else if is_probing_prov {
            "(probing…)".to_string()
        } else if probed_count > 0 {
            format!("({probed_count} models)")
        } else if history_count > 0 {
            format!("({history_count} from 2xx history)")
        } else {
            "(not probed)".to_string()
        };

        let narrow_hdr = usable_w < 64;
        let tpl_prefix = if narrow_hdr {
            "  Tpl: "
        } else {
            "  Template: "
        };
        let count_str = format!(" ({}/{})", tp.template_idx + 1, tp.templates.len());
        let rec_str = if is_recommended {
            if narrow_hdr {
                " [recommended]"
            } else {
                "  [recommended]"
            }
        } else {
            ""
        };
        let tpl_name_budget = usable_w.saturating_sub(
            display_width(tpl_prefix) + display_width(&count_str) + display_width(rec_str),
        );
        let tpl_name_disp = truncate_ellipsis(tpl_name, tpl_name_budget.max(6));
        let mut title_spans = vec![
            Span::styled(tpl_prefix, Style::default().fg(Color::DarkGray)),
            Span::styled(
                tpl_name_disp,
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(count_str, Style::default().fg(Color::DarkGray)),
        ];
        if is_recommended {
            title_spans.push(Span::styled(rec_str, Style::default().fg(Color::Green)));
        }

        let mode_disp = if narrow_hdr {
            if tp.merge {
                "Merge"
            } else {
                "Replace"
            }
        } else {
            mode_str
        };
        let prov_prefix = if narrow_hdr {
            "  Prov: "
        } else {
            "  Provider: "
        };
        let mode_sep = if narrow_hdr { "  Mode: " } else { "   Mode: " };
        let mut mode_spans = vec![
            Span::styled(prov_prefix, Style::default().fg(Color::DarkGray)),
            Span::styled(prov, Style::default().fg(Color::Cyan)),
            Span::styled(
                format!(" {prov_meta}"),
                Style::default().fg(Color::DarkGray),
            ),
            Span::styled(mode_sep, Style::default().fg(Color::DarkGray)),
            Span::styled(mode_disp, Style::default().fg(Color::Green)),
        ];
        if tp.force_manual {
            mode_spans.push(Span::styled(" +Force", Style::default().fg(Color::Yellow)));
        }

        let focus_hint = if tp.selected_row.is_some() {
            "  [Row Edit] ←/→ model  v/[] provider  x clear  p probe  Tab header"
        } else {
            "  Tip: [p] probe & replace from catalog  [Tab] customize  [Enter] apply"
        };

        let compact = inner_h < 15;
        let mut lines = vec![Line::from(title_spans), Line::from(mode_spans)];
        if compact {
            let line3 = if tp.selected_row.is_some() {
                focus_hint.to_string()
            } else {
                format!(
                    "  {}",
                    truncate_ellipsis(tpl_desc, usable_w.saturating_sub(2))
                )
            };
            lines.push(Line::from(Span::styled(
                line3,
                Style::default().fg(Color::DarkGray),
            )));
        } else {
            lines.push(Line::from(Span::styled(
                format!("  {tpl_desc}"),
                Style::default().fg(Color::DarkGray),
            )));
            lines.push(Line::from(Span::styled(
                focus_hint,
                Style::default().fg(Color::DarkGray),
            )));
            lines.push(Line::from(""));
        }

        // Build Dry-run Diff footer upfront so we can size the scrollable row window cleanly.
        let mut diff_lines: Vec<Line<'static>> = Vec::new();
        if let Some(plan_prev) = tp.plan_preview.as_ref() {
            use xfade_core::router::plan::{CellDiffAction, IssueSeverity};
            let mut added = 0usize;
            let mut updated = 0usize;
            let mut removed = 0usize;
            let mut kept_manual = 0usize;
            for d in &plan_prev.cell_diffs {
                match d.action {
                    CellDiffAction::Add { .. } => added += 1,
                    CellDiffAction::Update { .. } => updated += 1,
                    CellDiffAction::Remove { .. } => removed += 1,
                    CellDiffAction::KeptManual { .. } => kept_manual += 1,
                    CellDiffAction::Unchanged { .. } => {}
                }
            }
            if !compact {
                diff_lines.push(Line::from(""));
            }
            let mut diff_spans = vec![
                Span::styled("  Diff (v2): ", Style::default().fg(Color::DarkGray)),
                Span::styled(format!("+{added} add  "), Style::default().fg(Color::Green)),
                Span::styled(
                    format!("~{updated} upd  "),
                    Style::default().fg(Color::Cyan),
                ),
                Span::styled(format!("-{removed} del"), Style::default().fg(Color::Red)),
            ];
            if plan_prev.override_diffs_count > 0 {
                diff_spans.push(Span::styled(
                    format!("  +{} ovr", plan_prev.override_diffs_count),
                    Style::default().fg(Color::DarkGray),
                ));
            }
            if kept_manual > 0 {
                diff_spans.push(Span::styled(
                    format!("  [{kept_manual} manual kept — press f to force]"),
                    Style::default().fg(Color::Yellow),
                ));
            }
            diff_lines.push(Line::from(diff_spans));

            if !compact {
                if let Some(imp) = plan_prev.impact.as_ref() {
                    if imp.replayed_requests > 0 {
                        diff_lines.push(Line::from(Span::styled(
                            format!(
                                "  Impact ({}d): {} reqs | unmatched {} -> {} | est ${:.2} -> ${:.2}",
                                imp.window_days,
                                imp.replayed_requests,
                                imp.unmatched_before,
                                imp.unmatched_after,
                                imp.estimated_cost_usd_before,
                                imp.estimated_cost_usd_after
                            ),
                            Style::default().fg(Color::DarkGray),
                        )));
                    }
                }
            }
            let max_issues = if compact { 1 } else { 2 };
            for iss in plan_prev.issues.iter().take(max_issues) {
                let color = match iss.severity {
                    IssueSeverity::Error => Color::Red,
                    IssueSeverity::Warning => Color::Yellow,
                };
                diff_lines.push(Line::from(Span::styled(
                    format!("  ! [{}] {}", iss.code, iss.message),
                    Style::default().fg(color),
                )));
            }
        }

        let avail_rows = inner_h
            .saturating_sub(lines.len() + diff_lines.len())
            .max(1);
        let total_rows = tp.preview.len();
        let (win_start, win_end) = if total_rows <= avail_rows {
            (0, total_rows)
        } else {
            let focus = tp.selected_row.unwrap_or(0).min(total_rows - 1);
            let half = avail_rows / 2;
            let mut start = focus.saturating_sub(half);
            if start + avail_rows > total_rows {
                start = total_rows - avail_rows;
            }
            (start, start + avail_rows)
        };

        let format_rule_label =
            |r: &xfade_core::model_map_templates::ResolvedTemplateRule| -> String {
                if narrow_hdr {
                    return r.client_alias.clone();
                }
                match r.role_hint.as_deref() {
                    Some(hint) if !hint.is_empty() => {
                        if r.client_alias.eq_ignore_ascii_case(r.tier.as_str()) {
                            format!("{} ({})", r.tier.as_str(), hint)
                        } else {
                            format!("{} [{}]", r.client_alias, r.tier.as_str())
                        }
                    }
                    _ => r.client_alias.clone(),
                }
            };
        let max_alias = tp
            .preview
            .iter()
            .map(|r| display_width(&format_rule_label(r)))
            .max()
            .unwrap_or(12);
        let badge_w = 12usize;
        let fixed_overhead = 2 + 5 + 1 + badge_w;
        let alias_cap = (usable_w * 2 / 5)
            .clamp(10, 32)
            .min(usable_w.saturating_sub(fixed_overhead + 8).max(8));
        let alias_w = max_alias.clamp(10, alias_cap).min(alias_cap);
        let upstream_w = usable_w
            .saturating_sub(2 + alias_w + 5 + 1 + badge_w)
            .max(8);

        for idx in win_start..win_end {
            let r = &tp.preview[idx];
            let row_probed = app.model_probes.get(&r.provider_id).is_some_and(
                |p| matches!(p, crate::tui::app::ModelProbeResult::Models(m) if !m.is_empty()),
            );
            let row_history = mm
                .history_models
                .get(&r.provider_id)
                .is_some_and(|m| !m.is_empty());
            let row_probing = app.model_probing.contains(&r.provider_id);

            let (src_label, src_color) = match r.match_source {
                xfade_core::model_map_templates::MatchSource::ProbeExact => {
                    if !row_probed && row_history {
                        ("history", Color::Cyan)
                    } else {
                        ("probe", Color::Green)
                    }
                }
                xfade_core::model_map_templates::MatchSource::ProbeTier => {
                    if !row_probed && row_history {
                        ("history", Color::Cyan)
                    } else {
                        ("tier", Color::Cyan)
                    }
                }
                xfade_core::model_map_templates::MatchSource::Fallback => {
                    if row_probing {
                        ("probing…", Color::Yellow)
                    } else {
                        ("preset", Color::Magenta)
                    }
                }
                xfade_core::model_map_templates::MatchSource::Unmatched => {
                    if row_probing {
                        ("probing…", Color::Yellow)
                    } else if r.provider_id != "*" && !row_probed && !row_history {
                        ("not probed", Color::Yellow)
                    } else {
                        ("unmatched", Color::Red)
                    }
                }
            };

            let upstream_raw = if r.upstream_model.is_empty() {
                if row_probing {
                    "(probing /v1/models…)".to_string()
                } else if r.provider_id != "*" && !row_probed && !row_history {
                    "(not probed — press p)".to_string()
                } else {
                    "(unmatched — Tab+←/→ pick)".to_string()
                }
            } else if prov == "*" || r.provider_id != prov {
                format!("{}/{}", r.provider_id, r.upstream_model)
            } else {
                r.upstream_model.clone()
            };

            let alias_label = format_rule_label(r);
            let alias_disp = truncate_ellipsis(&alias_label, alias_w);
            let upstream_disp = truncate_ellipsis(&upstream_raw, upstream_w);
            let is_selected = tp.selected_row == Some(idx);
            let prefix = if is_selected { "▸ " } else { "  " };
            let row_style = if is_selected {
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD | Modifier::REVERSED)
            } else {
                Style::default()
            };

            let alias_padded = pad_right_display(&alias_disp, alias_w);
            let upstream_padded = pad_right_display(&upstream_disp, upstream_w);
            lines.push(Line::from(vec![
                Span::styled(
                    format!("{prefix}{alias_padded} ->  {upstream_padded} "),
                    row_style,
                ),
                Span::styled(format!("[{src_label}]"), Style::default().fg(src_color)),
            ]));
        }

        lines.extend(diff_lines);

        let title = if total_rows > avail_rows {
            format!(
                " Model Map · Apply Template ({}-{}/{total_rows}) ",
                win_start + 1,
                win_end
            )
        } else {
            " Model Map · Apply Template ".to_string()
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(Color::Cyan))
            .title(title);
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
            lines.push(input_line(
                "Save as:",
                name.clone(),
                true,
                false,
                false,
                Some(app.text_cursor),
            ));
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
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(Color::Cyan))
            .title(" Model Map · Profiles ");
        f.render_widget(Paragraph::new(lines).block(block), area);
        return;
    }

    if let Some(ex) = mm.explain_overlay.as_ref() {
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
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(Color::Cyan))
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
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(Color::Cyan))
            .title(" L1 Route Suggest · Press Enter to Commit ");
        f.render_widget(Paragraph::new(lines).block(block), area);
        return;
    }

    if let Some(uf) = mm.unmatched_overlay.as_ref() {
        let mode_str = if uf.as_override {
            "Exact Override (client_model)"
        } else {
            "Tier Matrix Cell (fallback to Override if unknown tier)"
        };
        let mut lines = vec![
            Line::from(vec![
                Span::styled("  Target: ", Style::default().fg(Color::DarkGray)),
                Span::styled(mode_str, Style::default().fg(Color::Green)),
            ]),
            Line::from(Span::styled(
                "  ←/→ model  Tab provider  Space toggle Tier/Override  Enter apply",
                Style::default().fg(Color::DarkGray),
            )),
            Line::from(""),
        ];
        let avail_rows = inner_h.saturating_sub(lines.len()).max(1);
        let total = uf.items.len();
        let (win_start, win_end) = if total <= avail_rows {
            (0, total)
        } else {
            let focus = uf.selected.min(total - 1);
            let mut start = focus.saturating_sub(avail_rows / 2);
            if start + avail_rows > total {
                start = total - avail_rows;
            }
            (start, start + avail_rows)
        };
        for idx in win_start..win_end {
            let it = &uf.items[idx];
            let selected = idx == uf.selected;
            let style = if selected {
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD | Modifier::REVERSED)
            } else {
                Style::default()
            };
            let prefix = if selected { "▸ " } else { "  " };
            let tier_lbl = it.inferred_tier.map(|t| t.as_str()).unwrap_or("override");
            let up = if it.upstream_model.is_empty() {
                "(no catalog model)"
            } else {
                it.upstream_model.as_str()
            };
            let row_txt = format!(
                "{prefix}{} ({}x, {tier_lbl}) -> {}/{up}",
                it.client_model, it.count, it.provider_id
            );
            lines.push(Line::from(Span::styled(
                truncate_ellipsis(&row_txt, usable_w),
                style,
            )));
        }
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(Color::Cyan))
            .title(" Model Map · Fix Unmatched Models ");
        f.render_widget(Paragraph::new(lines).block(block), area);
        return;
    }

    if let Some(ed) = mm.editing.as_ref() {
        let cursor = Some(app.text_cursor);
        let mut lines = vec![
            input_line(
                "Alias:",
                ed.alias.clone(),
                ed.field == ModelMapField::Alias,
                false,
                false,
                cursor,
            ),
            input_line(
                "Provider:",
                ed.provider_id.clone(),
                ed.field == ModelMapField::Provider,
                false,
                false,
                None,
            ),
            input_line(
                "Upstream:",
                ed.upstream_model.clone(),
                ed.field == ModelMapField::UpstreamModel,
                false,
                false,
                cursor,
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
                    "←/→ cycle probed models · [Ctrl+P] pick from list, or type custom upstream model ID."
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

    draw_rules_tab(f, mm, area);
}

fn tier_display_label(tier: xfade_core::model_alias::Tier) -> &'static str {
    match tier {
        xfade_core::model_alias::Tier::Flagship => "opus/flagship",
        xfade_core::model_alias::Tier::Balanced => "sonnet/balanced",
        xfade_core::model_alias::Tier::Fast => "haiku/fast",
        xfade_core::model_alias::Tier::Aux => "aux",
    }
}

fn matrix_cell_text(
    view: Option<&xfade_core::router::plan::RoutingMatrixView>,
    tier: xfade_core::model_alias::Tier,
    provider_id: &str,
) -> (String, Option<&'static str>) {
    let Some(cell) = view.and_then(|v| {
        v.cells
            .iter()
            .find(|c| c.tier == tier && c.provider_id == provider_id)
    }) else {
        return ("(empty)".to_string(), None);
    };
    let src = match cell.source {
        xfade_core::model_alias::RouteSource::Manual => "M",
        xfade_core::model_alias::RouteSource::Preset => "P",
        xfade_core::model_alias::RouteSource::Probe => "R",
        xfade_core::model_alias::RouteSource::Ai => "A",
    };
    (cell.upstream_model.clone(), Some(src))
}

fn draw_rules_tab(f: &mut Frame, mm: &crate::tui::app::ModelMapState, area: Rect) {
    use crate::tui::app::RulesCursor;
    let width = area.width as usize;
    let mut lines: Vec<Line<'static>> = Vec::new();

    if let Some(view) = mm.matrix.as_ref() {
        let unmatched_cnt: u64 = view.recent_unmatched.iter().map(|u| u.count).sum();
        if unmatched_cnt > 0 {
            let banner = truncate_display(
                &format!(
                    " ⚠ 7d unmatched: {unmatched_cnt} ({} models — [f] fix) · overrides: {} (redundant: {})",
                    view.recent_unmatched.len(),
                    view.override_count,
                    view.redundant_overrides.len()
                ),
                width,
            );
            lines.push(Line::from(Span::styled(
                banner,
                Style::default().fg(Color::Yellow),
            )));
        } else {
            let cat_label = if view.catalog_fetched_at.is_some() {
                "cached"
            } else if !mm.history_models.is_empty() {
                "2xx history"
            } else {
                "none"
            };
            lines.push(Line::from(Span::styled(
                truncate_display(
                    &format!(
                        "  7d unmatched: 0 · catalog: {cat_label} · overrides: {} (redundant: {})",
                        view.override_count,
                        view.redundant_overrides.len()
                    ),
                    width,
                ),
                Style::default().fg(Color::DarkGray),
            )));
        }
        lines.push(Line::from(""));
    }

    let provs = &mm.matrix_providers;
    if provs.is_empty() {
        lines.push(Line::from(Span::styled(
            "  (no concrete providers configured; press Esc and add one)",
            Style::default().fg(Color::DarkGray),
        )));
    } else if area.width >= 88 {
        const MAX_COLS: usize = 4;
        let offset = mm
            .matrix_col_offset
            .min(provs.len().saturating_sub(MAX_COLS));
        let end = (offset + MAX_COLS).min(provs.len());
        let visible = &provs[offset..end];
        let has_left = offset > 0;
        let has_right = end < provs.len();

        let tier_col_w = 17usize;
        let avail_for_cols = width.saturating_sub(2 + tier_col_w + 4);
        let col_w = (avail_for_cols / visible.len().max(1)).clamp(14, 34);

        let mut hdr_spans = vec![Span::styled(
            format!("  {}", pad_right_display("TIER", tier_col_w)),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )];
        hdr_spans.push(Span::styled(
            if has_left { "‹ " } else { "  " },
            Style::default().fg(Color::Yellow),
        ));
        for p in visible {
            let lbl = pad_right_display(&truncate_display(p, col_w.saturating_sub(1)), col_w);
            hdr_spans.push(Span::styled(
                lbl,
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        if has_right {
            hdr_spans.push(Span::styled("›", Style::default().fg(Color::Yellow)));
        }
        lines.push(Line::from(hdr_spans));

        for (t_idx, tier) in xfade_core::model_alias::Tier::ALL.iter().enumerate() {
            let mut row_spans = vec![Span::styled(
                format!("  {}", pad_right_display(tier_display_label(*tier), tier_col_w)),
                Style::default().add_modifier(Modifier::BOLD),
            )];
            row_spans.push(Span::raw("  "));
            for (v_idx, pid) in visible.iter().enumerate() {
                let abs_p_idx = offset + v_idx;
                let selected = mm.rules_cursor
                    == RulesCursor::Matrix {
                        tier_idx: t_idx,
                        provider_idx: abs_p_idx,
                    };
                let (model, src) = matrix_cell_text(mm.matrix.as_ref(), *tier, pid);
                let tag = src.map(|s| format!(" [{s}]")).unwrap_or_default();
                let budget = col_w.saturating_sub(display_width(&tag) + 1).max(4);
                let cell_raw = format!("{}{}", truncate_display(&model, budget), tag);
                let cell_padded = pad_right_display(&cell_raw, col_w);
                let style = if selected {
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD | Modifier::REVERSED)
                } else if src.is_none() {
                    Style::default().fg(Color::DarkGray)
                } else {
                    Style::default()
                };
                row_spans.push(Span::styled(cell_padded, style));
            }
            lines.push(Line::from(row_spans));
        }
    } else {
        // Narrow (< 88 cols): compact grouped-by-tier navigable list.
        let sel_prov_idx = match mm.rules_cursor {
            RulesCursor::Matrix { provider_idx, .. } => provider_idx.min(provs.len() - 1),
            RulesCursor::Override(_) => mm.matrix_col_offset.min(provs.len() - 1),
        };
        let active_pid = &provs[sel_prov_idx];
        lines.push(Line::from(Span::styled(
            truncate_display(
                &format!(
                    "  TIER MATRIX  (prov {}/{}: {}  ←/→ switch)",
                    sel_prov_idx + 1,
                    provs.len(),
                    active_pid
                ),
                width,
            ),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )));
        for (t_idx, tier) in xfade_core::model_alias::Tier::ALL.iter().enumerate() {
            let selected = mm.rules_cursor
                == RulesCursor::Matrix {
                    tier_idx: t_idx,
                    provider_idx: sel_prov_idx,
                };
            let (model, src) = matrix_cell_text(mm.matrix.as_ref(), *tier, active_pid);
            let tag = src.map(|s| format!(" [{s}]")).unwrap_or_default();
            let prefix = if selected { "▸ " } else { "  " };
            let txt = truncate_display(
                &format!("{prefix}{:<15} → {model}{tag}", tier.as_str()),
                width,
            );
            let style = if selected {
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD | Modifier::REVERSED)
            } else if src.is_none() {
                Style::default().fg(Color::DarkGray)
            } else {
                Style::default()
            };
            lines.push(Line::from(Span::styled(txt, style)));
        }
    }

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "  OVERRIDES (legacy exact / * — [a] add, [Enter] pick, [d] delete)",
        Style::default().fg(Color::DarkGray),
    )));
    if mm.rows.is_empty() {
        lines.push(Line::from(Span::styled(
            "  (no overrides configured; press [a] to add)",
            Style::default().fg(Color::DarkGray),
        )));
    } else {
        for (idx, (alias, prov, upstream)) in mm.rows.iter().enumerate() {
            let selected = mm.rules_cursor == RulesCursor::Override(idx);
            let style = if selected {
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD | Modifier::REVERSED)
            } else {
                Style::default()
            };
            let prefix = if selected { "▸ " } else { "  " };
            let row_txt =
                truncate_display(&format!("{prefix}{alias}  ->  {prov}={upstream}"), width);
            lines.push(Line::from(Span::styled(row_txt, style)));
        }
    }

    f.render_widget(Paragraph::new(lines), area);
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
                input_line(
                    "Model:",
                    entry.model.clone(),
                    true,
                    false,
                    false,
                    Some(app.text_cursor),
                ),
            ];
            let hint = if entry.available_models.is_empty() {
                "Fixed upstream model for this route (blank = use provider/mapping default)."
            } else {
                "←/→ cycle probed models · [Ctrl+P] pick from list, or type custom. Blank = default."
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
                    .fg(Color::Cyan)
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
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Cyan))
        .title(format!(" Proxy Routes ({enabled_count} active) "));
    f.render_widget(Paragraph::new(lines).block(block), area);
}
