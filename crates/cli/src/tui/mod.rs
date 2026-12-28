pub mod app;
pub mod ui;

use crossterm::{
    event::{
        self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEventKind,
        KeyModifiers,
    },
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{backend::CrosstermBackend, Terminal};
use std::io::{self, IsTerminal};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;
use xfade_core::store::db::{StatsGroupBy, StatsRow};
use xfade_core::{Core, CoreError, Result, ToolKind};

use app::{probe_latency, probe_target, App, ModelMapKeyEffect, ModelMapTab, ModelProbeResult};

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
fn leave_tui_screen<W: io::Write>(writer: &mut W) {
    let _ = disable_raw_mode();
    let _ = execute!(
        writer,
        DisableBracketedPaste,
        LeaveAlternateScreen,
        crossterm::cursor::Show
    );
}

pub fn run_tui(core: &Core, tool: ToolKind) -> Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return print_plain_list(core, tool);
    }

    // ── Terminal setup ────────────────────────────────────────────────
    enable_raw_mode().map_err(|e| CoreError::Proxy(format!("enable raw mode: {e}")))?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableBracketedPaste)
        .map_err(|e| CoreError::Proxy(format!("enter alternate screen: {e}")))?;

    // Restore the terminal on panic so it never stays garbled / cursor-hidden.
    let original_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        leave_tui_screen(&mut io::stdout());
        original_hook(info);
    }));

    let shutdown = Arc::new(AtomicBool::new(false));
    #[cfg(unix)]
    {
        let _ = signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&shutdown));
        let _ = signal_hook::flag::register(signal_hook::consts::SIGHUP, Arc::clone(&shutdown));
    }

    let backend = CrosstermBackend::new(stdout);
    let mut terminal = match Terminal::new(backend) {
        Ok(t) => t,
        Err(e) => {
            leave_tui_screen(&mut io::stdout());
            let _ = std::panic::take_hook();
            return Err(CoreError::Proxy(format!("init terminal: {e}")));
        }
    };

    let _hint_guard = xfade_core::store::secrets::StderrHintGuard::suppress();
    let result = event_loop(core, tool, &mut terminal, &shutdown);

    // ── Terminal cleanup ──────────────────────────────────────────────
    // Ensure all restoration steps execute unconditionally even if one fails.
    leave_tui_screen(terminal.backend_mut());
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

enum BgJob {
    SyncTemplates,
    RefreshCatalog,
    CheckGlobalKey,
    RuntimeSnapshot,
}

enum BgEvent {
    TemplateSynced(
        std::result::Result<xfade_core::model_map_templates::TemplateSyncResult, String>,
    ),
    CatalogRefreshed(std::result::Result<xfade_core::service::CatalogRefreshReport, String>),
    GlobalKeyChecked(bool),
    RuntimeSnapshot(Option<xfade_core::service::RuntimeSnapshot>),
}

fn spawn_bg_worker(core: &Core) -> (mpsc::Sender<BgJob>, mpsc::Receiver<BgEvent>) {
    let (job_tx, job_rx) = mpsc::channel::<BgJob>();
    let (ev_tx, ev_rx) = mpsc::channel::<BgEvent>();
    let core = core.clone();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok();
        while let Ok(job) = job_rx.recv() {
            let ev = match job {
                BgJob::SyncTemplates => {
                    let res = match rt.as_ref() {
                        Some(rt) => rt
                            .block_on(
                                xfade_core::model_map_templates::sync_model_map_templates_with_db(
                                    Some(core.db()),
                                    None,
                                    false,
                                ),
                            )
                            .map_err(|e| e.to_string()),
                        None => Err("failed to initialize tokio runtime".into()),
                    };
                    BgEvent::TemplateSynced(res)
                }
                BgJob::RefreshCatalog => {
                    let res = match rt.as_ref() {
                        Some(rt) => rt
                            .block_on(core.refresh_provider_catalog(None))
                            .map_err(|e| e.to_string()),
                        None => Err("failed to initialize tokio runtime".into()),
                    };
                    BgEvent::CatalogRefreshed(res)
                }
                BgJob::CheckGlobalKey => BgEvent::GlobalKeyChecked(core.global_api_key().is_some()),
                BgJob::RuntimeSnapshot => {
                    let snap = core.runtime_snapshot(Duration::from_millis(150));
                    BgEvent::RuntimeSnapshot(snap)
                }
            };
            if ev_tx.send(ev).is_err() {
                break;
            }
        }
    });
    (job_tx, ev_rx)
}

fn event_loop(
    core: &Core,
    tool: ToolKind,
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    shutdown: &AtomicBool,
) -> Result<()> {
    let mut app = App::new(tool, core);
    if let Ok((_, h)) = crossterm::terminal::size() {
        app.last_term_height = h;
    }
    let mut stats = load_stats(core, &app.tool);

    // Latency probes run in worker threads; results arrive over this channel.
    let (probe_tx, probe_rx) = mpsc::channel::<(ToolKind, String, Option<u128>)>();

    // `/v1/models` catalog probes run in worker threads; results arrive here.
    let (model_probe_tx, model_probe_rx) =
        mpsc::channel::<(ToolKind, String, std::result::Result<Vec<String>, String>)>();

    // Shared background worker for async network/keyring operations so the TUI
    // event loop never freezes on `rt.block_on` or OS Keychain prompts.
    let (bg_job_tx, bg_rx) = spawn_bg_worker(core);
    let mut snapshot_in_flight = bg_job_tx.send(BgJob::RuntimeSnapshot).is_ok();
    let mut last_snapshot_at = std::time::Instant::now();
    const RUNTIME_REFRESH_INTERVAL: Duration = Duration::from_secs(10);

    // Redraw only when state changed or an animation is in flight, so an idle
    // terminal doesn't repaint at the poll cadence.
    let mut dirty = true;
    loop {
        if shutdown.load(Ordering::Relaxed) {
            break;
        }
        if !snapshot_in_flight
            && last_snapshot_at.elapsed() >= RUNTIME_REFRESH_INTERVAL
            && bg_job_tx.send(BgJob::RuntimeSnapshot).is_ok()
        {
            snapshot_in_flight = true;
        }
        let mut drained = false;
        while let Ok((t, id, ms)) = probe_rx.try_recv() {
            if t != app.tool {
                continue;
            }
            app.probing.remove(&id);
            match ms {
                Some(ms) => {
                    app.probes.insert(id.clone(), app::ProbeResult::Ms(ms));
                    app.probe_round.ok += 1;
                    app.probe_round.worst_ms = app.probe_round.worst_ms.max(ms);
                }
                None => {
                    app.probes.insert(id.clone(), app::ProbeResult::Failed);
                    app.probe_round.fail += 1;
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
                let ok = app.probe_round.ok;
                let fail = app.probe_round.fail;
                let worst = app.probe_round.worst_ms;
                let n = ok + fail;
                app.message = Some(if fail == 0 {
                    format!("{ok}/{n} ok · worst {worst}ms")
                } else if ok == 0 {
                    format!("all {n} unreachable")
                } else {
                    format!("{ok}/{n} ok · {fail} down · worst {worst}ms")
                });
                app.probe_round = app::ProbeRoundStats::default();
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
                    app.model_probe_round.ok += 1;
                    app.model_probe_round.total += models.len();
                    app.model_probes
                        .insert(id, ModelProbeResult::Models(models));
                }
                Err(err) => {
                    app.model_probe_round.fail += 1;
                    if err.starts_with("keyring:") {
                        app.model_probe_round.keyring_err = true;
                    }
                    app.model_probes.insert(id, ModelProbeResult::Failed(err));
                }
            }
            model_drained = true;
        }
        if model_drained {
            if app.model_map.is_some() {
                app.model_map_refresh_matrix(core);
                app.model_map_template_refresh_preview_preserve_manual();
                app.model_map_template_refresh_plan(core);
                app.refresh_explain_bar(core);
            }
            dirty = true;
            if app.model_probing.is_empty() {
                let ok = app.model_probe_round.ok;
                let fail = app.model_probe_round.fail;
                let total = app.model_probe_round.total;
                let keyring_err = app.model_probe_round.keyring_err;
                let n = ok + fail;
                app.message = Some(if fail == 0 {
                    format!("models: {ok}/{n} ok · {total} models")
                } else if ok == 0 && keyring_err {
                    "models: keyring denied — run 'xfade doctor --security --fix' or use file secrets"
                        .into()
                } else if ok == 0 {
                    format!("models: all {n} failed")
                } else {
                    format!("models: {ok}/{n} ok · {fail} failed · {total} models")
                });
                app.model_probe_round = app::ModelProbeRoundStats::default();
            }
        }

        while let Ok(ev) = bg_rx.try_recv() {
            match ev {
                BgEvent::TemplateSynced(res) => app.apply_template_sync_result(core, res),
                BgEvent::CatalogRefreshed(res) => app.apply_catalog_refresh_result(core, res),
                BgEvent::GlobalKeyChecked(is_set) => app.apply_global_key_status(is_set),
                BgEvent::RuntimeSnapshot(snap) => {
                    snapshot_in_flight = false;
                    last_snapshot_at = std::time::Instant::now();
                    app.runtime_snapshot = snap;
                }
            }
            dirty = true;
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
        let key = match event::read().map_err(|e| CoreError::Proxy(format!("read event: {e}")))? {
            Event::Key(key) => key,
            Event::Resize(_, h) => {
                app.handle_terminal_resize(h);
                dirty = true;
                continue;
            }
            Event::Paste(text) => {
                if app.is_model_listing() {
                    app.model_list_paste(&text);
                } else if app.is_model_picking() {
                    app.model_picker_paste(&text);
                } else {
                    app.edit_paste(&text);
                    app.model_map_refresh_explain(core);
                    if app
                        .model_map
                        .as_ref()
                        .is_some_and(|mm| mm.explain_bar.focused)
                        || app
                            .routes_edit
                            .as_ref()
                            .is_some_and(|r| r.explain_bar.focused)
                    {
                        app.refresh_explain_bar(core);
                    }
                }
                app.user_interacted = true;
                dirty = true;
                continue;
            }
            _ => continue,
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
                KeyCode::Char('j') | KeyCode::Down => app.help_scroll_down(),
                KeyCode::Char('k') | KeyCode::Up => app.help_scroll_up(),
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

        if app.direct_confirm.is_some() {
            match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    app.confirm_direct_switch(core, true);
                    stats = load_stats(core, &app.tool);
                    if !snapshot_in_flight && bg_job_tx.send(BgJob::RuntimeSnapshot).is_ok() {
                        snapshot_in_flight = true;
                    }
                }
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc | KeyCode::Enter => {
                    app.confirm_direct_switch(core, false)
                }
                _ => {}
            }
            continue;
        }

        if let Some(bp) = app.backups_picker.as_ref() {
            if bp.confirm_restore {
                match key.code {
                    KeyCode::Char('y') | KeyCode::Char('Y') => {
                        app.confirm_restore_backup(core, true);
                        stats = load_stats(core, &app.tool);
                        if !snapshot_in_flight && bg_job_tx.send(BgJob::RuntimeSnapshot).is_ok() {
                            snapshot_in_flight = true;
                        }
                    }
                    KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc | KeyCode::Enter => {
                        app.confirm_restore_backup(core, false)
                    }
                    _ => {}
                }
            } else {
                match key.code {
                    KeyCode::Esc | KeyCode::Char('q') => app.close_backups(),
                    KeyCode::Char('j') | KeyCode::Down => app.backups_next(),
                    KeyCode::Char('k') | KeyCode::Up => app.backups_prev(),
                    KeyCode::Enter => app.request_restore_backup(),
                    _ => {}
                }
            }
            continue;
        }

        // The tool picker floats over the provider list and swallows keys.
        if app.is_picking_tools() {
            match key.code {
                KeyCode::Esc | KeyCode::Char('q') => app.close_tool_picker(),
                KeyCode::Enter => app.tool_picker_commit(core),
                KeyCode::Char('a') => app.tool_picker_reset_auto(core),
                KeyCode::Char('j') | KeyCode::Down => app.tool_picker_step(true),
                KeyCode::Char('k') | KeyCode::Up => app.tool_picker_step(false),
                KeyCode::Char(' ') => app.tool_picker_toggle(),
                _ => {}
            }
            continue;
        }

        // The model list floats over the add/edit form, so it has to swallow
        // keys before any of the form branches below.
        if app.is_model_listing() {
            match key.code {
                KeyCode::Esc => app.model_list_close(),
                KeyCode::Enter => app.model_list_commit(),
                KeyCode::Up => app.model_list_step(false),
                KeyCode::Down => app.model_list_step(true),
                KeyCode::PageUp => app.model_list_page(false),
                KeyCode::PageDown => app.model_list_page(true),
                KeyCode::Char(' ') => app.model_list_toggle(),
                KeyCode::Char('a') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    app.model_list_select_visible()
                }
                KeyCode::Char('n') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    app.model_list_clear_selection()
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    app.model_list_clear_query()
                }
                KeyCode::Backspace => app.model_list_backspace(),
                KeyCode::Char(c)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    app.model_list_char(c)
                }
                _ => {}
            }
            continue;
        }

        // The model picker floats over whichever form opened it, so it has to
        // swallow keys before any of the form branches below.
        if app.is_model_picking() {
            match key.code {
                KeyCode::Esc => app.model_picker_close(),
                KeyCode::Enter => app.model_picker_commit(core),
                KeyCode::Up => app.model_picker_step(false),
                KeyCode::Down => app.model_picker_step(true),
                KeyCode::PageUp => app.model_picker_page(false),
                KeyCode::PageDown => app.model_picker_page(true),
                KeyCode::Backspace => app.model_picker_backspace(),
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    app.model_picker_clear_query()
                }
                KeyCode::Char(c)
                    if !key
                        .modifiers
                        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
                {
                    app.model_picker_char(c)
                }
                _ => {}
            }
            continue;
        }

        if app.is_model_mapping() {
            let prev_tpl_prov = app
                .model_map
                .as_ref()
                .and_then(|mm| mm.template_picker.as_ref().map(|tp| tp.provider_idx));
            match handle_model_map_key(core, &mut app, key) {
                ModelMapKeyEffect::None => {
                    let cur_tpl_prov = app
                        .model_map
                        .as_ref()
                        .and_then(|mm| mm.template_picker.as_ref().map(|tp| tp.provider_idx));
                    if cur_tpl_prov.is_some() && cur_tpl_prov != prev_tpl_prov {
                        maybe_auto_probe_template_provider(core, &mut app, &model_probe_tx);
                    }
                }
                ModelMapKeyEffect::ProbeAll => {
                    if !app.model_probing.is_empty() {
                        app.message = Some("model probe already running…".into());
                    } else {
                        start_model_probes(core, &mut app, &model_probe_tx);
                    }
                }
                ModelMapKeyEffect::ProbeTemplate => {
                    probe_template_target(core, &mut app, &model_probe_tx);
                }
                ModelMapKeyEffect::RefreshCatalog => {
                    let _ = bg_job_tx.send(BgJob::RefreshCatalog);
                }
                ModelMapKeyEffect::SyncTemplates => {
                    let _ = bg_job_tx.send(BgJob::SyncTemplates);
                }
            }
            continue;
        }

        if app.is_routing() {
            handle_routes_key(core, &mut app, key);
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
                KeyCode::Left => app.edit_left(),
                KeyCode::Right => app.edit_right(),
                KeyCode::Home => app.edit_cursor_home(),
                KeyCode::End => app.edit_cursor_end(),
                KeyCode::Delete => app.edit_delete_forward(),
                KeyCode::Backspace => app.edit_backspace(),
                KeyCode::Char('a') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    app.edit_cursor_home()
                }
                KeyCode::Char('e') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    app.edit_cursor_end()
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    app.edit_clear_field()
                }
                KeyCode::Char('p') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    app.open_model_picker(core);
                }
                KeyCode::Char('l') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    app.open_model_list(core);
                }
                KeyCode::Char(c) => app.edit_char(c),
                _ => {}
            }
            continue;
        }

        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => break,
            KeyCode::Char('?') => app.open_help(),
            KeyCode::Char('j') | KeyCode::Down => app.next(),
            KeyCode::Char('k') | KeyCode::Up => app.prev(),
            KeyCode::Home => app.first(),
            KeyCode::End | KeyCode::Char('G') => app.last(),
            KeyCode::Tab | KeyCode::Right | KeyCode::Char('l') => {
                app.next_tool(core);
                stats = load_stats(core, &app.tool);
                if !snapshot_in_flight && bg_job_tx.send(BgJob::RuntimeSnapshot).is_ok() {
                    snapshot_in_flight = true;
                }
            }
            KeyCode::BackTab | KeyCode::Left | KeyCode::Char('h') => {
                app.prev_tool(core);
                stats = load_stats(core, &app.tool);
                if !snapshot_in_flight && bg_job_tx.send(BgJob::RuntimeSnapshot).is_ok() {
                    snapshot_in_flight = true;
                }
            }
            KeyCode::Char(c @ '1'..='9') => {
                app.select_tool(core, (c as u8 - b'1') as usize);
                stats = load_stats(core, &app.tool);
                if !snapshot_in_flight && bg_job_tx.send(BgJob::RuntimeSnapshot).is_ok() {
                    snapshot_in_flight = true;
                }
            }
            KeyCode::Char('R') => {
                app.reload(core);
                stats = load_stats(core, &app.tool);
                if !snapshot_in_flight && bg_job_tx.send(BgJob::RuntimeSnapshot).is_ok() {
                    snapshot_in_flight = true;
                }
                app.message = Some("Refreshed".into());
            }
            KeyCode::Enter | KeyCode::Char(' ') => {
                app.switch_selected(core);
                stats = load_stats(core, &app.tool);
                if !snapshot_in_flight && bg_job_tx.send(BgJob::RuntimeSnapshot).is_ok() {
                    snapshot_in_flight = true;
                }
            }
            KeyCode::Char('D') => app.request_direct_switch(),
            KeyCode::Char('i') => {
                app.import_current(core);
                stats = load_stats(core, &app.tool);
                if !snapshot_in_flight && bg_job_tx.send(BgJob::RuntimeSnapshot).is_ok() {
                    snapshot_in_flight = true;
                }
            }
            KeyCode::Char('b') => app.open_backups(core),
            KeyCode::Char('T') => app.open_tool_picker(core),
            KeyCode::Char('e') => app.start_edit(),
            KeyCode::Char('a') => app.start_add(core),
            KeyCode::Char('g') => {
                app.start_config_deferred(core);
                let _ = bg_job_tx.send(BgJob::CheckGlobalKey);
            }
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

pub(crate) fn handle_model_map_key(
    core: &Core,
    app: &mut App,
    key: event::KeyEvent,
) -> ModelMapKeyEffect {
    let Some(mm) = app.model_map.as_ref() else {
        return ModelMapKeyEffect::None;
    };
    let in_actions = mm.actions_menu.is_some();
    let is_editing = mm.editing.is_some();
    let in_explain = app.explain_overlay.is_some();
    let in_explain_bar = mm.explain_bar.focused;
    let in_suggest = mm.suggest_overlay.is_some();
    let in_unmatched = mm.unmatched_overlay.is_some();
    let tab = mm.tab;

    if in_actions {
        match key.code {
            KeyCode::Esc | KeyCode::Char('x') | KeyCode::Char('q') => app.model_map_close_actions(),
            KeyCode::Char('j') | KeyCode::Down => app.model_map_actions_step(true),
            KeyCode::Char('k') | KeyCode::Up => app.model_map_actions_step(false),
            KeyCode::Enter => return app.model_map_actions_run(core),
            _ => {}
        }
        return ModelMapKeyEffect::None;
    }

    if is_editing {
        match key.code {
            KeyCode::Esc => app.cancel_edit(),
            KeyCode::Enter => app.submit_input(core),
            KeyCode::Tab | KeyCode::Down => app.edit_next_field(),
            KeyCode::BackTab | KeyCode::Up => app.edit_prev_field(),
            KeyCode::Left => app.edit_left(),
            KeyCode::Right => app.edit_right(),
            KeyCode::Home => app.edit_cursor_home(),
            KeyCode::End => app.edit_cursor_end(),
            KeyCode::Delete => app.edit_delete_forward(),
            KeyCode::Backspace => app.edit_backspace(),
            KeyCode::Char('a') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                app.edit_cursor_home()
            }
            KeyCode::Char('e') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                app.edit_cursor_end()
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                app.edit_clear_field()
            }
            KeyCode::Char('p') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                app.open_model_picker(core);
            }
            KeyCode::Char(c) => app.edit_char(c),
            _ => {}
        }
        return ModelMapKeyEffect::None;
    }

    if in_explain {
        match key.code {
            KeyCode::Esc => app.model_map_close_explain(),
            KeyCode::Left => app.edit_cursor_left(),
            KeyCode::Right => app.edit_cursor_right(),
            KeyCode::Home => app.edit_cursor_home(),
            KeyCode::End => app.edit_cursor_end(),
            KeyCode::Delete => app.model_map_explain_delete(core),
            KeyCode::Backspace => app.model_map_explain_backspace(core),
            KeyCode::Char('a') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                app.edit_cursor_home()
            }
            KeyCode::Char('e') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                app.edit_cursor_end()
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                app.model_map_explain_clear(core)
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                app.model_map_explain_char(core, c)
            }
            _ => {}
        }
        return ModelMapKeyEffect::None;
    }

    if in_explain_bar {
        match key.code {
            KeyCode::Esc => app.cancel_edit(),
            KeyCode::Enter => app.expand_explain_bar_to_overlay(core),
            KeyCode::Left => app.edit_cursor_left(),
            KeyCode::Right => app.edit_cursor_right(),
            KeyCode::Home => app.edit_cursor_home(),
            KeyCode::End => app.edit_cursor_end(),
            KeyCode::Delete => app.explain_bar_delete(core),
            KeyCode::Backspace => app.explain_bar_backspace(core),
            KeyCode::Char('a') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                app.edit_cursor_home()
            }
            KeyCode::Char('e') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                app.edit_cursor_end()
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                app.explain_bar_clear(core)
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                app.explain_bar_char(core, c)
            }
            _ => {}
        }
        return ModelMapKeyEffect::None;
    }

    if in_suggest {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => app.model_map_close_suggest(),
            KeyCode::Char(' ') => app.model_map_suggest_cycle_strategy(core),
            KeyCode::Enter => app.model_map_suggest_commit(core),
            _ => {}
        }
        return ModelMapKeyEffect::None;
    }

    if in_unmatched {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => app.model_map_close_unmatched_fix(),
            KeyCode::Char('j') | KeyCode::Down => app.model_map_unmatched_step(true),
            KeyCode::Char('k') | KeyCode::Up => app.model_map_unmatched_step(false),
            KeyCode::Left => app.model_map_unmatched_cycle_model(false),
            KeyCode::Right => app.model_map_unmatched_cycle_model(true),
            KeyCode::Tab => app.model_map_unmatched_cycle_provider(true),
            KeyCode::BackTab => app.model_map_unmatched_cycle_provider(false),
            KeyCode::Char(' ') => app.model_map_unmatched_toggle_mode(),
            KeyCode::Enter => {
                app.model_map_open_unmatched_picker(core);
            }
            KeyCode::Char('a') | KeyCode::Char('c') => app.model_map_unmatched_commit(core),
            _ => {}
        }
        return ModelMapKeyEffect::None;
    }

    // Saving a profile name swallows global keys.
    let saving_profile = tab == ModelMapTab::Profiles
        && app
            .model_map
            .as_ref()
            .and_then(|mm| mm.profile_picker.as_ref())
            .is_some_and(|pp| pp.saving_name.is_some());
    if saving_profile {
        match key.code {
            KeyCode::Esc => app.model_map_profile_cancel_save(),
            KeyCode::Enter => app.model_map_profile_commit_save(core),
            KeyCode::Left => app.edit_cursor_left(),
            KeyCode::Right => app.edit_cursor_right(),
            KeyCode::Home => app.edit_cursor_home(),
            KeyCode::End => app.edit_cursor_end(),
            KeyCode::Delete => app.edit_delete_forward(),
            KeyCode::Backspace => app.model_map_profile_save_backspace(),
            KeyCode::Char('a') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                app.edit_cursor_home()
            }
            KeyCode::Char('e') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                app.edit_cursor_end()
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                app.edit_clear_field()
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                app.model_map_profile_save_char(c)
            }
            _ => {}
        }
        return ModelMapKeyEffect::None;
    }

    // Global conflict-free Model Map bindings across all 3 tabs.
    match key.code {
        KeyCode::Char('?') => {
            app.open_help();
            return ModelMapKeyEffect::None;
        }
        KeyCode::Tab => {
            app.model_map_next_tab(core);
            return ModelMapKeyEffect::None;
        }
        KeyCode::BackTab => {
            app.model_map_prev_tab(core);
            return ModelMapKeyEffect::None;
        }
        KeyCode::Char('x') => {
            app.model_map_open_actions();
            return ModelMapKeyEffect::None;
        }
        KeyCode::Char('p') => {
            return if tab == ModelMapTab::Templates {
                ModelMapKeyEffect::ProbeTemplate
            } else {
                ModelMapKeyEffect::ProbeAll
            };
        }
        _ => {}
    }

    match tab {
        ModelMapTab::Rules => match key.code {
            KeyCode::Esc | KeyCode::Char('q') => app.cancel_edit(),
            KeyCode::Char('j') | KeyCode::Down => app.model_map_rules_move_vert(true),
            KeyCode::Char('k') | KeyCode::Up => app.model_map_rules_move_vert(false),
            KeyCode::Char('h') | KeyCode::Left => app.model_map_rules_move_horiz(false),
            KeyCode::Char('l') | KeyCode::Right => app.model_map_rules_move_horiz(true),
            KeyCode::Char('a') => app.model_map_start_add(),
            KeyCode::Char('e') | KeyCode::Enter => app.model_map_rules_enter(core),
            KeyCode::Char('d') => app.model_map_rules_delete(core),
            KeyCode::Char('/') => {
                app.focus_explain_bar(core, app.last_term_height < ui::explain_bar_min_height())
            }
            KeyCode::Char('f') => app.model_map_open_unmatched_fix(core),
            KeyCode::Char('u') => app.model_map_undo(core),
            _ => {}
        },
        ModelMapTab::Templates => {
            let row_focused = app
                .model_map
                .as_ref()
                .and_then(|mm| mm.template_picker.as_ref())
                .is_some_and(|tp| tp.focus == app::TemplateFocus::Rows);
            if row_focused {
                match key.code {
                    KeyCode::Esc | KeyCode::Char('e') => app.model_map_template_exit_row_focus(),
                    KeyCode::Char('q') => app.cancel_edit(),
                    KeyCode::Char('j') | KeyCode::Down => app.model_map_template_row_step(true),
                    KeyCode::Char('k') | KeyCode::Up => app.model_map_template_row_step(false),
                    KeyCode::Char('h') | KeyCode::Left => {
                        app.model_map_template_row_cycle_provider(Some(core), false);
                    }
                    KeyCode::Char('l') | KeyCode::Right => {
                        app.model_map_template_row_cycle_provider(Some(core), true);
                    }
                    KeyCode::Char('d') => {
                        app.model_map_template_row_clear(Some(core));
                    }
                    KeyCode::Char(' ') => {
                        app.model_map_template_toggle_mode();
                        app.model_map_template_refresh_plan(core);
                    }
                    KeyCode::Char('F') => {
                        app.model_map_template_toggle_force(Some(core));
                    }
                    KeyCode::Enter => {
                        app.model_map_template_open_row_picker(core);
                    }
                    _ => {}
                }
            } else {
                match key.code {
                    KeyCode::Esc | KeyCode::Char('q') => app.cancel_edit(),
                    KeyCode::Char('j') | KeyCode::Down => {
                        app.model_map_template_step_tpl(true);
                        app.model_map_template_refresh_plan(core);
                    }
                    KeyCode::Char('k') | KeyCode::Up => {
                        app.model_map_template_step_tpl(false);
                        app.model_map_template_refresh_plan(core);
                    }
                    KeyCode::Char('h') | KeyCode::Left => {
                        app.model_map_template_cycle_provider(false);
                        app.model_map_template_refresh_plan(core);
                    }
                    KeyCode::Char('l') | KeyCode::Right => {
                        app.model_map_template_cycle_provider(true);
                        app.model_map_template_refresh_plan(core);
                    }
                    KeyCode::Char('e') => app.model_map_template_enter_row_focus(),
                    KeyCode::Char(' ') => {
                        app.model_map_template_toggle_mode();
                        app.model_map_template_refresh_plan(core);
                    }
                    KeyCode::Char('F') => {
                        app.model_map_template_toggle_force(Some(core));
                    }
                    KeyCode::Enter => app.model_map_template_apply(core),
                    _ => {}
                }
            }
        }
        ModelMapTab::Profiles => match key.code {
            KeyCode::Esc | KeyCode::Char('q') => app.cancel_edit(),
            KeyCode::Char('j') | KeyCode::Down => app.model_map_profile_step(true),
            KeyCode::Char('k') | KeyCode::Up => app.model_map_profile_step(false),
            KeyCode::Char(' ') => app.model_map_profile_toggle_mode(),
            KeyCode::Enter => app.model_map_profile_switch(core),
            KeyCode::Char('s') => app.model_map_profile_start_save(),
            KeyCode::Char('d') => app.model_map_profile_delete(core),
            _ => {}
        },
    }
    ModelMapKeyEffect::None
}

pub(crate) fn handle_routes_key(core: &Core, app: &mut App, key: event::KeyEvent) {
    if app.explain_overlay.is_some() {
        match key.code {
            KeyCode::Esc => app.model_map_close_explain(),
            KeyCode::Left => app.edit_cursor_left(),
            KeyCode::Right => app.edit_cursor_right(),
            KeyCode::Home => app.edit_cursor_home(),
            KeyCode::End => app.edit_cursor_end(),
            KeyCode::Delete => app.model_map_explain_delete(core),
            KeyCode::Backspace => app.model_map_explain_backspace(core),
            KeyCode::Char('a') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                app.edit_cursor_home()
            }
            KeyCode::Char('e') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                app.edit_cursor_end()
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                app.model_map_explain_clear(core)
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                app.model_map_explain_char(core, c)
            }
            _ => {}
        }
        return;
    }
    let Some(r) = app.routes_edit.as_ref() else {
        return;
    };
    if r.explain_bar.focused {
        match key.code {
            KeyCode::Esc => app.cancel_edit(),
            KeyCode::Enter => app.expand_explain_bar_to_overlay(core),
            KeyCode::Left => app.edit_cursor_left(),
            KeyCode::Right => app.edit_cursor_right(),
            KeyCode::Home => app.edit_cursor_home(),
            KeyCode::End => app.edit_cursor_end(),
            KeyCode::Delete => app.explain_bar_delete(core),
            KeyCode::Backspace => app.explain_bar_backspace(core),
            KeyCode::Char('a') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                app.edit_cursor_home()
            }
            KeyCode::Char('e') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                app.edit_cursor_end()
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                app.explain_bar_clear(core)
            }
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                app.explain_bar_char(core, c)
            }
            _ => {}
        }
        return;
    }
    if r.editing_model {
        match key.code {
            KeyCode::Esc | KeyCode::Enter => {
                app.routes_finish_edit_model();
                app.refresh_explain_bar(core);
            }
            KeyCode::Left => app.edit_left(),
            KeyCode::Right => app.edit_right(),
            KeyCode::Home => app.edit_cursor_home(),
            KeyCode::End => app.edit_cursor_end(),
            KeyCode::Delete => app.edit_delete_forward(),
            KeyCode::Backspace => app.edit_backspace(),
            KeyCode::Char('a') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                app.edit_cursor_home()
            }
            KeyCode::Char('e') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                app.edit_cursor_end()
            }
            KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                app.edit_clear_field()
            }
            KeyCode::Char('p') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                app.open_model_picker(core);
            }
            KeyCode::Char(c) => app.edit_char(c),
            _ => {}
        }
    } else {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => app.cancel_edit(),
            KeyCode::Char('?') => app.open_help(),
            KeyCode::Char('/') => {
                app.focus_explain_bar(core, app.last_term_height < ui::explain_bar_min_height())
            }
            KeyCode::Enter => app.submit_input(core),
            KeyCode::Char('j') | KeyCode::Down => app.routes_next(),
            KeyCode::Char('k') | KeyCode::Up => app.routes_prev(),
            KeyCode::Char(' ') => {
                app.routes_toggle_selected();
                app.refresh_explain_bar(core);
            }
            KeyCode::Char('K') | KeyCode::Char('+') => {
                app.routes_move_up();
                app.refresh_explain_bar(core);
            }
            KeyCode::Char('J') | KeyCode::Char('-') => {
                app.routes_move_down();
                app.refresh_explain_bar(core);
            }
            KeyCode::Char('e') | KeyCode::Char('m') => app.routes_start_edit_model(),
            _ => {}
        }
    }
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
    let target = app.model_map.as_ref().and_then(|mm| {
        let tp = mm.template_picker.as_ref()?;
        if tp.focus == app::TemplateFocus::Rows {
            if let Some(pid) = tp
                .selected_row
                .and_then(|idx| tp.preview.get(idx))
                .map(|r| r.provider_id.as_str())
                .filter(|p| *p != "*")
            {
                return Some(pid.to_string());
            }
        }
        mm.provider_choices
            .get(tp.provider_idx)
            .filter(|p| p.as_str() != "*")
            .cloned()
    });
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
                    let core = core.clone();
                    let id = p.id.clone();
                    std::thread::spawn(move || {
                        let res = match tokio::runtime::Builder::new_current_thread()
                            .enable_all()
                            .build()
                        {
                            Ok(rt) => rt
                                .block_on(xfade_core::service::probe_model_catalog_http(
                                    &base_url,
                                    protocol,
                                    auth_key.as_deref(),
                                    Duration::from_secs(5),
                                ))
                                .map(|entries| {
                                    let _ = core.db().upsert_provider_catalog_entries(&p, &entries);
                                    entries.into_iter().map(|m| m.id).collect::<Vec<_>>()
                                }),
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
