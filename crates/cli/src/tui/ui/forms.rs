use super::*;

pub(super) fn draw_edit(f: &mut Frame, app: &App, area: Rect) {
    let Some(e) = app.edit.as_ref() else {
        return;
    };
    let key_placeholder = e.api_key.is_empty();
    let cursor = Some(app.text_cursor);
    let supports_model_list = app.tool.supports_model_list();
    let protocol_focus = 2 + usize::from(supports_model_list);
    let api_key_focus = protocol_focus + 1;
    let mut lines = vec![
        input_line(
            "Base URL:",
            e.base_url.clone(),
            e.field == EditField::BaseUrl,
            false,
            false,
            cursor,
        ),
        input_line(
            "Model:",
            e.model.clone(),
            e.field == EditField::Model,
            false,
            false,
            cursor,
        ),
    ];
    if supports_model_list {
        lines.push(models_line(&e.model_list));
    }
    lines.push(choice_line(
        "Protocol:",
        &PROTOCOL_CHOICES[1..],
        &e.protocol,
        e.field == EditField::Protocol,
    ));
    lines.push(input_line(
        "API Key:",
        if key_placeholder {
            "(blank = keep current key)".into()
        } else {
            e.api_key.clone()
        },
        e.field == EditField::ApiKey,
        true,
        key_placeholder,
        cursor,
    ));
    let (focus, hint) = match e.field {
        EditField::BaseUrl => (
            0,
            "blank Base URL = official login   [Tab] next   [Enter] save   [Esc] cancel"
                .to_string(),
        ),
        EditField::Model => {
            let ctrl_l = if supports_model_list {
                " · [Ctrl+L] multi-model list"
            } else {
                ""
            };
            (
                1,
                if e.available_models.is_empty() {
                    format!(
                        "Model override (blank = clear){ctrl_l}   [Tab] next   [Enter] save   [Esc] cancel"
                    )
                } else {
                    format!(
                        "←/→ cycle probed · [Ctrl+P] pick{ctrl_l}   [Tab] next   [Enter] save   [Esc] cancel"
                    )
                },
            )
        }
        EditField::Protocol => (
            protocol_focus,
            "←/→ or Space on Protocol   [Tab] next   [Enter] save   [Esc] cancel".to_string(),
        ),
        EditField::ApiKey => (
            api_key_focus,
            "blank API Key = keep current key   [Tab] next   [Enter] save   [Esc] cancel"
                .to_string(),
        ),
    };
    lines.extend(hint_lines(&hint));
    if e.field == EditField::Model && !e.available_models.is_empty() {
        lines.push(Line::from(Span::styled(
            format!(
                "←/→ cycle {} probed models (or type custom)",
                e.available_models.len()
            ),
            Style::default().fg(Color::Cyan),
        )));
    }
    render_form(
        f,
        area,
        format!(" Edit provider: {} ", e.provider_id),
        lines,
        focus,
    );
}

pub(super) fn draw_input(f: &mut Frame, app: &App, area: Rect) {
    if app.is_adding() {
        draw_add(f, app, area);
    } else if app.is_configuring() {
        draw_config(f, app, area);
    } else if app.is_model_mapping() {
        draw_model_map(f, app, area, f.area().height);
    } else if app.is_routing() {
        draw_routes(f, app, area);
    } else {
        draw_edit(f, app, area);
    }
}

/// Read-only row listing the extra models registered with the tool
/// (`extra.model_list`). Edited in the multi-select overlay (Ctrl+L), so it is
/// never focused itself.
pub(super) fn models_line(models: &[String]) -> Line<'static> {
    let text = if models.is_empty() {
        "(none — Ctrl+L to add)".to_string()
    } else {
        let shown: Vec<&str> = models.iter().take(3).map(String::as_str).collect();
        let suffix = if models.len() > 3 {
            format!(", +{}", models.len() - 3)
        } else {
            String::new()
        };
        format!("[{} selected] {}{}", models.len(), shown.join(", "), suffix)
    };
    Line::from(vec![
        Span::raw(format!("{:<12}", "Models:")),
        Span::styled(text, Style::default().fg(Color::DarkGray)),
    ])
}

/// One form row. `masked` hides a typed secret; `placeholder` marks `value`
/// as hint text (dimmed) rather than something the user typed. `cursor` is the
/// character index of the edit caret into `value`; when `None` the focused row
/// falls back to a trailing `_` (choice rows and placeholders).
pub(super) fn input_line(
    label: &str,
    value: String,
    focused: bool,
    masked: bool,
    placeholder: bool,
    cursor: Option<usize>,
) -> Line<'static> {
    let shown = if masked && !placeholder && !value.is_empty() {
        "*".repeat(value.chars().count())
    } else {
        value
    };
    let style = if placeholder {
        Style::default().fg(Color::DarkGray)
    } else if focused {
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
    };
    let mut spans = vec![Span::raw(format!("{label:<12}"))];
    match cursor.filter(|_| focused && !placeholder) {
        Some(cur) => {
            let count = shown.chars().count();
            let cur = cur.min(count);
            spans.push(Span::styled(
                shown.chars().take(cur).collect::<String>(),
                style,
            ));
            let caret = Style::default().add_modifier(Modifier::REVERSED);
            if cur < count {
                spans.push(Span::styled(
                    shown.chars().skip(cur).take(1).collect::<String>(),
                    caret,
                ));
                spans.push(Span::styled(
                    shown.chars().skip(cur + 1).collect::<String>(),
                    style,
                ));
            } else {
                spans.push(Span::styled(" ", caret));
            }
        }
        None => {
            spans.push(Span::styled(shown, style));
            if focused {
                spans.push(Span::styled("_", Style::default().fg(Color::Cyan)));
            }
        }
    }
    Line::from(spans)
}

/// Render a form, scrolling so the focused row stays visible. Short terminals
/// (the single-pane layout can leave only a few rows) would otherwise clip the
/// field being edited.
/// Rows `line` occupies once word-wrapped to `width` columns (mirrors the
/// greedy wrapping of `Paragraph` with `Wrap`).
pub(super) fn wrapped_rows(line: &Line, width: usize) -> usize {
    if width == 0 {
        return 1;
    }
    let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
    let (mut rows, mut used) = (1usize, 0usize);
    for word in text.split_inclusive(' ') {
        let w = display_width(word);
        // A trailing space may hang past the edge; only the word must fit.
        let trimmed = display_width(word.trim_end_matches(' '));
        if used > 0 && used + trimmed > width {
            rows += 1;
            used = 0;
        }
        if trimmed > width {
            rows += (trimmed - 1) / width;
            used = (trimmed - 1) % width + 1 + (w - trimmed);
        } else {
            used += w;
        }
    }
    rows
}

pub(super) fn render_form(
    f: &mut Frame,
    area: Rect,
    title: String,
    lines: Vec<Line<'static>>,
    focus: usize,
) {
    let inner_height = area.height.saturating_sub(2) as usize;
    let inner_width = area.width.saturating_sub(2) as usize;
    // Rows are counted after wrapping: option lists and hints wrap in narrow
    // panes, so a logical row index would scroll to the wrong place.
    let rows_through_focus: usize = lines
        .iter()
        .take(focus + 1)
        .map(|l| wrapped_rows(l, inner_width))
        .sum();
    let scroll = rows_through_focus.saturating_sub(inner_height) as u16;
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Cyan))
        .title(title);
    f.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false })
            .scroll((scroll, 0)),
        area,
    );
}

/// A fixed-choice row: every valid value is listed, the current one marked
/// `(•)`. If the stored value isn't one of them (hand-edited config), it is
/// appended so the form never hides what is actually saved.
pub(super) fn choice_line(
    label: &str,
    choices: &[(&str, &str)],
    current: &str,
    focused: bool,
) -> Line<'static> {
    let mut spans = vec![Span::raw(format!("{label:<12}"))];
    let known = choices.iter().any(|(v, _)| *v == current);
    let mut push = |selected: bool, text: String| {
        let (mark, style) = match (selected, focused) {
            (true, true) => (
                "(•)",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD | Modifier::REVERSED),
            ),
            (true, false) => ("(•)", Style::default().add_modifier(Modifier::BOLD)),
            (false, _) => ("( )", Style::default().fg(Color::DarkGray)),
        };
        spans.push(Span::styled(format!("{mark} {text}  "), style));
    };
    for (value, shown) in choices {
        push(*value == current, (*shown).to_string());
    }
    if !known {
        push(true, format!("{current} (custom)"));
    }
    Line::from(spans)
}

/// One-line explanation of the focused field, so nobody has to guess what to
/// type. Shown under the form.
pub(super) fn hint_lines(text: &str) -> Vec<Line<'static>> {
    vec![
        Line::from(""),
        Line::from(Span::styled(
            text.to_string(),
            Style::default().fg(Color::DarkGray),
        )),
    ]
}

pub(super) fn draw_add(f: &mut Frame, app: &App, area: Rect) {
    let Some(add) = app.add.as_ref() else {
        return;
    };
    // Blank fields show the default Core will apply, dimmed.
    let (url, url_hint) = match (add.base_url.is_empty(), add.global_base_url.as_deref()) {
        (true, Some(g)) => (format!("(blank = global: {g})"), true),
        (true, None) => ("(required unless Official)".to_string(), true),
        (false, _) => (add.base_url.clone(), false),
    };
    let (model, model_hint) = match (add.model.is_empty(), add.global_model.as_deref()) {
        (true, Some(g)) => (format!("(blank = global: {g})"), true),
        (true, None) => ("(provider default)".to_string(), true),
        (false, _) => (add.model.clone(), false),
    };
    let key_hint = add.api_key.is_empty();
    let cursor = Some(app.text_cursor);
    let supports_model_list = app.tool.supports_model_list();
    let api_key_focus = 3 + usize::from(supports_model_list);
    let protocol_focus = api_key_focus + 1;
    let official_focus = protocol_focus + 1;
    let mut lines = vec![
        input_line(
            "ID:",
            add.id.clone(),
            add.field == AddField::Id,
            false,
            false,
            cursor,
        ),
        input_line(
            "Base URL:",
            url,
            add.field == AddField::BaseUrl,
            false,
            url_hint,
            cursor,
        ),
        input_line(
            "Model:",
            model,
            add.field == AddField::Model,
            false,
            model_hint,
            cursor,
        ),
    ];
    if supports_model_list {
        lines.push(models_line(&add.model_list));
    }
    lines.push(input_line(
        "API Key:",
        if key_hint {
            "(blank = global key)".into()
        } else {
            add.api_key.clone()
        },
        add.field == AddField::ApiKey,
        true,
        key_hint,
        cursor,
    ));
    lines.push(choice_line(
        "Protocol:",
        &PROTOCOL_CHOICES,
        &add.protocol,
        add.field == AddField::Protocol,
    ));
    lines.push(input_line(
        "Official:",
        if add.official { "[x]" } else { "[ ]" }.into(),
        add.field == AddField::Official,
        false,
        false,
        None,
    ));
    let (focus, hint) = match add.field {
        AddField::Id => (0, "Name for this provider, e.g. kimi. Must be new for this tool."),
        AddField::BaseUrl => (
            1,
            "Upstream endpoint, e.g. https://api.moonshot.cn/v1. Blank = global default.",
        ),
        AddField::Model => {
            let hint = if add.available_models.is_empty() {
                if supports_model_list {
                    "Model sent upstream. Blank = global default. [Ctrl+L] multi-model list."
                } else {
                    "Model sent upstream. Blank = global default."
                }
            } else if supports_model_list {
                "←/→ cycle probed · [Ctrl+P] pick · [Ctrl+L] multi-model list. Blank = global default."
            } else {
                "←/→ cycle probed · [Ctrl+P] pick. Blank = global default."
            };
            (2, hint)
        }
        AddField::ApiKey => (
            api_key_focus,
            "Key for this provider. Blank = copy the global API key. Stored in the secrets backend.",
        ),
        AddField::Protocol => (
            protocol_focus,
            "←/→ or Space. How xfade talks to this upstream. auto = chat (messages for anthropic.com).",
        ),
        AddField::Official => (
            official_focus,
            "Space toggles. Official = use the tool's own login; no URL or key is stored.",
        ),
    };
    lines.extend(hint_lines(hint));
    render_form(
        f,
        area,
        format!(" Add provider for {} ", app.tool.as_str()),
        lines,
        focus,
    );
}

pub(super) fn draw_config(f: &mut Frame, app: &App, area: Rect) {
    let Some(config) = app.config_edit.as_ref() else {
        return;
    };
    let key_empty = config.api_key.is_empty();
    let key_text = if !key_empty {
        config.api_key.clone()
    } else if config.api_key_checking {
        "(checking…)".to_string()
    } else if config.api_key_is_set {
        "(set · blank = keep current)".to_string()
    } else {
        "(not set)".to_string()
    };
    let cursor = Some(app.text_cursor);
    let mut lines = vec![
        choice_line(
            "Secrets:",
            &SECRETS_CHOICES,
            &config.secrets,
            config.field == ConfigField::Secrets,
        ),
        input_line(
            "Base URL:",
            config.base_url.clone(),
            config.field == ConfigField::BaseUrl,
            false,
            false,
            cursor,
        ),
        input_line(
            "Model:",
            config.model.clone(),
            config.field == ConfigField::Model,
            false,
            false,
            cursor,
        ),
        choice_line(
            "API:",
            &API_CHOICES,
            &config.api,
            config.field == ConfigField::Api,
        ),
        input_line(
            "TTFT (s):",
            if config.ttft_timeout_secs.is_empty() {
                "90 (default)".to_string()
            } else {
                config.ttft_timeout_secs.clone()
            },
            config.field == ConfigField::TtftTimeout,
            false,
            config.ttft_timeout_secs.is_empty(),
            cursor,
        ),
        input_line(
            "Idle (s):",
            if config.idle_timeout_secs.is_empty() {
                "60 (default)".to_string()
            } else {
                config.idle_timeout_secs.clone()
            },
            config.field == ConfigField::IdleTimeout,
            false,
            config.idle_timeout_secs.is_empty(),
            cursor,
        ),
        input_line(
            "Client Auth:",
            if config.require_client_token {
                "[x] require xfade-local-* token".into()
            } else {
                "[ ] optional on loopback".into()
            },
            config.field == ConfigField::RequireClientToken,
            false,
            false,
            None,
        ),
        input_line(
            "API Key:",
            key_text,
            config.field == ConfigField::ApiKey,
            true,
            key_empty,
            cursor,
        ),
    ];
    let secrets_hint = if config.secrets != config.active_secrets.to_string() {
        "←/→ or Space. Where API keys are stored. Change applies after restart; keys are not migrated."
    } else {
        "←/→ or Space. Where API keys are stored. keyring = OS keychain; file = secrets.json (0600), for servers/SSH."
    };
    let (focus, hint) = match config.field {
        ConfigField::Secrets => (0, secrets_hint),
        ConfigField::BaseUrl => (
            1,
            "Default endpoint copied into new providers that leave Base URL blank.",
        ),
        ConfigField::Model => (
            2,
            "Default model copied into new providers that leave Model blank. [Ctrl+P] pick from list.",
        ),
        ConfigField::Api => (
            3,
            "←/→ or Space. Only Pi, Oh My Pi and OpenClaw use it. Pick anthropic-messages for /v1/messages gateways.",
        ),
        ConfigField::TtftTimeout => (
            4,
            "Proxy Time-To-First-Token timeout in seconds (blank = 90s default; restart daemon to apply).",
        ),
        ConfigField::IdleTimeout => (
            5,
            "Proxy stream chunk idle timeout in seconds (blank = 60s default; restart daemon to apply).",
        ),
        ConfigField::RequireClientToken => (
            6,
            "Space or ←/→ toggles. Rejects loopback requests missing a valid xfade-local-* token (restart daemon).",
        ),
        ConfigField::ApiKey => (
            7,
            "Copied into new providers that leave API Key blank. Not shown after saving.",
        ),
    };
    lines.extend(hint_lines(hint));
    render_form(
        f,
        area,
        " Global defaults · used when creating providers ".to_string(),
        lines,
        focus,
    );
}
