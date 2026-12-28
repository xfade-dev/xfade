use super::*;
use crate::tui::app::{App, FADER_CLOUD, FADER_LOCAL, SPINNER};
use ratatui::backend::TestBackend;
use ratatui::Terminal;
use std::sync::Arc;
use xfade_core::store::secrets::FileStore;
use xfade_core::{Core, Provider, ToolKind};

fn isolated_color_test(name: &str, env: &[(&str, &str)], check: impl FnOnce()) {
    if std::env::var("XFADE_TUI_COLOR_TEST").as_deref() == Ok(name) {
        check();
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &format!("tui::ui::tests::{name}"), "--nocapture"])
        .env_remove("COLORTERM")
        .env_remove("NO_COLOR")
        .env_remove("WT_SESSION")
        .env("TERM", "xterm")
        .env("XFADE_TUI_COLOR_TEST", name)
        .envs(env.iter().copied())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn visual_windows_terminal_without_colorterm_uses_rgb() {
    isolated_color_test(
        "visual_windows_terminal_without_colorterm_uses_rgb",
        &[("WT_SESSION", "test-session")],
        || assert_eq!(gradient_mode(), GradientMode::Truecolor),
    );
}

#[test]
fn visual_no_color_covers_the_entire_frame() {
    isolated_color_test(
        "visual_no_color_covers_the_entire_frame",
        &[("NO_COLOR", "1"), ("COLORTERM", "truecolor")],
        || {
            let dir = tempfile::tempdir().unwrap();
            let core = test_core(&dir);
            let mut app = App::new(ToolKind::ClaudeCode, &core);
            for screen in 0..4 {
                app.show_help = screen == 1;
                if screen == 2 {
                    app.start_add(&core);
                }
                let (width, height) = if screen == 3 { (29, 12) } else { (100, 28) };
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                terminal.draw(|f| draw(f, &app, &[])).unwrap();
                assert!(
                    terminal
                        .backend()
                        .buffer()
                        .content()
                        .iter()
                        .all(|cell| cell.fg == Color::Reset && cell.bg == Color::Reset),
                    "screen {screen} leaked foreground/background colors"
                );
            }
        },
    );
}

#[test]
fn visual_256_color_terminal_has_intermediate_steps() {
    let spans = gradient_track(80, 1.0, GradientMode::Indexed256);
    let mut colors = Vec::new();
    for span in spans {
        assert!(matches!(span.style.fg, Some(Color::Indexed(_))));
        if !colors.contains(&span.style.fg) {
            colors.push(span.style.fg);
        }
    }
    assert!(
        colors.len() >= 6,
        "256-color gradient needs genuine intermediate colors"
    );
}

#[test]
fn visual_footer_keys_use_one_accent() {
    let line = keycap_line(&[("a", "add"), ("e", "edit"), ("q", "quit")]);
    let keys: Vec<_> = line
        .spans
        .iter()
        .filter(|s| ["a", "e", "q"].contains(&s.content.as_ref()))
        .collect();
    assert_eq!(keys.len(), 3);
    assert!(keys
        .windows(2)
        .all(|pair| pair[0].style.fg == pair[1].style.fg));
}

#[test]
fn visual_wrapped_footer_preserves_operation_messages() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.message = Some("Operation failed".into());
    for width in [30, 60, 80] {
        for height in [1, 3] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal.draw(|f| draw_footer(f, &app, f.area())).unwrap();
            assert!(buffer_text(&terminal).contains("Operation failed"));
        }
    }
}

#[test]
fn visual_no_color_retains_choice_focus() {
    for focused in [false, true] {
        let line = forms::choice_line("Secrets", &SECRETS_CHOICES, "file", focused);
        let mut terminal = Terminal::new(TestBackend::new(80, 1)).unwrap();
        terminal
            .draw(|f| {
                f.render_widget(Paragraph::new(line.clone()), f.area());
                apply_theme(f.buffer_mut(), GradientMode::NoColor);
            })
            .unwrap();
        let selected = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .find(|cell| cell.symbol() == "•")
            .unwrap();
        assert_eq!(selected.fg, Color::Reset);
        assert_eq!(selected.bg, Color::Reset);
        assert_eq!(selected.modifier.contains(Modifier::REVERSED), focused);
    }
}

#[test]
fn visual_narrow_tabs_keep_every_selected_tool_visible() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    for tool in ToolKind::ALL {
        let app = App::new(tool, &core);
        let line = tool_tabs(&app, 28);
        assert!(line.width() <= 28);
        assert!(line
            .spans
            .iter()
            .any(|span| span.content.trim() == tool.as_str()
                && span.style.add_modifier.contains(Modifier::REVERSED)));
    }
}

#[test]
fn visual_wide_fader_does_not_stretch_decoration() {
    let line = fader_line(160, 0.5, false, 1.0, GradientMode::Truecolor);
    assert!(line.width() <= 80);
    assert!(line.spans.iter().any(|span| span.content == "■"));
}

#[test]
fn visual_intro_gradient_remains_visible() {
    let Color::Rgb(r, g, b) = gradient_color(GradientMode::Truecolor, 0.5, 0.0) else {
        panic!("RGB mode must emit an RGB color");
    };
    assert!(
        r.max(g).max(b) >= 96,
        "intro must not hide the brand track in black"
    );
}

#[test]
fn visual_empty_dashboard_shows_security_and_next_action() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let app = App::new(ToolKind::ClaudeCode, &core);
    let mut terminal = Terminal::new(TestBackend::new(120, 32)).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    assert!(
        text.contains("Security:"),
        "health panel should retain actual trust state"
    );
    assert!(
        !text.contains("No provider selected."),
        "empty panels need distinct useful guidance"
    );
}

#[test]
fn visual_basic_colors_preserve_trust_and_brand_hues() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    for (trust, label, expected) in [
        (
            xfade_core::security::TrustState::Guarded,
            "GUARDED",
            Color::LightGreen,
        ),
        (
            xfade_core::security::TrustState::Direct,
            "DIRECT",
            Color::LightYellow,
        ),
        (
            xfade_core::security::TrustState::Exposed,
            "EXPOSED",
            Color::LightRed,
        ),
    ] {
        app.trust = trust;
        let mut terminal = Terminal::new(TestBackend::new(120, 32)).unwrap();
        terminal
            .draw(|f| draw_with_theme(f, &app, &[], GradientMode::Ansi))
            .unwrap();
        let cells = terminal.backend().buffer().content();
        let badge = cells
            .windows(label.len())
            .find(|cells| cells.iter().map(|c| c.symbol()).collect::<String>() == label)
            .unwrap();
        assert_eq!(badge[0].fg, expected);
        let cloud = cells
            .windows(5)
            .find(|cells| cells.iter().map(|c| c.symbol()).collect::<String>() == "cloud")
            .unwrap();
        assert_eq!(cloud[0].fg, Color::LightMagenta);
    }
}

#[test]
fn visual_secondary_titles_are_brighter_than_borders() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let app = App::new(ToolKind::ClaudeCode, &core);
    let mut terminal = Terminal::new(TestBackend::new(120, 32)).unwrap();
    terminal
        .draw(|f| draw_with_theme(f, &app, &[], GradientMode::Truecolor))
        .unwrap();
    let title = terminal
        .backend()
        .buffer()
        .content()
        .windows(7)
        .find(|cells| cells.iter().map(|c| c.symbol()).collect::<String>() == "Gateway")
        .unwrap();
    assert_eq!(title[0].fg, Color::Rgb(203, 213, 225));
    assert_ne!(title[0].fg, BORDER_COLOR);
}

#[test]
fn visual_selected_provider_has_one_focus_color() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new(
            "selected-provider",
            ToolKind::ClaudeCode,
            Some("https://example.invalid/v1".into()),
        ),
        Some("test-key"),
    )
    .unwrap();
    let app = App::new(ToolKind::ClaudeCode, &core);
    let stats = vec![StatsRow {
        group: "selected-provider".into(),
        requests: 2,
        ..Default::default()
    }];
    let mut terminal = Terminal::new(TestBackend::new(160, 40)).unwrap();
    terminal
        .draw(|f| draw_with_theme(f, &app, &stats, GradientMode::Truecolor))
        .unwrap();
    let row = terminal
        .backend()
        .buffer()
        .content()
        .chunks(160)
        .find(|row| {
            row.iter()
                .map(|c| c.symbol())
                .collect::<String>()
                .contains("selected-provider")
                && row.iter().any(|c| c.modifier.contains(Modifier::REVERSED))
        })
        .unwrap();
    let selected: Vec<_> = row
        .iter()
        .filter(|c| c.modifier.contains(Modifier::REVERSED))
        .collect();
    assert!(selected
        .iter()
        .all(|cell| cell.fg == Color::Rgb(56, 189, 248)));
    assert!(!row
        .iter()
        .map(|c| c.symbol())
        .collect::<String>()
        .contains("* selected-provider"));
}

#[test]
fn visual_profiles_cover_responsive_screens_without_color_leaks() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new(
            "中文-provider-with-a-long-name",
            ToolKind::ClaudeCode,
            Some("https://example.invalid/v1".into()),
        ),
        Some("test-key"),
    )
    .unwrap();
    for mode in [
        GradientMode::Truecolor,
        GradientMode::Indexed256,
        GradientMode::Ansi,
        GradientMode::NoColor,
    ] {
        for (width, height) in [(30, 13), (60, 20), (80, 15), (80, 24), (120, 32), (160, 40)] {
            for screen in 0..9 {
                let mut app = App::new(ToolKind::ClaudeCode, &core);
                match screen {
                    1 => app.show_help = true,
                    2 => app.start_add(&core),
                    3 => app.start_config(&core),
                    4 => app.start_routes(&core),
                    5 => app.start_model_map(&core),
                    6 => {
                        app.start_model_map(&core);
                        app.model_map_switch_tab(&core, crate::tui::app::ModelMapTab::Templates);
                    }
                    7 => {
                        app.start_model_map(&core);
                        app.model_map_switch_tab(&core, crate::tui::app::ModelMapTab::Profiles);
                    }
                    8 => {
                        app.start_model_map(&core);
                        app.model_map_open_actions();
                    }
                    _ => {}
                }
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                terminal
                    .draw(|f| draw_with_theme(f, &app, &[], mode))
                    .unwrap();
                for cell in terminal.backend().buffer().content() {
                    for color in [cell.fg, cell.bg] {
                        match mode {
                            GradientMode::NoColor => assert_eq!(color, Color::Reset),
                            GradientMode::Indexed256 => {
                                assert!(matches!(color, Color::Reset | Color::Indexed(_)))
                            }
                            GradientMode::Ansi => {
                                assert!(!matches!(color, Color::Rgb(..) | Color::Indexed(_)))
                            }
                            GradientMode::Truecolor => {}
                        }
                    }
                }
            }
        }
    }
}

fn test_core(dir: &tempfile::TempDir) -> Core {
    std::env::set_var("XFADE_TEST_SKIP_SPAWN", "1");
    let home = dir.path().join("home");
    let data = dir.path().join("data");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    Core::with_paths(
        &home,
        &data,
        Arc::new(FileStore::new(data.join("secrets.json"))),
    )
    .unwrap()
}

fn buffer_text(t: &Terminal<TestBackend>) -> String {
    let b = t.backend().buffer().clone();
    b.content().iter().map(|c| c.symbol()).collect()
}

#[test]
fn test_compact_terminal_degrades_to_single_pane() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new("glm", ToolKind::ClaudeCode, Some("http://gw:3000".into())),
        Some("sk-test"),
    )
    .unwrap();
    let app = App::new(ToolKind::ClaudeCode, &core);

    let backend = TestBackend::new(60, 20); // Width 60 < 70
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    assert!(
        !text.contains("Provider Details:"),
        "should not render right pane in narrow mode:\n{text}"
    );
    assert!(
        text.contains("Providers (claude)"),
        "should render list:\n{text}"
    );
}

#[test]
fn test_dual_pane_degrades_when_short_height() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new("glm", ToolKind::ClaudeCode, Some("http://gw:3000".into())),
        Some("sk-test"),
    )
    .unwrap();
    let app = App::new(ToolKind::ClaudeCode, &core);

    let backend = TestBackend::new(80, 15); // Width 80 >= 70, but Height 15 < 18
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    assert!(
        !text.contains("Provider Details:"),
        "should degrade vertically to single pane:\n{text}"
    );
    assert!(
        text.contains("Providers (claude)"),
        "should render list:\n{text}"
    );
}

#[test]
fn test_empty_provider_list_renders_clear_message() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let app = App::new(ToolKind::ClaudeCode, &core); // No providers added

    let backend = TestBackend::new(80, 20);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    assert!(
        text.contains("No providers configured for"),
        "empty msg:\n{text}"
    );
    assert!(
        text.contains("Press [a] to add a provider"),
        "actionable instructions:\n{text}"
    );
}

#[test]
fn test_token_saturation_large_numbers() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let p = Provider::new("sat", ToolKind::ClaudeCode, Some("http://sat:3000".into()));
    core.add_provider(p, Some("sk-sat")).unwrap();
    core.use_provider(ToolKind::ClaudeCode, "sat", true)
        .unwrap();
    let app = App::new(ToolKind::ClaudeCode, &core);

    let stats = vec![StatsRow {
        group: "sat".into(),
        requests: 1,
        prompt_tokens: i64::MAX - 10,
        completion_tokens: 100, // Would overflow i64 without saturating_add
        cost_usd_micros: 1000,
        errors: 0,
        avg_duration_ms: 10,
        ..Default::default()
    }];

    let backend = TestBackend::new(100, 25);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &stats)).unwrap();
    let text = buffer_text(&terminal);
    assert!(
        text.contains("Tokens(7d):"),
        "header tokens present:\n{text}"
    );
}

#[test]
fn test_dual_pane_renders_details_and_metrics_when_wide() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let mut p = Provider::new(
        "deepseek",
        ToolKind::ClaudeCode,
        Some("https://api.deepseek.com/v1".into()),
    );
    p.protocol = xfade_core::ProviderProtocol::Chat;
    p.extra = serde_json::json!({"model": "deepseek-chat"});
    core.add_provider(p, Some("sk-secret")).unwrap();
    core.use_provider(ToolKind::ClaudeCode, "deepseek", true)
        .unwrap();

    let app = App::new(ToolKind::ClaudeCode, &core);
    let stats = vec![StatsRow {
        group: "deepseek".into(),
        requests: 50,
        prompt_tokens: 10_000,
        completion_tokens: 2_000,
        cost_usd_micros: 35_000, // $0.035
        errors: 0,
        avg_duration_ms: 220,
        ..Default::default()
    }];

    let backend = TestBackend::new(100, 25);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &stats)).unwrap();
    let text = buffer_text(&terminal);
    assert!(
        text.contains("Provider Details: deepseek"),
        "details title:\n{text}"
    );
    assert!(
        text.contains("https://api.deepseek.com/v1"),
        "endpoint:\n{text}"
    );
    assert!(text.contains("Chat"), "protocol:\n{text}");
    assert!(
        text.contains("Gateway & Traffic Health"),
        "metrics title:\n{text}"
    );
    assert!(text.contains("$0.0350"), "estimated cost:\n{text}");
}

#[test]
fn fader_header_shows_route_and_knob_on_cloud_side_for_remote() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new(
            "glmcc",
            ToolKind::ClaudeCode,
            Some("http://gw.example:3000".into()),
        ),
        Some("sk-test"),
    )
    .unwrap();
    core.use_provider(ToolKind::ClaudeCode, "glmcc", true)
        .unwrap();
    let app = App::new(ToolKind::ClaudeCode, &core);

    let backend = TestBackend::new(80, 20);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    assert!(text.contains("local"), "fader label missing:\n{text}");
    assert!(text.contains("cloud"), "fader label missing:\n{text}");
    assert!(text.contains('■'), "fader knob missing:\n{text}");
    assert!(
        text.contains("Route: glmcc"),
        "status line missing:\n{text}"
    );
}

#[test]
fn fader_knob_moves_toward_local_end_as_pos_decreases() {
    let local = fader_line(60, FADER_LOCAL, false, 1.0, GradientMode::Truecolor);
    let cloud = fader_line(60, FADER_CLOUD, false, 1.0, GradientMode::Truecolor);
    let pos = |l: &Line| {
        l.spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect::<String>()
            .find('■')
            .unwrap()
    };
    assert!(pos(&local) < pos(&cloud));
    let mid = fader_line(60, 0.5, false, 1.0, GradientMode::Truecolor);
    assert!(pos(&local) < pos(&mid) && pos(&mid) < pos(&cloud));
}

#[test]
fn fader_knob_is_white_and_inverts_on_flash() {
    let knob_style = |l: &Line| {
        l.spans
            .iter()
            .find(|s| s.content.as_ref() == "■")
            .unwrap()
            .style
    };
    // The track now carries the side via a gradient plus the knob's
    // position; the knob itself is always white and inverts on flash.
    assert_eq!(
        knob_style(&fader_line(
            60,
            FADER_LOCAL,
            false,
            1.0,
            GradientMode::Truecolor
        ))
        .fg,
        Some(Color::White)
    );
    assert_eq!(
        knob_style(&fader_line(
            60,
            FADER_CLOUD,
            false,
            1.0,
            GradientMode::Truecolor
        ))
        .fg,
        Some(Color::White)
    );
    let flashed = knob_style(&fader_line(60, 0.5, true, 1.0, GradientMode::Truecolor));
    assert_eq!(flashed.fg, Some(Color::White));
    assert!(
        flashed.add_modifier.contains(Modifier::REVERSED),
        "flash must invert the knob"
    );
}

#[test]
fn gradient_lerps_between_endpoints() {
    assert_eq!(
        lerp_rgb(GRADIENT_FROM, GRADIENT_TO, 0.0),
        Color::Rgb(0, 195, 255)
    );
    assert_eq!(
        lerp_rgb(GRADIENT_FROM, GRADIENT_TO, 1.0),
        Color::Rgb(255, 60, 190)
    );
    assert_eq!(
        lerp_rgb((0, 0, 0), (200, 200, 200), 0.5),
        Color::Rgb(100, 100, 100)
    );
}

#[test]
fn gradient_mode_detection_follows_env_rules() {
    assert_eq!(
        detect_gradient_mode(true, true, u16::MAX),
        GradientMode::NoColor
    );
    assert_eq!(
        detect_gradient_mode(true, false, 256),
        GradientMode::NoColor
    );
    assert_eq!(
        detect_gradient_mode(false, true, 8),
        GradientMode::Truecolor
    );
    assert_eq!(
        detect_gradient_mode(false, false, u16::MAX),
        GradientMode::Truecolor
    );
    assert_eq!(
        detect_gradient_mode(false, false, 256),
        GradientMode::Indexed256
    );
    assert_eq!(detect_gradient_mode(false, false, 8), GradientMode::Ansi);
}

#[test]
fn gradient_color_degrades_gracefully() {
    // NoColor: terminal default fg — meaning carried by bold + glyphs.
    assert_eq!(
        gradient_color(GradientMode::NoColor, 0.0, 1.0),
        Color::Reset
    );
    // Ansi: two-tone crossfade between the label colors.
    assert_eq!(gradient_color(GradientMode::Ansi, 0.0, 1.0), Color::Cyan);
    assert_eq!(gradient_color(GradientMode::Ansi, 0.5, 1.0), Color::Magenta);
    // The intro retains a visible base color.
    assert_eq!(
        gradient_color(GradientMode::Truecolor, 0.0, 1.0),
        lerp_rgb(GRADIENT_FROM, GRADIENT_TO, 0.0)
    );
    assert_eq!(
        gradient_color(GradientMode::Truecolor, 1.0, 0.0),
        lerp_rgb(dim(GRADIENT_FROM, 0.65), dim(GRADIENT_TO, 0.65), 1.0)
    );
}

#[test]
fn fader_line_survives_degenerate_widths() {
    // Track goes to zero below the label+borders width; the knob must
    // still render and nothing may panic.
    for width in [0u16, 5, 10, 11] {
        let line = fader_line(width, 0.5, false, 1.0, GradientMode::Truecolor);
        let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(
            text.contains('■'),
            "width {width} must keep the knob: {text}"
        );
    }
}

#[test]
fn status_line_shows_spinner_while_probing_active_provider() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new("glm", ToolKind::ClaudeCode, Some("http://gw:3000".into())),
        Some("sk-test"),
    )
    .unwrap();
    core.use_provider(ToolKind::ClaudeCode, "glm", true)
        .unwrap();
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.probing.insert("glm".to_string());

    let backend = TestBackend::new(80, 20);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    assert!(
        SPINNER.iter().any(|g| text.contains(*g)),
        "spinner glyph must render while probing:\n{text}"
    );
    assert!(!text.contains("Latency: -"), "no dead dash:\n{text}");
}

#[test]
fn tab_bar_shows_visible_tools_and_the_add_entry() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new("glm", ToolKind::ClaudeCode, Some("http://gw:3000".into())),
        Some("sk-test"),
    )
    .unwrap();
    let app = App::new(ToolKind::ClaudeCode, &core);

    let backend = TestBackend::new(100, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    // The default home screen lists two tools plus the way to add more.
    assert!(text.contains(" claude "), "claude tab missing:\n{text}");
    assert!(text.contains(" codex "), "codex tab missing:\n{text}");
    assert!(text.contains(" +"), "add entry missing:\n{text}");
    for hidden in [
        ToolKind::OpenCode,
        ToolKind::Pi,
        ToolKind::OhMyPi,
        ToolKind::Aider,
        ToolKind::Cline,
        ToolKind::Hermes,
        ToolKind::OpenClaw,
        ToolKind::Agy,
    ] {
        assert!(
            !text.contains(&format!(" {} ", hidden.as_str())),
            "tab for {} should be hidden:\n{text}",
            hidden.as_str()
        );
    }
    assert!(text.contains("T tools"), "footer hint missing:\n{text}");
}

#[test]
fn latency_badge_tiers_and_timeout() {
    assert_eq!(latency_badge(&ProbeResult::Ms(12)).0, "⚡ 12ms");
    assert_eq!(latency_badge(&ProbeResult::Ms(12)).1, Color::Cyan);
    assert_eq!(latency_badge(&ProbeResult::Ms(201)).0, "● 201ms");
    assert_eq!(latency_badge(&ProbeResult::Ms(201)).1, Color::Green);
    assert_eq!(latency_badge(&ProbeResult::Ms(600)).1, Color::Yellow);
    assert_eq!(latency_badge(&ProbeResult::Ms(1500)).1, Color::Red);
    assert_eq!(latency_badge(&ProbeResult::Failed).0, "✖ timeout");
    assert_eq!(latency_badge(&ProbeResult::Failed).1, Color::Red);
}

#[test]
fn list_rows_show_badge_and_success_rate() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new("glm", ToolKind::ClaudeCode, Some("http://gw:3000".into())),
        Some("sk-test"),
    )
    .unwrap();
    core.use_provider(ToolKind::ClaudeCode, "glm", true)
        .unwrap();
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.probes.insert("glm".into(), ProbeResult::Ms(12));
    let stats = vec![StatsRow {
        group: "glm".into(),
        requests: 100,
        prompt_tokens: 0,
        completion_tokens: 0,
        cost_usd_micros: 0,
        errors: 2,
        avg_duration_ms: 150,
        ..Default::default()
    }];

    let backend = TestBackend::new(100, 20);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &stats)).unwrap();
    let text = buffer_text(&terminal);
    // ⚡ is a wide (2-column) glyph, so assert the parts separately.
    assert!(text.contains('⚡'), "badge glyph missing:\n{text}");
    assert!(text.contains("12ms"), "badge latency missing:\n{text}");
    assert!(text.contains("98% ok"), "success rate missing:\n{text}");
}

#[test]
fn edit_mode_shows_fields_and_masks_api_key() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let mut p = Provider::new("glm", ToolKind::ClaudeCode, Some("http://gw:3000".into()));
    p.extra = serde_json::json!({"model": "glm-4.6"});
    core.add_provider(p, None).unwrap();
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_edit();
    app.edit_next_field(); // -> Model
    app.edit_next_field(); // -> Protocol
    app.edit_next_field(); // -> ApiKey
    for c in "secret".chars() {
        app.edit_char(c);
    }

    let backend = TestBackend::new(80, 20);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    assert!(text.contains("Edit provider: glm"), "edit title:\n{text}");
    assert!(text.contains("http://gw:3000"), "base url:\n{text}");
    assert!(text.contains("glm-4.6"), "model:\n{text}");
    assert!(text.contains("******"), "masked key:\n{text}");
    assert!(!text.contains("secret"), "api key must not render in clear");
}

#[test]
fn add_mode_renders_cli_synced_provider_fields() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_add(&core);

    let backend = TestBackend::new(100, 25);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    assert!(text.contains("Add provider for claude"), "{text}");
    assert!(text.contains("Protocol:"), "{text}");
    assert!(text.contains("Official:"), "{text}");
    assert!(text.contains("blank = global key"), "{text}");
}

#[test]
fn add_mode_shows_global_defaults_as_placeholders() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.update_config(None, Some("https://g.example"), Some("g-model"), None)
        .unwrap();
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_add(&core);

    let backend = TestBackend::new(100, 25);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    assert!(text.contains("blank = global: https://g.example"), "{text}");
    assert!(text.contains("blank = global: g-model"), "{text}");
}

#[test]
fn form_scrolls_to_keep_focused_field_visible_in_short_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_add(&core);
    for _ in 0..5 {
        app.edit_next_field(); // -> Official, the 6th row
    }
    // Minimum height leaves only a few rows for the form.
    let backend = TestBackend::new(60, MIN_HEIGHT);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    assert!(text.contains("Official:"), "focused row clipped:\n{text}");
}

#[test]
fn wrapped_rows_counts_word_wrap() {
    let line = Line::from("aaaa bbbb cccc");
    assert_eq!(wrapped_rows(&line, 20), 1);
    assert_eq!(wrapped_rows(&line, 9), 2);
    assert_eq!(wrapped_rows(&line, 4), 3);
    assert_eq!(wrapped_rows(&line, 0), 1);
    assert_eq!(wrapped_rows(&Line::from("abcdefghij"), 4), 3);
}

#[test]
fn focused_field_stays_visible_when_option_rows_wrap() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_config(&core);
    while app.config_edit.as_ref().unwrap().field != ConfigField::ApiKey {
        app.edit_next_field(); // -> API Key, the last field
    }
    // Narrow + short: the Secrets/API option rows wrap here.
    let backend = TestBackend::new(40, 14);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    assert!(text.contains("API Key:"), "focused row clipped:\n{text}");
}

#[test]
fn footer_hints_fit_in_80_columns() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let app = App::new(ToolKind::ClaudeCode, &core);
    let backend = TestBackend::new(80, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    assert!(text.contains("q quit"), "footer truncated:\n{text}");
}

#[test]
fn global_form_lists_every_secrets_and_api_option() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_config(&core);

    let backend = TestBackend::new(120, 30);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    for option in [
        "keyring",
        "file",
        "default",
        "openai-completions",
        "anthropic-messages",
    ] {
        assert!(text.contains(option), "option {option} missing:\n{text}");
    }
    assert!(text.contains("(•) keyring"), "selection marker:\n{text}");
    // Focus starts on Secrets, so its explanation is on screen.
    assert!(text.contains("OS keychain"), "secrets hint:\n{text}");
}

#[test]
fn global_form_explains_api_field_when_focused() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_config(&core);
    for _ in 0..3 {
        app.edit_next_field();
    }
    let backend = TestBackend::new(120, 30);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    assert!(text.contains("Only Pi, Oh My Pi and OpenClaw"), "{text}");
}

#[test]
fn add_form_lists_protocol_options_and_hints_focus() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_add(&core);
    for _ in 0..4 {
        app.edit_next_field(); // -> Protocol
    }
    let backend = TestBackend::new(120, 30);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    for option in ["auto", "chat", "messages", "responses"] {
        assert!(text.contains(option), "option {option} missing:\n{text}");
    }
    assert!(text.contains("How xfade talks to this upstream"), "{text}");
}

#[test]
fn global_config_mode_labels_values_as_creation_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_config(&core);

    let backend = TestBackend::new(100, 25);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    assert!(text.contains("Global defaults"), "{text}");
    assert!(text.contains("used when creating providers"), "{text}");
    assert!(text.contains("Secrets:"), "{text}");
}

#[test]
fn format_tokens_compacts_large_counts() {
    assert_eq!(format_tokens(999), "999");
    assert_eq!(format_tokens(1_234), "1.2k");
    assert_eq!(format_tokens(2_500_000), "2.5M");
}

#[test]
fn too_small_terminal_shows_guard_message() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new("glm", ToolKind::ClaudeCode, Some("http://gw:3000".into())),
        Some("sk-test"),
    )
    .unwrap();
    let app = App::new(ToolKind::ClaudeCode, &core);

    let backend = TestBackend::new(MIN_WIDTH - 1, MIN_HEIGHT - 1);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    assert!(
        text.contains("terminal too small"),
        "guard message missing:\n{text}"
    );
}

#[test]
fn header_title_renders_crossfade_wordmark() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new("glm", ToolKind::ClaudeCode, Some("http://gw:3000".into())),
        Some("sk-test"),
    )
    .unwrap();
    let app = App::new(ToolKind::ClaudeCode, &core);

    let backend = TestBackend::new(80, 20);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    assert!(
        text.contains("◀ xfade ▶"),
        "crossfade wordmark missing in title:\n{text}"
    );
}

#[test]
fn selected_row_uses_reverse_video() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new("a", ToolKind::ClaudeCode, Some("http://x".into())),
        Some("sk-test"),
    )
    .unwrap();
    core.add_provider(
        Provider::new("b", ToolKind::ClaudeCode, Some("http://y".into())),
        Some("sk-test"),
    )
    .unwrap();
    let app = App::new(ToolKind::ClaudeCode, &core);

    let backend = TestBackend::new(80, 20);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let buffer = terminal.backend().buffer().clone();
    let reversed = buffer
        .content()
        .iter()
        .filter(|c| c.modifier.contains(Modifier::REVERSED))
        .count();
    assert!(
        reversed > 0,
        "selected row must render reverse-video; no REVERSED cell found"
    );
}

#[test]
fn provider_details_shows_probed_model_catalog_and_spinner() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new("glm", ToolKind::ClaudeCode, Some("http://gw:3000".into())),
        Some("sk-test"),
    )
    .unwrap();
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.model_probes.insert(
        "glm".into(),
        ModelProbeResult::Models(vec!["glm-4".into(), "glm-4-air".into()]),
    );

    let backend = TestBackend::new(90, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    assert!(text.contains("2 models (glm-4, glm-4-air)"));

    app.model_probing.insert("glm".into());
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    assert!(text.contains("probing /v1/models"));
}

#[test]
fn model_map_view_renders_rules_and_merge_toggle() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new("glm", ToolKind::ClaudeCode, Some("http://gw:3000".into())),
        Some("sk-test"),
    )
    .unwrap();
    core.db()
        .set_model_mappings_batch("sonnet", &[("glm".into(), "glm-4".into())])
        .unwrap();
    core.db().set_models_merge_enabled(true).unwrap();

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);

    let backend = TestBackend::new(90, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    assert!(text.contains("Model Map · claude (1 rule)"), "got:\n{text}");
    assert!(text.contains("models-merge: ON"), "got:\n{text}");
    assert!(text.contains("sonnet  ->  glm=glm-4"), "got:\n{text}");

    app.model_map_open_template();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let tpl_text = buffer_text(&terminal);
    assert!(tpl_text.contains("Provider:"), "got:\n{tpl_text}");
    assert!(
        tpl_text.contains("Claude Code Best Practice"),
        "got:\n{tpl_text}"
    );
}

#[test]
fn routes_view_renders_active_routes_and_models() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new("glm", ToolKind::ClaudeCode, Some("http://gw:3000".into())),
        Some("sk-test"),
    )
    .unwrap();
    let mut rm = std::collections::BTreeMap::new();
    rm.insert("glm".to_string(), "glm-4-plus".to_string());
    core.db()
        .set_routes_with_models(&["glm".to_string()], None, "chat", &rm)
        .unwrap();

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_routes(&core);

    let backend = TestBackend::new(90, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    assert!(text.contains("Proxy Routes (1 active)"));
    assert!(text.contains("[x] glm  ->  glm-4-plus"));
}

#[test]
fn help_overlay_renders_shortcuts() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.show_help = true;

    let backend = TestBackend::new(90, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    assert!(text.contains("Keyboard Shortcuts (?)"));
    assert!(text.contains("1-9, ←/→, h/l"));
    assert!(text.contains("Global config (incl. TTFT)"));
}

#[test]
fn gateway_metrics_displays_cache_hit_rate() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new(
            "devops",
            ToolKind::ClaudeCode,
            Some("http://gw:3000".into()),
        ),
        Some("sk-test"),
    )
    .unwrap();
    let app = App::new(ToolKind::ClaudeCode, &core);
    let stats = vec![StatsRow {
        group: "devops".into(),
        requests: 2,
        prompt_tokens: 2_000,
        completion_tokens: 300,
        cached_prompt_tokens: 8_000,
        cache_write_tokens: 500,
        cost_usd_micros: 12_000,
        errors: 0,
        avg_duration_ms: 450,
    }];

    let backend = TestBackend::new(100, 25);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &stats)).unwrap();
    let text = buffer_text(&terminal);
    assert!(
        text.contains("8.0k read (80.0% hit)"),
        "cache read:\n{text}"
    );
    assert!(text.contains("500 write"), "cache write:\n{text}");
}

#[test]
fn model_map_template_long_alias_recommended_and_diff_fit_in_90x24() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new("agy-gw", ToolKind::Agy, Some("http://gw:3000".into())),
        Some("sk-agy"),
    )
    .unwrap();
    core.db()
        .upsert_provider_catalog_batch(
            "agy-gw",
            &[
                "gemini-3.1-pro-high".into(),
                "gemini-3.1-flash-lite-preview".into(),
                "claude-sonnet-4-6".into(),
            ],
        )
        .unwrap();

    let mut app = App::new(ToolKind::Agy, &core);
    app.start_model_map(&core);
    app.model_map_open_template();
    app.model_map_template_refresh_plan(&core);

    let backend = TestBackend::new(90, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    assert!(
        text.contains("★ recommended") || text.contains("★"),
        "missing badge:\n{text}"
    );
    assert!(text.contains("Diff (v2):"), "missing diff summary:\n{text}");
    assert!(
        text.contains("[probe]") || text.contains("[tier]"),
        "missing probe/tier source badge:\n{text}"
    );

    // Cycle to 4-rule cost-saver template and focus the last row in short height -> scroll + Diff stay visible
    let cs_idx = app
        .model_map
        .as_ref()
        .unwrap()
        .template_picker
        .as_ref()
        .unwrap()
        .templates
        .iter()
        .position(|t| t.id == "cost-saver")
        .unwrap();
    {
        let tp = app
            .model_map
            .as_mut()
            .unwrap()
            .template_picker
            .as_mut()
            .unwrap();
        tp.template_idx = cs_idx;
    }
    app.model_map_template_refresh_preview();
    app.model_map_template_refresh_plan(&core);
    app.model_map_template_toggle_focus();
    for _ in 0..3 {
        app.model_map_template_row_step(true);
    }

    let short_backend = TestBackend::new(90, 17);
    let mut short_terminal = Terminal::new(short_backend).unwrap();
    short_terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let cs_text = buffer_text(&short_terminal);
    assert!(
        cs_text.contains("Diff (v2):"),
        "Diff must remain visible on short terminal:\n{cs_text}"
    );
    assert!(
        cs_text.contains("▸"),
        "focused row must remain visible in scroll window:\n{cs_text}"
    );
}

#[test]
fn model_map_unmatched_banner_and_fix_overlay_render_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new("glm", ToolKind::ClaudeCode, Some("http://gw:3000".into())),
        Some("sk-test"),
    )
    .unwrap();
    core.db()
        .upsert_provider_catalog_batch("glm", &["glm-4.6".into()])
        .unwrap();
    core.db()
        .insert_request_log(&xfade_core::store::db::RequestLog {
            ts: "2099-01-01T00:00:00Z".to_string(),
            endpoint: "/v1/messages".into(),
            model: Some("weird-model-x".into()),
            provider_id: "glm".into(),
            tool: "claude".into(),
            status: 400,
            prompt_tokens: 0,
            completion_tokens: 0,
            cached_prompt_tokens: 0,
            cache_write_tokens: 0,
            duration_ms: 40,
            error: Some("unmatched".into()),
            session_id: None,
            cost_usd_micros: 0,
            route_match_status: Some("unmatched".into()),
            matched_tier: None,
            match_layer: None,
        })
        .unwrap();

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);

    let backend = TestBackend::new(90, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    assert!(
        text.contains("1 (1 models — [f] fix)"),
        "expected actionable unmatched banner:\n{text}"
    );

    app.model_map_open_unmatched_fix(&core);
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let fix_text = buffer_text(&terminal);
    assert!(fix_text.contains("Model Map · Fix Unmatched Models"));
    assert!(fix_text.contains("weird-model-x"));
}

#[test]
fn model_map_footer_fits_in_80_columns() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new("glm", ToolKind::ClaudeCode, Some("http://gw:3000".into())),
        Some("sk-test"),
    )
    .unwrap();
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);

    let backend = TestBackend::new(80, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let mm_text = buffer_text(&terminal);
    assert!(
        mm_text.contains("Esc back"),
        "Model Map footer truncated at 80 cols:\n{mm_text}"
    );

    app.model_map_open_template();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let tp_text = buffer_text(&terminal);
    assert!(
        tp_text.contains("Esc back"),
        "Template Picker footer truncated at 80 cols:\n{tp_text}"
    );
}

#[test]
fn dashboard_reflects_secrets_backend_and_real_circuit_state() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.update_config(Some("file"), None, None, None).unwrap();
    core.add_provider(
        Provider::new("p1", ToolKind::ClaudeCode, Some("http://gw:3000".into())),
        Some("sk-test"),
    )
    .unwrap();

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    let backend = TestBackend::new(100, 25);
    let mut terminal = Terminal::new(backend).unwrap();

    // Without a daemon snapshot, never show hardcoded "CLOSED (Healthy / Standby)" or "OS Keychain".
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text_no_snap = buffer_text(&terminal);
    assert!(
        text_no_snap.contains("Secrets file"),
        "expected file secrets backend label:\n{text_no_snap}"
    );
    assert!(
        !text_no_snap.contains("OS Keychain"),
        "should not hardcode OS Keychain when file backend is active:\n{text_no_snap}"
    );
    assert!(
        !text_no_snap.contains("CLOSED (Healthy / Standby)"),
        "should not hardcode CLOSED circuit without daemon snapshot:\n{text_no_snap}"
    );

    // A tripped circuit on another tool (`codex/p1`) must not mark Claude's `p1` as OPEN.
    let mut other_tool_open = std::collections::HashSet::new();
    other_tool_open.insert("codex/p1".to_string());
    app.runtime_snapshot = Some(xfade_core::service::RuntimeSnapshot {
        open_circuit_keys: other_tool_open,
    });
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text_other_tool = buffer_text(&terminal);
    assert!(
        text_other_tool.contains("CLOSED (Healthy)"),
        "codex/p1 must not trip claude/p1:\n{text_other_tool}"
    );

    // With `claude/p1` open in the daemon snapshot, render OPEN state.
    let mut open = std::collections::HashSet::new();
    open.insert("claude/p1".to_string());
    app.runtime_snapshot = Some(xfade_core::service::RuntimeSnapshot {
        open_circuit_keys: open,
    });
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text_open = buffer_text(&terminal);
    assert!(
        text_open.contains("OPEN"),
        "expected OPEN circuit badge when tripped:\n{text_open}"
    );
}

#[test]
fn help_and_backups_overlay_render_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.show_help = true;

    let backend = TestBackend::new(90, 26);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let help_text = buffer_text(&terminal);
    assert!(
        help_text.contains("direct")
            && help_text.contains("Import")
            && help_text.contains("Backup"),
        "expected help overlay to document D/i/b shortcuts:\n{help_text}"
    );

    app.show_help = false;
    app.backups_picker = Some(crate::tui::app::BackupPickerState {
        items: vec![std::path::PathBuf::from(
            "/tmp/settings.json.20261211-010203",
        )],
        selected: 0,
        confirm_restore: false,
    });
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let backup_text = buffer_text(&terminal);
    assert!(
        backup_text.contains("settings.json.20261211-010203"),
        "expected backup filename in overlay:\n{backup_text}"
    );
}

#[test]
fn list_scrolls_to_keep_selected_provider_visible() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    for i in 0..20 {
        core.add_provider(
            Provider::new(
                format!("prov-{i:02}"),
                ToolKind::ClaudeCode,
                Some(format!("https://p{i}.example/v1")),
            ),
            Some("sk-test"),
        )
        .unwrap();
    }
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.last();
    assert_eq!(app.selected, 19);

    let backend = TestBackend::new(80, 15);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    assert!(
        text.contains("prov-19"),
        "expected scrolled list to keep last selected item visible:\n{text}"
    );
}

#[test]
fn edit_form_scrolls_to_keep_focused_field_visible_in_short_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new("kimi", ToolKind::ClaudeCode, Some("https://gw/v1".into())),
        Some("sk-test"),
    )
    .unwrap();
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_edit();
    app.edit_next_field(); // Model
    app.edit_next_field(); // Protocol
    app.edit_next_field(); // ApiKey

    let backend = TestBackend::new(80, 14);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    assert!(
        text.contains("API Key:"),
        "expected focused API Key row to remain visible in short terminal:\n{text}"
    );
}

#[test]
fn cjk_wrapped_rows_and_truncate_respect_display_width() {
    let line = Line::from("中文测试宽字符");
    assert_eq!(super::forms::wrapped_rows(&line, 8), 2);
    let truncated = super::truncate_display("中文测试宽字符", 7);
    assert!(
        unicode_width::UnicodeWidthStr::width(truncated.as_str()) <= 7,
        "truncated width exceeded 7: {truncated}"
    );
    assert!(truncated.ends_with('…'));
}

#[test]
fn help_overlay_adapts_to_active_screen_and_scrolls() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_routes(&core);
    app.show_help = true;

    let backend = TestBackend::new(80, 18);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let routes_help = buffer_text(&terminal);
    assert!(
        routes_help.contains("Routes"),
        "expected context-sensitive Routes help:\n{routes_help}"
    );
}

#[test]
fn model_picker_overlay_lists_candidates_and_filter() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new("kimi", ToolKind::ClaudeCode, Some("https://gw/v1".into())),
        Some("sk-test"),
    )
    .unwrap();
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.model_probes.insert(
        "kimi".into(),
        crate::tui::app::ModelProbeResult::Models(vec![
            "kimi-k2.5".into(),
            "kimi-k2-thinking".into(),
        ]),
    );
    app.start_edit();
    app.edit_next_field(); // Model
    assert!(app.open_model_picker(&core));

    let backend = TestBackend::new(100, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    assert!(text.contains("Select model · kimi"), "title:\n{text}");
    assert!(text.contains("Filter:"), "filter box:\n{text}");
    assert!(text.contains("kimi-k2.5"), "candidate:\n{text}");
    assert!(text.contains("probed"), "source label:\n{text}");
}

#[test]
fn model_picker_overlay_shows_custom_row_when_nothing_matches() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new("kimi", ToolKind::ClaudeCode, Some("https://gw/v1".into())),
        Some("sk-test"),
    )
    .unwrap();
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.model_probes.insert(
        "kimi".into(),
        crate::tui::app::ModelProbeResult::Models(vec!["kimi-k2.5".into()]),
    );
    app.start_edit();
    app.edit_next_field(); // Model
    app.open_model_picker(&core);
    for c in "glm-4.6".chars() {
        app.model_picker_char(c);
    }

    let backend = TestBackend::new(100, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    assert!(text.contains("Use custom: glm-4.6"), "custom row:\n{text}");
}

#[test]
fn model_picker_overlay_explains_empty_catalog() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new("kimi", ToolKind::ClaudeCode, Some("https://gw/v1".into())),
        Some("sk-test"),
    )
    .unwrap();
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_edit();
    app.edit_next_field(); // Model
    assert!(app.open_model_picker(&core));

    let backend = TestBackend::new(100, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    assert!(text.contains("no catalog yet"), "empty hint:\n{text}");
}

#[test]
fn test_model_list_overlay_shows_ticks_and_hints() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new("glm", ToolKind::Pi, Some("http://gw:3000".into())),
        Some("sk-test"),
    )
    .unwrap();
    let mut app = App::new(ToolKind::Pi, &core);
    app.model_probes.insert(
        "glm".into(),
        crate::tui::app::ModelProbeResult::Models(vec!["glm-4".into(), "glm-4-air".into()]),
    );
    app.start_edit();
    assert!(app.open_model_list(&core));
    app.model_list_toggle();

    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    assert!(text.contains("Models · glm"), "overlay title:\n{text}");
    assert!(text.contains("[x] glm-4"), "ticked row:\n{text}");
    assert!(text.contains("[ ] glm-4-air"), "unticked row:\n{text}");
    assert!(text.contains("Space toggle"), "footer hint:\n{text}");
    // The bottom bar must describe the overlay, not the form underneath it.
    assert!(
        text.contains("Esc cancel"),
        "overlay keycaps in footer:\n{text}"
    );
    assert!(!text.contains("Enter save"), "form keycaps leaked:\n{text}");
    assert!(!text.contains("Esc back"), "form keycaps leaked:\n{text}");
}

#[test]
fn single_model_tools_hide_model_list_row_and_ctrl_l_hint() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    for (tool, hide) in [
        (ToolKind::ClaudeCode, true),
        (ToolKind::Codex, true),
        (ToolKind::Aider, true),
        (ToolKind::Hermes, true),
        (ToolKind::Pi, false),
        (ToolKind::OpenCode, false),
        (ToolKind::OhMyPi, false),
        (ToolKind::Cline, false),
        (ToolKind::OpenClaw, false),
        (ToolKind::Agy, false),
    ] {
        core.add_provider(
            Provider::new("p", tool, Some("http://gw:3000".into())),
            Some("sk-test"),
        )
        .unwrap();
        for probed in [false, true] {
            for adding in [false, true] {
                let mut app = App::new(tool, &core);
                if probed {
                    app.model_probes.insert(
                        "p".into(),
                        crate::tui::app::ModelProbeResult::Models(vec!["m1".into()]),
                    );
                }
                if adding {
                    app.start_add(&core);
                    app.add.as_mut().unwrap().field = AddField::Model;
                } else {
                    app.start_edit();
                    app.edit.as_mut().unwrap().field = EditField::Model;
                }
                let mut terminal = Terminal::new(TestBackend::new(160, 40)).unwrap();
                terminal.draw(|f| draw(f, &app, &[])).unwrap();
                let text = buffer_text(&terminal);
                assert_eq!(
                    text.contains("Models:"),
                    !hide,
                    "{tool}, adding={adding}, probed={probed}:\n{text}"
                );
                assert_eq!(
                    text.contains("[Ctrl+L] multi-model list"),
                    !hide,
                    "model field hint for {tool}, adding={adding}, probed={probed}:\n{text}"
                );
                assert_eq!(
                    text.contains("[Ctrl+P] pick"),
                    probed,
                    "probed model hint for {tool}, adding={adding}, probed={probed}:\n{text}"
                );
            }
        }
    }
}

#[test]
fn tool_picker_renders_fully_at_80x22_and_scrolls_at_min_size() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.open_tool_picker(&core);

    for (w, h) in [(80, 24), (80, 22)] {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal.draw(|f| draw(f, &app, &[])).unwrap();
        let text = buffer_text(&terminal);
        assert!(
            text.contains("Which agent tools get a tab?"),
            "prompt missing at {w}x{h}:\n{text}"
        );
        for tool in ToolKind::ALL {
            assert!(
                text.contains(tool.as_str()),
                "tool {} clipped at {w}x{h}:\n{text}",
                tool.as_str()
            );
        }
        assert!(
            text.contains("(current)"),
            "current marker missing at {w}x{h}:\n{text}"
        );
        assert!(
            text.contains("Unticked tools keep working; they just have no tab here."),
            "hint clipped at {w}x{h}:\n{text}"
        );
        assert!(
            text.contains("a auto") && text.contains("Esc/q cancel"),
            "footer hints missing at {w}x{h}:\n{text}"
        );
    }

    // At MIN_WIDTH x MIN_HEIGHT (30x13), stepping to the last tool scrolls it into view.
    app.tool_picker.as_mut().unwrap().selected = ToolKind::ALL.len() - 1;
    let mut terminal = Terminal::new(TestBackend::new(30, 13)).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    assert!(
        text.contains("Show tools (10/10)"),
        "scroll indicator missing at 30x13:\n{text}"
    );
    assert!(text.contains("agy"), "last tool missing at 30x13:\n{text}");
    assert!(
        text.contains("Unticked still work."),
        "narrow hint missing at 30x13:\n{text}"
    );
}

#[test]
fn footer_stays_one_line_at_80_and_never_splits_t_tools_at_60() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let mut app = App::new(ToolKind::ClaudeCode, &core);

    // 80 cols: all main-screen hints fit on one line.
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let buf80 = terminal.backend().buffer();
    let footer_rows_80: Vec<String> = (20..24)
        .map(|y| {
            (0..80)
                .map(|x| buf80[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect();
    assert!(
        footer_rows_80
            .iter()
            .any(|row| row.contains("T tools") && row.contains("? help") && row.contains("q quit")),
        "80-col footer must keep T tools, ? help, q quit on one line:\n{footer_rows_80:?}"
    );

    // 60 cols: T and tools must stay on the same line, and ? help / q quit remain visible.
    let mut terminal60 = Terminal::new(TestBackend::new(60, 24)).unwrap();
    terminal60.draw(|f| draw(f, &app, &[])).unwrap();
    let text60 = buffer_text(&terminal60);
    assert!(
        text60.contains("T tools"),
        "T tools was split across lines at 60 cols:\n{text60}"
    );
    assert!(
        text60.contains("? help") && text60.contains("q quit"),
        "critical hints missing at 60 cols:\n{text60}"
    );

    // 30x13 with an active status message: critical hints are still preserved.
    app.message = Some("Saved".into());
    let mut terminal30 = Terminal::new(TestBackend::new(30, 13)).unwrap();
    terminal30.draw(|f| draw(f, &app, &[])).unwrap();
    let text30 = buffer_text(&terminal30);
    assert!(
        text30.contains("? help") && text30.contains("q quit"),
        "critical hints dropped at 30x13:\n{text30}"
    );
}

#[test]
fn model_map_renders_full_width_and_hides_provider_list() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new("glm", ToolKind::ClaudeCode, Some("http://gw:3000".into())),
        Some("sk-test"),
    )
    .unwrap();
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);

    let mut terminal = Terminal::new(TestBackend::new(100, 28)).unwrap();
    terminal.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&terminal);
    assert!(
        !text.contains("Providers (claude)"),
        "Model Map must hide left Providers list:\n{text}"
    );
    assert!(text.contains("Rules"), "missing Rules tab:\n{text}");
    assert!(text.contains("Templates"), "missing Templates tab:\n{text}");
    assert!(text.contains("Profiles"), "missing Profiles tab:\n{text}");
    assert!(
        text.contains("models-merge:"),
        "missing models-merge status:\n{text}"
    );
}

#[test]
fn model_map_footer_copy_fits_in_80_columns() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new("glm", ToolKind::ClaudeCode, Some("http://gw:3000".into())),
        Some("sk-test"),
    )
    .unwrap();
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);

    for tab in crate::tui::app::ModelMapTab::ALL {
        app.model_map_switch_tab(&core, tab);
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|f| draw(f, &app, &[])).unwrap();
        let text = buffer_text(&terminal);
        assert!(
            text.contains("Tab view") && text.contains("x actions") && text.contains("Esc back"),
            "tab {tab:?} footer missing required hints at 80 cols:\n{text}"
        );
    }
}

#[test]
fn rules_matrix_degrades_below_88_cols_and_windows_over_4_providers() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    for id in [
        "中文-provider-with-a-very-long-id",
        "prov-2",
        "prov-3",
        "prov-4",
        "prov-5",
    ] {
        core.add_provider(
            Provider::new(id, ToolKind::ClaudeCode, Some("http://gw:3000".into())),
            Some("sk-test"),
        )
        .unwrap();
    }
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);

    // Narrow (< 88 cols): compact grouped-by-tier list with cursor marker.
    let mut term80 = Terminal::new(TestBackend::new(80, 24)).unwrap();
    term80.draw(|f| draw(f, &app, &[])).unwrap();
    let text80 = buffer_text(&term80);
    assert!(
        text80.contains("▸"),
        "compact view missing cursor:\n{text80}"
    );
    assert!(
        text80.contains("flagship") || text80.contains("opus"),
        "compact view missing tier labels:\n{text80}"
    );

    // Wide (>= 88 cols) with > 4 providers: shows scroll indicator and hides the 5th column.
    let hidden_pid = app.model_map.as_ref().unwrap().matrix_providers[4].clone();
    let mut term110 = Terminal::new(TestBackend::new(110, 26)).unwrap();
    term110.draw(|f| draw(f, &app, &[])).unwrap();
    let text110 = buffer_text(&term110);
    assert!(
        text110.contains("›"),
        "expected right scroll indicator for >4 providers:\n{text110}"
    );
    assert!(
        !text110.contains(&hidden_pid),
        "5th provider ({hidden_pid}) should be outside initial 4-col window:\n{text110}"
    );
}

#[test]
fn rules_explain_bar_visible_at_24_rows_and_hidden_at_20_rows() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new("glm", ToolKind::ClaudeCode, Some("http://gw:3000".into())),
        Some("sk-test"),
    )
    .unwrap();
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);

    let mut term24 = Terminal::new(TestBackend::new(100, 24)).unwrap();
    term24.draw(|f| draw(f, &app, &[])).unwrap();
    let text24 = buffer_text(&term24);
    assert!(
        text24.contains("Explain:") && text24.contains("→"),
        "expected inline Explain bar at 24 rows:\n{text24}"
    );

    let mut term20 = Terminal::new(TestBackend::new(100, 20)).unwrap();
    term20.draw(|f| draw(f, &app, &[])).unwrap();
    let text20 = buffer_text(&term20);
    assert!(
        !text20.contains("Explain:"),
        "inline Explain bar must collapse below 22 rows:\n{text20}"
    );
    assert!(
        text20.contains("/ explain"),
        "collapsed terminal must still advertise / explain in footer:\n{text20}"
    );
}

#[test]
fn templates_tab_renders_master_detail_split_and_narrow_stack() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new("glm", ToolKind::ClaudeCode, Some("http://gw:3000".into())),
        Some("sk-test"),
    )
    .unwrap();
    core.db()
        .upsert_provider_catalog_batch("glm", &["glm-4.6".into()])
        .unwrap();

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);
    app.model_map_switch_tab(&core, crate::tui::app::ModelMapTab::Templates);

    let mut term110 = Terminal::new(TestBackend::new(110, 28)).unwrap();
    term110.draw(|f| draw(f, &app, &[])).unwrap();
    let text110 = buffer_text(&term110);
    assert!(
        text110.contains("★"),
        "missing recommended star:\n{text110}"
    );
    assert!(
        text110.contains("Provider:") && text110.contains("Mode:") && text110.contains("Force:"),
        "missing right-pane explicit controls:\n{text110}"
    );
    assert!(
        text110.contains("Diff (v2):"),
        "missing diff bar:\n{text110}"
    );

    let mut term72 = Terminal::new(TestBackend::new(72, 22)).unwrap();
    term72.draw(|f| draw(f, &app, &[])).unwrap();
    let text72 = buffer_text(&term72);
    assert!(
        text72.contains("Diff (v2):"),
        "narrow stacked template view must preserve Diff (v2):\n{text72}"
    );
}

#[test]
fn profiles_tab_and_actions_overlay_render_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new("glm", ToolKind::ClaudeCode, Some("http://gw:3000".into())),
        Some("sk-test"),
    )
    .unwrap();
    core.db()
        .save_model_map_profile("prod", "Production rules", None)
        .unwrap();

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);
    app.model_map_switch_tab(&core, crate::tui::app::ModelMapTab::Profiles);

    let mut term_p = Terminal::new(TestBackend::new(100, 24)).unwrap();
    term_p.draw(|f| draw(f, &app, &[])).unwrap();
    let text_p = buffer_text(&term_p);
    assert!(text_p.contains("prod"), "missing profile row:\n{text_p}");
    assert!(
        text_p.contains("Switch mode:"),
        "missing profile mode header:\n{text_p}"
    );

    app.model_map_open_actions();
    let mut term_a = Terminal::new(TestBackend::new(100, 26)).unwrap();
    term_a.draw(|f| draw(f, &app, &[])).unwrap();
    let text_a = buffer_text(&term_a);
    for expected in [
        "Actions (x)",
        "Fix unmatched models",
        "Explain route resolution",
        "Auto-suggest routing plan",
        "Refresh provider catalog",
        "Sync templates online",
        "Toggle models-merge",
        "Undo last change",
    ] {
        assert!(
            text_a.contains(expected),
            "missing action '{expected}' in:\n{text_a}"
        );
    }
}

#[test]
fn routes_view_renders_inline_explain_bar_and_collapses_when_short() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new("glm", ToolKind::ClaudeCode, Some("http://gw:3000".into())),
        Some("sk-test"),
    )
    .unwrap();
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_routes(&core);

    let mut term24 = Terminal::new(TestBackend::new(100, 24)).unwrap();
    term24.draw(|f| draw(f, &app, &[])).unwrap();
    let text24 = buffer_text(&term24);
    assert!(
        text24.contains("Proxy Routes") && text24.contains("Explain:"),
        "expected inline Explain bar inside Routes at 24 rows:\n{text24}"
    );

    let mut term20 = Terminal::new(TestBackend::new(100, 20)).unwrap();
    term20.draw(|f| draw(f, &app, &[])).unwrap();
    let text20 = buffer_text(&term20);
    assert!(
        !text20.contains("Explain:"),
        "inline Explain bar must collapse below 22 rows in Routes:\n{text20}"
    );
    assert!(
        text20.contains("/ explain"),
        "Routes footer must show / explain:\n{text20}"
    );
}

#[test]
fn review_fix_rules_scrolls_to_focused_override_and_templates_footer_matches_focus() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new("glm", ToolKind::ClaudeCode, Some("http://gw:3000".into())),
        Some("sk-test"),
    )
    .unwrap();
    for i in 0..8 {
        core.db()
            .set_model_mapping(&format!("ov-{i}"), "glm", &format!("m-{i}"))
            .unwrap();
    }
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);
    app.model_map.as_mut().unwrap().rules_cursor = crate::tui::app::RulesCursor::Override(7);

    let mut term = Terminal::new(TestBackend::new(100, 24)).unwrap();
    term.draw(|f| draw(f, &app, &[])).unwrap();
    let text = buffer_text(&term);
    assert!(
        text.contains("ov-7") && text.contains("▸"),
        "focused override ov-7 must scroll into view at 24 rows:\n{text}"
    );

    // Templates footer must reflect Rows focus vs List focus.
    app.model_map_switch_tab(&core, crate::tui::app::ModelMapTab::Templates);
    app.model_map_template_enter_row_focus();
    term.draw(|f| draw(f, &app, &[])).unwrap();
    let row_text = buffer_text(&term);
    assert!(
        row_text.contains("Enter pick") && row_text.contains("d clr"),
        "Templates Rows footer must match active keybinds:\n{row_text}"
    );
}

#[test]
fn audit_fix_explain_bar_unfocused_hint_and_narrow_cursor_window() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new("glm", ToolKind::ClaudeCode, Some("http://gw:3000".into())),
        Some("sk-test"),
    )
    .unwrap();
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);

    let mut term = Terminal::new(TestBackend::new(100, 24)).unwrap();
    term.draw(|f| draw(f, &app, &[])).unwrap();
    let unfocused = buffer_text(&term);
    assert!(
        unfocused.contains("[/ explain]") && !unfocused.contains("Enter detail"),
        "unfocused Explain bar must not claim Enter opens detail:\n{unfocused}"
    );

    // In 80x24 dual-pane Routes, focusing Explain bar with a long query must keep
    // the caret and typed suffix visible rather than truncating at 8 columns.
    app.cancel_edit();
    app.start_routes(&core);
    app.focus_explain_bar(&core, false);
    app.edit_clear_field();
    app.edit_paste("claude-sonnet-5-5-very-long-suffix-xyz");
    app.refresh_explain_bar(&core);

    let mut term80 = Terminal::new(TestBackend::new(80, 24)).unwrap();
    term80.draw(|f| draw(f, &app, &[])).unwrap();
    let narrow = buffer_text(&term80);
    assert!(
        narrow.contains("suffix-xyz|"),
        "focused Explain bar in 80-col dual-pane Routes must keep caret and typed suffix visible:\n{narrow}"
    );
}

#[test]
fn audit_fix_short_rules_matrix_scroll_routes_scroll_help_and_title_count() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    for i in 0..12 {
        core.add_provider(
            Provider::new(
                format!("p{i:02}"),
                ToolKind::ClaudeCode,
                Some(format!("http://gw:30{i:02}")),
            ),
            Some("sk-test"),
        )
        .unwrap();
    }
    // Commit one v2 matrix cell (0 legacy overrides) and confirm title counts it.
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);
    app.model_map_commit_matrix_cell(
        &core,
        xfade_core::model_alias::Tier::Aux,
        "p00",
        "fast-aux-model",
    );
    app.model_map.as_mut().unwrap().rules_cursor = crate::tui::app::RulesCursor::Matrix {
        tier_idx: 3,
        provider_idx: 0,
    };

    // Short 15-row terminal: Matrix row 3 (`aux`) must scroll into view and title shows 1 rule.
    let mut short_term = Terminal::new(TestBackend::new(100, 15)).unwrap();
    short_term.draw(|f| draw(f, &app, &[])).unwrap();
    let short_txt = buffer_text(&short_term);
    assert!(
        short_txt.contains("Model Map · claude (1 rule)"),
        "Model Map title must count v2 matrix cells:\n{short_txt}"
    );
    assert!(
        short_txt.contains("fast-aux-model"),
        "selected bottom Matrix row (aux) must scroll into view on short terminals:\n{short_txt}"
    );

    // Proxy Routes with 12 providers at 100x24: selecting p11 must scroll it into view.
    app.cancel_edit();
    app.start_routes(&core);
    app.routes_edit.as_mut().unwrap().selected_row = 11;
    let mut routes_term = Terminal::new(TestBackend::new(100, 24)).unwrap();
    routes_term.draw(|f| draw(f, &app, &[])).unwrap();
    let routes_txt = buffer_text(&routes_term);
    assert!(
        routes_txt.contains("▸") && routes_txt.contains("p11"),
        "selected route p11 must scroll into view above Explain bar:\n{routes_txt}"
    );

    // Routes help overlay must document `/` live Explain bar shortcut.
    app.open_help();
    routes_term.draw(|f| draw(f, &app, &[])).unwrap();
    let help_txt = buffer_text(&routes_term);
    assert!(
        help_txt.contains("Focus live Explain bar"),
        "Routes help overlay must list `/` Explain shortcut:\n{help_txt}"
    );
}
