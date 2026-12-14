# Architecture

## Workspace structure

```
xfade/
├── crates/
│   ├── core/                       # core library xfade-core
│   │   ├── assets/
│   │   │   └── model_map_templates.json
│   │   └── src/
│   │       ├── models.rs           # Provider / ProviderProtocol / ToolKind (10 tools)
│   │       ├── paths.rs            # AppPaths (XFADE_HOME / XFADE_CONFIG_DIR / XFADE_DATA_DIR)
│   │       ├── store/
│   │       │   ├── config.rs       # Config (<data_dir>/config.json) + SecretsBackend
│   │       │   ├── db/             # rusqlite WAL store split by domain (providers, routes, tier_routes,
│   │       │   │                   # overrides, catalog, snapshots, mappings, pricing, sessions, egress, logs_stats, …)
│   │       │   │                   # + writer.rs: background write-behind for logs / sessions / circuits / token last_used
│   │       │   ├── secrets.rs      # SecretStore trait + KeyringStore / VaultStore (vault.enc) / FileStore / MockStore
│   │       │   └── tokens.rs       # TokenManager (xfade-local-<tool>-<hex> per-tool client tokens)
│   │       ├── adapters/           # ToolAdapter impls: claude_code, codex, opencode, pi, omp, aider, cline, hermes, openclaw, agy
│   │       ├── router/             # v1 SmartRouter/DefaultRouter + v2 DbRouteResolver, ExecutionPlan, RoutePlan, RoutingState
│   │       ├── proxy/
│   │       │   ├── mod.rs          # ProxyService, RoutingState cache, HealthSnapshot, circuit_key
│   │       │   ├── router.rs       # Axum Router (/v1/*, /v1beta/models*, /health, /__xfade/status)
│   │       │   ├── auth.rs         # host_origin_guard (DNS-rebinding defense) + auth_guard
│   │       │   ├── forward/        # mod, resolve, convert_glue, execute, stream, log
│   │       │   ├── convert/        # Chat ↔ Anthropic Messages (anthropic.rs) / OpenAI Responses (responses.rs)
│   │       │   ├── convert_gemini.rs # Chat ↔ Gemini conversion
│   │       │   ├── sse_frame.rs    # Byte-level SSE re-framer feeding whole lines/events to every stream converter
│   │       │   ├── circuit_breaker.rs # Atomic Closed / Open / HalfOpen circuit breaker
│   │       │   ├── robustness.rs   # Pre-commit SemanticDetector, Retry-After, stream keepalive/interrupt
│   │       │   ├── cache_injector.rs # Vendor-gated Anthropic prompt cache_control injection/stripping
│   │       │   ├── extra_fields_rectifier.rs & thinking_rectifier.rs # 400 self-healing rectifiers
│   │       │   ├── pricing.rs & pricing_sync.rs # 3-tier dynamic pricing + OpenRouter sync
│   │       │   ├── usage.rs        # JSON + SSE tail-buffer token usage extraction
│   │       │   └── status.rs       # GET /__xfade/status + StatusDto/CircuitDto
│   │       ├── security/doctor.rs  # SecurityDoctor trust audit & auto-remediation
│   │       ├── sessions/           # Session tracking & handover context synthesis
│   │       ├── analyzer/           # Repo fingerprint & git pulse
│   │       ├── launch/ & run.rs    # Instant launcher & temporary env-based `xfade run`
│   │       ├── model_alias.rs & model_map_templates/ # 5-step normalization, Tier blueprints, OpenRouter sync
│   │       ├── service/            # Core facade: mod (providers, switching, backups), routing, catalog probing
│   │       ├── daemon.rs & daemon_spawner.rs # launchd/systemd unit management + auto-spawn/health probe
│   │       └── error.rs            # CoreError (thiserror, Send+Sync)
│   ├── cli/                        # xfade binary
│   │   └── src/
│   │       ├── main.rs & args.rs   # Thin entrypoint + Clap CLI definitions
│   │       ├── commands/           # dispatch, provider, route, model_map, pricing, security, system
│   │       ├── daemon.rs           # CLI daemon install/uninstall/status/restart wrappers
│   │       └── tui/                # Ratatui interactive TUI (app/ + ui/ + ui/theme.rs)
│   └── gui/                        # Tauri v2 desktop app (xfade-desktop / "Xfade")
│       ├── src/                    # React + TS frontend (Vite + Tailwind)
│       │   ├── pages/              # ProvidersPage / ProxyPage / StatsPage / LogsPage / SettingsPage
│       │   ├── components/         # Layout / Toast / ConfirmDialog / Icons / ui / ProviderForm / RoutesEditor / BackupsPanel / ModelMapEditor / SecurityDoctorPanel
│       │   └── api.ts, types.ts, theme.ts, observability.ts, requestGuard.ts # Tauri invoke() wrappers, DTOs, theme & guards
│       └── src-tauri/              # Rust backend
│           ├── src/{lib,commands,daemon_ctl,dto,state,tray}.rs
│           ├── tauri.conf.json     # bundle + externalBin (xfade sidecar)
│           ├── tauri.windows.conf.json # Windows-specific NSIS bundle config
│           └── binaries/xfade-<triple> # build artifact (gitignored)
└── docs/
```

## Data model

- `Provider { id, tool, base_url, key_ref, protocol, extra, is_active }`, with `(tool, id)` composite primary key.
- `proxy_state`: `routes`, `model_override`, `target_protocol`, `route_models`, `smart_enabled`, `failover_4xx`, `models_merge`, `model_routes`, `handover_auto_inject`, `routing_v2_exec`.
- `tool_routes`: per-tool route list, `model_override`, `target_protocol`.
- `tier_routes`, `model_overrides`, `provider_catalog`, `route_snapshots`: Tier Routing v2 matrix, explicit model overrides, probed catalogs, and undo/preset snapshots.
- `request_logs`, `audit_logs`, `sessions`, `handovers`, `client_tokens`, `model_pricing`, `egress_policy`, `egress_whitelist`, `circuits`.

`Core: Clone` (`Database` wraps `Arc<Mutex<Connection>>`, `Arc<dyn SecretStore>`), so the GUI, TUI, and `ProxyService` share the same core handle.

## Data flow

### CLI / GUI provider switch

```
xfade use <id> --tool <t> [--direct]
  → Core::use_provider(tool, id, direct)
    → ensure_imported → db.get(provider)
    → backup (back up config before writing, keep 10 per config file)
    → if !direct && !official: ensure_gateway_running(port) + TokenManager::get_or_create(tool) + adapter.apply_gateway
      else: adapter.apply(provider, key)
    → db.set_active(tool, id) + sessions::record_handover
```

### Proxy forwarding

```
POST /v1/{chat/completions,responses,messages} | /v1beta/models/*
  → host_origin_guard → auth_guard (validates xfade-local-* token or auth_token, strips client credentials)
  → session resolution & optional handover injection
  → ProxyService::routing_state()  # cached RwLock<Arc<RoutingState>> invalidated by (PRAGMA data_version, routing_gen)
  → router::execution::build()     # v1 Legacy/SmartRouter + v2 DbRouteResolver + ContextHold
  → failover_loop
    → CircuitBreaker::allow_request (atomic Closed/Open/HalfOpen; FAIL_THRESHOLD=5, COOLDOWN=15s)
    → egress policy check → secret lookup → body conversion (hub-and-spoke via Chat IR)
    → Anthropic null-extra sanitization & vendor-gated cache_control injection/stripping
    → reqwest upstream (pre-commit TTFT + 200-error-body gating; 400 self-healing retry; Retry-After <= 2s)
    → record_success / record_failure → post-commit streaming + 8KB head/tail usage & cost logging
```

### Daemon (macOS launchd / Linux systemd)

```
xfade serve install
  → cli::daemon::install(home, host, port, token, load=true)
    → write owner-only auth_token file + daemon.json
    → write ~/Library/LaunchAgents/ai.xfade.serve.plist (macOS) or ~/.config/systemd/user/ai.xfade.serve.service (Linux)
      passing --auth-token-file <path>
    → launchctl / systemctl --user load
```

### GUI ↔ daemon

```
GUI Proxy page "Start" / Tray "Start proxy"
  → proxy_start(app, host, port, token)
    → daemon_ctl::start(app, …)
      → macOS/Linux: sidecar `xfade serve install` (launchd / systemd)
      → Windows: direct detached sidecar `xfade serve` with PID tracking & port-release probe
    → daemon_ctl::status_from_config()  # HTTP GET /__xfade/status (reused reqwest::Client)
```

`xfade` is bundled into the `.app` as a Tauri sidecar (`bundle.externalBin`), and `setup()` registers the sidecar path via `daemon_spawner::set_daemon_exe` so both explicit starts and `Core::use_provider` auto-spawn work cleanly.

## Testing

- `core`: `MockUpstream` + `test_core(tempdir, providers)` + `MockStore` / `FileStore`, covering conversion, forwarding, circuit breaker, routing v2, pricing, security doctor, and sessions.
- `cli`: `assert_cmd` integration tests (`cli`, `route_contract`, `failover_robustness`, `model_mapping_golden_cascade`, `protocol_golden_cascade`) + `ratatui::backend::TestBackend` UI tests.
- `gui`: unit tests for `commands`/`daemon_ctl` + `vitest` frontend API tests.
- CI `isolation-guard.sh` verifies tests never touch host `~/.config/xfade` or bind port `24860`.
