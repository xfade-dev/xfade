use super::picker::{filter_candidates, CandidateSource, ModelCandidate, ModelPickerTarget};
use super::*;
use std::sync::Arc;
use xfade_core::store::secrets::FileStore;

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

fn add(core: &Core, tool: ToolKind, id: &str, base_url: Option<&str>) {
    core.add_provider(
        Provider::new(id, tool, base_url.map(str::to_string)),
        Some("sk-test"),
    )
    .unwrap();
}

#[test]
fn next_wraps_around_the_list() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "a", Some("http://x"));
    add(&core, ToolKind::ClaudeCode, "b", Some("http://y"));
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    assert_eq!(app.selected, 0);
    app.next();
    assert_eq!(app.selected, 1);
    app.next();
    assert_eq!(app.selected, 0);
}

#[test]
fn prev_wraps_to_last_from_first() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "a", Some("http://x"));
    add(&core, ToolKind::ClaudeCode, "b", Some("http://y"));
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.prev();
    assert_eq!(app.selected, 1);
}

#[test]
fn new_selects_the_active_provider() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "a", Some("http://x"));
    add(&core, ToolKind::ClaudeCode, "b", Some("http://y"));
    core.use_provider(ToolKind::ClaudeCode, "b", true).unwrap();
    let app = App::new(ToolKind::ClaudeCode, &core);
    assert_eq!(app.selected_provider().map(|p| p.id.as_str()), Some("b"));
}

#[test]
fn next_tool_cycles_through_visible_tools_and_reloads() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::Codex, "cx", Some("http://x"));
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    // Out of the box only Claude Code and Codex have a tab.
    assert_eq!(
        app.visible_tools,
        vec![ToolKind::ClaudeCode, ToolKind::Codex]
    );
    let mut seen = vec![app.tool];
    for _ in 0..app.visible_tools.len() {
        app.next_tool(&core);
        seen.push(app.tool);
    }
    // Full cycle returns to the starting tool without passing hidden tabs.
    assert_eq!(
        seen,
        vec![ToolKind::ClaudeCode, ToolKind::Codex, ToolKind::ClaudeCode]
    );
    // Providers were reloaded for the final tool.
    assert!(app.providers.iter().all(|p| p.tool == app.tool));
}

#[test]
fn tool_picker_extends_the_tabs_and_persists_them() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let mut app = App::new(ToolKind::ClaudeCode, &core);

    app.open_tool_picker(&core);
    // Tick every tool: move to the top, then toggle each row.
    for idx in 0..ToolKind::ALL.len() {
        if !app.tool_picker.as_ref().unwrap().ticked[idx] {
            app.tool_picker.as_mut().unwrap().selected = idx;
            app.tool_picker_toggle();
        }
    }
    app.tool_picker_commit(&core);
    assert!(app.tool_picker.is_none());
    assert_eq!(app.visible_tools, ToolKind::ALL.to_vec());
    assert!(app.message.as_deref().unwrap().contains("10 tools"));
    // Persisted: a fresh app sees the same tabs, and Tab cycles through all.
    assert_eq!(
        core.config().visible_tool_kinds(),
        Some(ToolKind::ALL.to_vec())
    );
    let mut app = App::new(ToolKind::Agy, &core);
    let mut seen = Vec::new();
    for _ in 0..ToolKind::ALL.len() {
        app.prev_tool(&core);
        seen.push(app.tool);
    }
    seen.sort_by_key(|t| t.as_str());
    seen.dedup();
    assert_eq!(seen.len(), ToolKind::ALL.len());

    // Unticking everything still leaves the current tool reachable and counts it.
    app.open_tool_picker(&core);
    for idx in 0..ToolKind::ALL.len() {
        if app.tool_picker.as_ref().unwrap().ticked[idx] {
            app.tool_picker.as_mut().unwrap().selected = idx;
            app.tool_picker_toggle();
        }
    }
    app.tool_picker_commit(&core);
    assert_eq!(app.visible_tools, vec![ToolKind::Agy]);
    assert_eq!(app.message.as_deref(), Some("1 tool shown"));
    app.next_tool(&core);
    assert_eq!(app.tool, ToolKind::Agy);

    // Esc closes without changing anything.
    app.open_tool_picker(&core);
    app.tool_picker_step(true);
    app.tool_picker_toggle();
    app.close_tool_picker();
    assert_eq!(core.config().visible_tool_kinds(), Some(Vec::new()));
}

#[test]
fn prev_tool_cycles_backwards() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    let start = app.tool;
    app.next_tool(&core);
    assert_ne!(app.tool, start);
    app.prev_tool(&core);
    assert_eq!(app.tool, start);
}

#[test]
fn next_tool_selects_new_tools_active_provider_not_colliding_id() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    // Same id "dup" in both tools, but with different roles. The old tool's
    // first provider id must not leak selection into the new tool.
    add(&core, ToolKind::ClaudeCode, "dup", Some("http://old"));
    add(&core, ToolKind::ClaudeCode, "z", Some("http://z"));
    add(&core, ToolKind::Codex, "dup", Some("http://new"));
    add(&core, ToolKind::Codex, "active-cx", Some("http://a"));
    core.use_provider(ToolKind::Codex, "active-cx", true)
        .unwrap();
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    assert_eq!(app.selected_provider().map(|p| p.id.as_str()), Some("dup"));
    app.next_tool(&core); // claude -> codex
    assert_eq!(
        app.selected_provider().map(|p| p.id.as_str()),
        Some("active-cx"),
        "tool switch must select the new tool's active provider, not the colliding id"
    );
}

#[test]
fn next_tool_clears_probes_from_previous_tool() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "dup", Some("http://old"));
    add(&core, ToolKind::Codex, "dup", Some("http://new"));
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.probes.insert("dup".into(), ProbeResult::Ms(42));
    app.next_tool(&core);
    assert!(
        !app.probes.contains_key("dup"),
        "probes must not leak across tools with colliding ids"
    );
}

#[test]
fn switch_selected_activates_and_sets_message() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "a", Some("http://x"));
    add(&core, ToolKind::ClaudeCode, "b", Some("http://y"));
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.next();
    app.switch_selected(&core);
    assert_eq!(
        app.active_provider().map(|p| p.id.as_str()),
        Some("b"),
        "provider b should be active after switch"
    );
    assert!(app.message.as_deref().unwrap_or("").contains('b'));
}

#[test]
fn open_animates_from_center_with_scheduled_intro() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(
        &core,
        ToolKind::ClaudeCode,
        "glm",
        Some("http://gw.example:3000"),
    );
    core.use_provider(ToolKind::ClaudeCode, "glm", true)
        .unwrap();
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    // The knob starts centered, not snapped to the cloud target, and the
    // intro fade is scheduled to run.
    assert!(
        (app.fader_pos - 0.5).abs() < 1e-6,
        "open must start centered, got {}",
        app.fader_pos
    );
    assert!(app.is_animating(), "open must animate");
    assert!(app.intro_until.is_some(), "intro must be scheduled");
    // Re-pin the deadline so a stalled test runner (> INTRO_DURATION
    // between new() and this line) can't clamp progress to 1.0.
    app.intro_until = Some(Instant::now() + INTRO_DURATION);
    assert!(
        app.intro_progress() < 1.0,
        "intro must not be complete at open"
    );
}

#[test]
fn fader_eases_to_local_target_after_switch() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(
        &core,
        ToolKind::ClaudeCode,
        "cloudy",
        Some("http://gw.example:3000"),
    );
    add(
        &core,
        ToolKind::ClaudeCode,
        "localy",
        Some("http://127.0.0.1:11434"),
    );
    core.use_provider(ToolKind::ClaudeCode, "cloudy", true)
        .unwrap();
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.intro_until = None; // isolate the switch slide from the open intro
    app.next(); // select localy
    app.switch_selected(&core);
    assert!(app.is_animating(), "switch must start a slide");
    let mut positions = vec![app.fader_pos];
    for _ in 0..60 {
        app.tick();
        positions.push(app.fader_pos);
    }
    assert!(
        positions.windows(2).any(|w| (w[0] - w[1]).abs() > 1e-4),
        "knob must move across frames: {positions:?}"
    );
    assert!(
        (app.fader_pos - FADER_LOCAL).abs() < 1e-3,
        "knob must settle on the local target, got {}",
        app.fader_pos
    );
    // is_animating also covers the (time-based) switch flash; clear it so
    // the final assert reflects the fader alone.
    app.flash_until = None;
    assert!(!app.is_animating());
}

#[test]
fn is_animating_includes_active_flash() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "a", Some("http://x"));
    add(&core, ToolKind::ClaudeCode, "b", Some("http://y"));
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.intro_until = None;
    app.next();
    app.switch_selected(&core);
    assert!(app.flash_until.is_some(), "switch must set a flash");
    // Simulate the fader having settled while the flash is still active:
    // the frame loop must keep repainting so the flash actually clears.
    app.fader_pos = app.fader_target();
    assert!(
        app.is_animating(),
        "an active flash must keep is_animating true"
    );
}

#[test]
fn user_interaction_overrides_slow_intro_easing() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(
        &core,
        ToolKind::ClaudeCode,
        "glm",
        Some("http://gw.example:3000"),
    );
    core.use_provider(ToolKind::ClaudeCode, "glm", true)
        .unwrap();
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    assert!(app.intro_until.is_some(), "intro must be running");
    // Before interaction: one tick advances the knob by the slow factor.
    app.fader_pos = 0.5;
    app.tick();
    let slow_step = app.fader_pos;
    // After interaction: the same tick must advance faster, even while
    // the intro window is still open.
    app.fader_pos = 0.5;
    app.user_interacted = true;
    app.tick();
    assert!(
        app.fader_pos > slow_step,
        "interacted tick must outpace the intro glide: {} vs {slow_step}",
        app.fader_pos
    );
}

#[test]
fn successful_switch_sets_flash_and_tick_expires_it() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "a", Some("http://x"));
    add(&core, ToolKind::ClaudeCode, "b", Some("http://y"));
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.next();
    app.switch_selected(&core);
    assert!(app.flash_until.is_some(), "flash must follow a switch");
    app.flash_until = Some(Instant::now() - Duration::from_millis(1));
    app.tick();
    assert!(app.flash_until.is_none(), "expired flash must clear");
}

#[test]
fn tick_cycles_the_spinner_glyph() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "a", Some("http://x"));
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    let first = app.spinner_glyph();
    app.tick();
    assert_ne!(first, app.spinner_glyph(), "spinner must advance");
    for _ in 0..(SPINNER.len() - 1) {
        app.tick();
    }
    assert_eq!(
        app.spinner_glyph(),
        first,
        "spinner must wrap the full cycle"
    );
}

#[test]
fn start_edit_prefills_from_selected_provider() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let mut p = Provider::new("glm", ToolKind::ClaudeCode, Some("http://gw:3000".into()));
    p.extra = serde_json::json!({"model": "glm-4.6"});
    core.add_provider(p, Some("sk-test")).unwrap();
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_edit();
    let edit = app.edit.as_ref().expect("edit state");
    assert_eq!(edit.provider_id, "glm");
    assert_eq!(edit.base_url, "http://gw:3000");
    assert_eq!(edit.model, "glm-4.6");
    assert!(edit.api_key.is_empty(), "api key starts blank = keep");
    assert_eq!(edit.field, EditField::BaseUrl);
}

#[test]
fn edit_char_and_backspace_touch_only_focused_field() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "a", Some("http://x"));
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_edit();
    app.edit_char('!');
    assert!(app.edit.as_ref().unwrap().base_url.ends_with('!'));
    assert_eq!(app.edit.as_ref().unwrap().model, "");
    app.edit_backspace();
    assert_eq!(app.edit.as_ref().unwrap().base_url, "http://x");
    app.edit_next_field(); // -> Model
    app.edit_char('m');
    assert_eq!(app.edit.as_ref().unwrap().model, "m");
    assert_eq!(app.edit.as_ref().unwrap().base_url, "http://x");
}

#[test]
fn edit_next_field_cycles_base_url_model_apikey() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "a", Some("http://x"));
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_edit();
    assert_eq!(app.edit.as_ref().unwrap().field, EditField::BaseUrl);
    app.edit_next_field();
    assert_eq!(app.edit.as_ref().unwrap().field, EditField::Model);
    app.edit_next_field();
    assert_eq!(app.edit.as_ref().unwrap().field, EditField::Protocol);
    app.edit_next_field();
    assert_eq!(app.edit.as_ref().unwrap().field, EditField::ApiKey);
    app.edit_next_field();
    assert_eq!(app.edit.as_ref().unwrap().field, EditField::BaseUrl);
}

#[test]
fn edit_prev_field_moves_backwards() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "a", Some("http://x"));
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_edit();
    assert_eq!(app.edit.as_ref().unwrap().field, EditField::BaseUrl);
    app.edit_prev_field();
    assert_eq!(app.edit.as_ref().unwrap().field, EditField::ApiKey);
    app.edit_prev_field();
    assert_eq!(app.edit.as_ref().unwrap().field, EditField::Protocol);
    app.edit_prev_field();
    assert_eq!(app.edit.as_ref().unwrap().field, EditField::Model);
    app.edit_prev_field();
    assert_eq!(app.edit.as_ref().unwrap().field, EditField::BaseUrl);
}

#[test]
fn edit_protocol_saves_and_select_tool_jumps() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "a", Some("http://x"));
    add(&core, ToolKind::ClaudeCode, "b", Some("http://y"));
    let mut app = App::new(ToolKind::ClaudeCode, &core);

    app.last();
    assert_eq!(app.selected, 1);
    app.first();
    assert_eq!(app.selected, 0);

    app.start_edit();
    app.edit_next_field(); // -> Model
    app.edit_next_field(); // -> Protocol
    app.edit_cycle(true); // chat -> messages
    app.submit_edit(&core);
    let p = core
        .list(Some(ToolKind::ClaudeCode))
        .unwrap()
        .into_iter()
        .find(|p| p.id == "a")
        .unwrap();
    assert_eq!(p.protocol, ProviderProtocol::Messages);

    app.select_tool(&core, 1);
    assert_eq!(app.tool, ToolKind::ALL[1]);
}

#[test]
fn cancel_edit_discards_and_returns_to_list() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "a", Some("http://x"));
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_edit();
    app.edit_char('z');
    app.cancel_edit();
    assert!(!app.is_editing());
    let p = &app.providers[0];
    assert_eq!(p.base_url.as_deref(), Some("http://x"));
}

#[test]
fn submit_edit_updates_base_url_and_model() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "a", Some("http://x"));
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_edit();
    {
        let e = app.edit.as_mut().unwrap();
        e.base_url = "http://new:8080".into();
        e.model = "m-1".into();
    }
    app.submit_edit(&core);
    assert!(!app.is_editing());
    let p = &app.providers[0];
    assert_eq!(p.base_url.as_deref(), Some("http://new:8080"));
    assert_eq!(p.extra["model"].as_str(), Some("m-1"));
}

#[test]
fn submit_edit_blank_base_url_switches_to_official() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "a", Some("http://x"));
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_edit();
    app.edit.as_mut().unwrap().base_url = "   ".into();
    app.submit_edit(&core);
    assert!(app.providers[0].is_official());
}

#[test]
fn submit_edit_blank_api_key_keeps_existing_key() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "a", Some("http://x"));
    let before = core.secrets().get("xfade/claude/a").unwrap();
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_edit();
    app.submit_edit(&core);
    let after = core.secrets().get("xfade/claude/a").unwrap();
    assert_eq!(before, after, "blank api key must not rotate the secret");
    assert_eq!(after, "sk-test");
}

#[test]
fn submit_edit_preserves_original_capture_keys() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let mut p = Provider::new("cx", ToolKind::Codex, Some("http://gw:3000".into()));
    p.extra = serde_json::json!({
        "model": "glm-4.6",
        "_original_model": "gpt-5",
        "_original_context_window": 200000
    });
    core.add_provider(p, Some("sk-test")).unwrap();
    let mut app = App::new(ToolKind::Codex, &core);
    app.start_edit();
    {
        let e = app.edit.as_mut().unwrap();
        e.base_url = "http://new:8080".into();
        e.model = "glm-4.7".into();
    }
    app.submit_edit(&core);
    let p = &app.providers[0];
    assert_eq!(p.extra["model"], "glm-4.7", "model must be updated");
    assert_eq!(
        p.extra["_original_model"], "gpt-5",
        "_original_* must survive"
    );
    assert_eq!(p.extra["_original_context_window"], 200000);
}

#[test]
fn submit_edit_reapplies_adapter_when_active() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "a", Some("http://x"));
    core.use_provider(ToolKind::ClaudeCode, "a", true).unwrap();
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_edit();
    {
        let e = app.edit.as_mut().unwrap();
        e.base_url = "http://new:8080".into();
    }
    app.submit_edit(&core);
    // The adapter config on disk must reflect the new base_url.
    let written = std::fs::read_to_string(
        dir.path()
            .join("home")
            .join(".claude")
            .join("settings.json"),
    )
    .unwrap();
    assert!(
        written.contains("new:8080"),
        "active provider's live config must be re-applied, got: {written}"
    );
}

#[test]
fn submit_add_uses_shared_global_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.update_config(
        None,
        Some("https://global.example"),
        Some("global-model"),
        None,
    )
    .unwrap();
    core.set_global_api_key("sk-global").unwrap();
    let mut app = App::new(ToolKind::ClaudeCode, &core);

    app.start_add(&core);
    {
        let add = app.add.as_mut().unwrap();
        add.id = "shared".into();
        // Blank values exercise the shared Core defaults rather than
        // merely persisting the values prefilled by start_add.
        add.base_url.clear();
        add.model.clear();
    }
    app.submit_input(&core);

    let provider = app
        .providers
        .iter()
        .find(|provider| provider.id == "shared")
        .unwrap();
    assert_eq!(provider.base_url.as_deref(), Some("https://global.example"));
    assert_eq!(provider.extra["model"], "global-model");
    assert_eq!(core.secrets().get(&provider.key_ref).unwrap(), "sk-global");
}

#[test]
fn start_add_leaves_fields_blank_and_keeps_global_as_hints() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.update_config(None, Some("https://g.example"), Some("g-model"), None)
        .unwrap();
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_add(&core);
    let add = app.add.as_ref().unwrap();
    assert!(add.base_url.is_empty() && add.model.is_empty());
    assert_eq!(add.global_base_url.as_deref(), Some("https://g.example"));
    assert_eq!(add.global_model.as_deref(), Some("g-model"));
}

#[test]
fn submit_add_blank_url_without_global_requires_official() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_add(&core);
    app.add.as_mut().unwrap().id = "x".into();
    app.submit_input(&core);
    assert!(app.is_adding(), "form must stay open so input isn't lost");
    assert!(app
        .message
        .as_deref()
        .unwrap()
        .contains("Base URL required"));
    assert!(core.list(Some(ToolKind::ClaudeCode)).unwrap().is_empty());

    app.add.as_mut().unwrap().official = true;
    app.submit_input(&core);
    assert!(!app.is_adding());
    assert!(app.providers[0].is_official());
}

#[test]
fn submit_add_duplicate_id_keeps_existing_and_form() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "a", Some("http://x"));
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_add(&core);
    {
        let add = app.add.as_mut().unwrap();
        add.id = "a".into();
        add.base_url = "http://other".into();
        add.api_key = "sk-new".into();
    }
    app.submit_input(&core);
    assert!(app.is_adding());
    assert!(app.message.as_deref().unwrap().contains("already exists"));
    assert_eq!(app.providers[0].base_url.as_deref(), Some("http://x"));
    assert_eq!(core.secrets().get("xfade/claude/a").unwrap(), "sk-test");
}

#[test]
fn submit_add_selects_the_new_provider() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "a", Some("http://x"));
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_add(&core);
    {
        let add = app.add.as_mut().unwrap();
        add.id = "z".into();
        add.base_url = "http://z".into();
        add.api_key = "sk".into();
    }
    app.submit_input(&core);
    assert_eq!(app.selected_provider().map(|p| p.id.as_str()), Some("z"));
}

#[test]
fn pending_backend_switch_refuses_global_key_write() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    // test_core injects a store, so "active" falls back to the config value
    // (keyring). Asking for a different backend therefore models the
    // pending-switch state: a key must not be written to the old store.
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_config(&core);
    let active = app.config_edit.as_ref().unwrap().active_secrets;
    assert_eq!(active, SecretsBackend::Keyring);
    {
        let c = app.config_edit.as_mut().unwrap();
        c.secrets = "file".into();
        c.api_key = "sk-would-go-to-old-store".into();
    }
    app.submit_input(&core);
    assert!(app.is_configuring(), "form must stay open");
    assert!(app.message.as_deref().unwrap().contains("backend change"));
    assert!(core.global_api_key().is_none());
    assert_eq!(core.config().secrets, SecretsBackend::Keyring);
}

#[test]
fn delete_clears_stale_probe_state() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "gone", Some("http://x"));
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.probes.insert("gone".into(), ProbeResult::Ms(5));
    app.request_delete();
    app.confirm_delete(&core, true);
    assert!(!app.probes.contains_key("gone"));
}

#[test]
fn config_choice_fields_cycle_instead_of_accepting_typed_text() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_config(&core);

    // Secrets: typed text is ignored; Space/Right/Left cycle and wrap.
    app.edit_char('x');
    assert_eq!(app.config_edit.as_ref().unwrap().secrets, "keyring");
    app.edit_char(' ');
    assert_eq!(app.config_edit.as_ref().unwrap().secrets, "file");
    app.edit_cycle(true);
    assert_eq!(app.config_edit.as_ref().unwrap().secrets, "keyring");
    app.edit_cycle(false);
    assert_eq!(app.config_edit.as_ref().unwrap().secrets, "file");
    app.edit_backspace();
    assert_eq!(app.config_edit.as_ref().unwrap().secrets, "file");

    // API: openai (preselected) <-> anthropic; Backspace resets.
    app.edit_next_field();
    app.edit_next_field();
    app.edit_next_field();
    assert_eq!(app.config_edit.as_ref().unwrap().field, ConfigField::Api);
    assert_eq!(app.config_edit.as_ref().unwrap().api, "openai-completions");
    app.edit_cycle(true);
    assert_eq!(app.config_edit.as_ref().unwrap().api, "anthropic-messages");
    app.edit_cycle(true);
    assert_eq!(app.config_edit.as_ref().unwrap().api, "openai-completions");
    app.edit_cycle(false);
    assert_eq!(app.config_edit.as_ref().unwrap().api, "anthropic-messages");
    app.edit_backspace();
    assert_eq!(app.config_edit.as_ref().unwrap().api, "openai-completions");
}

#[test]
fn add_protocol_and_official_are_choices() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_add(&core);
    for _ in 0..4 {
        app.edit_next_field();
    }
    assert_eq!(app.add.as_ref().unwrap().field, AddField::Protocol);
    app.edit_char('z'); // ignored
    assert_eq!(app.add.as_ref().unwrap().protocol, "");
    app.edit_cycle(true);
    assert_eq!(app.add.as_ref().unwrap().protocol, "chat");
    app.edit_char(' ');
    assert_eq!(app.add.as_ref().unwrap().protocol, "messages");
    app.edit_cycle(false);
    app.edit_cycle(false);
    assert_eq!(app.add.as_ref().unwrap().protocol, "");
    app.edit_cycle(false);
    assert_eq!(app.add.as_ref().unwrap().protocol, "gemini");
    app.edit_cycle(false);
    assert_eq!(app.add.as_ref().unwrap().protocol, "responses");
    app.edit_backspace();
    assert_eq!(app.add.as_ref().unwrap().protocol, "");

    app.edit_next_field();
    assert_eq!(app.add.as_ref().unwrap().field, AddField::Official);
    app.edit_cycle(true);
    assert!(app.add.as_ref().unwrap().official);
    app.edit_cycle(false);
    assert!(!app.add.as_ref().unwrap().official);
}

#[test]
fn cycle_choice_recovers_from_unknown_value() {
    // A hand-edited config.json value outside the list must not trap the
    // user: stepping lands on a valid option in either direction.
    assert_eq!(
        cycle_choice(&API_CHOICES, "weird", true),
        "openai-completions"
    );
    assert_eq!(
        cycle_choice(&API_CHOICES, "weird", false),
        "anthropic-messages"
    );
}

#[test]
fn config_saves_chosen_secrets_and_api() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_config(&core);
    app.edit_cycle(true); // secrets -> file
    for _ in 0..3 {
        app.edit_next_field();
    }
    assert_eq!(app.config_edit.as_ref().unwrap().api, "openai-completions");
    app.edit_cycle(true); // api -> anthropic-messages
    app.submit_input(&core);
    let cfg = core.config();
    assert_eq!(cfg.secrets, SecretsBackend::File);
    assert_eq!(cfg.api.as_deref(), Some("anthropic-messages"));
    assert!(app.message.as_deref().unwrap().contains("restart"));
}

#[test]
fn submit_global_config_updates_cli_visible_config() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_config(&core);
    {
        let config = app.config_edit.as_mut().unwrap();
        config.base_url = "https://gateway.example".into();
        config.model = "model-x".into();
        config.api = "anthropic-messages".into();
        config.api_key = "sk-shared".into();
    }
    app.submit_input(&core);

    let config = core.config();
    assert_eq!(config.base_url.as_deref(), Some("https://gateway.example"));
    assert_eq!(config.model.as_deref(), Some("model-x"));
    assert_eq!(config.api.as_deref(), Some("anthropic-messages"));
    assert_eq!(core.global_api_key().as_deref(), Some("sk-shared"));
}

#[test]
fn delete_requires_confirmation_and_removes_non_active_provider() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "unused", Some("http://x"));
    let mut app = App::new(ToolKind::ClaudeCode, &core);

    app.request_delete();
    assert_eq!(app.delete_confirm.as_deref(), Some("unused"));
    assert!(core
        .list(Some(ToolKind::ClaudeCode))
        .unwrap()
        .iter()
        .any(|provider| provider.id == "unused"));
    app.confirm_delete(&core, true);
    assert!(app.providers.is_empty());
}

#[test]
fn is_local_url_detects_loopback_and_treats_official_as_cloud() {
    assert!(is_local_url(Some("http://127.0.0.1:24860")));
    assert!(is_local_url(Some("http://localhost:11434/v1")));
    assert!(is_local_url(Some("http://[::1]:8080")));
    assert!(is_local_url(Some("http://192.168.1.10:11434")));
    assert!(is_local_url(Some("http://10.0.0.5:3000")));
    assert!(is_local_url(Some("http://172.16.3.4:8080")));
    assert!(!is_local_url(Some("https://api.deepseek.com")));
    assert!(!is_local_url(Some("https://8.8.8.8")));
    assert!(!is_local_url(None), "official login counts as cloud side");
}

#[test]
fn probe_target_parses_host_and_default_ports() {
    assert_eq!(
        probe_target("http://127.0.0.1:24860"),
        Some(("127.0.0.1".into(), 24860))
    );
    assert_eq!(
        probe_target("https://api.deepseek.com/v1"),
        Some(("api.deepseek.com".into(), 443))
    );
    assert_eq!(
        probe_target("http://localhost:11434"),
        Some(("localhost".into(), 11434))
    );
    assert_eq!(
        probe_target("http://[::1]:8080"),
        Some(("::1".into(), 8080))
    );
    assert_eq!(probe_target("not a url"), None);
}

#[test]
fn probe_latency_measures_a_listening_socket() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let ms = probe_latency("127.0.0.1", port, std::time::Duration::from_millis(500));
    assert!(ms.is_some(), "probe to a live listener should succeed");
}

#[test]
fn probe_latency_returns_none_for_a_closed_port() {
    // Bind then drop to get a port that is closed again.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    assert!(probe_latency("127.0.0.1", port, std::time::Duration::from_millis(200)).is_none());
}

#[test]
fn cycle_model_candidate_wraps_and_handles_empty() {
    assert_eq!(cycle_model_candidate(&[], "x", true), None);
    let models = vec!["m1".into(), "m2".into(), "m3".into()];
    assert_eq!(cycle_model_candidate(&models, "", true), Some("m1".into()));
    assert_eq!(cycle_model_candidate(&models, "", false), Some("m3".into()));
    assert_eq!(
        cycle_model_candidate(&models, "m1", true),
        Some("m2".into())
    );
    assert_eq!(
        cycle_model_candidate(&models, "m1", false),
        Some("m3".into())
    );
}

#[test]
fn start_edit_and_cycle_use_probed_models_and_tool_switch_clears_them() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new("glm", ToolKind::ClaudeCode, Some("http://gw:3000".into())),
        Some("sk"),
    )
    .unwrap();
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.model_probes.insert(
        "glm".into(),
        ModelProbeResult::Models(vec!["glm-4".into(), "glm-4-plus".into()]),
    );
    app.model_probing.insert("glm".into());
    assert!(app.is_animating());

    app.start_edit();
    app.edit_next_field(); // -> EditField::Model
    app.edit_cycle(true);
    assert_eq!(app.edit.as_ref().unwrap().model, "glm-4");
    app.edit_cycle(true);
    assert_eq!(app.edit.as_ref().unwrap().model, "glm-4-plus");
    app.cancel_edit();

    app.next_tool(&core);
    assert!(app.model_probes.is_empty());
    assert!(app.model_probing.is_empty());
}

#[test]
fn model_map_add_edit_delete_and_toggle_merge() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new("glm", ToolKind::ClaudeCode, Some("http://gw:3000".into())),
        Some("sk"),
    )
    .unwrap();
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.model_probes.insert(
        "glm".into(),
        ModelProbeResult::Models(vec!["glm-4".into(), "glm-4-plus".into()]),
    );

    app.start_model_map(&core);
    assert!(app.is_model_mapping());
    assert!(!app.model_map.as_ref().unwrap().models_merge);

    app.model_map_toggle_merge(&core);
    assert!(app.model_map.as_ref().unwrap().models_merge);
    assert!(core.db().models_merge_enabled().unwrap());

    app.model_map_start_add();
    for c in "sonnet".chars() {
        app.edit_char(c);
    }
    app.edit_next_field(); // Provider (defaults to "glm")
    app.edit_next_field(); // UpstreamModel
    app.edit_cycle(true); // picks "glm-4"
    app.submit_input(&core);

    let mm = app.model_map.as_ref().unwrap();
    assert!(mm.editing.is_none());
    assert_eq!(
        mm.rows,
        vec![("sonnet".into(), "glm".into(), "glm-4".into())]
    );
    assert_eq!(
        core.db()
            .get_model_mappings()
            .unwrap()
            .get("sonnet")
            .and_then(|m| m.get("glm"))
            .map(String::as_str),
        Some("glm-4")
    );

    app.model_map_delete(&core);
    assert!(app.model_map.as_ref().unwrap().rows.is_empty());
    app.cancel_edit();
    assert!(!app.is_model_mapping());
}

#[test]
fn routes_toggle_reorder_edit_model_and_save() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new("glm", ToolKind::ClaudeCode, Some("http://gw:3000".into())),
        Some("sk1"),
    )
    .unwrap();
    core.add_provider(
        Provider::new("ds", ToolKind::ClaudeCode, Some("http://ds:3000".into())),
        Some("sk2"),
    )
    .unwrap();

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.model_probes.insert(
        "ds".into(),
        ModelProbeResult::Models(vec!["deepseek-chat".into(), "deepseek-reasoner".into()]),
    );

    app.start_routes(&core);
    assert!(app.is_routing());

    // Enable first route ("ds" or "glm" depending on list order)
    let first_id = app.routes_edit.as_ref().unwrap().entries[0]
        .provider_id
        .clone();
    app.routes_toggle_selected();
    app.routes_next();
    let second_id = app.routes_edit.as_ref().unwrap().entries[1]
        .provider_id
        .clone();
    app.routes_toggle_selected();

    // Swap second into first place
    app.routes_move_up();
    assert_eq!(
        app.routes_edit.as_ref().unwrap().entries[0].provider_id,
        second_id
    );

    // Set model on whichever is "ds"
    if second_id == "ds" {
        app.routes_start_edit_model();
        app.edit_cycle(true);
        app.routes_finish_edit_model();
    } else {
        app.routes_next();
        app.routes_start_edit_model();
        app.edit_cycle(true);
        app.routes_finish_edit_model();
    }

    app.submit_input(&core);
    assert!(!app.is_routing());

    let (routes, _, _) = core.db().get_routes().unwrap().unwrap();
    assert_eq!(routes, vec![second_id, first_id]);
    let rm = core.db().get_route_models().unwrap();
    assert_eq!(rm.get("ds").map(String::as_str), Some("deepseek-chat"));
}

#[test]
fn delete_clears_stale_model_probe_state() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "gone", Some("http://x"));
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.model_probes
        .insert("gone".into(), ModelProbeResult::Models(vec!["m1".into()]));
    app.model_probing.insert("gone".into());
    app.request_delete();
    app.confirm_delete(&core, true);
    assert!(!app.model_probes.contains_key("gone"));
    assert!(!app.model_probing.contains("gone"));
}

#[test]
fn model_map_provider_field_is_cycle_only_and_wildcard_models_sorted() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "glm", Some("http://gw:3000"));
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.model_probes.insert(
        "glm".into(),
        ModelProbeResult::Models(vec!["z-model".into(), "a-model".into()]),
    );

    let sorted = App::models_for_provider_choice(&app.model_probes, "*");
    assert_eq!(sorted, vec!["a-model", "z-model"]);

    app.start_model_map(&core);
    app.model_map_start_add();
    app.edit_next_field(); // move to Provider
    let initial = app
        .model_map
        .as_ref()
        .unwrap()
        .editing
        .as_ref()
        .unwrap()
        .provider_id
        .clone();
    app.edit_char('x');
    app.edit_backspace();
    assert_eq!(
        app.model_map
            .as_ref()
            .unwrap()
            .editing
            .as_ref()
            .unwrap()
            .provider_id,
        initial
    );
}

#[test]
fn model_map_template_and_profile_overlays_work() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new(
            "anthropic",
            ToolKind::ClaudeCode,
            Some("https://api.anthropic.com".into()),
        ),
        Some("sk-ant"),
    )
    .unwrap();

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.model_probes.insert(
        "anthropic".into(),
        ModelProbeResult::Models(vec![
            "claude-opus-5-5".into(),
            "claude-sonnet-5-5".into(),
            "claude-haiku-5-5".into(),
        ]),
    );
    app.start_model_map(&core);

    // Open template picker (defaults to selected provider "ds"), apply
    app.model_map_open_template();
    assert!(app.model_map.as_ref().unwrap().template_picker.is_some());
    app.model_map_template_apply(&core);
    assert!(app.model_map.as_ref().unwrap().template_picker.is_none());
    assert_eq!(app.model_map.as_ref().unwrap().rows.len(), 3);

    // Open profile picker, save, clear, switch back, delete
    app.model_map_open_profile(&core);
    app.model_map_profile_start_save();
    for c in "ds-fast".chars() {
        app.model_map_profile_save_char(c);
    }
    app.model_map_profile_commit_save(&core);
    assert_eq!(
        app.model_map
            .as_ref()
            .unwrap()
            .profile_picker
            .as_ref()
            .unwrap()
            .profiles
            .len(),
        1
    );

    core.db().clear_model_mappings().unwrap();
    app.model_map_profile_switch(&core);
    assert_eq!(app.model_map.as_ref().unwrap().rows.len(), 3);

    app.model_map_open_profile(&core);
    app.model_map_profile_delete(&core);
    assert!(app
        .model_map
        .as_ref()
        .unwrap()
        .profile_picker
        .as_ref()
        .unwrap()
        .profiles
        .is_empty());
}

#[test]
fn model_map_template_replace_refuses_zero_resolved_rules() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new(
            "custom-gw",
            ToolKind::ClaudeCode,
            Some("https://custom.example.com".into()),
        ),
        Some("sk-custom"),
    )
    .unwrap();
    core.db()
        .set_model_mapping("claude-sonnet-5-5[1m]", "custom-gw", "claude-sonnet-5-5")
        .unwrap();

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);
    // Open template picker for "custom-gw" without probing -> shows best-practice preset targets
    app.model_map_open_template();
    {
        let tp = app
            .model_map
            .as_ref()
            .unwrap()
            .template_picker
            .as_ref()
            .unwrap();
        assert!(!tp.merge);
        assert!(tp.preview.iter().all(|r| r.match_source
            == xfade_core::model_map_templates::MatchSource::Fallback
            && !r.upstream_model.is_empty()));
    }

    // Probing an incompatible catalog yields 0 resolved rules; replace refuses and preserves DB
    app.model_probes.insert(
        "custom-gw".into(),
        ModelProbeResult::Models(vec!["deepseek-chat".into()]),
    );
    app.model_map_template_refresh_preview();
    assert!(app
        .model_map
        .as_ref()
        .unwrap()
        .template_picker
        .as_ref()
        .unwrap()
        .preview
        .iter()
        .all(|r| r.upstream_model.is_empty()));

    app.model_map_template_apply(&core);
    // Template picker stays open with guidance message, and DB mapping is preserved
    assert!(app.model_map.as_ref().unwrap().template_picker.is_some());
    assert!(app
        .message
        .as_deref()
        .unwrap_or("")
        .contains("0 rules resolved"));
    let saved = core.db().get_model_mappings().unwrap();
    assert_eq!(
        saved["claude-sonnet-5-5[1m]"]["custom-gw"],
        "claude-sonnet-5-5"
    );
}

#[test]
fn model_map_explain_suggest_and_undo_overlays_work() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new(
            "devops",
            ToolKind::ClaudeCode,
            Some("https://api.anthropic.com".into()),
        ),
        Some("sk-devops"),
    )
    .unwrap();
    core.db()
        .upsert_provider_catalog_batch(
            "devops",
            &[
                "claude-opus-5-5".into(),
                "claude-sonnet-5-5".into(),
                "claude-haiku-5-5".into(),
            ],
        )
        .unwrap();

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);

    // Open L1 suggest, cycle strategy, commit
    app.model_map_open_suggest(&core);
    assert!(app.model_map.as_ref().unwrap().suggest_overlay.is_some());
    app.model_map_suggest_cycle_strategy(&core);
    app.model_map_suggest_commit(&core);
    assert!(app.model_map.as_ref().unwrap().suggest_overlay.is_none());
    assert_eq!(
        core.db()
            .list_tier_routes(Some(ToolKind::ClaudeCode.as_str()))
            .unwrap()
            .len(),
        3
    );

    // Open Explain overlay and verify resolution
    app.model_map_open_explain(&core);
    let ex = app.explain_overlay.as_ref().unwrap();
    assert_eq!(
        ex.result
            .as_ref()
            .unwrap()
            .resolved
            .as_ref()
            .unwrap()
            .candidates[0]
            .provider_id,
        "devops"
    );
    app.model_map_close_explain();

    // Undo restores empty matrix
    app.model_map_undo(&core);
    assert_eq!(
        core.db()
            .list_tier_routes(Some(ToolKind::ClaudeCode.as_str()))
            .unwrap()
            .len(),
        0
    );
}

#[test]
fn model_map_hydrates_db_catalog_and_history_into_template_preview() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new(
            "anthropic",
            ToolKind::ClaudeCode,
            Some("https://api.anthropic.com".into()),
        ),
        Some("sk-ant"),
    )
    .unwrap();
    core.add_provider(
        Provider::new(
            "hist-gw",
            ToolKind::ClaudeCode,
            Some("https://hist.example.com".into()),
        ),
        Some("sk-hist"),
    )
    .unwrap();
    core.db()
        .upsert_provider_catalog_batch(
            "anthropic",
            &[
                "claude-opus-5-5".into(),
                "claude-sonnet-5-5".into(),
                "claude-haiku-5-5".into(),
            ],
        )
        .unwrap();

    let now = "2099-01-01T00:00:00Z".to_string();
    core.db()
        .insert_request_log(&xfade_core::store::db::RequestLog {
            ts: now,
            endpoint: "/v1/messages".into(),
            model: Some("claude-sonnet-4-5".into()),
            provider_id: "hist-gw".into(),
            tool: "claude".into(),
            status: 200,
            prompt_tokens: 10,
            completion_tokens: 5,
            cached_prompt_tokens: 0,
            cache_write_tokens: 0,
            duration_ms: 80,
            error: None,
            session_id: None,
            cost_usd_micros: 0,
            route_match_status: Some("matched".into()),
            matched_tier: None,
            match_layer: None,
        })
        .unwrap();

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    assert!(!app.model_probes.contains_key("anthropic"));
    app.start_model_map(&core);

    // DB catalog hydrated automatically into model_probes
    assert!(matches!(
        app.model_probes.get("anthropic"),
        Some(ModelProbeResult::Models(m)) if m.len() == 3
    ));

    // Switch template provider onto unprobed hist-gw -> 2xx history resolves sonnet rule
    app.model_map_open_template();
    let hist_idx = app
        .model_map
        .as_ref()
        .unwrap()
        .provider_choices
        .iter()
        .position(|p| p == "hist-gw")
        .unwrap();
    app.model_map
        .as_mut()
        .unwrap()
        .template_picker
        .as_mut()
        .unwrap()
        .provider_idx = hist_idx;
    app.model_map_template_refresh_preview();

    let tp = app
        .model_map
        .as_ref()
        .unwrap()
        .template_picker
        .as_ref()
        .unwrap();
    assert!(tp
        .preview
        .iter()
        .any(|r| r.upstream_model == "claude-sonnet-4-5"));
}

#[test]
fn model_map_template_sorts_by_active_tool_and_wildcard_does_auto_mix() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new(
            "local-ollama",
            ToolKind::Codex,
            Some("http://127.0.0.1:11434/v1".into()),
        ),
        None,
    )
    .unwrap();
    core.add_provider(
        Provider::new(
            "openai",
            ToolKind::Codex,
            Some("https://api.openai.com".into()),
        ),
        Some("sk-oa"),
    )
    .unwrap();
    core.use_provider(ToolKind::Codex, "openai", true).unwrap();
    core.db()
        .upsert_provider_catalog_batch("local-ollama", &["qwen2.5-coder:32b".into()])
        .unwrap();
    core.db()
        .upsert_provider_catalog_batch("openai", &["gpt-5.3-codex".into(), "gpt-5.1-mini".into()])
        .unwrap();

    let mut app = App::new(ToolKind::Codex, &core);
    app.start_model_map(&core);
    app.model_map_open_template();

    let tp = app
        .model_map
        .as_ref()
        .unwrap()
        .template_picker
        .as_ref()
        .unwrap();
    assert_eq!(tp.templates[0].id, "codex-standard");

    // Provider index 0 is "*" (Auto-Mix across registered providers)
    app.model_map
        .as_mut()
        .unwrap()
        .template_picker
        .as_mut()
        .unwrap()
        .provider_idx = 0;
    app.model_map_template_refresh_preview();
    let tp = app
        .model_map
        .as_ref()
        .unwrap()
        .template_picker
        .as_ref()
        .unwrap();
    assert!(tp.preview.iter().all(|r| !r.upstream_model.is_empty()));
    assert!(tp.preview.iter().any(|r| r.provider_id == "openai"));
}

#[test]
fn model_map_template_inline_row_edit_and_v2_commit_with_undo() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new(
            "devops",
            ToolKind::ClaudeCode,
            Some("https://api.anthropic.com".into()),
        ),
        Some("sk-devops"),
    )
    .unwrap();
    core.db()
        .upsert_provider_catalog_batch(
            "devops",
            &[
                "claude-opus-5-5".into(),
                "claude-sonnet-5-5".into(),
                "claude-haiku-5-5".into(),
                "claude-sonnet-4-5".into(),
            ],
        )
        .unwrap();

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);
    app.model_map_open_template();
    app.model_map_template_refresh_plan(&core);
    assert!(app
        .model_map
        .as_ref()
        .unwrap()
        .template_picker
        .as_ref()
        .unwrap()
        .plan_preview
        .is_some());

    // Enter inline row edit, move to row 1 (sonnet), cycle upstream model
    app.model_map_template_toggle_focus();
    app.model_map_template_row_step(true);
    let before = app
        .model_map
        .as_ref()
        .unwrap()
        .template_picker
        .as_ref()
        .unwrap()
        .preview[1]
        .upstream_model
        .clone();
    app.model_map_template_row_cycle_model(Some(&core), true);
    let tp = app
        .model_map
        .as_ref()
        .unwrap()
        .template_picker
        .as_ref()
        .unwrap();
    assert!(tp.has_manual_edits);
    assert_ne!(tp.preview[1].upstream_model, before);
    let edited_sonnet = tp.preview[1].upstream_model.clone();

    // Apply writes BOTH v2 tier_routes and v1 model_mappings
    app.model_map_template_apply(&core);
    assert!(app.model_map.as_ref().unwrap().template_picker.is_none());
    assert_eq!(app.model_map.as_ref().unwrap().rows.len(), 3);
    let v2_cells = core
        .db()
        .list_tier_routes(Some(ToolKind::ClaudeCode.as_str()))
        .unwrap();
    assert_eq!(v2_cells.len(), 3);
    assert!(v2_cells.iter().any(|c| c.upstream_model == edited_sonnet));

    // Undo rolls back v2 matrix
    app.model_map_undo(&core);
    let after_undo = core
        .db()
        .list_tier_routes(Some(ToolKind::ClaudeCode.as_str()))
        .unwrap();
    assert_eq!(after_undo.len(), 0);
}

#[test]
fn model_map_unmatched_quick_fix_commits_tier_and_override_with_undo() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new(
            "devops",
            ToolKind::ClaudeCode,
            Some("https://api.anthropic.com".into()),
        ),
        Some("sk-devops"),
    )
    .unwrap();
    core.db()
        .upsert_provider_catalog_batch(
            "devops",
            &[
                "claude-sonnet-5-5".into(),
                "claude-haiku-5-5".into(),
                "glm-4.6".into(),
            ],
        )
        .unwrap();

    let now = "2099-01-01T00:00:00Z".to_string();
    for m in ["claude-sonnet-4-5", "custom-agent-model"] {
        core.db()
            .insert_request_log(&xfade_core::store::db::RequestLog {
                ts: now.clone(),
                endpoint: "/v1/messages".into(),
                model: Some(m.into()),
                provider_id: "devops".into(),
                tool: "claude".into(),
                status: 400,
                prompt_tokens: 0,
                completion_tokens: 0,
                cached_prompt_tokens: 0,
                cache_write_tokens: 0,
                duration_ms: 50,
                error: Some("unmatched".into()),
                session_id: None,
                cost_usd_micros: 0,
                route_match_status: Some("unmatched".into()),
                matched_tier: None,
                match_layer: None,
            })
            .unwrap();
    }

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);
    app.model_map_open_unmatched_fix(&core);
    let uf = app
        .model_map
        .as_ref()
        .unwrap()
        .unmatched_overlay
        .as_ref()
        .unwrap();
    assert_eq!(uf.items.len(), 2);
    assert!(!uf.as_override);

    // Commit first item -> overlay stays open with 1 remaining item
    app.model_map_unmatched_cycle_model(true);
    app.model_map_unmatched_commit(&core);
    assert_eq!(
        app.model_map
            .as_ref()
            .unwrap()
            .unmatched_overlay
            .as_ref()
            .unwrap()
            .items
            .len(),
        1
    );

    // Commit second item -> overlay closes automatically once queue is empty
    app.model_map_unmatched_commit(&core);
    assert!(app.model_map.as_ref().unwrap().unmatched_overlay.is_none());

    let cells = core
        .db()
        .list_tier_routes(Some(ToolKind::ClaudeCode.as_str()))
        .unwrap();
    let overrides = core
        .db()
        .list_model_overrides(Some(ToolKind::ClaudeCode.as_str()))
        .unwrap();
    assert_eq!(cells.len(), 1);
    assert_eq!(overrides.len(), 1);
    assert_eq!(overrides[0].client_model, "custom-agent-model");

    // Undo restores state right before commit #2 (tier cell remains, override removed)
    app.model_map_undo(&core);
    assert_eq!(
        core.db()
            .list_tier_routes(Some(ToolKind::ClaudeCode.as_str()))
            .unwrap()
            .len(),
        1
    );
    assert!(core
        .db()
        .list_model_overrides(Some(ToolKind::ClaudeCode.as_str()))
        .unwrap()
        .is_empty());
}

#[test]
fn protocol_choices_include_gemini_and_edit_saves_gemini() {
    assert!(
        PROTOCOL_CHOICES.iter().any(|(v, _)| *v == "gemini"),
        "PROTOCOL_CHOICES should include gemini"
    );

    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(
        &core,
        ToolKind::Agy,
        "gem",
        Some("https://generativelanguage.googleapis.com"),
    );
    let mut app = App::new(ToolKind::Agy, &core);

    app.start_edit();
    app.edit_next_field(); // -> Model
    app.edit_next_field(); // -> Protocol
                           // Cycle forward from "chat" until "gemini" is reached (bounded by choice count).
    for _ in 0..PROTOCOL_CHOICES.len() {
        if app.edit.as_ref().unwrap().protocol == "gemini" {
            break;
        }
        app.edit_cycle(true);
    }
    assert_eq!(app.edit.as_ref().unwrap().protocol, "gemini");
    app.submit_edit(&core);

    let saved = core
        .list(Some(ToolKind::Agy))
        .unwrap()
        .into_iter()
        .find(|p| p.id == "gem")
        .unwrap();
    assert_eq!(saved.protocol, ProviderProtocol::Gemini);
}

#[test]
fn import_current_captures_tool_config_into_providers() {
    let dir = tempfile::tempdir().unwrap();
    let claude_dir = dir.path().join("home").join(".claude");
    std::fs::create_dir_all(&claude_dir).unwrap();
    std::fs::write(
        claude_dir.join("settings.json"),
        serde_json::json!({
            "env": {
                "ANTHROPIC_BASE_URL": "https://imported.example/v1",
                "ANTHROPIC_AUTH_TOKEN": "sk-imported-123"
            }
        })
        .to_string(),
    )
    .unwrap();

    let core = test_core(&dir);
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    assert!(app.providers.is_empty());

    app.import_current(&core);
    assert!(
        app.providers.iter().any(|p| p.id == "imported"),
        "expected 'imported' provider after import_current: {:?}",
        app.providers
    );
    assert!(
        app.message
            .as_deref()
            .is_some_and(|m| m.contains("imported")),
        "expected import confirmation message: {:?}",
        app.message
    );
}

#[test]
fn direct_switch_requires_confirmation_and_enables_direct_mode() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(
        &core,
        ToolKind::ClaudeCode,
        "custom",
        Some("https://api.example/v1"),
    );
    let mut app = App::new(ToolKind::ClaudeCode, &core);

    app.request_direct_switch();
    assert_eq!(app.direct_confirm.as_deref(), Some("custom"));
    app.confirm_direct_switch(&core, false);
    assert!(app.direct_confirm.is_none());
    assert!(!core.is_direct(ToolKind::ClaudeCode).unwrap());

    app.request_direct_switch();
    app.confirm_direct_switch(&core, true);
    assert!(app.direct_confirm.is_none());
    assert!(core.is_direct(ToolKind::ClaudeCode).unwrap());
    assert_eq!(app.trust, xfade_core::security::TrustState::Direct);
}

#[test]
fn backups_picker_lists_and_restores_backup() {
    let dir = tempfile::tempdir().unwrap();
    let claude_dir = dir.path().join("home").join(".claude");
    std::fs::create_dir_all(&claude_dir).unwrap();
    let settings_path = claude_dir.join("settings.json");
    std::fs::write(
        &settings_path,
        r#"{"env":{"ANTHROPIC_MODEL":"orig-model"}}"#,
    )
    .unwrap();

    let core = test_core(&dir);
    add(
        &core,
        ToolKind::ClaudeCode,
        "custom",
        Some("https://api.example/v1"),
    );
    // Direct switch creates a backup of settings.json before overwriting it.
    core.use_provider(ToolKind::ClaudeCode, "custom", true)
        .unwrap();

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.open_backups(&core);
    let picker = app
        .backups_picker
        .as_ref()
        .expect("backups_picker should open when backups exist");
    assert!(!picker.items.is_empty());

    app.request_restore_backup();
    assert!(app.backups_picker.as_ref().unwrap().confirm_restore);
    app.confirm_restore_backup(&core, true);
    assert!(app.backups_picker.is_none());

    let restored = std::fs::read_to_string(&settings_path).unwrap();
    assert!(
        restored.contains("orig-model"),
        "expected backup restore to recover original file:\n{restored}"
    );
}

#[test]
fn switch_tool_resets_probe_and_model_probe_round_accumulators() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let mut app = App::new(ToolKind::ClaudeCode, &core);

    app.probe_round.ok = 2;
    app.probe_round.fail = 1;
    app.probe_round.worst_ms = 240;
    app.model_probe_round.ok = 3;
    app.model_probe_round.fail = 1;
    app.model_probe_round.total = 42;
    app.model_probe_round.keyring_err = true;

    app.next_tool(&core);

    assert_eq!(app.probe_round, ProbeRoundStats::default());
    assert_eq!(app.model_probe_round, ModelProbeRoundStats::default());
}

#[test]
fn template_sync_and_catalog_refresh_callbacks_clear_flags_and_update_state() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "p1", Some("http://gw:3000"));
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);
    app.model_map_open_template();

    assert!(app.begin_template_sync());
    assert!(!app.begin_template_sync(), "duplicate sync must be ignored");
    assert!(app.is_animating());

    app.apply_template_sync_result(
        &core,
        Ok(xfade_core::model_map_templates::TemplateSyncResult {
            source_url: "https://openrouter.ai/api/v1/models".into(),
            source_kind: xfade_core::model_map_templates::TemplateSyncSource::OpenRouterCatalog,
            templates_updated: 2,
            models_inspected: 50,
            output_path: "/tmp/model_map_templates.json".into(),
            templates: vec![],
        }),
    );
    assert!(!app.template_syncing);
    assert!(app
        .message
        .as_deref()
        .is_some_and(|m| m.contains("Synced 2 template(s)")));

    assert!(app.begin_catalog_refresh());
    assert!(
        !app.begin_catalog_refresh(),
        "duplicate refresh must be ignored"
    );
    app.apply_catalog_refresh_result(
        &core,
        Ok(xfade_core::service::CatalogRefreshReport {
            total_models: 12,
            providers: vec![],
        }),
    );
    assert!(!app.catalog_refreshing);
    assert!(app
        .message
        .as_deref()
        .is_some_and(|m| m.contains("Refreshed 12 catalog model(s)")));
}

#[test]
fn start_config_deferred_awaits_background_key_status() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let mut app = App::new(ToolKind::ClaudeCode, &core);

    app.start_config_deferred(&core);
    let cfg = app.config_edit.as_ref().unwrap();
    assert!(cfg.api_key_checking);
    assert!(!cfg.api_key_is_set);

    app.apply_global_key_status(true);
    let cfg = app.config_edit.as_ref().unwrap();
    assert!(!cfg.api_key_checking);
    assert!(cfg.api_key_is_set);
}

#[test]
fn text_cursor_supports_mid_string_insert_delete_home_end_and_paste() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "kimi", Some("https://gw/v1"));
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_edit();
    assert_eq!(app.active_screen(), ActiveScreen::Edit);

    // Move cursor to start, insert prefix, move right, delete forward, paste suffix.
    app.edit_cursor_home();
    app.edit_paste("api.");
    assert_eq!(app.edit.as_ref().unwrap().base_url, "api.https://gw/v1");

    app.edit_cursor_home();
    app.edit_delete_forward();
    app.edit_delete_forward();
    app.edit_delete_forward();
    app.edit_delete_forward();
    assert_eq!(app.edit.as_ref().unwrap().base_url, "https://gw/v1");

    app.edit_cursor_end();
    app.edit_cursor_left();
    app.edit_cursor_left();
    app.edit_char('2');
    assert_eq!(app.edit.as_ref().unwrap().base_url, "https://gw/2v1");

    app.edit_clear_field();
    assert_eq!(app.edit.as_ref().unwrap().base_url, "");
}

#[test]
fn model_map_explain_and_profile_save_reset_and_respect_text_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.add_provider(
        Provider::new(
            "devops",
            ToolKind::ClaudeCode,
            Some("https://api.anthropic.com".into()),
        ),
        Some("sk-devops"),
    )
    .unwrap();
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);

    // Opening explain sets cursor to end of default query and supports mid-string edits.
    app.text_cursor = 0;
    app.model_map_open_explain(&core);
    let default_len = "claude-sonnet-5-5[1m]".chars().count();
    assert_eq!(app.text_cursor, default_len);

    app.edit_cursor_home();
    app.edit_cursor_right();
    app.model_map_explain_delete(&core);
    app.model_map_explain_char(&core, 'L');
    assert_eq!(
        app.explain_overlay.as_ref().unwrap().query,
        "cLaude-sonnet-5-5[1m]"
    );
    app.model_map_explain_clear(&core);
    assert_eq!(app.explain_overlay.as_ref().unwrap().query, "");
    assert!(app.explain_overlay.as_ref().unwrap().result.is_none());
    app.model_map_close_explain();

    // Starting profile save resets stale cursor to 0 and edits at cursor position.
    app.text_cursor = 99;
    app.model_map_open_profile(&core);
    app.model_map_profile_start_save();
    assert_eq!(app.text_cursor, 0);

    app.model_map_profile_save_char('a');
    app.model_map_profile_save_char('c');
    app.edit_cursor_left();
    app.model_map_profile_save_char('b');
    assert_eq!(
        app.model_map
            .as_ref()
            .unwrap()
            .profile_picker
            .as_ref()
            .unwrap()
            .saving_name
            .as_deref(),
        Some("abc")
    );
    app.model_map_profile_save_backspace();
    assert_eq!(
        app.model_map
            .as_ref()
            .unwrap()
            .profile_picker
            .as_ref()
            .unwrap()
            .saving_name
            .as_deref(),
        Some("ac")
    );
}

#[test]
fn picker_filter_ranks_prefix_then_substring_then_subsequence() {
    let candidates: Vec<ModelCandidate> = ["kimi-k2.5", "k2-turbo", "moonshot-k2-vl", "glm-4"]
        .iter()
        .map(|id| ModelCandidate {
            id: (*id).to_string(),
            source: CandidateSource::Probed,
            context_window: None,
        })
        .collect();

    // Empty query keeps the original order.
    assert_eq!(filter_candidates(&candidates, ""), vec![0, 1, 2, 3]);

    // "k2": prefix (k2-turbo) < substring (kimi-k2.5, moonshot-k2-vl) < nothing.
    assert_eq!(filter_candidates(&candidates, "k2"), vec![1, 0, 2]);

    // Subsequence only: "kk5" is not a substring of kimi-k2.5 but is ordered in it.
    assert_eq!(filter_candidates(&candidates, "kk5"), vec![0]);

    // No match at all.
    assert!(filter_candidates(&candidates, "zzz").is_empty());
}

#[test]
fn picker_opens_only_on_model_fields_and_commits_into_them() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "glm", Some("http://gw:3000"));
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.model_probes.insert(
        "glm".into(),
        ModelProbeResult::Models(vec!["glm-4".into(), "glm-4-plus".into()]),
    );

    app.start_edit();
    // Base URL is not a model field.
    assert!(!app.open_model_picker(&core));
    assert!(app.model_picker.is_none());

    app.edit_next_field(); // -> Model
    assert!(app.open_model_picker(&core));
    let picker = app.model_picker.as_ref().unwrap();
    assert_eq!(picker.target, ModelPickerTarget::Edit);
    assert_eq!(picker.candidates.len(), 2);

    app.model_picker_step(true);
    app.model_picker_commit(&core);
    assert!(app.model_picker.is_none());
    assert_eq!(app.edit.as_ref().unwrap().model, "glm-4-plus");
}

#[test]
fn picker_offers_custom_row_when_query_matches_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "glm", Some("http://gw:3000"));
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.model_probes
        .insert("glm".into(), ModelProbeResult::Models(vec!["glm-4".into()]));
    app.start_edit();
    app.edit_next_field(); // -> Model
    app.open_model_picker(&core);

    for c in "custom-model".chars() {
        app.model_picker_char(c);
    }
    let rows = app.model_picker.as_ref().unwrap().rows();
    assert_eq!(rows, vec![PickerRow::Custom("custom-model".into())]);

    app.model_picker_commit(&core);
    assert_eq!(app.edit.as_ref().unwrap().model, "custom-model");
}

#[test]
fn picker_typing_filters_and_resets_selection() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "glm", Some("http://gw:3000"));
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.model_probes.insert(
        "glm".into(),
        ModelProbeResult::Models(vec!["glm-4".into(), "glm-4-plus".into(), "other".into()]),
    );
    app.start_edit();
    app.edit_next_field(); // -> Model
    app.open_model_picker(&core);

    app.model_picker_step(true);
    app.model_picker_step(true);
    assert_eq!(app.model_picker.as_ref().unwrap().selected, 2);

    app.model_picker_char('g');
    app.model_picker_char('l');
    app.model_picker_char('m');
    let p = app.model_picker.as_ref().unwrap();
    assert_eq!(p.selected, 0, "typing must reset the selection");
    // Only the two glm-* candidates match; "other" is gone. The typed text is
    // not one of them, so a custom row is appended last.
    assert_eq!(
        p.rows(),
        vec![
            PickerRow::Candidate(0),
            PickerRow::Candidate(1),
            PickerRow::Custom("glm".into()),
        ]
    );
}

#[test]
fn picker_commits_into_model_map_upstream_and_route_model() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "glm", Some("http://gw:3000"));
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.model_probes
        .insert("glm".into(), ModelProbeResult::Models(vec!["glm-4".into()]));

    app.start_model_map(&core);
    app.model_map_start_add();
    app.edit_next_field(); // Provider
    app.edit_next_field(); // Upstream
    assert!(app.open_model_picker(&core));
    app.model_picker_commit(&core);
    assert_eq!(
        app.model_map
            .as_ref()
            .unwrap()
            .editing
            .as_ref()
            .unwrap()
            .upstream_model,
        "glm-4"
    );
    app.cancel_edit();

    app.start_routes(&core);
    app.routes_start_edit_model();
    assert!(app.open_model_picker(&core));
    app.model_picker_commit(&core);
    assert_eq!(app.routes_edit.as_ref().unwrap().entries[0].model, "glm-4");
}

#[test]
fn picker_lists_models_already_configured_for_pi_and_opencode() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);

    // Pi reads back `extra.models` as an array of `{id}`; OpenCode as a map.
    let mut pi = Provider::new("pi", ToolKind::Pi, Some("http://gw:3000".into()));
    pi.extra = serde_json::json!({ "models": [{ "id": "pi-model" }] });
    core.add_provider(pi, Some("sk")).unwrap();

    let mut oc = Provider::new("oc", ToolKind::OpenCode, Some("http://gw:3000".into()));
    oc.extra = serde_json::json!({ "models": { "oc-model": {} } });
    core.add_provider(oc, Some("sk")).unwrap();

    let mut app = App::new(ToolKind::Pi, &core);
    app.start_add(&core);
    app.edit_next_field(); // Base URL
    app.edit_next_field(); // Model
    assert!(app.open_model_picker(&core));
    let ids: Vec<String> = app
        .model_picker
        .as_ref()
        .unwrap()
        .candidates
        .iter()
        .map(|c| c.id.clone())
        .collect();
    assert!(
        ids.contains(&"pi-model".to_string()),
        "Pi models array must be offered: {ids:?}"
    );
}

#[test]
fn model_list_toggles_and_commits_into_edit_form() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::Pi, "glm", Some("http://gw:3000"));
    let mut app = App::new(ToolKind::Pi, &core);
    app.model_probes.insert(
        "glm".into(),
        ModelProbeResult::Models(vec!["glm-4".into(), "glm-4-plus".into()]),
    );

    app.start_edit();
    assert!(app.open_model_list(&core));
    app.model_list_toggle(); // glm-4
    app.model_list_step(true);
    app.model_list_toggle(); // glm-4-plus
    app.model_list_commit();

    assert!(app.model_list.is_none());
    assert_eq!(
        app.edit.as_ref().unwrap().model_list,
        vec!["glm-4", "glm-4-plus"]
    );

    // Ticking the same row again removes it.
    app.open_model_list(&core);
    app.model_list_toggle();
    app.model_list_commit();
    assert_eq!(app.edit.as_ref().unwrap().model_list, vec!["glm-4-plus"]);
}

#[test]
fn model_list_select_visible_and_clear() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::Pi, "glm", Some("http://gw:3000"));
    let mut app = App::new(ToolKind::Pi, &core);
    app.model_probes.insert(
        "glm".into(),
        ModelProbeResult::Models(vec!["glm-4".into(), "other".into()]),
    );
    app.start_edit();
    app.open_model_list(&core);
    // A query that is itself a candidate id adds no custom row.
    for c in "glm-4".chars() {
        app.model_list_char(c);
    }
    app.model_list_select_visible();
    assert_eq!(app.model_list.as_ref().unwrap().chosen, vec!["glm-4"]);
    app.model_list_clear_selection();
    assert!(app.model_list.as_ref().unwrap().chosen.is_empty());

    // A query that is not one of the candidates offers a custom row.
    app.model_list_clear_query();
    app.model_list_char('z');
    let list = app.model_list.as_ref().unwrap();
    assert!(matches!(list.rows().last(), Some(PickerRow::Custom(s)) if s == "z"));
}

#[test]
fn submit_edit_persists_model_list_and_drops_it_when_empty() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::Pi, "glm", Some("http://gw:3000"));
    let mut app = App::new(ToolKind::Pi, &core);

    app.start_edit();
    app.edit.as_mut().unwrap().model_list = vec!["glm-4-air".into()];
    app.submit_edit(&core);
    let stored = core.db().get(ToolKind::Pi, "glm").unwrap().unwrap();
    assert_eq!(stored.extra["model_list"][0], "glm-4-air");

    // An empty list must not leave an empty array behind.
    app.start_edit();
    assert_eq!(app.edit.as_ref().unwrap().model_list, vec!["glm-4-air"]);
    app.edit.as_mut().unwrap().model_list.clear();
    app.submit_edit(&core);
    let stored = core.db().get(ToolKind::Pi, "glm").unwrap().unwrap();
    assert!(stored.extra.get("model_list").is_none());
}

#[test]
fn model_list_select_visible_skips_the_custom_filter_row() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::Pi, "glm", Some("http://gw:3000"));
    let mut app = App::new(ToolKind::Pi, &core);
    app.model_probes.insert(
        "glm".into(),
        ModelProbeResult::Models(vec!["glm-4".into(), "glm-4-air".into(), "other".into()]),
    );
    app.start_edit();
    app.open_model_list(&core);
    // "g" narrows the list to the glm-* rows and adds a custom row "g".
    app.model_list_char('g');
    app.model_list_select_visible();
    assert_eq!(
        app.model_list.as_ref().unwrap().chosen,
        vec!["glm-4", "glm-4-air"],
        "the filter text must not be ticked"
    );
}

#[test]
fn model_list_commit_fills_a_blank_default_model() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::Pi, "glm", Some("http://gw:3000"));
    let mut app = App::new(ToolKind::Pi, &core);
    app.model_probes.insert(
        "glm".into(),
        ModelProbeResult::Models(vec!["glm-4".into(), "glm-4-air".into()]),
    );
    app.start_edit();
    assert!(app.edit.as_ref().unwrap().model.is_empty());
    app.open_model_list(&core);
    app.model_list_step(true);
    app.model_list_toggle(); // glm-4-air
    app.model_list_commit();
    let edit = app.edit.as_ref().unwrap();
    assert_eq!(edit.model, "glm-4-air");
    assert_eq!(edit.model_list, vec!["glm-4-air"]);
}

#[test]
fn extra_model_list_mirrors_registered_ids_minus_default() {
    let extra = serde_json::json!({
        "model": "d",
        "model_list": ["a"],
        "models": [{"id": "b"}, {"id": "d"}],
    });
    assert_eq!(extra_model_list(&extra), vec!["a", "b"]);
    // OpenCode import shape, no default: every id is listed.
    let map = serde_json::json!({"models": {"x": {}, "y": {}}});
    assert_eq!(extra_model_list(&map), vec!["x", "y"]);
    assert!(extra_model_list(&serde_json::json!({})).is_empty());
}

#[test]
fn single_model_tools_reject_model_list_and_clean_stale_key() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    for tool in [
        ToolKind::ClaudeCode,
        ToolKind::Codex,
        ToolKind::Aider,
        ToolKind::Hermes,
    ] {
        let mut p = Provider::new("p", tool, Some("http://gw:3000".into()));
        p.extra = serde_json::json!({"model": "m1", "model_list": ["m1", "m2"]});
        core.add_provider(p, Some("sk-test")).unwrap();

        let mut app = App::new(tool, &core);
        app.start_edit();
        assert!(
            app.edit.as_ref().unwrap().model_list.is_empty(),
            "stale model_list must be ignored for {tool}"
        );
        assert!(
            !app.open_model_list(&core),
            "overlay must stay closed for {tool}"
        );
        assert!(app.model_list.is_none(), "{tool}");
        app.submit_edit(&core);
        let stored = core.db().get(tool, "p").unwrap().unwrap();
        assert_eq!(stored.extra["model"], "m1", "{tool}");
        assert!(
            stored.extra.get("model_list").is_none(),
            "stale model_list must be removed for {tool}"
        );

        app.start_add(&core);
        assert!(
            !app.open_model_list(&core),
            "overlay must stay closed for {tool}"
        );
        assert!(app.model_list.is_none(), "{tool}");
    }
}

#[test]
fn single_model_tools_preserve_model_metadata_on_edit() {
    for tool in [
        ToolKind::ClaudeCode,
        ToolKind::Codex,
        ToolKind::Aider,
        ToolKind::Hermes,
    ] {
        for models in [
            serde_json::json!({"m1": {"name": "One"}, "m2": {"name": "Two"}}),
            serde_json::json!([{"id": "m1", "name": "One"}, {"id": "m2", "name": "Two"}]),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let core = test_core(&dir);
            let mut provider = Provider::new("p", tool, Some("http://gw:3000".into()));
            provider.extra = serde_json::json!({
                "model": "m1",
                "model_list": ["m2"],
                "models": models,
            });
            core.add_provider(provider, Some("sk-test")).unwrap();
            let mut app = App::new(tool, &core);

            app.start_edit();
            app.submit_edit(&core);
            let stored = core.db().get(tool, "p").unwrap().unwrap();
            assert_eq!(stored.extra["models"], models, "{tool}");
            assert!(stored.extra.get("model_list").is_none(), "{tool}");

            app.start_edit();
            app.edit.as_mut().unwrap().model.clear();
            app.submit_edit(&core);
            let stored = core.db().get(tool, "p").unwrap().unwrap();
            assert!(stored.extra.get("model").is_none(), "{tool}");
            assert_eq!(stored.extra["models"], models, "{tool}");
        }
    }
}

#[test]
fn submit_add_persists_model_list_only_for_native_model_tools() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    for (tool, id, persisted) in [
        (ToolKind::ClaudeCode, "claude-x", false),
        (ToolKind::Pi, "pi-x", true),
    ] {
        let mut app = App::new(tool, &core);
        app.start_add(&core);
        {
            let add = app.add.as_mut().unwrap();
            add.id = id.into();
            add.base_url = "http://gw:3000".into();
            add.api_key = "sk-test".into();
            add.model = "m1".into();
            add.model_list = vec!["m2".into()];
        }
        app.submit_input(&core);
        let stored = core.db().get(tool, id).unwrap().unwrap();
        assert_eq!(stored.extra["model"], "m1", "{tool}");
        if persisted {
            assert_eq!(stored.extra["model_list"][0], "m2", "{tool}");
        } else {
            assert!(stored.extra.get("model_list").is_none(), "{tool}");
        }
    }
}

#[test]
fn submit_edit_untick_removes_model_from_native_models_shape() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);

    // Pi/OMP: extra.models is an array of {id}.
    let mut pi = Provider::new("pi", ToolKind::Pi, Some("http://x".into()));
    pi.extra = serde_json::json!({"model": "m1", "models": [{"id": "m1"}, {"id": "m2"}]});
    core.add_provider(pi, Some("k")).unwrap();
    let mut app = App::new(ToolKind::Pi, &core);
    app.start_edit();
    assert_eq!(app.edit.as_ref().unwrap().model_list, vec!["m2"]);
    app.edit.as_mut().unwrap().model_list.clear();
    app.submit_edit(&core);
    let stored = core.db().get(ToolKind::Pi, "pi").unwrap().unwrap();
    assert_eq!(stored.extra["models"], serde_json::json!([{"id": "m1"}]));
    assert_eq!(xfade_core::adapters::model_ids(&stored.extra), vec!["m1"]);

    // OpenCode: extra.models is an {id: {...}} map; kept entries keep their
    // hand-written metadata.
    let mut oc = Provider::new("oc", ToolKind::OpenCode, Some("http://x".into()));
    oc.extra = serde_json::json!({
        "model": "m1",
        "models": {"m1": {"name": "One"}, "m2": {"name": "Two"}},
    });
    core.add_provider(oc, Some("k")).unwrap();
    let mut app = App::new(ToolKind::OpenCode, &core);
    app.start_edit();
    assert_eq!(app.edit.as_ref().unwrap().model_list, vec!["m2"]);
    app.edit.as_mut().unwrap().model_list.clear();
    app.submit_edit(&core);
    let stored = core.db().get(ToolKind::OpenCode, "oc").unwrap().unwrap();
    assert_eq!(
        stored.extra["models"],
        serde_json::json!({"m1": {"name": "One"}})
    );
}

#[test]
fn auto_mode_only_cline_keeps_cline_tab_across_tab_switches() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::Cline, "cl", Some("http://cline"));

    let mut app = App::new(ToolKind::Cline, &core);
    assert_eq!(
        app.visible_tools,
        vec![ToolKind::ClaudeCode, ToolKind::Codex, ToolKind::Cline]
    );
    app.next_tool(&core);
    assert_eq!(app.tool, ToolKind::ClaudeCode);
    assert!(app.visible_tools.contains(&ToolKind::Cline));
    app.next_tool(&core);
    assert_eq!(app.tool, ToolKind::Codex);
    app.next_tool(&core);
    assert_eq!(app.tool, ToolKind::Cline);
}

#[test]
fn tool_picker_unticks_current_only_tool_and_counts_visible_tabs() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.update_visible_tools(&[ToolKind::ClaudeCode]).unwrap();

    // Open on Cline even though only Claude Code is explicitly saved.
    let mut app = App::new(ToolKind::Cline, &core);
    assert_eq!(
        app.visible_tools,
        vec![ToolKind::ClaudeCode, ToolKind::Cline]
    );

    app.open_tool_picker(&core);
    let picker = app.tool_picker.as_ref().unwrap();
    let claude_idx = ToolKind::ALL
        .iter()
        .position(|t| *t == ToolKind::ClaudeCode)
        .unwrap();
    let cline_idx = ToolKind::ALL
        .iter()
        .position(|t| *t == ToolKind::Cline)
        .unwrap();
    assert!(picker.ticked[claude_idx]);
    assert!(
        !picker.ticked[cline_idx],
        "current tool shown only by fallback must stay unticked until user ticks it"
    );

    // Committing without toggling must not persist Cline, and message counts both tabs.
    app.tool_picker_commit(&core);
    assert_eq!(
        core.config().visible_tool_kinds(),
        Some(vec![ToolKind::ClaudeCode])
    );
    assert_eq!(app.message.as_deref(), Some("2 tools shown"));
}

#[test]
fn tool_picker_unticking_configured_tool_stays_hidden_and_auto_restores() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::Cline, "cl", Some("http://cline"));

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    assert!(app.visible_tools.contains(&ToolKind::Cline));

    // Untick Cline and save.
    app.open_tool_picker(&core);
    let cline_idx = ToolKind::ALL
        .iter()
        .position(|t| *t == ToolKind::Cline)
        .unwrap();
    app.tool_picker.as_mut().unwrap().selected = cline_idx;
    app.tool_picker_toggle();
    app.tool_picker_commit(&core);

    // Reload and fresh App must keep Cline hidden while its providers stay intact.
    let fresh = App::new(ToolKind::ClaudeCode, &core);
    assert_eq!(
        fresh.visible_tools,
        vec![ToolKind::ClaudeCode, ToolKind::Codex]
    );
    assert_eq!(core.list(Some(ToolKind::Cline)).unwrap().len(), 1);

    // Adding a provider for another tool does not auto-add while in explicit mode.
    add(&core, ToolKind::Agy, "ag", Some("http://agy"));
    let fresh = App::new(ToolKind::ClaudeCode, &core);
    assert!(!fresh.visible_tools.contains(&ToolKind::Agy));

    // Resetting to auto brings back both Cline and Agy.
    app.open_tool_picker(&core);
    app.tool_picker_reset_auto(&core);
    assert!(app.tool_picker.is_none());
    assert_eq!(core.config().visible_tool_kinds(), None);
    assert_eq!(
        app.visible_tools,
        vec![
            ToolKind::ClaudeCode,
            ToolKind::Codex,
            ToolKind::Cline,
            ToolKind::Agy
        ]
    );
    assert!(app
        .message
        .as_deref()
        .unwrap()
        .contains("Auto tool tabs restored (4 tools shown)"));
}

#[test]
fn model_map_tab_cycling_and_actions_menu() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "p1", Some("http://p1"));

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);
    assert_eq!(app.model_map.as_ref().unwrap().tab, ModelMapTab::Rules);

    app.model_map_next_tab(&core);
    assert_eq!(app.model_map.as_ref().unwrap().tab, ModelMapTab::Templates);
    app.model_map_next_tab(&core);
    assert_eq!(app.model_map.as_ref().unwrap().tab, ModelMapTab::Profiles);
    app.model_map_next_tab(&core);
    assert_eq!(app.model_map.as_ref().unwrap().tab, ModelMapTab::Rules);

    app.model_map_prev_tab(&core);
    assert_eq!(app.model_map.as_ref().unwrap().tab, ModelMapTab::Profiles);

    app.model_map_open_actions();
    let items = app.model_map_actions_items();
    assert_eq!(items.len(), 7);
    assert_eq!(items[0].0, ModelMapAction::FixUnmatched);
    assert!(items[5].1.contains("models-merge: OFF"));
    app.model_map_actions_step(true);
    assert_eq!(
        app.model_map
            .as_ref()
            .unwrap()
            .actions_menu
            .as_ref()
            .unwrap()
            .selected,
        1
    );
    app.model_map_close_actions();
    assert!(app.model_map.as_ref().unwrap().actions_menu.is_none());
}

#[test]
fn model_map_keybindings_have_no_cross_mode_conflicts() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "p1", Some("http://p1"));
    core.db()
        .insert_request_log(&xfade_core::store::db::RequestLog {
            ts: "2099-01-01T00:00:00Z".to_string(),
            endpoint: "/v1/messages".into(),
            model: Some("unmatched-test".into()),
            provider_id: "p1".into(),
            tool: "claude".into(),
            status: 400,
            prompt_tokens: 0,
            completion_tokens: 0,
            cached_prompt_tokens: 0,
            cache_write_tokens: 0,
            duration_ms: 10,
            error: Some("unmatched".into()),
            session_id: None,
            cost_usd_micros: 0,
            route_match_status: Some("unmatched".into()),
            matched_tier: None,
            match_layer: None,
        })
        .unwrap();

    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);

    for tab in ModelMapTab::ALL {
        let mut app = App::new(ToolKind::ClaudeCode, &core);
        app.start_model_map(&core);
        app.model_map_switch_tab(&core, tab);

        // `?` always opens help, never explain.
        let eff = crate::tui::handle_model_map_key(&core, &mut app, key(KeyCode::Char('?')));
        assert_eq!(eff, ModelMapKeyEffect::None);
        assert!(app.show_help, "? must open help on {tab:?}");
        assert!(
            app.explain_overlay.is_none(),
            "? must not open explain on {tab:?}"
        );
        app.show_help = false;

        // `p` always probes models, never opens profiles.
        let eff = crate::tui::handle_model_map_key(&core, &mut app, key(KeyCode::Char('p')));
        let expected_probe = if tab == ModelMapTab::Templates {
            ModelMapKeyEffect::ProbeTemplate
        } else {
            ModelMapKeyEffect::ProbeAll
        };
        assert_eq!(eff, expected_probe, "p must probe on {tab:?}");

        // `g` never opens suggest.
        let _ = crate::tui::handle_model_map_key(&core, &mut app, key(KeyCode::Char('g')));
        assert!(app.model_map.as_ref().unwrap().suggest_overlay.is_none());

        // `f` opens unmatched fix ONLY on Rules.
        let _ = crate::tui::handle_model_map_key(&core, &mut app, key(KeyCode::Char('f')));
        assert_eq!(
            app.model_map.as_ref().unwrap().unmatched_overlay.is_some(),
            tab == ModelMapTab::Rules,
            "f must only open unmatched on Rules, got tab={tab:?}"
        );
        app.model_map_close_unmatched_fix();

        // `x` always opens actions menu.
        let _ = crate::tui::handle_model_map_key(&core, &mut app, key(KeyCode::Char('x')));
        assert!(
            app.model_map.as_ref().unwrap().actions_menu.is_some(),
            "x must open actions menu on {tab:?}"
        );
        app.model_map_close_actions();

        // `Tab` always cycles top-level tabs.
        let _ = crate::tui::handle_model_map_key(&core, &mut app, key(KeyCode::Tab));
        assert_ne!(
            app.model_map.as_ref().unwrap().tab,
            tab,
            "Tab must cycle away from {tab:?}"
        );
    }
}

#[test]
fn rules_cursor_moves_continuously_between_matrix_and_overrides() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "p1", Some("http://p1"));
    add(&core, ToolKind::ClaudeCode, "p2", Some("http://p2"));
    core.db().set_model_mapping("sonnet", "p1", "m1").unwrap();
    core.db().set_model_mapping("haiku", "p2", "m2").unwrap();

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);

    assert_eq!(
        app.model_map.as_ref().unwrap().rules_cursor,
        RulesCursor::Matrix {
            tier_idx: 0,
            provider_idx: 0
        }
    );
    app.model_map_rules_move_horiz(true);
    assert_eq!(
        app.model_map.as_ref().unwrap().rules_cursor,
        RulesCursor::Matrix {
            tier_idx: 0,
            provider_idx: 1
        }
    );
    app.model_map_rules_move_horiz(true);
    assert_eq!(
        app.model_map.as_ref().unwrap().rules_cursor,
        RulesCursor::Matrix {
            tier_idx: 0,
            provider_idx: 0
        }
    );

    // Step through 4 tiers -> 2 overrides -> wrap back to flagship.
    for expected in [
        RulesCursor::Matrix {
            tier_idx: 1,
            provider_idx: 0,
        },
        RulesCursor::Matrix {
            tier_idx: 2,
            provider_idx: 0,
        },
        RulesCursor::Matrix {
            tier_idx: 3,
            provider_idx: 0,
        },
        RulesCursor::Override(0),
        RulesCursor::Override(1),
        RulesCursor::Matrix {
            tier_idx: 0,
            provider_idx: 0,
        },
    ] {
        app.model_map_rules_move_vert(true);
        assert_eq!(app.model_map.as_ref().unwrap().rules_cursor, expected);
    }
}

#[test]
fn rules_navigation_safe_with_zero_providers() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);

    app.model_map_rules_move_vert(true);
    app.model_map_rules_move_vert(false);
    app.model_map_rules_move_horiz(true);
    app.model_map_rules_move_horiz(false);
    app.model_map_rules_enter(&core);
    app.model_map_rules_delete(&core);
    assert!(!app.is_model_picking());
}

#[test]
fn matrix_cell_picker_commit_and_clear_use_v2_route_plan_with_undo() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "p1", Some("http://p1"));
    core.db()
        .upsert_provider_catalog_batch("p1", &["glm-4.6".into()])
        .unwrap();

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);
    app.model_map_rules_enter(&core);
    assert!(app.is_model_picking());
    app.model_picker_commit(&core);

    let tier_rows = core
        .db()
        .list_tier_routes(Some(ToolKind::ClaudeCode.as_str()))
        .unwrap();
    assert_eq!(tier_rows.len(), 1);
    assert_eq!(tier_rows[0].tier, xfade_core::model_alias::Tier::Flagship);
    assert_eq!(tier_rows[0].provider_id, "p1");
    assert_eq!(tier_rows[0].upstream_model, "glm-4.6");
    assert_eq!(
        tier_rows[0].source,
        xfade_core::model_alias::RouteSource::Manual
    );
    assert!(core.db().get_model_mappings().unwrap().is_empty());

    // Delete cell via `d` -> clears v2 tier route with undo snapshot.
    app.model_map_rules_delete(&core);
    assert!(core
        .db()
        .list_tier_routes(Some(ToolKind::ClaudeCode.as_str()))
        .unwrap()
        .is_empty());
    assert!(app.message.as_deref().unwrap_or("").contains("undo:"));

    // Undo restores the cleared cell.
    app.model_map_undo(&core);
    assert_eq!(
        core.db()
            .list_tier_routes(Some(ToolKind::ClaudeCode.as_str()))
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn override_delete_does_not_remove_tier_matrix_cell() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "p1", Some("http://p1"));
    core.db()
        .set_model_mapping("sonnet", "p1", "legacy-m")
        .unwrap();

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);
    app.model_map_commit_matrix_cell(&core, xfade_core::model_alias::Tier::Flagship, "p1", "v2-m");
    // Jump cursor to Override(0)
    app.model_map.as_mut().unwrap().rules_cursor = RulesCursor::Override(0);
    app.model_map_rules_delete(&core);

    assert!(core.db().get_model_mappings().unwrap().is_empty());
    assert!(app
        .message
        .as_deref()
        .unwrap_or("")
        .contains("Tier Matrix unchanged"));
    assert_eq!(
        core.db()
            .list_tier_routes(Some(ToolKind::ClaudeCode.as_str()))
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn add_override_enter_auto_opens_model_picker_and_commits() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "p1", Some("http://p1"));
    core.db()
        .upsert_provider_catalog_batch("p1", &["glm-4.6".into()])
        .unwrap();

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);
    app.model_map_start_add();
    for ch in "opus-custom".chars() {
        app.edit_char(ch);
    }
    app.submit_input(&core);
    assert!(
        app.is_model_picking(),
        "Enter on alias must auto-open ModelPicker"
    );
    app.model_picker_commit(&core);

    assert!(app.model_map.as_ref().unwrap().editing.is_none());
    let mappings = core.db().get_model_mappings().unwrap();
    assert_eq!(
        mappings
            .get("opus-custom")
            .and_then(|m| m.get("p1"))
            .map(String::as_str),
        Some("glm-4.6")
    );
}

#[test]
fn unmatched_fix_enter_opens_model_picker_and_updates_item() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "p1", Some("http://p1"));
    core.db()
        .upsert_provider_catalog_batch("p1", &["glm-4.6".into(), "glm-4.7".into()])
        .unwrap();
    core.db()
        .insert_request_log(&xfade_core::store::db::RequestLog {
            ts: "2099-01-01T00:00:00Z".to_string(),
            endpoint: "/v1/messages".into(),
            model: Some("weird-x".into()),
            provider_id: "p1".into(),
            tool: "claude".into(),
            status: 400,
            prompt_tokens: 0,
            completion_tokens: 0,
            cached_prompt_tokens: 0,
            cache_write_tokens: 0,
            duration_ms: 20,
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
    app.model_map_open_unmatched_fix(&core);
    assert!(app.model_map_open_unmatched_picker(&core));
    app.model_picker_step(true);
    app.model_picker_commit(&core);
    assert_eq!(
        app.model_map
            .as_ref()
            .unwrap()
            .unmatched_overlay
            .as_ref()
            .unwrap()
            .items[0]
            .upstream_model,
        "glm-4.7"
    );
}

#[test]
fn matrix_col_offset_tracks_cursor_with_six_providers() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    for i in 1..=6 {
        add(
            &core,
            ToolKind::ClaudeCode,
            &format!("p{i}"),
            Some(&format!("http://p{i}")),
        );
    }
    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);

    for _ in 0..5 {
        app.model_map_rules_move_horiz(true);
    }
    let mm = app.model_map.as_ref().unwrap();
    let RulesCursor::Matrix { provider_idx, .. } = mm.rules_cursor else {
        panic!("expected Matrix cursor");
    };
    assert_eq!(provider_idx, 5);
    assert!(
        provider_idx >= mm.matrix_col_offset && provider_idx < mm.matrix_col_offset + 4,
        "provider_idx={provider_idx} outside window starting at {}",
        mm.matrix_col_offset
    );

    // Wrapping back to 0 must reset offset so column 0 is visible.
    app.model_map_rules_move_horiz(true);
    let mm = app.model_map.as_ref().unwrap();
    assert_eq!(mm.matrix_col_offset, 0);
}

#[test]
fn explain_bar_default_query_per_tool_and_session_memory() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "p1", Some("http://p1"));
    let mut cx = Provider::new("cx1", ToolKind::Codex, Some("http://cx1".into()));
    cx.extra = serde_json::json!({ "model": "gpt-5.3-codex" });
    core.add_provider(cx, Some("sk-cx")).unwrap();

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);
    assert_eq!(
        app.model_map.as_ref().unwrap().explain_bar.query,
        "claude-sonnet-5-5[1m]"
    );

    // Edit query, close, reopen -> session remembers it.
    app.focus_explain_bar(&core, false);
    app.edit_clear_field();
    for ch in "haiku".chars() {
        app.explain_bar_char(&core, ch);
    }
    app.cancel_edit(); // exit bar focus
    app.cancel_edit(); // exit Model Map
    app.start_model_map(&core);
    assert_eq!(app.model_map.as_ref().unwrap().explain_bar.query, "haiku");

    // Fresh Codex app without session memory defaults to configured model.
    let mut codex_app = App::new(ToolKind::Codex, &core);
    codex_app.start_model_map(&core);
    assert_eq!(
        codex_app.model_map.as_ref().unwrap().explain_bar.query,
        "gpt-5.3-codex"
    );
}

#[test]
fn explain_bar_refreshes_immediately_after_matrix_and_override_edits() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "p1", Some("http://p1"));

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);
    app.model_map_commit_matrix_cell(
        &core,
        xfade_core::model_alias::Tier::Balanced,
        "p1",
        "sonnet-live-v2",
    );
    let has_v2 = app
        .model_map
        .as_ref()
        .unwrap()
        .explain_bar
        .result
        .as_ref()
        .is_some_and(|r| {
            r.entries
                .iter()
                .any(|e| e.model_override.as_deref() == Some("sonnet-live-v2"))
        });
    assert!(has_v2, "explain bar must refresh right after matrix edit");

    app.model_map_clear_matrix_cell(&core, xfade_core::model_alias::Tier::Balanced, "p1");
    let still_v2 = app
        .model_map
        .as_ref()
        .unwrap()
        .explain_bar
        .result
        .as_ref()
        .is_some_and(|r| {
            r.entries
                .iter()
                .any(|e| e.model_override.as_deref() == Some("sonnet-live-v2"))
        });
    assert!(
        !still_v2,
        "explain bar must refresh right after matrix clear"
    );
}

#[test]
fn explain_bar_focus_swallows_shortcuts_and_enter_expands_overlay() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "p1", Some("http://p1"));

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.last_term_height = 24;
    app.start_model_map(&core);
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);

    let _ = crate::tui::handle_model_map_key(&core, &mut app, key(KeyCode::Char('/')));
    assert!(app.model_map.as_ref().unwrap().explain_bar.focused);

    // Clear and type shortcut characters -> must enter query text.
    let _ = crate::tui::handle_model_map_key(
        &core,
        &mut app,
        KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL),
    );
    for ch in ['q', 'x', '/', '?'] {
        let _ = crate::tui::handle_model_map_key(&core, &mut app, key(KeyCode::Char(ch)));
    }
    assert!(app.is_model_mapping(), "q must not close Model Map");
    assert!(!app.show_help, "? must not open Help while bar focused");
    assert!(
        app.model_map.as_ref().unwrap().actions_menu.is_none(),
        "x must not open Actions while bar focused"
    );
    assert_eq!(app.model_map.as_ref().unwrap().explain_bar.query, "qx/?");

    // Enter expands into full explain overlay with the same query.
    let _ = crate::tui::handle_model_map_key(&core, &mut app, key(KeyCode::Enter));
    assert!(!app.model_map.as_ref().unwrap().explain_bar.focused);
    assert_eq!(
        app.explain_overlay.as_ref().map(|e| e.query.as_str()),
        Some("qx/?")
    );
    let _ = crate::tui::handle_model_map_key(&core, &mut app, key(KeyCode::Esc));
    assert!(app.explain_overlay.is_none());

    // Focus -> Esc unfocuses while preserving query.
    let _ = crate::tui::handle_model_map_key(&core, &mut app, key(KeyCode::Char('/')));
    assert!(app.model_map.as_ref().unwrap().explain_bar.focused);
    let _ = crate::tui::handle_model_map_key(&core, &mut app, key(KeyCode::Esc));
    assert!(!app.model_map.as_ref().unwrap().explain_bar.focused);
    assert_eq!(app.model_map.as_ref().unwrap().explain_bar.query, "qx/?");
}

#[test]
fn explain_bar_short_terminal_opens_full_overlay_directly() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "p1", Some("http://p1"));

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.last_term_height = 20;
    app.start_model_map(&core);

    let _ = crate::tui::handle_model_map_key(
        &core,
        &mut app,
        KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE),
    );
    assert!(
        app.explain_overlay.is_some(),
        "short terminal must open full explain overlay directly on /"
    );
    assert!(!app.model_map.as_ref().unwrap().explain_bar.focused);
}

#[test]
fn templates_tab_initializes_and_applies_back_to_rules() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "p1", Some("http://p1"));
    core.db()
        .upsert_provider_catalog_batch(
            "p1",
            &[
                "claude-opus-4-6".into(),
                "claude-sonnet-4-5".into(),
                "claude-haiku-4-5".into(),
            ],
        )
        .unwrap();

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);
    app.model_map_switch_tab(&core, ModelMapTab::Templates);

    let tp = app
        .model_map
        .as_ref()
        .unwrap()
        .template_picker
        .as_ref()
        .expect("template_picker must initialize on tab entry");
    assert_eq!(tp.focus, TemplateFocus::List);
    assert!(tp.plan_preview.is_some());

    let _ = crate::tui::handle_model_map_key(
        &core,
        &mut app,
        KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
    );
    assert_eq!(app.model_map.as_ref().unwrap().tab, ModelMapTab::Rules);
    assert!(app.model_map.as_ref().unwrap().template_picker.is_none());
    assert!(app.model_map.as_ref().unwrap().explain_bar.result.is_some());
}

#[test]
fn templates_row_edit_uses_model_picker_and_d_clears() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "p1", Some("http://p1"));
    core.db()
        .upsert_provider_catalog_batch("p1", &["glm-4.6".into(), "glm-4.7".into()])
        .unwrap();

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);
    app.model_map_switch_tab(&core, ModelMapTab::Templates);
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);

    // `e` enters right-pane row focus.
    let _ = crate::tui::handle_model_map_key(&core, &mut app, key(KeyCode::Char('e')));
    assert_eq!(
        app.model_map
            .as_ref()
            .unwrap()
            .template_picker
            .as_ref()
            .unwrap()
            .focus,
        TemplateFocus::Rows
    );

    // `Enter` opens ModelPicker scoped to that row's provider.
    let _ = crate::tui::handle_model_map_key(&core, &mut app, key(KeyCode::Enter));
    assert!(app.is_model_picking());
    app.model_picker_step(true); // glm-4.7
    app.model_picker_commit(&core);
    let tp = app
        .model_map
        .as_ref()
        .unwrap()
        .template_picker
        .as_ref()
        .unwrap();
    assert_eq!(tp.preview[0].upstream_model, "glm-4.7");
    assert!(tp.has_manual_edits);

    // `d` clears the selected row.
    let _ = crate::tui::handle_model_map_key(&core, &mut app, key(KeyCode::Char('d')));
    assert!(app
        .model_map
        .as_ref()
        .unwrap()
        .template_picker
        .as_ref()
        .unwrap()
        .preview[0]
        .upstream_model
        .is_empty());

    // `Esc` returns to List focus (does not exit Model Map).
    let _ = crate::tui::handle_model_map_key(&core, &mut app, key(KeyCode::Esc));
    assert!(app.is_model_mapping());
    assert_eq!(
        app.model_map
            .as_ref()
            .unwrap()
            .template_picker
            .as_ref()
            .unwrap()
            .focus,
        TemplateFocus::List
    );
}

#[test]
fn templates_force_toggle_uses_shift_f_not_lowercase_f() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "p1", Some("http://p1"));

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);
    app.model_map_switch_tab(&core, ModelMapTab::Templates);

    let _ = crate::tui::handle_model_map_key(
        &core,
        &mut app,
        KeyEvent::new(KeyCode::Char('f'), KeyModifiers::NONE),
    );
    assert!(
        !app.model_map
            .as_ref()
            .unwrap()
            .template_picker
            .as_ref()
            .unwrap()
            .force_manual
    );

    let _ = crate::tui::handle_model_map_key(
        &core,
        &mut app,
        KeyEvent::new(KeyCode::Char('F'), KeyModifiers::SHIFT),
    );
    assert!(
        app.model_map
            .as_ref()
            .unwrap()
            .template_picker
            .as_ref()
            .unwrap()
            .force_manual
    );
}

#[test]
fn profiles_tab_save_switch_delete_and_refreshes_explain() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "p1", Some("http://p1"));
    core.db()
        .set_model_mapping("sonnet", "p1", "sonnet-dev-m")
        .unwrap();

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);
    app.model_map_switch_tab(&core, ModelMapTab::Profiles);
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);

    // Save current mapping as profile "dev"
    let _ = crate::tui::handle_model_map_key(&core, &mut app, key(KeyCode::Char('s')));
    for ch in "dev".chars() {
        let _ = crate::tui::handle_model_map_key(&core, &mut app, key(KeyCode::Char(ch)));
    }
    let _ = crate::tui::handle_model_map_key(&core, &mut app, key(KeyCode::Enter));
    assert_eq!(core.db().list_model_map_profiles().unwrap().len(), 1);

    // Remove mapping, toggle mode, switch profile -> restores mapping and refreshes explain bar.
    core.db()
        .remove_model_mapping("sonnet", Some("p1"))
        .unwrap();
    let _ = crate::tui::handle_model_map_key(&core, &mut app, key(KeyCode::Char(' ')));
    assert!(
        app.model_map
            .as_ref()
            .unwrap()
            .profile_picker
            .as_ref()
            .unwrap()
            .merge
    );
    let _ = crate::tui::handle_model_map_key(&core, &mut app, key(KeyCode::Enter));
    assert!(core
        .db()
        .get_model_mappings()
        .unwrap()
        .contains_key("sonnet"));
    assert!(app.model_map.as_ref().unwrap().explain_bar.result.is_some());

    // Delete profile with `d`
    app.model_map_switch_tab(&core, ModelMapTab::Profiles);
    let _ = crate::tui::handle_model_map_key(&core, &mut app, key(KeyCode::Char('d')));
    assert!(core.db().list_model_map_profiles().unwrap().is_empty());
}

#[test]
fn actions_menu_dispatches_all_seven_actions() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "p1", Some("http://p1"));
    core.db()
        .upsert_provider_catalog_batch("p1", &["claude-sonnet-4-5".into()])
        .unwrap();

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);

    let items = app.model_map_actions_items();
    let kinds: Vec<_> = items.iter().map(|(k, _)| *k).collect();
    assert_eq!(
        kinds,
        vec![
            ModelMapAction::FixUnmatched,
            ModelMapAction::Explain,
            ModelMapAction::Suggest,
            ModelMapAction::RefreshCatalog,
            ModelMapAction::SyncTemplates,
            ModelMapAction::ToggleMerge,
            ModelMapAction::Undo,
        ]
    );

    // 1: Explain
    app.model_map_open_actions();
    app.model_map
        .as_mut()
        .unwrap()
        .actions_menu
        .as_mut()
        .unwrap()
        .selected = 1;
    assert_eq!(app.model_map_actions_run(&core), ModelMapKeyEffect::None);
    assert!(app.explain_overlay.is_some());
    app.model_map_close_explain();

    // 2: Suggest
    app.model_map_open_actions();
    app.model_map
        .as_mut()
        .unwrap()
        .actions_menu
        .as_mut()
        .unwrap()
        .selected = 2;
    assert_eq!(app.model_map_actions_run(&core), ModelMapKeyEffect::None);
    assert!(app.model_map.as_ref().unwrap().suggest_overlay.is_some());
    app.model_map_close_suggest();

    // 3: RefreshCatalog
    app.model_map_open_actions();
    app.model_map
        .as_mut()
        .unwrap()
        .actions_menu
        .as_mut()
        .unwrap()
        .selected = 3;
    assert_eq!(
        app.model_map_actions_run(&core),
        ModelMapKeyEffect::RefreshCatalog
    );
    app.catalog_refreshing = false;

    // 4: SyncTemplates
    app.model_map_open_actions();
    app.model_map
        .as_mut()
        .unwrap()
        .actions_menu
        .as_mut()
        .unwrap()
        .selected = 4;
    assert_eq!(
        app.model_map_actions_run(&core),
        ModelMapKeyEffect::SyncTemplates
    );
    app.template_syncing = false;

    // 5: ToggleMerge
    assert!(!app.model_map.as_ref().unwrap().models_merge);
    app.model_map_open_actions();
    app.model_map
        .as_mut()
        .unwrap()
        .actions_menu
        .as_mut()
        .unwrap()
        .selected = 5;
    assert_eq!(app.model_map_actions_run(&core), ModelMapKeyEffect::None);
    assert!(app.model_map.as_ref().unwrap().models_merge);

    // 6: Undo (no snapshot -> error message handled cleanly)
    app.model_map_open_actions();
    app.model_map
        .as_mut()
        .unwrap()
        .actions_menu
        .as_mut()
        .unwrap()
        .selected = 6;
    assert_eq!(app.model_map_actions_run(&core), ModelMapKeyEffect::None);
    assert!(app.message.is_some());

    // 0: FixUnmatched (0 unmatched -> clean notice)
    app.model_map_open_actions();
    app.model_map
        .as_mut()
        .unwrap()
        .actions_menu
        .as_mut()
        .unwrap()
        .selected = 0;
    assert_eq!(app.model_map_actions_run(&core), ModelMapKeyEffect::None);
    assert!(app
        .message
        .as_deref()
        .unwrap_or("")
        .contains("No unmatched"));
}

#[test]
fn routes_explain_bar_focus_expand_and_esc_preserves_routes() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "p1", Some("http://p1"));

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.last_term_height = 24;
    app.start_routes(&core);
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);

    assert_eq!(
        app.routes_edit.as_ref().unwrap().explain_bar.query,
        "claude-sonnet-5-5[1m]"
    );

    crate::tui::handle_routes_key(&core, &mut app, key(KeyCode::Char('/')));
    assert!(app.routes_edit.as_ref().unwrap().explain_bar.focused);

    // Clear and type 'q' -> must go into query, not close Routes.
    crate::tui::handle_routes_key(
        &core,
        &mut app,
        KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL),
    );
    crate::tui::handle_routes_key(&core, &mut app, key(KeyCode::Char('q')));
    assert!(app.is_routing());
    assert_eq!(app.routes_edit.as_ref().unwrap().explain_bar.query, "q");

    // Enter expands shared full explain overlay.
    crate::tui::handle_routes_key(&core, &mut app, key(KeyCode::Enter));
    assert!(app.explain_overlay.is_some());
    assert!(!app.routes_edit.as_ref().unwrap().explain_bar.focused);

    // Esc closes overlay without closing Routes.
    crate::tui::handle_routes_key(&core, &mut app, key(KeyCode::Esc));
    assert!(app.explain_overlay.is_none());
    assert!(app.is_routing());

    // Focus bar -> Esc unfocuses without closing Routes.
    crate::tui::handle_routes_key(&core, &mut app, key(KeyCode::Char('/')));
    assert!(app.routes_edit.as_ref().unwrap().explain_bar.focused);
    crate::tui::handle_routes_key(&core, &mut app, key(KeyCode::Esc));
    assert!(!app.routes_edit.as_ref().unwrap().explain_bar.focused);
    assert!(app.is_routing());
}

#[test]
fn review_fix_profile_switch_and_suggest_reset_tab_and_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "p1", Some("http://p1"));
    core.db().set_model_mapping("sonnet", "p1", "m1").unwrap();
    core.db()
        .save_model_map_profile("empty-ish", "", None)
        .unwrap();
    core.db()
        .remove_model_mapping("sonnet", Some("p1"))
        .unwrap();

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);
    // Simulate cursor previously on Override(3) (past new row count)
    app.model_map.as_mut().unwrap().rules_cursor = RulesCursor::Override(3);
    app.model_map_switch_tab(&core, ModelMapTab::Profiles);
    app.model_map_profile_switch(&core);
    let mm = app.model_map.as_ref().unwrap();
    assert_eq!(
        mm.tab,
        ModelMapTab::Rules,
        "profile switch must return mm.tab to Rules"
    );
    assert_eq!(
        mm.rules_cursor,
        RulesCursor::Matrix {
            tier_idx: 0,
            provider_idx: 0
        },
        "profile switch must reset stale Override cursor"
    );

    // Suggest opened from Templates must also reset mm.tab to Rules.
    app.model_map_switch_tab(&core, ModelMapTab::Templates);
    app.model_map_open_suggest(&core);
    assert_eq!(app.model_map.as_ref().unwrap().tab, ModelMapTab::Rules);
}

#[test]
fn review_fix_resize_below_22_unfocuses_explain_bar() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "p1", Some("http://p1"));

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);
    app.focus_explain_bar(&core, false);
    assert!(app.model_map.as_ref().unwrap().explain_bar.focused);
    app.handle_terminal_resize(20);
    assert!(!app.model_map.as_ref().unwrap().explain_bar.focused);

    app.cancel_edit();
    app.start_routes(&core);
    app.focus_explain_bar(&core, false);
    assert!(app.routes_edit.as_ref().unwrap().explain_bar.focused);
    app.handle_terminal_resize(20);
    assert!(!app.routes_edit.as_ref().unwrap().explain_bar.focused);
}

#[test]
fn review_fix_paste_into_explain_bar_updates_last_query() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "p1", Some("http://p1"));

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);
    app.focus_explain_bar(&core, false);
    app.edit_clear_field();
    app.edit_paste("claude-opus-4-6");
    app.refresh_explain_bar(&core);
    assert_eq!(app.last_explain_query.as_deref(), Some("claude-opus-4-6"));
}

#[test]
fn audit_fix_routes_explain_reflects_unsaved_draft_edits() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "p1", Some("http://p1"));
    add(&core, ToolKind::ClaudeCode, "p2", Some("http://p2"));
    // Even if tool_routes is pinned to p1, editing global routes in Proxy Routes
    // must preview the draft entries rather than stale persisted routes.
    core.db()
        .set_tool_routes("claude", &["p1".into()], None, "chat")
        .unwrap();
    core.db()
        .set_routes(&["p1".into(), "p2".into()], None, "chat")
        .unwrap();

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_routes(&core);
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);

    // Move to p2 and push it ahead of p1 using '+'.
    crate::tui::handle_routes_key(&core, &mut app, key(KeyCode::Down));
    crate::tui::handle_routes_key(&core, &mut app, key(KeyCode::Char('+')));
    let entries = &app
        .routes_edit
        .as_ref()
        .unwrap()
        .explain_bar
        .result
        .as_ref()
        .unwrap()
        .entries;
    assert_eq!(
        entries.first().map(|e| e.route_id.as_str()),
        Some("p2"),
        "unsaved reorder must immediately update Routes Explain bar"
    );

    // Set an unsaved fixed model on p2 and confirm Explain bar picks it up.
    crate::tui::handle_routes_key(&core, &mut app, key(KeyCode::Char('e')));
    for ch in "custom-p2".chars() {
        crate::tui::handle_routes_key(&core, &mut app, key(KeyCode::Char(ch)));
    }
    crate::tui::handle_routes_key(&core, &mut app, key(KeyCode::Enter));
    let first = &app
        .routes_edit
        .as_ref()
        .unwrap()
        .explain_bar
        .result
        .as_ref()
        .unwrap()
        .entries[0];
    assert_eq!(first.route_id, "p2");
    assert_eq!(first.model_override.as_deref(), Some("custom-p2"));

    // Toggle p2 off: Explain bar must immediately drop p2 and lead with p1.
    crate::tui::handle_routes_key(&core, &mut app, key(KeyCode::Char(' ')));
    let entries_after = &app
        .routes_edit
        .as_ref()
        .unwrap()
        .explain_bar
        .result
        .as_ref()
        .unwrap()
        .entries;
    assert_eq!(
        entries_after.first().map(|e| e.route_id.as_str()),
        Some("p1")
    );
}

#[test]
fn audit_fix_templates_preserve_manual_edits_on_async_refresh_and_hl_keys() {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "p1", Some("http://p1"));
    add(&core, ToolKind::ClaudeCode, "p2", Some("http://p2"));

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);

    // Switch to Templates tab and verify h/l cycle provider in List focus.
    app.model_map_switch_tab(&core, ModelMapTab::Templates);
    let prov_before = app
        .model_map
        .as_ref()
        .unwrap()
        .template_picker
        .as_ref()
        .unwrap()
        .provider_idx;
    crate::tui::handle_model_map_key(&core, &mut app, key(KeyCode::Char('l')));
    let prov_after_l = app
        .model_map
        .as_ref()
        .unwrap()
        .template_picker
        .as_ref()
        .unwrap()
        .provider_idx;
    assert_ne!(prov_before, prov_after_l, "l must cycle template provider");
    crate::tui::handle_model_map_key(&core, &mut app, key(KeyCode::Char('h')));
    assert_eq!(
        app.model_map
            .as_ref()
            .unwrap()
            .template_picker
            .as_ref()
            .unwrap()
            .provider_idx,
        prov_before,
        "h must cycle template provider back"
    );

    // Enter Row Edit, cycle row provider with l/h, and manually pick a model on row 0.
    app.model_map_template_enter_row_focus();
    let row0_prov = app
        .model_map
        .as_ref()
        .unwrap()
        .template_picker
        .as_ref()
        .unwrap()
        .preview[0]
        .provider_id
        .clone();
    crate::tui::handle_model_map_key(&core, &mut app, key(KeyCode::Char('l')));
    let row0_prov_after = app
        .model_map
        .as_ref()
        .unwrap()
        .template_picker
        .as_ref()
        .unwrap()
        .preview[0]
        .provider_id
        .clone();
    assert_ne!(row0_prov, row0_prov_after, "l must cycle row provider");

    assert!(app.model_map_template_open_row_picker(&core));
    for ch in "my-manual-model".chars() {
        app.model_picker_char(ch);
    }
    app.model_picker_commit(&core);

    // Simulate a late background probe finishing for p1/p2.
    app.model_probes.insert(
        "p1".into(),
        ModelProbeResult::Models(vec!["claude-sonnet-5-5".into(), "claude-haiku-5-5".into()]),
    );
    app.model_map_template_refresh_preview_preserve_manual();

    let tp = app
        .model_map
        .as_ref()
        .unwrap()
        .template_picker
        .as_ref()
        .unwrap();
    assert!(tp.has_manual_edits);
    assert_eq!(
        tp.preview[0].upstream_model, "my-manual-model",
        "async probe refresh must not overwrite manual row edit"
    );
}

#[test]
fn audit_fix_empty_matrix_providers_skips_invisible_matrix_rows() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    core.db().set_model_mapping("a1", "*", "m1").unwrap();
    core.db().set_model_mapping("a2", "*", "m2").unwrap();

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);
    assert_eq!(
        app.model_map.as_ref().unwrap().rules_cursor,
        RulesCursor::Override(0),
        "with zero concrete providers, initial cursor should land on first override"
    );

    app.model_map_rules_move_vert(true);
    assert_eq!(
        app.model_map.as_ref().unwrap().rules_cursor,
        RulesCursor::Override(1)
    );
    app.model_map_rules_move_vert(true);
    assert_eq!(
        app.model_map.as_ref().unwrap().rules_cursor,
        RulesCursor::Override(0),
        "moving vertically must wrap across overrides without invisible matrix rows"
    );
}

#[test]
fn audit_fix_toggle_merge_and_catalog_refresh_update_explain_bar() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir);
    add(&core, ToolKind::ClaudeCode, "p1", Some("http://p1"));
    add(&core, ToolKind::ClaudeCode, "p2", Some("http://p2"));
    core.db()
        .set_routes(&["p1".into(), "p2".into()], None, "chat")
        .unwrap();
    let mut pinned = xfade_core::store::db::ModelRoutes::new();
    pinned.insert(
        "claude-sonnet-5-5[1m]".into(),
        xfade_core::store::db::ModelRoute {
            route_id: "p2".into(),
            upstream_model: "p2-sonnet".into(),
        },
    );
    core.db().set_model_routes(&pinned).unwrap();

    let mut app = App::new(ToolKind::ClaudeCode, &core);
    app.start_model_map(&core);
    assert_eq!(
        app.model_map
            .as_ref()
            .unwrap()
            .explain_bar
            .result
            .as_ref()
            .unwrap()
            .entries[0]
            .route_id,
        "p1"
    );

    // Toggling models-merge ON must immediately refresh Explain bar to reflect p2 pin.
    app.model_map_toggle_merge(&core);
    assert_eq!(
        app.model_map
            .as_ref()
            .unwrap()
            .explain_bar
            .result
            .as_ref()
            .unwrap()
            .entries[0]
            .route_id,
        "p2"
    );
}
