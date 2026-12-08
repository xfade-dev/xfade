pub mod app;
pub mod ui;

use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{backend::CrosstermBackend, Terminal};
use std::io::{self, IsTerminal};
use std::sync::mpsc;
use std::time::Duration;
use xfade_core::store::db::{StatsGroupBy, StatsRow};
use xfade_core::{Core, CoreError, Result, ToolKind};

use app::{probe_latency, probe_target, App, ModelProbeResult};

/// Run the interactive TUI for a given tool.
///
/// Keys (list mode): j/k or arrows to move, Enter to switch, `t` to probe the
/// selected provider's latency, `a`/`e`/`d` to add/edit/remove it, `g` for
/// global defaults, Tab to cycle tools, q or Ctrl+C to quit.
///
/// Non-TTY degradation: when stdin/stdout is not a terminal (pipes, CI,
/// redirect), print the plain provider list instead of failing inside
/// crossterm's input reader.
///
/// Terminal safety: raw mode + alternate screen are restored via a panic hook,
/// so a panic never leaves the user with a hidden cursor / garbled terminal.
pub fn run_tui(core: &Core, tool: ToolKind) -> Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return print_plain_list(core, tool);
    }

    // ── Terminal setup ────────────────────────────────────────────────
    enable_raw_mode().map_err(|e| CoreError::Proxy(format!("enable raw mode: {e}")))?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)
        .map_err(|e| CoreError::Proxy(format!("enter alternate screen: {e}")))?;

    // Restore the terminal on panic so it never stays garbled / cursor-hidden.
    let original_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(io::stdout(), LeaveAlternateScreen, crossterm::cursor::Show);
        original_hook(info);
    }));

    let backend = CrosstermBackend::new(stdout);
    let mut terminal = match Terminal::new(backend) {
        Ok(t) => t,
        Err(e) => {
            let _ = disable_raw_mode();
            let _ = execute!(io::stdout(), LeaveAlternateScreen, crossterm::cursor::Show);
            let _ = std::panic::take_hook();
            return Err(CoreError::Proxy(format!("init terminal: {e}")));
        }
    };

    let _hint_guard = xfade_core::store::secrets::StderrHintGuard::suppress();
    let result = event_loop(core, tool, &mut terminal);

    // ── Terminal cleanup ──────────────────────────────────────────────
    // Ensure all restoration steps execute unconditionally even if one fails.
    let _ = disable_raw_mode();
    let _ = execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        crossterm::cursor::Show
    );
    let _ = terminal.show_cursor();
    let _ = std::panic::take_hook();

    result
}

/// Non-interactive fallback mirroring `xfade ls` output.
fn print_plain_list(core: &Core, tool: ToolKind) -> Result<()> {
    let providers = core.list(Some(tool))?;
    if providers.is_empty() {
        println!("no providers for {}; run `xfade add`", tool.as_str());
        return Ok(());
    }
    for p in providers {
        let mark = if p.is_active { "*" } else { " " };
        let base = p.base_url.as_deref().unwrap_or("(official)");
        println!("{mark} {:<10} {:<18} {base}", tool.as_str(), p.id);
    }
    Ok(())
}

fn event_loop(
    core: &Core,
    tool: ToolKind,
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
) -> Result<()> {
    let mut app = App::new(tool, core);
    let mut stats = load_stats(core, &app.tool);

    // Latency probes run in worker threads; results arrive over this channel.
    let (probe_tx, probe_rx) = mpsc::channel::<(ToolKind, String, Option<u128>)>();
    // Accumulators for the end-of-round summary message.
    let (mut probe_ok, mut probe_fail, mut probe_worst) = (0u32, 0u32, 0u128);

    // `/v1/models` catalog probes run in worker threads; results arrive here.
    let (model_probe_tx, model_probe_rx) =
        mpsc::channel::<(ToolKind, String, std::result::Result<Vec<String>, String>)>();
    let (mut mprobe_ok, mut mprobe_fail, mut mprobe_total, mut mprobe_keyring_err) =
        (0u32, 0u32, 0usize, false);

    // Redraw only when state changed or an animation is in flight, so an idle
    // terminal doesn't repaint at the poll cadence.
    let mut dirty = true;
    loop {
        let mut drained = false;
        while let Ok((t, id, ms)) = probe_rx.try_recv() {
            if t != app.tool {
                continue;
            }
            app.probing.remove(&id);
            match ms {
                Some(ms) => {
                    app.probes.insert(id.clone(), app::ProbeResult::Ms(ms));
                    probe_ok += 1;
                    probe_worst = probe_worst.max(ms);
                }
                None => {
                    app.probes.insert(id.clone(), app::ProbeResult::Failed);
                    probe_fail += 1;
                }
            }
            drained = true;
        }
        // Per-provider badges carry the detail; the message line only needs a
        // summary once the whole round finishes (results arrive out of order,
        // so per-result messages would just overwrite each other).
        if drained {
            dirty = true;
            if app.probing.is_empty() {
                let n = probe_ok + probe_fail;
                app.message = Some(if probe_fail == 0 {
                    format!("{probe_ok}/{n} ok · worst {probe_worst}ms")
                } else if probe_ok == 0 {
                    format!("all {n} unreachable")
                } else {
                    format!("{probe_ok}/{n} ok · {probe_fail} down · worst {probe_worst}ms")
                });
                probe_ok = 0;
                probe_fail = 0;
                probe_worst = 0;
            }
        }

        let mut model_drained = false;
        while let Ok((t, id, res)) = model_probe_rx.try_recv() {
            if t != app.tool {
                continue;
            }
            app.model_probing.remove(&id);
            match res {
                Ok(models) => {
                    mprobe_ok += 1;
                    mprobe_total += models.len();
                    let _ = core.db().upsert_provider_catalog_batch(&id, &models);
                    app.model_probes
                        .insert(id, ModelProbeResult::Models(models));
                }
                Err(err) => {
                    mprobe_fail += 1;
                    if err.starts_with("keyring:") {
                        mprobe_keyring_err = true;
                    }
                    app.model_probes.insert(id, ModelProbeResult::Failed(err));
                }
            }
            model_drained = true;
        }
        if model_drained {
            if app.model_map.is_some() {
                app.model_map_refresh_matrix(core);
                app.model_map_template_refresh_preview();
                app.model_map_template_refresh_plan(core);
            }
            dirty = true;
            if app.model_probing.is_empty() {
                let n = mprobe_ok + mprobe_fail;
                app.message = Some(if mprobe_fail == 0 {
                    format!("models: {mprobe_ok}/{n} ok · {mprobe_total} models")
                } else if mprobe_ok == 0 && mprobe_keyring_err {
                    "models: keyring denied — run 'xfade doctor --security --fix' or use file secrets"
                        .into()
                } else if mprobe_ok == 0 {
                    format!("models: all {n} failed")
                } else {
                    format!(
                        "models: {mprobe_ok}/{n} ok · {mprobe_fail} failed · {mprobe_total} models"
                    )
                });
                mprobe_ok = 0;
                mprobe_fail = 0;
                mprobe_total = 0;
                mprobe_keyring_err = false;
            }
        }

        // Repaint while the fader/spinner is animating, and on the frame where
        // it settles so the knob lands exactly on target.
        let was_animating = app.is_animating();
        app.tick();
        if was_animating || app.is_animating() {
            dirty = true;
        }

        if dirty {
            terminal
                .draw(|f| ui::draw(f, &app, &stats))
                .map_err(|e| CoreError::Proxy(format!("draw: {e}")))?;
            dirty = false;
        }

        // Poll with a timeout so probe results repaint without a keypress.
        // While the fader is sliding or a probe spinner is up, poll fast for
        // smooth frames; otherwise idle at a slower cadence.
        let poll_ms = if app.is_animating() { 16 } else { 100 };
        if !event::poll(Duration::from_millis(poll_ms))
            .map_err(|e| CoreError::Proxy(format!("poll event: {e}")))?
        {
            continue;
        }
        let Event::Key(key) =
            event::read().map_err(|e| CoreError::Proxy(format!("read event: {e}")))?
        else {
            // Non-key events (notably Resize) must trigger a repaint at the
            // new terminal size; otherwise the dirty flag never gets set and
            // the UI keeps showing the stale layout.
            dirty = true;
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }

        // Any key press counts as interaction: repaint next frame, and drop
        // the slow opening glide so mid-intro switches stay snappy.
        dirty = true;
        app.user_interacted = true;

        // Ctrl+C must always quit cleanly: raw mode turns SIGINT into a key
        // event (Char('c') + CONTROL), so it never reaches the default signal
        // handler on its own.
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            break;
        }

        if app.show_help {
            match key.code {
                KeyCode::Char('?')
                | KeyCode::Esc
                | KeyCode::Char('q')
                | KeyCode::Enter
                | KeyCode::Char(' ') => app.show_help = false,
                _ => {}
            }
            continue;
        }

        if app.delete_confirm.is_some() {
            match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => app.confirm_delete(core, true),
                // Enter takes the [y/N] default, which is No.
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc | KeyCode::Enter => {
                    app.confirm_delete(core, false)
                }
                _ => {}
            }
            continue;
        }

        if app.is_model_mapping() {
            let is_editing = app
                .model_map
                .as_ref()
                .is_some_and(|mm| mm.editing.is_some());
            let in_template = app
                .model_map
                .as_ref()
                .is_some_and(|mm| mm.template_picker.is_some());
            let in_profile = app
                .model_map
                .as_ref()
                .is_some_and(|mm| mm.profile_picker.is_some());
            let in_explain = app
                .model_map
                .as_ref()
                .is_some_and(|mm| mm.explain_overlay.is_some());
            let in_suggest = app
                .model_map
                .as_ref()
                .is_some_and(|mm| mm.suggest_overlay.is_some());
            let in_unmatched = app
                .model_map
                .as_ref()
                .is_some_and(|mm| mm.unmatched_overlay.is_some());
            if is_editing {
                match key.code {
                    KeyCode::Esc => app.cancel_edit(),
                    KeyCode::Enter => app.submit_input(core),
                    KeyCode::Tab | KeyCode::Down => app.edit_next_field(),
                    KeyCode::BackTab | KeyCode::Up => app.edit_prev_field(),
                    KeyCode::Left => app.edit_cycle(false),
                    KeyCode::Right => app.edit_cycle(true),
                    KeyCode::Backspace => app.edit_backspace(),
                    KeyCode::Char(c) => app.edit_char(c),
                    _ => {}
                }
            } else if in_template {
                let row_focused = app
                    .model_map
                    .as_ref()
                    .and_then(|mm| mm.template_picker.as_ref())
                    .is_some_and(|tp| tp.selected_row.is_some());
                if row_focused {
                    match key.code {
                        KeyCode::Esc => app.model_map_template_exit_row_focus(),
                        KeyCode::Char('q') => app.model_map_close_template(),
                        KeyCode::Tab => app.model_map_template_toggle_focus(),
                        KeyCode::Char('j') | KeyCode::Down => app.model_map_template_row_step(true),
                        KeyCode::Char('k') | KeyCode::Up => app.model_map_template_row_step(false),
                        KeyCode::Left => {
                            app.model_map_template_row_cycle_model(Some(core), false);
                        }
                        KeyCode::Right => {
                            app.model_map_template_row_cycle_model(Some(core), true);
                        }
                        KeyCode::Char('v') | KeyCode::Char('[') => {
                            app.model_map_template_row_cycle_provider(Some(core), false);
                        }
                        KeyCode::Char(']') => {
                            app.model_map_template_row_cycle_provider(Some(core), true);
                        }
                        KeyCode::Char('x') | KeyCode::Backspace => {
                            app.model_map_template_row_clear(Some(core));
                        }
                        KeyCode::Char(' ') => {
                            app.model_map_template_toggle_mode();
                            app.model_map_template_refresh_plan(core);
                        }
                        KeyCode::Char('f') => {
                            app.model_map_template_toggle_force(Some(core));
                        }
                        KeyCode::Char('p') => {
                            probe_template_target(core, &mut app, &model_probe_tx);
                        }
                        KeyCode::Enter => app.model_map_template_apply(core),
                        _ => {}
                    }
                } else {
                    match key.code {
                        KeyCode::Esc | KeyCode::Char('q') => app.model_map_close_template(),
                        KeyCode::Tab => app.model_map_template_toggle_focus(),
                        KeyCode::Char('j') | KeyCode::Down => {
                            app.model_map_template_step_tpl(true);
                            app.model_map_template_refresh_plan(core);
                        }
                        KeyCode::Char('k') | KeyCode::Up => {
                            app.model_map_template_step_tpl(false);
                            app.model_map_template_refresh_plan(core);
                        }
                        KeyCode::Left => {
                            app.model_map_template_cycle_provider(false);
                            app.model_map_template_refresh_plan(core);
                            maybe_auto_probe_template_provider(core, &mut app, &model_probe_tx);
                        }
                        KeyCode::Right => {
                            app.model_map_template_cycle_provider(true);
                            app.model_map_template_refresh_plan(core);
                            maybe_auto_probe_template_provider(core, &mut app, &model_probe_tx);
                        }
                        KeyCode::Char(' ') => {
                            app.model_map_template_toggle_mode();
                            app.model_map_template_refresh_plan(core);
                        }
                        KeyCode::Char('f') => {
                            app.model_map_template_toggle_force(Some(core));
                        }
                        KeyCode::Char('p') => {
                            probe_template_target(core, &mut app, &model_probe_tx);
                        }
                        KeyCode::Char('s') => {
                            app.model_map_template_sync(core);
                            app.model_map_template_refresh_plan(core);
                        }
                        KeyCode::Enter => app.model_map_template_apply(core),
                        _ => {}
                    }
                }
            } else if in_profile {
                let saving = app
                    .model_map
                    .as_ref()
                    .and_then(|mm| mm.profile_picker.as_ref())
                    .is_some_and(|pp| pp.saving_name.is_some());
                if saving {
                    match key.code {
                        KeyCode::Esc => app.model_map_profile_cancel_save(),
                        KeyCode::Enter => app.model_map_profile_commit_save(core),
                        KeyCode::Backspace => app.model_map_profile_save_backspace(),
                        KeyCode::Char(c) => app.model_map_profile_save_char(c),
                        _ => {}
                    }
                } else {
                    match key.code {
                        KeyCode::Esc | KeyCode::Char('q') => app.model_map_close_profile(),
                        KeyCode::Char('j') | KeyCode::Down => app.model_map_profile_step(true),
                        KeyCode::Char('k') | KeyCode::Up => app.model_map_profile_step(false),
                        KeyCode::Char(' ') => app.model_map_profile_toggle_mode(),
                        KeyCode::Enter => app.model_map_profile_switch(core),
                        KeyCode::Char('s') => app.model_map_profile_start_save(),
                        KeyCode::Char('d') => app.model_map_profile_delete(core),
                        _ => {}
                    }
                }
            } else if in_explain {
                match key.code {
                    KeyCode::Esc => app.model_map_close_explain(),
                    KeyCode::Backspace => app.model_map_explain_backspace(core),
                    KeyCode::Char(c) => app.model_map_explain_char(core, c),
                    _ => {}
                }
            } else if in_suggest {
                match key.code {
                    KeyCode::Esc | KeyCode::Char('q') => app.model_map_close_suggest(),
                    KeyCode::Char(' ') => app.model_map_suggest_cycle_strategy(core),
                    KeyCode::Enter => app.model_map_suggest_commit(core),
                    _ => {}
                }
            } else if in_unmatched {
                match key.code {
                    KeyCode::Esc | KeyCode::Char('q') => app.model_map_close_unmatched_fix(),
                    KeyCode::Char('j') | KeyCode::Down => app.model_map_unmatched_step(true),
                    KeyCode::Char('k') | KeyCode::Up => app.model_map_unmatched_step(false),
                    KeyCode::Left => app.model_map_unmatched_cycle_model(false),
                    KeyCode::Right => app.model_map_unmatched_cycle_model(true),
                    KeyCode::Tab => app.model_map_unmatched_cycle_provider(true),
                    KeyCode::BackTab => app.model_map_unmatched_cycle_provider(false),
                    KeyCode::Char(' ') => app.model_map_unmatched_toggle_mode(),
                    KeyCode::Enter => app.model_map_unmatched_commit(core),
                    _ => {}
                }
            } else {
                match key.code {
                    KeyCode::Esc | KeyCode::Char('q') => app.cancel_edit(),
                    KeyCode::Char('j') | KeyCode::Down => app.model_map_next(),
                    KeyCode::Char('k') | KeyCode::Up => app.model_map_prev(),
                    KeyCode::Char('a') => app.model_map_start_add(),
                    KeyCode::Char('e') | KeyCode::Enter => app.model_map_start_edit(),
                    KeyCode::Char('d') => app.model_map_delete(core),
                    KeyCode::Char(' ') => app.model_map_toggle_merge(core),
                    KeyCode::Char('t') => {
                        app.model_map_open_template();
                        app.model_map_template_refresh_plan(core);
                        maybe_auto_probe_template_provider(core, &mut app, &model_probe_tx);
                    }
                    KeyCode::Char('f') => app.model_map_open_unmatched_fix(core),
                    KeyCode::Char('p') => app.model_map_open_profile(core),
                    KeyCode::Char('?') => app.model_map_open_explain(core),
                    KeyCode::Char('g') => app.model_map_open_suggest(core),
                    KeyCode::Char('u') => app.model_map_undo(core),
                    KeyCode::Char('c') => app.model_map_refresh_catalog(core),
                    _ => {}
                }
            }
            continue;
        }

        if app.is_routing() {
            let editing_model = app.routes_edit.as_ref().is_some_and(|r| r.editing_model);
            if editing_model {
                match key.code {
                    KeyCode::Esc | KeyCode::Enter => app.routes_finish_edit_model(),
                    KeyCode::Left => app.edit_cycle(false),
                    KeyCode::Right => app.edit_cycle(true),
                    KeyCode::Backspace => app.edit_backspace(),
                    KeyCode::Char(c) => app.edit_char(c),
                    _ => {}
                }
            } else {
                match key.code {
                    KeyCode::Esc | KeyCode::Char('q') => app.cancel_edit(),
                    KeyCode::Enter => app.submit_input(core),
                    KeyCode::Char('j') | KeyCode::Down => app.routes_next(),
                    KeyCode::Char('k') | KeyCode::Up => app.routes_prev(),
                    KeyCode::Char(' ') => app.routes_toggle_selected(),
                    KeyCode::Char('K') | KeyCode::Char('+') => app.routes_move_up(),
                    KeyCode::Char('J') | KeyCode::Char('-') => app.routes_move_down(),
                    KeyCode::Char('e') | KeyCode::Char('m') => app.routes_start_edit_model(),
                    _ => {}
                }
            }
            continue;
        }

        if app.is_input_mode() {
            match key.code {
                KeyCode::Esc => app.cancel_edit(),
                KeyCode::Enter => {
                    app.submit_input(core);
                    stats = load_stats(core, &app.tool);
                }
                KeyCode::Tab | KeyCode::Down => app.edit_next_field(),
                KeyCode::BackTab | KeyCode::Up => app.edit_prev_field(),
                KeyCode::Left => app.edit_cycle(false),
                KeyCode::Right => app.edit_cycle(true),
                KeyCode::Backspace => app.edit_backspace(),
                KeyCode::Char(c) => app.edit_char(c),
                _ => {}
            }
            continue;
        }

        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => break,
            KeyCode::Char('?') => app.show_help = true,
            KeyCode::Char('j') | KeyCode::Down => app.next(),
            KeyCode::Char('k') | KeyCode::Up => app.prev(),
            KeyCode::Home => app.first(),
            KeyCode::End | KeyCode::Char('G') => app.last(),
            KeyCode::Tab | KeyCode::Right | KeyCode::Char('l') => {
                app.next_tool(core);
                stats = load_stats(core, &app.tool);
            }
            KeyCode::BackTab | KeyCode::Left | KeyCode::Char('h') => {
                app.prev_tool(core);
                stats = load_stats(core, &app.tool);
            }
            KeyCode::Char(c @ '1'..='9') => {
                app.select_tool(core, (c as u8 - b'1') as usize);
                stats = load_stats(core, &app.tool);
            }
            KeyCode::Char('R') => {
                app.reload(core);
                stats = load_stats(core, &app.tool);
                app.message = Some("Refreshed".into());
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                app.switch_selected(core);
                stats = load_stats(core, &app.tool);
            }
            KeyCode::Char('e') => app.start_edit(),
            KeyCode::Char('a') => app.start_add(core),
            KeyCode::Char('g') => app.start_config(core),
            KeyCode::Char('m') => app.start_model_map(core),
            KeyCode::Char('r') => app.start_routes(core),
            KeyCode::Char('d') => app.request_delete(),
            KeyCode::Char('t') => {
                if !app.probing.is_empty() {
                    app.message = Some("probe already running…".into());
                } else {
                    // Probe every provider of the current tool in parallel.
                    // Official-login providers (no base_url) are skipped, as
                    // are base_urls that fail to parse (counted separately).
                    let mut targets: Vec<(String, String, u16)> = Vec::new();
                    let mut unparseable = 0usize;
                    for p in &app.providers {
                        match p.base_url.as_deref().and_then(probe_target) {
                            Some((host, port)) => targets.push((p.id.clone(), host, port)),
                            None if p.base_url.is_some() => unparseable += 1,
                            None => {}
                        }
                    }
                    if targets.is_empty() {
                        app.message = Some(if unparseable > 0 {
                            format!("no probeable base_url ({unparseable} unparseable)")
                        } else {
                            "no probeable provider (all official)".into()
                        });
                    } else {
                        let n = targets.len();
                        let current_tool = app.tool;
                        for (id, host, port) in targets {
                            let tx = probe_tx.clone();
                            app.probing.insert(id.clone());
                            std::thread::spawn(move || {
                                let ms = probe_latency(&host, port, Duration::from_secs(3));
                                let _ = tx.send((current_tool, id, ms));
                            });
                        }
                        app.message = Some(format!("probing {n} providers…"));
                    }
                }
            }
            KeyCode::Char('p') => {
                if !app.model_probing.is_empty() {
                    app.message = Some("model probe already running…".into());
                } else {
                    start_model_probes(core, &mut app, &model_probe_tx);
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Token/latency aggregates for the status line, over the last `STATS_DAYS`.
/// Scoped to `tool`: provider ids can collide across tools, so an unfiltered
/// query would bleed another tool's numbers into this view.
fn load_stats(core: &Core, tool: &ToolKind) -> Vec<StatsRow> {
    let Ok(since) = crate::parse_since(ui::STATS_DAYS) else {
        return Vec::new();
    };
    core.db()
        .stats_since(&since, StatsGroupBy::Provider, Some(tool))
        .unwrap_or_default()
}

/// Start `/v1/models` probes for all probeable providers of the active tool.
///
/// Keyring lookups happen sequentially on a background thread so the TUI event
/// loop never blocks on an OS Keychain dialog, and a keyring error (such as
/// the user denying/canceling the prompt) immediately aborts remaining lookups
/// instead of popping up a dialog for every provider in the list.
type ModelProbeSender = mpsc::Sender<(ToolKind, String, std::result::Result<Vec<String>, String>)>;

fn maybe_auto_probe_template_provider(
    core: &Core,
    app: &mut App,
    model_probe_tx: &ModelProbeSender,
) {
    let Some(pid) = app
        .model_map
        .as_ref()
        .and_then(|mm| {
            mm.template_picker
                .as_ref()
                .and_then(|tp| mm.provider_choices.get(tp.provider_idx))
        })
        .filter(|p| p.as_str() != "*")
        .cloned()
    else {
        return;
    };
    if app.model_probing.contains(&pid) {
        return;
    }
    if matches!(
        app.model_probes.get(&pid),
        Some(ModelProbeResult::Models(m)) if !m.is_empty()
    ) || matches!(
        app.model_probes.get(&pid),
        Some(ModelProbeResult::Failed(_))
    ) {
        return;
    }
    start_model_probes_for(core, app, model_probe_tx, Some(&pid), true);
}

fn probe_template_target(core: &Core, app: &mut App, model_probe_tx: &ModelProbeSender) {
    let target = app
        .model_map
        .as_ref()
        .and_then(|mm| {
            mm.template_picker
                .as_ref()
                .and_then(|tp| mm.provider_choices.get(tp.provider_idx))
        })
        .filter(|p| p.as_str() != "*")
        .cloned();
    start_model_probes_for(core, app, model_probe_tx, target.as_deref(), false);
}

fn start_model_probes(core: &Core, app: &mut App, model_probe_tx: &ModelProbeSender) {
    start_model_probes_for(core, app, model_probe_tx, None, false);
}

fn start_model_probes_for(
    core: &Core,
    app: &mut App,
    model_probe_tx: &ModelProbeSender,
    only_provider: Option<&str>,
    quiet_if_unprobeable: bool,
) {
    let candidates: Vec<_> = app
        .providers
        .iter()
        .filter(|p| only_provider.is_none_or(|pid| p.id == pid))
        .filter(|p| !app.model_probing.contains(&p.id))
        .filter(|p| {
            p.base_url
                .as_deref()
                .is_some_and(|url| matches!(core.is_domain_allowed(url), Ok(true)))
        })
        .cloned()
        .collect();

    if candidates.is_empty() {
        if !quiet_if_unprobeable {
            app.message = Some("no probeable provider for /v1/models".into());
        }
        return;
    }

    let n = candidates.len();
    for p in &candidates {
        app.model_probing.insert(p.id.clone());
    }
    app.message = Some(format!("probing models on {n} providers…"));

    let current_tool = app.tool;
    let core = core.clone();
    let tx = model_probe_tx.clone();
    std::thread::spawn(move || {
        let mut iter = candidates.into_iter();
        while let Some(p) = iter.next() {
            match core.resolve_probe_params(&p) {
                Ok((base_url, protocol, auth_key)) => {
                    let tx = tx.clone();
                    let id = p.id;
                    std::thread::spawn(move || {
                        let res = match tokio::runtime::Builder::new_current_thread()
                            .enable_all()
                            .build()
                        {
                            Ok(rt) => rt.block_on(xfade_core::service::probe_models_http(
                                &base_url,
                                protocol,
                                auth_key.as_deref(),
                                Duration::from_secs(5),
                            )),
                            Err(e) => Err(format!("runtime: {e}")),
                        };
                        let _ = tx.send((current_tool, id, res));
                    });
                }
                Err(xfade_core::service::ProbeParamError::Keyring(err)) => {
                    let _ = tx.send((current_tool, p.id, Err(format!("keyring: {err}"))));
                    for rest in iter {
                        let _ = tx.send((
                            current_tool,
                            rest.id,
                            Err("aborted: keyring access denied".to_string()),
                        ));
                    }
                    break;
                }
                Err(err) => {
                    let _ = tx.send((current_tool, p.id, Err(err.to_string())));
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use xfade_core::models::Provider;
    use xfade_core::store::secrets::SecretStore;

    struct FailingKeyringStore {
        calls: AtomicUsize,
    }

    impl SecretStore for FailingKeyringStore {
        fn set(&self, _key_ref: &str, _secret: &str) -> Result<()> {
            Ok(())
        }

        fn get(&self, _key_ref: &str) -> Result<String> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Err(CoreError::Keyring("User canceled the operation".into()))
        }

        fn delete(&self, _key_ref: &str) -> Result<()> {
            Ok(())
        }
    }

    #[test]
    fn start_model_probes_aborts_after_first_keyring_error() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(FailingKeyringStore {
            calls: AtomicUsize::new(0),
        });
        let core = Core::with_paths(
            &dir.path().join("home"),
            &dir.path().join("data"),
            store.clone(),
        )
        .unwrap();

        for id in ["p1", "p2", "p3"] {
            let p = Provider::new(
                id,
                ToolKind::ClaudeCode,
                Some("https://api.example.com".into()),
            );
            core.add_provider(p, None).unwrap();
        }

        let mut app = App::new(ToolKind::ClaudeCode, &core);
        let (tx, rx) = mpsc::channel();
        start_model_probes(&core, &mut app, &tx);

        assert_eq!(app.model_probing.len(), 3);
        let results: Vec<_> = (0..3)
            .map(|_| rx.recv_timeout(Duration::from_secs(2)).unwrap())
            .collect();

        // Must prompt at most once: no fallback to global_api_key and no
        // queries for p2/p3 after p1 fails with a keyring error.
        assert_eq!(store.calls.load(Ordering::SeqCst), 1);
        assert!(results[0].2.as_ref().unwrap_err().starts_with("keyring:"));
        assert_eq!(
            results[1].2.as_ref().unwrap_err(),
            "aborted: keyring access denied"
        );
        assert_eq!(
            results[2].2.as_ref().unwrap_err(),
            "aborted: keyring access denied"
        );
    }
}
