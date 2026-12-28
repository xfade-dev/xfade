# Changelog

This project follows [Semantic Versioning](https://semver.org/).

## v0.22.1 — 2026-12-28

### Desktop GUI Palette & State-Highlight Polish
- **feat(gui)**: Brightened the light-mode accent palette to `#007e8e` (hover `#006976`, soft `#e6f6f8`, ink `#005f6c`), introduced `--accent-border` tokens for light/dark themes, and switched `Reset to auto` actions to `--accent-ink`.
- **fix(gui)**: Synchronized active highlight states across the sidebar (`Layout`), `SegmentedControl` tabs, and `ProvidersPage` tool rail by adding ARIA/data state attributes (`aria-current`, `role="tablist"`/`tab`, `aria-selected`, `aria-pressed`, `data-active`), setting explicit `bg-transparent` on inactive buttons, and removing `transition-colors` lag. Replaced the fix-unmatched modal mode toggle in `ModelMapEditor` with `SegmentedControl`.
- **feat(gui)**: Unified disabled button styling with dedicated `--bg-disabled`, `--ink-disabled`, and `--border-disabled` tokens at `opacity: 1` (plus `border: 1px solid transparent` on `.btn-primary` / `.btn-danger`) across all button tiers.
- **feat(gui)**: Added `StatusDot` `tone="hollow"` and switched unprobed/uncataloged model cells in `ModelMapEditor` from amber dots to hollow rings with `aria-label="Not found in persisted catalog"`.
- **feat(gui)**: Standardized 4-tier action hierarchy on `ProvidersPage`, `ModelMapEditor`, and `RoutesEditor` (demoted non-active `Switch` and `Save current` to `btn-secondary`, neutralized `Direct` to plain `btn-ghost`, and converted `Delete`/`Remove`/`Clear` to danger `btn-ghost` with disabled token styling).
- **fix(gui)**: Added distinct React `key` props (`restart`, `stop`, `start`) on `ProxyPage` header action buttons and `ariaLabel="Proxy sections"` on its `SegmentedControl`.
- **fix(gui)**: Prevented `ProvidersPage` provider IDs from wrapping (`min-w-[150px] whitespace-nowrap` + `title={p.id}`) and tuned responsive endpoint truncation (`max-w-[210px] xl:max-w-[260px]`).
- **test(gui)**: Added `crates/gui/src/palette.test.tsx` covering palette tokens, active states, disabled states, action tiers, and column/key fixes.

### Release CI
- **ci(release)**: Updated the release workflow to run `homebrew-tap` whenever the `release` job succeeds.

## v0.22.0 — 2026-12-28

### Model Combo Profiles & Multi-Window Isolation
- **feat(db)**: Extended `model_map_profiles` with an idempotent `bundle_json` column (`ModelMapProfileBundle`) storing `tier_routes` and `model_overrides` alongside `mappings_json`. Legacy profiles with `bundle_json IS NULL` preserve existing `tier_routes` and `model_overrides` on switch.
- **feat(auth)**: Added `profile_tokens` table, `TokenManager::create_profile_token` (`xfade-prof-<tool>-<hex24>`, reused per `(tool, profile)`), constant-time `validate_scoped`, revocation on profile deletion, and `ProfileOverride` request extension.
- **feat(router,proxy)**: Added `combo/<profile>[:<model>]` parsing (`parse_combo_model`), request-scoped `RoutingState::with_profile_override` (precedence: `combo/` prefix > `ProfileOverride` token > global active state), and `Core::explain_route_with_profile`.
- **feat(cli)**: Added `--profile <NAME>` and `XFADE_PROFILE` support on `xfade run` and instant launch (`xfade <tool>`), scrubbing `UPSTREAM_CREDENTIAL_ENVS` before injecting scoped tokens and rejecting incompatible overrides (`--direct`, `--base-url`, `--key`, `--key-stdin`, `--key-env`) up front. Updated `xfade model-map profile ls` to display `RULES (M/T/O)` counts.

### Hardening & Edge Cases
- **fix(proxy,router)**: Bumped `routing_gen` on profile save/delete; returned canonical tier selectors (`flagship`/`balanced`/`fast`/`aux`) for bare `combo/<profile>` defaults so tier routing is preserved; stripped only the trailing Gemini URL action via `rsplit_once(':')` and avoided inserting `model` into native Gemini JSON bodies; failed closed locally with HTTP `400` (`invalid_combo_model` / `unknown_profile` / `empty_profile`) or `404` (`profile_not_found`).

## v0.21.0 — 2026-12-28

### TUI & GUI Model Map Overhaul
- **feat(tui)**: Rebuilt the Model Map into a full-width 3-tab shell (`Rules`, `Templates`, `Profiles`) with an actions menu, direct tier matrix editing with unified `ModelPicker` targets, a master-detail Templates tab, Profiles tab wiring, and a reusable inline `ExplainRouteBar` (also reused in Proxy Routes) with draft-state `explain_route` previews.
- **feat(gui)**: Added `list_model_candidates` IPC and API wrapper, `modelMapHelpers`, a reusable `ModelCombobox` (with portal, blur, Enter, and IME handling), a shared auto-refreshing `ExplainRouteBar`, and a clickable unmatched quick-fix banner and modal in `ModelMapEditor`.

### Core Routing, Failover & Supply Chain
- **fix(proxy)**: Enabled failover on HTTP `422` `budget_exceeded` responses (e.g. LiteLLM exhausted key budget) while keeping generic `422` validation errors non-retryable.
- **fix(db)**: Cleared cached `proxy_state.model_routes` inside the `set_tool_routes` transaction so switching active providers cannot be hijacked by stale pins.
- **chore(deps)**: Updated yanked transitive dependency `field-offset` from `0.3.6` to `0.3.8`.

## v0.20.2 — 2026-12-27

### Model Catalog & Adapter Limits
- **fix(catalog,db)**: Persisted `context_window` and `max_output_tokens` in `provider_catalog`, scoped by `(tool, provider_id, base_url, protocol, model_id)` with lossless migration from legacy rows, and deduplicated probe targets by `(tool, id, base_url, protocol)`.
- **fix(adapters,cli)**: Removed Oh My Pi's hardcoded `128000` fallback, shared `merge_pi_style_model_entries` across Pi, Oh My Pi, and OpenClaw so non-limit metadata is preserved without leaking stale limits across providers, and injected scoped catalog limits in `use_provider` and `xfade run`/instant launch for Pi, Oh My Pi, OpenClaw, OpenCode, Cline (including blank `model` fallback), and Codex.

### Proxy Streaming & CI
- **fix(proxy)**: Checked both `reasoning_content` and `reasoning` independently in `SemanticDetector`, committed on protocol terminal events (`finish_reason`, `message_stop`, `message_delta.delta.stop_reason`, `response.completed` / `response.incomplete`, `finishReason`), and polled queued upstream data before firing idle timeout when the deadline has elapsed.
- **ci(release,security)**: Supported Python `<3.11` in `scripts/ci/check-release-sync.py`, and ignored the upstream-blocked Linux-only GUI advisory `RUSTSEC-2026-0724` (`zbus <6.9.0` via `tauri-plugin-single-instance`) in `deny.toml`.

## v0.20.1 — 2026-12-25

### Release & Desktop Packaging
- **fix(release,gui)**: Aligned `@tauri-apps/api` (`2.12.5`) and `@tauri-apps/cli` (`2.12.6`) with `tauri` (`2.12.7`) in `Cargo.lock` so desktop bundling (`tauri build`) passes major/minor version checks.
- **ci(release)**: Added `scripts/ci/check-release-sync.py` (enforced in CI `frontend` job and `just sync-check` / `just preflight`) to verify version, `Cargo.lock`, Tauri crate/npm major/minor, `CHANGELOG.md`, and release notes alignment.
- **ci(release)**: Hardened `.github/workflows/release.yml` so `release` runs whenever all CLI targets succeed (`if: ${{ always() && needs.cli.result == 'success' }}`) and added `timeout-minutes: 30` on best-effort GUI packaging jobs.

### Docs
- **docs(release)**: Documented the Tauri alignment requirement, tag immutability rule, and post-release `xfade.dev` website sync steps in `RELEASE.md`.

## v0.20.0 — 2026-12-25

### Features
- **feat(import)**: Added `xfade import cc-switch [--path <PATH>] [--dry-run]` to migrate providers and API keys from a CC Switch SQLite database into xfade.
- **feat(cli)**: Added `--key-stdin` and `--key-env <VAR>` (mutually exclusive with `--key`) for safer API key input without shell history or process-list exposure, and scrubbed inline key examples from public docs.

### Routing & Desktop Reliability
- **fix(router)**: Enforced the `tool_routes` boundary (R3) consistently on tool-specific `tier_routes` and `model_overrides` via `ExcludeReason::OutsideToolRoutes`, preventing stale matrix rows from hijacking single-route switches. Added `Core::matrix_switch_notice` and CLI `warning:` / `note:` output on `xfade use` when matrix rows shadow or ignore providers, and synced `"outside_tool_routes"` in desktop TypeScript types.
- **fix(gui)**: Reported the expected sidecar path on missing/spawn errors and guarded macOS LaunchAgent relinking against nonexistent target binaries (`should_relink_launch_agent`).

### Security, Testing & Governance
- **chore(security)**: Updated `Cargo.lock` dependencies (`tauri 2.11.5 -> 2.12.7`, `tauri-runtime-wry 2.11.4 -> 2.12.5`, `tao 0.35.3 -> 0.37.3`) to resolve `RUSTSEC-2026-0717`, keeping `cargo deny check` green.
- **chore(security)**: Added `scripts/ci/outbound-guard.sh` (wired into CI and `just outbound-check`) and an offline zero-telemetry test, and documented outbound network guarantees in READMEs.
- **test(cli)**: Used current UTC timestamps in cost estimation tests and wrote a `.cmd` shim on Windows in `install_env_capturing_bin`.
- **docs(agent)**: Standardized repository instructions on `AGENTS.md`, added `crates/gui/AGENTS.md`, updated `AGENT.md`/`CLAUDE.md`, and added `clean` to `justfile`.

## v0.19.3 — 2026-12-17

### Security & Reliability
- **fix(proxy,core)**: Hardened proxy/drain path handling and `W1-6` security/reliability fixes.

### Developer Experience & Governance
- **chore(dev)**: Added minimal `justfile` (`W2-6`) with `fmt`, `clippy`, `test`, `check`, and `doctor` recipes.
- **docs(agent)**: Added `AGENTS.md` and `CLAUDE.md` symlinks pointing to `AGENT.md` for unified agent governance.

## v0.19.2 — 2026-12-15

### TUI Model Configuration
- **fix(tui,core)**: Limit the `Models:` row, `Ctrl+L` multi-select overlay, and `extra.model_list` persistence to tools whose adapters register multiple models: Pi, Oh My Pi, OpenCode, OpenClaw, Antigravity, and Cline. Claude Code, Codex, Aider, and Hermes remain single-model; `Ctrl+P` and probed-model cycling remain available.
- **fix(tui)**: Remove stale `extra.model_list` on edits for single-model tools without deleting native `extra.models` metadata or configured picker candidates. Preserve deselected-model pruning for supported tools and keep focused form fields visible with the conditional model-list row.
- **test(tui,core)**: Cover all ten tools' capability flags, add/edit persistence, Model-field hints with and without probes, and array/map model metadata preservation.

## v0.19.1 — 2026-12-14

### TUI, Desktop & Core Ergonomics
- **feat(tui,core)**: Added multi-model registration per provider (`extra.model_list`) across Pi, Oh My Pi, OpenCode, OpenClaw, Antigravity, and Cline while keeping `extra.model` as the selected default, along with TUI `Ctrl+L` multi-select model configuration (pruning deselected native `extra.models`) and `Ctrl+P` 4-source single-select model picker (session `/v1/models` probes, saved catalog, recent 2xx responses, and configured IDs) with type-to-filter.
- **feat(tui,core,gui)**: Added `visible_tools` (`Option<Vec<String>>`) with automatic mode (Claude Code, Codex, and all tools with at least one provider until explicitly saved), `+` overflow indicator, `T` show-tools overlay (`a` to reset to auto, `q`/`Esc` to close, scrollable on short terminals), non-wrapping footer keycaps, shared `Core::default_tool()` startup resolution, and Xfade Desktop `ProvidersPage` tool rail parity (`More (N)` dropdown, `Show / hide tools…`, `Reset to auto`, and lightweight `get_tool_tabs` / `set_tool_tabs` commands).

### Proxy, Adapters & Reliability
- **fix(proxy)**: Fixed Responses/Anthropic/Gemini SSE streaming conversion edge cases, upstream error-frame passthrough, and upstream idle-timeout tracking.
- **fix(adapters)**: Preserved and derived client API fields across Pi, Oh My Pi, and OpenClaw adapters, and added Oh My Pi `config.yml` synchronization.
- **fix(core,deps)**: Improved daemon restart hints, normalized/backfilled model pricing records, and ignored unmaintained `zbus` v5 split advisories (`RUSTSEC-2026-0370`, `RUSTSEC-2026-0371`, `RUSTSEC-2026-0372`) pulled indirectly by `xfade-desktop`.

## v0.19.0 — 2026-12-13

### Xfade Desktop Redesign, Windows Support & Lifecycle Hardening
- **feat(gui,release)**: Renamed the desktop crate from `xfade-gui` to `xfade-desktop` (display name **Xfade**), added a unified theme/component/icon system (`Icons.tsx`, `ui.tsx`, `ConfirmDialog.tsx`, `theme.ts`), restyled all pages/panels (`Providers`, `Proxy`, `Stats`, `Logs`, `Settings`, `ModelMap`, `Routes`, `SecurityDoctor`, `Backups`, `Layout`, `Toast`), and wired request guards plus persistent provider probe caching.
- **feat(gui,windows)**: Added Windows desktop packaging (`tauri.windows.conf.json` NSIS installer in `release.yml`), detached sidecar supervision with `CREATE_NO_WINDOW`, bind-based `wait_for_port_release` probing, and hard Windows/GUI CI gates.
- **fix(gui,tray)**: Fixed Windows tray menu click glitches by rebuilding the menu only when structural state changes (with typed signature structs instead of delimiter-packed strings), fixed "Quit Xfade" exiting cleanly from `TrackPopupMenu`, added single-instance focus, macOS `Reopen` restore, tray left-click window toggle, and immediate tray refresh.
- **feat(gui,observability)**: Added `get_proxy_flags` / `set_proxy_flags` live switches, `ttft_timeout_secs` / `idle_timeout_secs` settings, 401 auth-mismatch surfacing in `ProxyPage` and sidebar, `LogsPage` search/filter/detail/auto-refresh, and cost/cache/session/route/circuit observability views.

### TUI Visual Overhaul & Ergonomics
- **feat(tui)**: Added a dedicated `theme` module with gradient fader rendering, truecolor detection for Windows Terminal, refreshed dashboard/forms/routing views, and responsive layouts (single-pane degradation, tab overflow keeping selected tools visible, wrapped footer hints).
- **feat(tui,ux)**: Surfaced real secrets backend and live tool/provider circuit state via background snapshot refresh, added `gemini` protocol selection, wired import/direct/backup overlays, offloaded blocking operations to a background worker, and fixed CJK display width, form scrolling, `SIGTERM`/`SIGHUP` cleanup (`leave_tui_screen`), bracketed paste, context-aware help, and unified text cursor editing.

### Core Routing, Canonical Tool IDs & Store Safety
- **feat(core,db)**: Unified `ToolKind` serde serialization to canonical short IDs (`claude`, `codex`, `opencode`, `pi`, `omp`, `aider`, `cline`, `hermes`, `openclaw`, `agy`) with legacy alias compatibility and an idempotent DB v3 migration for historical tool keys.
- **feat(core,routing)**: Preserved multi-node, override, and protocol routes in `use_provider` while pruning stale IDs; protected `_original_*` keys in `update_provider`; deduplicated `update_provider_and_reapply` and shared `RoutePlan` v2 template builders (`build_plan_from_template_rules` / `build_plan_from_template_entries`).
- **fix(gui,core)**: Removed dead-code warnings and MSRV-incompatible helper usage in the desktop crate, and fixed Windows-only clippy lints in `core/fsutil`, `core/daemon`, `cli/daemon`, and `security/doctor`.

## v0.18.5 — 2026-12-09

### CI Stability, Security Gate Maintenance & CLI/Docs Alignment
- **ci(macOS runners)**: Switched CI macOS jobs from `macos-14` to `macos-15` and made `isolation (macOS)` best-effort (`continue-on-error`) to prevent transient hosted arm64 capacity shortages from failing the entire CI workflow, while keeping Linux isolation as a hard gate.
- **security(deps)**: Updated yanked lockfile entries `serde`, `serde_core`, and `serde_derive` from `1.0.229` to `1.0.230`, restoring `cargo-deny` `advisories` gate health (`yanked = deny`).
- **fix(core,test,windows)**: Made the `run::tests::resolve_command_finds_cmd_shim_via_pathext` assertion case-insensitive for Windows path extension casing (`.CMD` vs `.cmd`) to avoid false negatives without changing runtime behavior.
- **feat(cli,doctor)**: Added `xfade doctor --strict` to return non-zero when trust is not `GUARDED` (CI/automation-friendly), surfaced `route` and `catalog` in root `--help`, clarified daemon help text, and warn when tool-specific routes mask global `proxy use` routes.
- **docs**: Synced `README`/`README.zh-CN`/`SECURITY.md`/`docs/api.md` with actual behavior (client-config key isolation wording, optional `require_client_token`, and corrected CLI syntax).

## v0.18.4 — 2026-12-09

### Cross-Platform, Isolation & Egress Hardening
- **security(egress,doctor)**: Parse loopback hosts with `IpAddr::is_loopback` so lookalike domains (`127.0.0.1.evil.com`, `127.attacker.com`) never bypass egress checks or fool `security doctor`; enforce fail-closed `is_domain_allowed` across proxy forwarding, `/v1/models` probing, `pricing sync`, and `model-map sync`, plus streaming 25 MB / 10 MB body caps against chunked responses.
- **fix(windows,paths)**: Route `Core::from_env`, CLI `home_dir`/`data_dir`, and GUI `daemon_ctl` through `AppPaths::try_from_env()` (`XFADE_HOME` → `HOME` → platform `USERPROFILE`), and handle `.zip` release archives and in-use `.exe` replacement in `self-update` on Windows.
- **fix(daemon,ci)**: Pass `home: &Path` into `daemon::write_systemd_unit` and `systemd_unit_path` so Linux unit/integration tests and `scripts/ci/isolation-guard.sh` stay strictly inside sandbox directories instead of modifying `~/.config/systemd/user`.
- **security(deps)**: Update `serde_json` (`1.0.157+`) and `pin-project-lite` (`0.2.19`) in `Cargo.lock` to resolve `RUSTSEC-2026-0649`, `RUSTSEC-2026-0650`, `RUSTSEC-2026-0659`, and a yanked release.

### Proxy Correctness, Usage Accounting & Store Safety
- **fix(proxy)**: Streaming protocol converters (Chat↔Messages, Chat↔Responses, Chat↔Gemini) no longer drop or corrupt output when an upstream network chunk ends mid-line, mid-event, or inside a multi-byte UTF-8 character (`proxy/sse_frame.rs`). Anthropic→Chat streaming tool calls now route `input_json_delta` by `block_idx`, non-ASCII failover error headers are escaped safely, and 400 payload self-heal retries honor the TTFT deadline.
- **fix(usage)**: Distinguish OpenAI Responses API `input_tokens` (already inclusive of `input_tokens_details.cached_tokens`) from Anthropic `input_tokens` (uncached-only + `cache_read_input_tokens`) in `Usage::from_json` and `Usage::from_sse_tail` so cached Responses requests are no longer double-counted.
- **fix(templates)**: Persist a versioned sync envelope in `model_map_templates.json` via `fsutil::write_private` and merge synced `recommended_model` / `preferred_patterns` / `vendor_fallbacks` onto built-in rules for the matching binary version while automatically expiring stale snapshots on binary upgrades.
- **fix(secrets,config,backup)**: `FileStore` (`XFADE_SECRETS=file`) and `Config::try_load` refuse to silently overwrite corrupt files; `VaultStore` caches decrypted maps by `(mtime, len)` and `FileStore` serializes in-process writes; `backup.rs` rotates backups per config filename prefix; `commit_route_plan` runs inside a single SQLite transaction; plist and systemd unit generators escape special characters.
- **docs**: Client token prefix documented as `xfade-local-<tool>-*` (was `xf-tok-*`), matching the implementation.

### Request-Path Latency
- **perf(store,proxy)**: Request logs, audit rows, session accounting, circuit-state persistence and token `last_used` are now written by a background writer (`Database::write_behind`) instead of synchronously on the request path, so a busy SQLite write lock held by the CLI no longer stalls in-flight requests. Reads that must see queued writes (`recent_request_logs`, stats, sessions, ...) flush the queue first; graceful shutdown flushes too. Session resolution and handover injection run in `spawn_blocking`. The healthy-provider path no longer issues a `DELETE` per successful request.

### Authentication & GUI/TUI Parity
- **feat(proxy,tui,gui,doctor)**: New opt-in `require_client_token` config (`xfade config set require_client_token true`, TUI Config form, GUI `SettingsPage`, and `security doctor` `Local Client Auth` check): requests must carry a valid per-tool client token (or the static `--auth-token`); unknown credentials get 401. Off by default, so existing setups are unchanged.
- **fix(tokens)**: A client token rotated by another process (e.g. the CLI) is now revoked in a running daemon within 5 seconds; previously the daemon kept accepting the old token until an unrelated cache miss. Token-table reloads on bad credentials are rate-limited and no longer evict valid cached tokens.
- **fix(gui)**: Offload blocking Tauri commands onto `spawn_blocking`, pass `dryRun` in camelCase for `sync_model_map_templates`, clear per-tool routes cleanly in `RoutesEditor`, and expose `gemini` protocol in `ProviderForm`.

### Supply Chain
- **feat(self-update,install)**: When `cosign` is installed, `xfade self-update` and `install.sh` verify the Sigstore signature of `SHA256SUMS` (pinned to the release workflow identity) and abort on failure. Without `cosign` they print a notice; `XFADE_REQUIRE_SIGNATURE=1` makes the signature mandatory.
- **ci**: Workflow actions pinned to commit SHAs with `permissions: contents: read`; added an `e2e` job (`scripts/e2e-test.sh`) and informational `windows` and `gui` (Tauri backend clippy/test) jobs; publish `scripts/install.sh` as a checksummed, Sigstore-signed, provenance-attested `install.sh` GitHub Release asset (`xfade.sh` installer entry point).
- **docs**: Backfilled missing `docs/release-notes/` (`v0.1.0`–`v0.6.0`, `v0.8.3`), organized public `docs/` boundaries (`docs/README.md`), and updated `AGENT.md` release-notes sync guidance.

### Refactor
- **refactor(core)**: Split `proxy/convert.rs` (3184 lines) into `convert/{mod,anthropic,responses,tests}.rs` and `service.rs` (2202 lines) into `service/{mod,routing,catalog,tests}.rs`. No behavior or public API change; deduplicated `token_matches`.

## v0.18.3 — 2026-12-03

### Vendor-Gated Prompt Caching & GLM Tier Inference
- **fix(core,proxy)**: Gate Anthropic `cache_control` injection (`needs_cache_injection`) by resolved upstream model vendor (`model_vendor`) instead of protocol/endpoint alone, and add `strip_cache_control` (covering top-level, `tools`, `system`, `messages`, `content` blocks, and nested `tool_result.content`) so non-Anthropic models routed through `Messages`-protocol aggregators (e.g. Gemini on LiteLLM) never fail with 400 explicit-caching errors while retaining `strip_null_extras`.
- **fix(core,model-alias)**: Move and unify `model_vendor` in `model_alias.rs` with slash-first then Bedrock/region prefix stripping (`bedrock/`, `anthropic.`, `us.anthropic.`, `eu.anthropic.`, `global.anthropic.`) so Bedrock-prefixed Anthropic models continue receiving prompt caching.
- **feat(core,routing)**: Add `infer_glm_tier` (`glm-5.3` / `glm-4.6` / `glm-4-plus` → `Balanced`, `glm-*-flash` / `glm-*-air` → `Fast`, `glm-*-flash-lite` → `Aux`, `glm-*-max` / `glm-*-ultra` → `Flagship`) to the default and `agy` branches of `infer_tier_for_tool` so `pi` and generic tools hit `MatrixAuthoritative` tier routing for GLM models without affecting `claude` or `codex`.

## v0.18.2 — 2026-12-02

### Tier-First Model Map Template Blueprints
- **feat(core,templates)**: Redesign built-in `model_map_templates.json` around Tier-first best-practice blueprints (`flagship`, `balanced`, `fast`, `aux`) with `role_hint` and `recommended_model` fields: add `hybrid-flagship-aux`, convert `codex-standard`, `agy-gemini`, and `cost-saver` to all-4-tier rules (removing legacy `o3`/`o4-mini`/`gpt-5`/`gemini-2.5-*` lock-in), and enrich `claude-code-standard`.
- **feat(core,matching)**: Fall back to compatible `recommended_model` presets (`MatchSource::Fallback`) when a provider catalog has not been probed yet, cascade `cost-saver` tiers (`Flagship → Balanced → Fast`) on partial catalogs, and rank clean canonical model IDs ahead of channel wrappers (`-azure`, `-bedrock`, `-vertex`, `:free`, `:beta`, `:extended`) and pre-release variants (`-preview`, `-exp`, `-alpha`, `-beta`, `-latest`).
- **feat(core,sync)**: Populate `rule.recommended_model` during OpenRouter catalog template derivation (`derive_templates_from_openrouter_bytes`).
- **feat(tui,model-map)**: Render `tier (role_hint)` / `alias [tier]` labels, `[preset]` badges for unprobed presets, `+{n} ovr` override counts in `Diff (v2)`, and `[p]` probe-and-replace hints in the Template Picker.

## v0.18.1 — 2026-12-02

### Model Map UX Overhaul & Raw-Mode Fix
- **feat(tui,core)**: Hydrate DB `provider_catalog` into TUI probes on Model Map open, persist `/v1/models` results back to DB, auto-probe unprobed single providers on demand, sort templates by active tool (`[recommended]`), and adapt column widths / scroll windows cleanly to 80–90 col terminals.
- **feat(tui,core)**: Unify Template Apply onto v2 `tier_routes` via `commit_route_plan` (syncing legacy `model_mappings`), add `*` cross-provider Auto-Mix (`resolve_template_auto_mix`), `Tab` inline per-row model/provider customization, and live Dry-Run `Diff (v2)` / 7d impact preview.
- **feat(tui,core)**: Add recent 2xx `request_logs` model memory fallback (`list_successful_provider_models`) and `[f]` Unmatched Models Quick-Fix overlay writing Tier cells or Exact Overrides with `[u]` undo.
- **fix(core,router)**: Snapshot and restore `model_overrides` in `commit_route_plan` / `undo_route_change` using nanosecond snapshot IDs to avoid rapid-commit collisions.
- **fix(tui,core)**: Suppress background stderr hints while `StderrHintGuard` is active so raw-mode alternate screens never get corrupted.

## v0.18.0 — 2026-12-02

### Internal Refactoring & Maintainability
- **refactor(core,store)**: Split `store/db.rs` into focused submodules under `crates/core/src/store/db/` (`schema_migrations`, `providers`, `routes`, `tokens`, `proxy_state`, `mappings`, `tier_routes`, `overrides`, `catalog`, `snapshots`, `logs_stats`, `repo_maps`, `egress`, `sessions`, `circuits`, `pricing`, `tests`).
- **refactor(cli)**: Extract CLI arguments into `crates/cli/src/args.rs` and command handlers into `crates/cli/src/commands/*`, keeping `crates/cli/src/main.rs` as a thin entrypoint; split `tui/app.rs` and `tui/ui.rs` into `tui/app/*` and `tui/ui/*`.
- **refactor(core,proxy)**: Split `proxy/forward.rs` into `crates/core/src/proxy/forward/{mod,convert_glue,log,resolve,stream,execute,tests}.rs`, split `proxy/router.rs` and `proxy/tests.rs` out of `proxy/mod.rs`, group `failover_loop` parameters into `ForwardCtx<'a>`, and narrow `#[allow(clippy::too_many_arguments)]` to individual functions.
- **refactor(core,templates)**: Extract built-in model map templates into `crates/core/assets/model_map_templates.json` (`include_str!`), split `model_map_templates.rs` into `{mod,matching,sync,tests}.rs`, and add schema/tier coverage tests.

## v0.17.0 — 2026-12-02

### Routing Execution Unification & Hot-Path Caching
- **feat(core,router)**: Introduce unified `ExecutionPlan` & `ExplainResult` (`router/execution.rs`) so proxy forwarding (`forward.rs`) and `Core::explain_route` share the exact same candidate ordering, `tool='*'` route-membership filtering (R3), circuit filtering, and `503` `unavailable_cb_keys` reporting. Add `proxy_state.routing_v2_exec` kill-switch with `xfade proxy routing-v2 on|off|status` and `xfade route exec-diff`.
- **feat(core,cache)**: Add `RoutingState` snapshot cache (`router/state.rs`) invalidated by `(PRAGMA data_version, Database::routing_gen())` across all routing write paths, eliminating repeated per-request SQLite queries on the hot path; fall back gracefully to `RoutingState::empty()` if initial load fails.
- **feat(core,context-hold)**: Move `ContextHold` to `ProxyService` (`router/execution.rs` + `HoldFailureGuard`) so session provider stickiness persists across requests until turn-boundary failure or TTL expiry, removing stateless per-request `DbRouteResolver.context_hold` and `is_turn_boundary`.
- **feat(gui,routes)**: Add `get_tool_routes` / `set_tool_routes` Tauri commands, tool selector and fallback warning in `RoutesEditor.tsx`, and `ExplainResult` trace view in `ModelMapEditor.tsx`.
- **fix(core,plan)**: Exempt `PlanOrigin::Undo` from `TIER_DOWNGRADE` checks so `route undo` can always restore pre-apply snapshots, and downgrade `PlanOrigin::Manual` `TIER_DOWNGRADE` from `Error` to `Warning` while keeping `Preset`/`AutoRule`/`AiAssisted` enforced.
- **test(cli,guard)**: Add `route_contract` (C1–C10) and `failover_robustness` (F1–F5) integration suites using shared mock harness (`tests/common/mod.rs`), and make `scripts/ci/isolation-guard.sh` tolerate pre-existing local port `24860` listeners.

## v0.16.2 — 2026-11-30

### Breaking
- **cli/gui(route)**: `xfade route apply` (and GUI preset apply) now defaults to `PartialUpsert` regardless of `--provider` (previously `--provider *` implicitly triggered `ReplaceAllTool`, and a named provider implicitly triggered `ScopedReplace`). Pass `--replace` to replace only the preset's tiers for the target provider(s), or `--replace-all` to restore the previous full-tool replacement behavior.

### Fixes & Guardrails
- **fix(core,paths)**: Unify `AppPaths::from_env()` default config dir to `~/.config`, route `presets.json` and `model_map_templates.json` through `AppPaths` (with macOS legacy fallback), add `find_builtin_template()`, and add CI `isolation` guard job (`scripts/ci/isolation-guard.sh`).
- **fix(core,routing)**: Normalize tool keys across `Core`/CLI/GUI, deduplicate `catalog refresh` by `(id, base_url, protocol)` with structured `CatalogRefreshReport`, enforce `TIER_DOWNGRADE` validation and vendor constraints in presets/commit, preserve extra same-tier aliases as overrides, and add `xfade route remove`.
- **feat(core,cli,tui,gui)**: Probe live `/__xfade/status` circuit state in `route list`/`explain`/TUI/GUI (`Option<bool>` with `--offline` flag), write `route_match_status`/`matched_tier`/`match_layer` to `request_logs`, and merge `ModelTier` into `model_alias::Tier`.

## v0.16.1 — 2026-11-30

### Tier Routing v2 Hotfixes (P0-1 / P0-2 / P1-3)
- **fix(core,model-alias)**: Guard `infer_openai_tier()` with explicit OpenAI/Codex prefixes and `-mini` / `-nano` suffix boundaries so `gemini-*` models (which contain the substring `mini`) are never misclassified as `Tier::Fast`.
- **fix(core,router)**: Prevent `codex` and `agy` from falling back to incompatible `tool='*'` rows in `DbRouteResolver::resolve`, align `claude`/`claude-code` (`opencode`/`open-code`, `omp`/`oh-my-pi`, `openclaw`/`open-claw`) lookup aliases across `DbRouteResolver` and `Core`, and merge `tool='*'` fallback rows into `build_routing_matrix_view()` so `route list` / TUI / GUI display migrated global rows properly.

## v0.16.0 — 2026-11-30

### Tier Routing v2 Foundation (Phase 1)
- **feat(core,paths)**: Add `AppPaths` (`crates/core/src/paths.rs`) with explicit constructor → `XFADE_CONFIG_DIR`/`XFADE_DATA_DIR` → platform default resolution.
- **feat(core,db)**: Add SQLite `tier_routing_v2` schema (`tier_routes`, `model_overrides`, `provider_catalog`, `route_snapshots`, `schema_migrations`, and `request_logs` match-status columns) with lossless, idempotent migration from `model_mappings` and `model_map_profiles`.
- **feat(core,router)**: Upgrade `model_alias.rs` with 5-step `normalize_model` pipeline and tool-scoped tier inference; add `DbRouteResolver` (`router/resolver.rs`) with `ContextHold` session stickiness and `RedundantOverride` detection; wire v2 resolution into `proxy/forward.rs`.
- **feat(core,plan)**: Add declarative `RoutePlan` pipeline (`router/plan.rs`) with `PlanValidator`, `PlanSimulator` (7d offline replay), `ScopedReplace` + `manual` cell protection, pre-apply `undo` snapshots, L1 `suggest_route_plan`, and 8 unified facade methods on `Core`.
- **feat(cli,route)**: Add `xfade route list|explain|apply|suggest|undo` and `xfade catalog refresh` commands.

### Tier Routing v2 Dual-End UI (Phase 2)
- **feat(tui,route)**: Upgrade `ModelMapState` with responsive Tier × Provider matrix / collapsed tier rows, `?` live `explain` overlay, `g` L1 `suggest` overlay with 7d impact replay, `u` one-key undo, and `c` catalog refresh.
- **feat(gui,route)**: Register 9 Tier Routing v2 Tauri commands (`get_routing_matrix`, `explain_route`, `build_preset_plan`, `suggest_route_plan`, `preview_route_plan`, `commit_route_plan`, `undo_route_change`, `refresh_provider_catalog`, `list_model_overrides`) and refactor `ModelMapEditor.tsx` into a Tier × Provider matrix with Catalog age/refresh, cell editor, Preset/Suggest preview drawer, Explain bar, and collapsible Overrides/7d-Unmatched drawer.

## v0.15.3 — 2026-11-30

### Phase 0: Template Isolation, Family-Only Claude Template & Hyphenated IDs
- **fix(core,model-map)**: Support `XFADE_CONFIG_DIR` in `custom_templates_path()` (and isolate CLI integration tests via `XFADE_CONFIG_DIR`) so tests never read host `~/.config/xfade/model_map_templates.json`.
- **fix(core,model-map)**: Prevent stale/corrupt `model_map_templates.json` entries from overwriting built-in template IDs (`all_templates_from_path`), ensuring binary upgrades immediately expose updated built-in templates.
- **fix(core,model-map)**: Converge `claude-code-standard` to family-only rules (`opus`, `sonnet`, `haiku`) and use Anthropic's hyphenated IDs (`claude-opus-5-5`, `claude-sonnet-5-5`, `claude-haiku-5-5`) in built-in vendor fallbacks.

## v0.15.2 — 2026-11-30

### Versioned Alias Normalization, Claude Family Fallback, Replace Safety & Test Daemon Isolation
- **feat(core,model-alias)**: Add `crates/core/src/model_alias.rs` (`normalize_client_model`, `client_model_family`, `resolve_client_mappings`) and wire it into `proxy/forward.rs` so versioned client models like `claude-sonnet-5-5` and `claude-sonnet-5-5[1m]` resolve in priority order: exact match → normalized (`[1m]` stripped) → Claude family fallback (`opus` / `sonnet` / `haiku`).
- **fix(core,db)**: Guard `apply_model_mappings_batch(..., replace=true)` against wiping all `model_mappings` when 0 valid rules are provided.
- **fix(tui,model-map)**: Block Replace apply in `model_map_template_apply` when 0 rules are resolved (guiding users to press `p` to probe or switch to Merge), and distinguish `[not probed]` vs `[unmatched]` in the template preview UI.
- **fix(core,test,daemon)**: Guard `daemon::restart()`, `load()`, `unload_job()`, and `unload()` against non-default `HOME` / `XFADE_DATA_DIR` and `XFADE_TEST_SKIP_LAUNCHCTL`, and set `XFADE_TEST_SKIP_SPAWN=1` / `XFADE_TEST_NO_DAEMON_RESTART=1` across CLI integration test helpers so `cargo test` never hijacks or unloads the active `ai.xfade.serve` daemon.

## v0.15.1 — 2026-11-30

### Dynamic Model Map Sync, Latest Model Catalog & Qwen/MiniMax/GLM-Direct Presets
- **feat(core,model-map)**: Update `builtin_templates()` to the latest model generation (`claude-*-5.5`, `gpt-6.2-*`, `gpt-6-luna`, `gemini-4-*`, `deepseek-v4-*`, `glm-5.3*`, `kimi-k3.1-pro`/`k2.5`, `qwen3.8-*`, `MiniMax-M3*`), add `qwen` and `minimax` vendor detection, and upgrade `match_preferred_in_catalog` / `match_tier_in_catalog` to prefer higher semantic/date versions over shorter older model names.
- **feat(core,model-map)**: Add `sync_model_map_templates` and `reset_custom_templates` supporting both OpenRouter `/api/v1/models` catalog derivation and remote `model_map_templates.json` manifest sync into `~/.config/xfade/model_map_templates.json`.
- **feat(cli,tui,gui)**: Add `xfade model-map sync [--url <URL>] [--dry-run] [--reset]`, `[s]` sync shortcut inside the TUI template picker, `sync_model_map_templates` Tauri command, and **Sync Latest** button in `ModelMapEditor`.
- **feat(core,presets)**: Update `google-ai-studio` and Gemini default fallbacks/fixtures from `gemini-2.5-pro` to `gemini-4-hydrogen`, and add `glm-direct`, `qwen`, and `minimax` built-in presets for OpenAI-compatible tools (`Codex` with `wire_api: "chat"`, `OpenCode`, `Pi`, `OhMyPi`, `Aider`, `Cline`, `Hermes`, `OpenClaw`).

## v0.15.0 — 2026-11-27

### Model Map Templates, Probe Auto-Mapping & Profile Switching
- **feat(core,model-map)**: Add `crates/core/src/model_map_templates.rs` with 4 built-in templates (`claude-code-standard`, `codex-standard`, `agy-gemini`, `cost-saver`), custom user template loading (`~/.config/xfade/model_map_templates.json`), and `resolve_template_for_provider` three-tier auto-mapping (`ProbeExact` → `ProbeTier` → `Fallback`).
- **feat(core,db)**: Add `model_map_profiles` table and transactional `apply_model_mappings_batch`, `list_model_map_profiles`, `get_model_map_profile`, `save_model_map_profile`, `switch_model_map_profile`, and `delete_model_map_profile` methods while keeping `model_mappings` as the single runtime source of truth.
- **feat(cli,model-map)**: Add `xfade model-map template ls|apply [--probe] [--replace|--merge] [--dry-run] [--save-profile]` and `xfade model-map profile ls|save|use|rm`.
- **feat(tui,model-map)**: Add `[t]` template auto-configure overlay (with `[p]` live `/v1/models` probe refresh) and `[p]` profile switcher overlay (`Enter` switch, `s` save snapshot, `d` delete) inside `ModelMapState`.
- **feat(gui,model-map)**: Register 7 Tauri template/profile commands and upgrade `ModelMapEditor.tsx` with a Profile quick-switch bar and an interactive Template Auto-Configure wizard with probe source badges and `<datalist>` autocomplete.

## v0.14.9 — 2026-11-27

### Antigravity CLI (`agy`) Bare `modelName` & Gateway Title-Model Fallback
- **fix(adapter,agy)**: Emit bare model IDs in `customModelsConfig.customModels.<model>.modelName` instead of `gemini-api://<base>/models/<model>` (which caused `agy` fallback parsing to send `https` as the model name and trigger `403 key_model_access_denied`). `AgyAdapter::read_current` now supports bare names, `models/<id>`, and legacy `gemini-api://` URIs.
- **fix(cli,agy)**: Print a reminder after `xfade use <name> --tool agy` for third-party providers to launch via `xfade agy <name>` / `xfade run <name> --tool agy` so `GOOGLE_GEMINI_BASE_URL` and `GEMINI_API_KEY` are injected.
- **feat(proxy,forward)**: Add a default gateway fallback mapping (`gemini-3.1-flash-lite-preview` → `gemini-3.8-flash`) for `agy` / Gemini `/v1beta` requests when no explicit `model_mappings`, `route_models`, or `model_override` is configured (overridable anytime via `xfade model-map set gemini-3.1-flash-lite-preview "*" <model>`).

## v0.14.8 — 2026-11-27

### Antigravity CLI (`agy`) Instant Launch & Anthropic `tool_use` Sanitizer
- **fix(cli,agy)**: Add `ToolKind::Agy` to `cmd_run_instant` so `xfade agy <name>` works alongside `xfade run <name> --tool agy`.
- **fix(adapter,agy)**: Format `customModelsConfig.customModels` as a model-ID-keyed map (`jetbox_state_pb.CustomModelsConfig`) instead of an array so `agy --settings` and `~/.gemini/antigravity-cli/settings.json` validate cleanly (while keeping `read_current` backward-compatible with array entries).
- **fix(proxy,messages)**: Add `extra_fields_rectifier` (`strip_null_extras` + `rectify_extra_fields_error`) to proactively strip `null`-valued extra fields (e.g. `toolset_name: null`, `caller: null`) on `messages[*].content[*]` `tool_use` / `tool_result` blocks before forwarding Anthropic requests, and fall back to a single 400 retry on `"extra inputs are not permitted"` / `"extra fields not permitted"` / `"additional properties are not allowed"` errors.

## v0.14.7 — 2026-11-27

### Antigravity CLI (`agy`) & Gemini `/v1beta` Protocol Support
- **feat(tool,adapter,launch)**: Add `ToolKind::Agy` (`agy` / `antigravity`), `AgyAdapter` (managing `~/.gemini/antigravity-cli/settings.json` `modelProvider`, `model`, and `customModelsConfig`), built-in `agy` presets (`official`, `google-ai-studio`, `local-proxy`), and zero-disk-touch `xfade agy` / `xfade run agy` launch via `--settings` + `GOOGLE_GEMINI_BASE_URL` / `GEMINI_API_KEY`.
- **feat(proxy,convert)**: Add `ProviderProtocol::Gemini`, `/v1beta/models/*` proxy routes, `x-goog-api-key` gateway authentication, bidirectional `Gemini ↔ Chat` request/response/streaming conversion (`convert_gemini.rs`), `usageMetadata` token accounting, and `SemanticDetector` / stream interruption support for Gemini streams.
- **fix(tui,gui)**: Adjust TUI tool-tab spacing so all 10 tools fit cleanly in 80 columns, add `[gem]` protocol badge support, and sync `agy` / `gemini` types into `xfade-gui`.

## v0.14.6 — 2026-11-27

### Streaming Idle Timeout, Keepalive & Diagnostics
- **fix(proxy,forward)**: Log the underlying cause (`upstream stream read error` vs `upstream stream idle timeout after <ms>ms`) in `make_robust_stream` so mid-stream interruptions can be diagnosed in `serve.log` while preserving client-visible error payloads.
- **fix(proxy,robustness)**: Raise default `TimeoutConfig.idle_timeout` from `15s` to `60s` (`DEFAULT_IDLE_TIMEOUT_SECS`) so extended thinking or tool-call pauses on upstreams without periodic keepalives (e.g. Bedrock relays) do not prematurely trip `xfade_stream_interrupted`.
- **feat(config,cli,tui)**: Add `idle_timeout_secs` to global `Config` (`config.json`), `Core::set_idle_timeout_secs`, `TimeoutConfig::from_config`, `xfade config set idle_timeout_secs <secs|default>`, and the TUI `Config` form (`Idle (s)`).
- **feat(proxy,forward)**: Inject protocol-native SSE keepalives every `10s` (`event: ping` for Anthropic `/v1/messages`, `: keepalive` for Chat/Responses) outside `make_robust_stream` so downstream clients stay connected during long upstream pauses without resetting the upstream `idle_timeout` detector.

## v0.14.5 — 2026-11-26

### macOS GUI Ad-Hoc Signing & UX Fixes
- **fix(gui,release)**: Configure `bundle.macOS.signingIdentity: "-"` in `tauri.conf.json` so `.app`/`.dmg` bundles are ad-hoc signed (avoiding Gatekeeper "damaged" errors on Apple Silicon), and add `codesign --verify --deep --strict` verification to the `gui` job in `release.yml`.
- **fix(gui)**: Fix `OpenClaw` tool key (`"openclaw"` → `"open-claw"`) in `types.ts` and `ProvidersPage.tsx` to match `ToolKind` kebab-case serde serialization.
- **feat(gui)**: Replace HTML5 `<datalist>` in `ProviderForm.tsx` with a real `<select>` dropdown for probed `/v1/models` results so model selection works reliably in macOS WKWebView.

## v0.14.4 — 2026-11-26

### GUI Release Build Fix
- **fix(gui,build)**: Upgrade `tauri-build` from `2.6.3` to `2.7.6` so `OUT_DIR` target-directory detection handles Cargo's `build/<pkg>/<hash>/out` layout without panicking on macOS `copy_binaries`.
- **fix(gui)**: Import `RequestLog` in `commands.rs` (`recent_logs`) and annotate the `update_provider` `spawn_blocking` closure return type (`Result<(), CoreError>`).

## v0.14.3 — 2026-11-26

### TUI Shortcuts, Visual Polish & Form Parity
- **feat(tui)**: Add `1`–`9` direct tool-tab hotkeys, `h`/`l` (`←`/`→`) tab switching in list mode, `Home`/`End`/`G` jump navigation, `R` manual refresh, and `?` keyboard shortcuts help overlay.
- **feat(tui,ui)**: Upgrade panel borders to `BorderType::Rounded` with active-pane `Cyan` focus highlighting, per-row protocol badges (`[msg]` / `[resp]` / `[chat]`), cache hit rate & read/write token metrics in `Gateway & Traffic Health`, and a Cyan → Magenta gradient footer with bold underlined single-letter hotkeys.
- **feat(tui,forms)**: Add `Protocol` (`chat` / `messages` / `responses`) to the `Edit` provider form and `TTFT (s)` (`ttft_timeout_secs`) to the global `Config` form for full parity with CLI flags.

## v0.14.2 — 2026-11-26

### Protocol Management & Cache Observability
- **feat(cli)**: Add `--protocol <chat|messages|responses>` to `xfade edit` so provider wire protocols can be updated in place without re-adding the provider or overwriting its API key.
- **fix(cli,proxy)**: Clarify `xfade proxy status` by displaying per-route `protocols:` (`<id>=<protocol>`) and marking `xfade proxy use --target` as a deprecated legacy fallback for `chat`-protocol routes.
- **feat(db,cli)**: Persist `cached_prompt_tokens` and `cache_write_tokens` in `request_logs` (with automatic `ALTER TABLE` migration) and display `cache_read` / `cache_write` columns in `xfade stats`.
- **feat(proxy,forward)**: Forward client `anthropic-beta` headers when targeting Anthropic `/v1/messages` upstreams while continuing to strip them for non-Anthropic upstreams.

## v0.14.1 — 2026-11-26

### Configurable Proxy TTFT Timeout
- **fix(proxy,robustness)**: Raise default `TimeoutConfig.ttft_timeout` from `30s` to `90s` (`DEFAULT_TTFT_TIMEOUT_SECS`) so large-context prefill requests do not falsely trip `ttft_timeout` (502) and trigger circuit-breaker cooldowns during upstream latency spikes.
- **feat(config,cli)**: Add `ttft_timeout_secs` to global `Config` (`config.json`), `Core::set_ttft_timeout_secs`, `TimeoutConfig::from_config`, `xfade config set ttft_timeout_secs <secs|default>`, and `xfade serve --ttft-timeout <secs>`.

## v0.14.0 — 2026-11-25

### GUI TUI Parity & Hardening
- **feat(gui)**: Add latency & `/v1/models` catalog probing (`Probe` / `Probe All`), ad-hoc form probing with unsaved field overrides, protocol selector (`chat` / `messages` / `responses`), and model field with probed autocomplete in `ProviderForm`.
- **feat(gui)**: Add `Direct` switch mode with confirmation warning, `RoutesEditor` per-route upstream model & checkbox ordering, `ModelMapEditor` (`alias → provider=upstream_model` + `models-merge`), and `SecurityDoctorPanel` with one-click fixes.
- **feat(gui)**: Add sidebar proxy status indicator, restart action, TrustState badge, external/unmanaged proxy detection, `keychain_allow_all` toggle, and global `api` selector in `SettingsPage`.
- **fix(gui,daemon)**: Separate daemon stop from uninstall so `Stop` preserves `daemon.json`, add `systemctl --user daemon-reload` on Linux `load`/`unload`, and prevent missing sidecar fallback from spawning `xfade-gui`.
- **security(gui)**: Enforce Tauri CSP (`default-src 'self'; connect-src 'self' ipc: http://ipc.localhost; ...`), remove `shell:allow-execute` capability, and fix Windows sidecar `.exe` extension in `build-sidecar.sh`.
- **refactor(core)**: Share `probe_target`/`probe_latency`, add `SecretStore::normalize_key_acl` so `VaultStore` only migrates legacy keyring entries, and make `KeyringStore.allow_all_acl` live-updatable via `AtomicBool`.
- **chore(ci)**: Upgrade GitHub Actions (`checkout`, `setup-node`, `upload-artifact`, `download-artifact`) to Node 24-compatible versions.

## v0.13.5 — 2026-11-25

### Proxy Upstream Compression Fix
- **fix(proxy,forward)**: Strip client `accept-encoding` in `STRIP_HEADERS` before forwarding requests upstream. Because `reqwest` is built with `default-features = false` (no gzip/deflate/brotli decompression), forwarding `Accept-Encoding: gzip, deflate, br` caused compressed upstream SSE/JSON responses to fail pre-commit parsing with `502 stream_ended_before_commit` (or `502 non_json_response`).

## v0.13.4 — 2026-11-25

### Circuit Breaker & Upstream Jitter Resilience
- **fix(proxy,circuit-breaker)**: Relax default circuit-breaker thresholds (`failure_threshold: 5`, `success_threshold: 1`, `timeout_seconds: 15`, `error_rate_threshold: 0.9`, `min_requests: 20`) and align `FAIL_THRESHOLD` / `COOLDOWN_SECS` constants in `proxy/mod.rs` so brief upstream jitter does not prematurely lock out routes for 60s.
- **fix(proxy,forward)**: Add a 150ms same-route retry before recording failure on pre-commit streaming drops (`stream_ended_before_commit` and `upstream_read_error`) and single-route transport errors.
- **fix(proxy,forward)**: Exclude `403 Forbidden` passthrough responses from tripping the circuit breaker, return structured JSON `503 circuit_open` with `Retry-After` when all routes are cooling down, and log those 503s to `request_logs`.

## v0.13.3 — 2026-11-25

### Single-Master-Key Encrypted Vault
- **feat(secrets,core)**: Replace per-provider OS keyring storage with `VaultStore`, storing **only one** 256-bit master key (`xfade/master_key`) in the OS keyring and encrypting all provider API keys at rest in `<data_dir>/vault.enc` (`0600` permissions) using AES-256-GCM (`ring`).
- **feat(migration,doctor)**: Lazily migrate existing per-provider keyring entries into `vault.enc` on first read (and clean up the old per-provider entries), and update `xfade doctor --security --fix` to normalize the single `xfade/master_key` ACL and migrate legacy entries.

## v0.13.2 — 2026-11-25

### macOS Keychain Prompt & ACL Fixes
- **fix(secrets)**: Delete any existing `(service, key_ref)` keychain entry before recreating it with `add-generic-password ... -T ""` in `set_password_macos_allow_all` (with `entry.set_password` rollback on failure), because `-U` preserved the old restricted `SecAccess` ACL on macOS.
- **fix(doctor,service)**: Normalize Keychain ACLs across all non-official providers (active/routed first) in `xfade doctor --security --fix`, and immediately abort remaining lookups in `normalize_keychain_acls` and `migrate_legacy_key_refs` when a keyring error (such as user denial/cancellation) occurs.
- **fix(tui,core)**: Move TUI `/v1/models` parameter resolution (`p`) to a background thread, stop falling back to `global_api_key()` on `CoreError::Keyring` (`ProbeParamError::Keyring`), abort the remaining batch on first keyring error, and suppress stderr keyring-wait hints while the alternate screen is active.

## v0.13.1 — 2026-11-25

### Circuit Isolation & Keychain Upgrade Ergonomics
- **fix(proxy,router)**: Scope circuit-breaker keys by `(tool, provider_id)` (`circuit_key(tool, id)`) and pass `&Provider` to router circuit checks so tools sharing the same provider ID never share circuit state or mix credentials.
- **feat(secrets,cli)**: Add `keychain_allow_all` config option (default `true`) and in-memory `KeyringStore` cache so macOS Keychain entries survive Homebrew binary cdhash changes without repeated authorization prompts; `xfade doctor --fix` can refresh active credential ACLs.

## v0.13.0 — 2026-11-24

### TUI Model Probing, Model Mapping & Multi-Route Configuration
- **feat(tui,core)**: Press `p` in `xfade tui` to probe `/v1/models` from every custom provider (`Core::resolve_probe_params`, `probe_models_http`, `parse_models_response`), showing a live `Catalog` row in provider details and allowing `←/→` cycling of probed models in Add/Edit model fields.
- **feat(tui)**: Press `m` to open the **Model Map** panel for managing alias → `provider=upstream_model` rules (`a` add, `e`/`Enter` edit, `d` delete) and toggling `models-merge` (`Space`). Provider selection cycles valid configured providers (or `*`), with deterministic sorted candidate lists.
- **feat(tui)**: Press `r` to open the **Proxy Routes** panel to enable/disable routes (`Space`), reorder priority (`K`/`J` or `+`/`-`), bind per-route upstream models (`e`/`m`), and save (`Enter`).
- **refactor(cli)**: Consolidate `xfade status` daemon circuit lookup into a single async block.

### Upgrade & Daemon Lifecycle
- **fix(cli)**: `xfade self-update` refuses to run on a Homebrew-managed install (a binary under `/opt/homebrew/`, `/usr/local/`, or resolving into `.../Cellar/...`), directing users to `brew update && brew upgrade xfade` instead of overwriting the Cellar link in place.
- **feat(core)**: `/health` and `GET /__xfade/status` now report `version` (from `CARGO_PKG_VERSION`; the status DTO field is `#[serde(default)]` for backward compatibility).
- **feat(core)**: The CLI version handshake compares the running daemon's version against its own whenever the gateway is already up; on mismatch it restarts the daemon (`launchctl kickstart -k` on macOS, `systemctl --user restart` on Linux), so a replaced binary is actually picked up by the serving process.
- **feat(cli)**: New `xfade serve restart` subcommand to restart the daemon without hand-writing `launchctl`/`systemctl`.
- **feat(cli)**: `xfade doctor` gains two checks — whether the current executable is a Homebrew symlink, and whether the daemon version matches the CLI version.
- **docs**: Homebrew tap caveats and release notes now document the `brew link --overwrite xfade` migration step and that **the daemon does not auto-restart after an upgrade**.

## v0.12.4 — 2026-11-24

### Circuit Breaker Reliability
- **fix(proxy)**: Prevent a HalfOpen probe-slot leak in the failover loop that could permanently reject a route with `503 no usable provider`. `allow_request` now hands the probe reservation to an RAII guard, so every early `continue`/`return`/drop path (missing provider, missing base URL, conversion failure, client disconnect) releases the slot; explicit outcomes disarm the guard instead.
- **fix(proxy)**: Deferred streaming success now advances HalfOpen recovery without clobbering a newer probe's reservation (`record_success_streamed`), and a client disconnect mid-stream logs the request and closes the session instead of silently dropping it.

### Dependencies
- **fix(deps)**: Bump `cookie` to 0.18.3 for RUSTSEC-2026-0594.

## v0.12.3 — 2026-11-23

### TUI Forms: Guided Choices
- **feat(tui)**: Fixed-choice fields are now radio-style selectors instead of free text, so first-time users see every valid value: global **Secrets** (`keyring` / `file`), global **API** (`openai-completions` / `anthropic-messages`, `openai-completions` preselected) and the add form's **Protocol** (`auto` / `chat` / `messages` / `responses`). Pick with `←/→` or Space; Backspace resets to the default.
- **feat(tui)**: Each field in the global defaults form shows an explanatory hint when focused (what it stores, which tools use it, and that a Secrets backend change needs a restart; keys are not migrated).
- **fix(tui)**: Form scrolling now counts wrapped rows, so the focused field is no longer clipped when option rows wrap in narrow panes.

## v0.12.2 — 2026-11-23

### TUI Provider & Global Defaults Management
- **feat(tui)**: Provider lifecycle without leaving the TUI — `a` add, `e` edit, `d` remove (with `[y/N]` confirmation; Enter cancels). The empty-list hint now points at `a` instead of sending users to the CLI.
- **feat(tui)**: `g` opens the global defaults form (secrets backend, base URL, model, API type, global API key), mirroring `xfade config`. Values are creation-time defaults copied into new providers; they are not dynamically inherited by existing ones.
- **feat(tui)**: Add form shows global defaults as dimmed `(blank = global: …)` placeholders instead of prefilled text, supports `Protocol` and an explicit `Official` toggle, and selects the new provider on success.
- **fix(tui)**: Forms scroll to keep the focused field visible on short terminals; footer hints fit 80 columns.

### Shared Provider Creation (Core)
- **refactor(core)**: `Core::add_provider_from_input` / `AddProviderInput` centralize global-default rules (base URL, model, API type, API key) so CLI and TUI create providers identically. `Core::effective_base_url` exposes the resolution for callers that must know whether a key is needed.
- **fix(core)**: Official providers no longer inherit the global model/API type; base URL and API key input is trimmed, and whitespace-only keys fall back to the global key.
- **feat(core)**: `AddProviderInput.overwrite` — the TUI rejects an existing `(tool, id)` rather than silently replacing its key and extras; `xfade add` keeps its historical upsert behavior.
- **fix(security)**: `Core::active_secrets_backend()` reports the backend the process actually resolved. After switching `secrets` in the TUI, entering a global API key is refused until restart so it can't be written to the old store.
- **fix(cli)**: Interactive `xfade add` again prompts for the API key instead of silently reusing the global key; the global key fallback applies to non-interactive adds only.

### Dependencies
- **fix(deps)**: Bump `url` 2.5.8 → 2.5.9 (and `form_urlencoded` 1.2.3) for RUSTSEC-2026-0592 (stack overflow in `Url::origin()` on nested `blob:` URLs).

## v0.12.1 — 2026-11-22

### CLI Ergonomics & Command Grouping
- **feat(cli)**: Structured top-level command categorization in `xfade --help`, organizing 34 subcommands into 6 logical functional groups (`CORE ROUTING & SWITCHING`, `GATEWAY & TRAFFIC GOVERNANCE`, `SECURITY & TRUST`, `CONFIGURATION & ASSETS`, `TOOL LAUNCHERS`, `GENERAL`) for immediate clarity while maintaining 100% backward compatibility.

### TUI Dual-Pane Modernization & Dashboard
- **feat(tui)**: Adaptive dual-pane layout for `xfade tui` on wide displays (width ≥ 70, height ≥ 18), providing a responsive provider list on the left and stacked detail/traffic health cards on the right.
- **feat(tui)**: Right-hand cards display detailed provider endpoint, protocol format, default model, multi-slot bindings (Claude `haiku`/`sonnet`/`opus`), OS keychain credential references (`ref:<id>`), and 7-day gateway performance metrics (request volume, error rate, latency, and estimated micro-dollar cost).
- **feat(tui)**: Enhanced keyboard controls: `Space` or `Enter` to switch providers, `Tab` and `Shift+Tab` (`BackTab`) for bidirectional tool tab cycling, and `BackTab` field navigation in edit mode.
- **feat(tui)**: Smooth responsive degradation: automatically falls back to compact single-pane view on terminal dimensions below 70 width or 18 height.
- **fix(tui)**: Hardened terminal safety with unconditional teardown cleanup and cursor restoration on panics (`crossterm::cursor::Show`).
- **fix(tui)**: Scoped background latency probes strictly to active `ToolKind` to eliminate cross-tool latency probe leaks when cycling tools.
- **fix(tui)**: Saturated token addition arithmetic to prevent debug-build integer overflow panics on large usage aggregations.

## v0.12.0 — 2026-11-21

### Security & Credential Isolation (F1, F2, F7, T7, T8)
- **feat(credentials)**: Zero-raw-key credential isolation by default. `xfade use` writes a virtual local token (`xf-tok-*`) to client configurations (`settings.json`, `config.toml`, etc.) pointing to the local gateway at `127.0.0.1:24860`. Upstream API keys are held strictly in the system keyring or private storage, never exposed on disk. Includes automatic client config backup and rollback on migration failure.
- **feat(escape-hatch)**: `--direct` escape hatch on `xfade use` for troubleshooting or unsupported setups, with explicit warning prompts, trust state `DIRECT`, and audit trail tracking.
- **feat(security)**: `xfade doctor --security [--fix]` command suite to audit client configs for raw key leakage, file permissions, and daemon connectivity, with automatic remediation.
- **feat(audit)**: Structured `xfade audit` log recording client origin, route path, failover trajectories, and token counts (without logging prompt contents or keys).
- **feat(egress)**: Outbound domain whitelist filtering to guard against SSRF, malicious redirects, and credential exfiltration.
- **feat(permissions)**: Cross-platform owner-only file permissions (Unix atomic `0600` + Windows protected owner/SYSTEM DACL on NTFS, blocking inherited permissions).
- **feat(policy)**: Published formal vulnerability response SLA (48h triage, 7d mitigation, 90d coordinated public disclosure, `security@xfade.dev`).

### Routing & Failover Robustness (F4, F5, F6)
- **feat(protocols)**: Independent per-provider protocols (`ProviderProtocol::Chat`, `Messages`, `Responses`). Transcodes requests and streaming responses bidirectionally between OpenAI Chat, Anthropic Messages, and Responses.
- **feat(model-map)**: Explicit client-to-upstream model mapping via `xfade model-map` (`set`, `ls`, `rm`, `clear`) with wildcard fallback and Stage 2c models-merge bypass.
- **feat(robustness)**: Semantic commit gate supporting pre-commit failover on upstream HTTP 200 JSON error bodies, TTFT timeouts, and idle timeouts.
- **feat(robustness)**: Upstream rate limit backoff parsing `Retry-After` headers (≤2s) for instant intra-upstream retry before escalating.
- **feat(robustness)**: Post-commit non-replay safety guarantee. Interrupted streams synthesize a protocol-native `xfade_stream_interrupted` event and terminate without duplicated token billing or duplicate tool calls.

### Dynamic Cost Estimation (F8 & F8-Ext)
- **feat(pricing)**: Three-tier dynamic model pricing (`Custom Overrides` > `Synced OpenRouter Catalog` > `Built-in 2026 Flagship Baseline`) with micro-dollar ($0.000001) integer arithmetic and prompt cache read/write discounts.
- **feat(cli)**: Added `xfade pricing` (`list`, `sync`, `set`, `rm`, `reset`) subcommand suite.
- **feat(stats)**: Surface estimated USD cost in `xfade stats` and `xfade sessions`.

### Performance & Benchmarks (F10)
- **feat(benchmarks)**: Automated Criterion microbenchmark suite measuring local gateway overhead:
  - Gateway loopback added latency overhead: **~0.32 ms** (Direct: 0.032 ms vs Gateway: 0.353 ms).
  - Effective model resolution: **~26 ns**.
  - Micro-dollar price lookup: **~30 ns – 88 ns**.
  - Stream chunk semantic inspection: **< 1 µs**.

---

## v0.11.1 — 2026-11-15

### Security
- **fix(deps)**: v0.11.0 binaries were built with TLS and runtime crates that have published advisories. Updated `rustls` 0.23.42 → 0.23.46 (RUSTSEC-2026-0285, -0346, -0348, -0349), `rustls-webpki` 0.103.13 → 0.103.17 (RUSTSEC-2026-0382), `webpki-roots` 1.0.9 → 1.0.12 (RUSTSEC-2026-0381, distrusted emSign roots), `tokio` 1.53.1 → 1.54.1 (RUSTSEC-2026-0386), `rustix` 1.1.4 → 1.1.6 (RUSTSEC-2026-0486).
- **fix(deps)**: `rusqlite` 0.32 → 0.41 (bundled SQLite 3.54, fixes RUSTSEC-2026-0459 / CVE-2026-119375, WAL page-size mismatch returning uninitialized memory).
- **chore(deps)**: `ratatui` 0.29 → 0.30 and `crossterm` 0.28 → 0.29 (one crossterm in the tree; drops `paste`, fixes `lru` unsoundness RUSTSEC-2026-0253 / -0002).
- **feat(supply-chain)**: `cargo-deny` is now a CI hard gate (`deny.toml`, `.github/workflows/supply-chain.yml`, also run daily). Releases additionally publish a CycloneDX SBOM (`xfade.cdx.json`) covered by `SHA256SUMS`, the Sigstore signature and the provenance attestation.

### Added
- **feat(sessions)**: handover L2 — `xfade <tool> --handover` now also passes the brief to Claude Code, Codex, OpenCode (as the initial prompt) and Aider (`--message`), in addition to printing/copying it.
- **feat(sessions)**: handover L3 — opt-in transparent injection of model-switch context. Off by default; enable with `xfade proxy handover-inject on` (shown in `proxy status`). Context is prepended to the final user message as data and never written into `system` / `instructions`; it is injected once per switch and only after the upstream accepts the request. Project root comes from a vetted `x-xfade-project-root` header (stripped before forwarding), the latest analyzed project, or the daemon cwd. `xfade <tool>` now caches the launch directory's project map for this.

### Known gaps
- Handover L3 is experimental. Without the header, project resolution is "most recently analyzed project", which is ambiguous when several projects are active.
- With `--handover`, Codex treats the first positional argument as its initial task and starts working on it.
- `serde_yaml` (via `unsafe-libyaml`, unmaintained) and GUI-only tauri/gtk3 crates are recorded as reasoned ignores in `deny.toml`.

## v0.11.0 — 2026-11-15

### Security
- **fix(proxy)**: inbound credentials no longer reach upstreams. Only `Authorization` used to be stripped, so a client's `x-api-key` / `api-key` / `x-goog-api-key` / `x-auth-token` / `proxy-authorization` / `cookie` were forwarded to the first-choice provider *and every failover target*. All are now dropped before the route's own key is injected.
- **fix(proxy)**: browser / DNS-rebinding defence. A loopback-bound listener now rejects requests whose `Host` is not `localhost` / a loopback IP, and requests carrying a non-loopback `Origin` (including `null`) with 403. CLI and SDK clients are unaffected.
- **fix(proxy)**: binding a non-loopback `--host` without an auth token is now refused at startup. An empty token counts as no token.
- **feat(proxy)**: when `auth_token` is set, it is accepted as `Authorization: Bearer` **or** `x-api-key` (Anthropic-native clients), and compared in constant time.
- **fix(daemon)**: the auth token is no longer written into the launchd plist / systemd `ExecStart` (visible to every local user via `ps`). It lives in an owner-only `auth_token` file and the unit passes `--auth-token-file`. New flag: `xfade serve --auth-token-file <path>`. Re-run `xfade serve install` to migrate an existing install.
- **fix(files)**: files that can hold credentials are created owner-only (0600) from the start and renamed into place — client config files written by every adapter, their backups and restores, the file secrets backend (previously written first, then chmod'ed), `daemon.json`, and the plist/unit.
- **fix(cli)**: `xfade config` no longer prints the first 8 characters of the global API key.
- **fix(install)**: `install.sh` and `xfade self-update` now verify the downloaded tarball against the release's `SHA256SUMS` and abort (installing nothing) on a mismatch, a missing `SHA256SUMS`, or an unlisted asset. The release workflow no longer ignores a failed checksum check.
- **feat(supply-chain)**: releases now publish a keyless Sigstore signature bundle for `SHA256SUMS` plus GitHub build-provenance attestations for all assets. Release workflow actions are pinned to immutable commits, and `scripts/verify-release.sh` verifies the signer identity and selected CLI archive.

### Compatibility
- Clients that reach the proxy through a non-loopback hostname (for example from a container via `host.docker.internal`) need `--host <addr>` **and** an auth token now.
- Existing 0644 client config files are rewritten as 0600 the next time xfade writes them.

### Known gaps (tracked, not in this change)
- The proxy still defaults to no auth token on loopback; a generated per-install token needs a client-config migration and ships separately.
- Adapters still write the real upstream API key into client config files (now 0600). Writing only a local proxy credential in proxy mode is planned.

## v0.10.1 — 2026-11-06

### New
- **feat(proxy)**: opt-in aggregated `/v1/models` — `xfade proxy models-merge on|off` (off by default). When on, the daemon probes `/v1/models` on every configured route concurrently and merges the catalogs, so AI coding tools can see and select models from all providers. Raw ids stay unchanged when unambiguous; ids exposed by multiple routes are namespaced as `<route_id>/<model>`. A persisted `model → owning route` map pins a later POST to the provider owning the client-selected model and forwards the real upstream model id. Unrecognized/legacy model ids keep the existing `--route-model` / `--model` / Smart Fader behavior. With the toggle off, GET and POST behavior is byte-for-byte unchanged.
- **feat(cli)**: `xfade proxy status` prints the `models merge` state; `/__xfade/status` exposes `models_merge`.

### Compatibility
- DB migration adds `models_merge` (toggle) and `model_routes` (JSON map) via guarded `ALTER TABLE`. The legacy three-arg `set_routes` used by the GUI stays column-scoped, so no GUI changes are required. Route writers clear the cached map; all independent toggles survive `proxy use` / `proxy clear`.

### Testing
- **test**: `cargo fmt --all`, `cargo clippy --all-targets --workspace -- -D warnings`, and `cargo test --workspace` are clean — 405 passed. New coverage: OFF passthrough is byte-for-byte, the zero-success degrade retains the last-known map, and failed catalog probes leave the circuit breaker untouched, alongside the aggregation / namespacing / pinning / degrade integration tests. Internal refactor: a shared `upsert_proxy_state_column` writer and a `Database::model_route_for` lookup.

## v0.10.0 — 2026-11-04

### New
- **feat(proxy)**: per-provider model overrides — `xfade proxy use a b --route-model a=<model> --route-model b=<model>` (repeatable). Each route resolves its own model *after* the router plans, so upstreams with disjoint model catalogs (a local gateway vs. a cloud router) can finally share one route list; `--model` stays the global fallback. Stored in a new `route_models` column and resolved by `resolve_model_for`; `clear_routes` resets it. The failover loop already keyed its prepared bodies on `RouteEntry.model_override`, so each upstream gets its own rewritten body with no cache redesign.
- **feat(proxy)**: configurable 4xx failover — `xfade proxy failover-4xx on|off` (off by default). Only narrow cases qualify: `401`/`403`, and `400` model-rejection responses (`model_not_allowed`, "model … not in / not allowed / not found"). Transport errors, `429` and `5xx` always fail over; generic `400`/`404`/`422` still pass straight through to the client, so a bad request is never mistaken for a dead upstream.
- **feat(cli)**: `xfade proxy status` now prints the per-route model map and the `failover 4xx` state.

### Fixes
- **fix(proxy)**: Anthropic `/v1/messages` streaming emitted `message_start` twice when the first upstream chunk was empty — `phase == Initial` was the guard, but an empty chunk never leaves `Initial`. A dedicated `StreamState.started` flag now guards the event; `Phase::Initial` is kept only for lazy content-block opening.
- **fix(cli)**: the new subcommand is explicitly named `failover-4xx` (clap would otherwise derive `failover4xx` from the `Failover4xx` variant).
- **docs**: removed non-existent flags/examples across both READMEs and `docs/` — `--routes a,b`, `--model-override`, `--target-protocol`, `xfade current --tool <t>`, `xfade serve --foreground`, comma-separated route names. `docs/api.md` gains a per-provider model / 4xx failover section.

### Compatibility
- DB migration adds `route_models` and `failover_4xx` via guarded `ALTER TABLE`. The legacy `set_routes` path (used by the GUI) performs a column-scoped UPSERT, so GUI saves do not wipe CLI-configured values — no GUI changes needed. Both toggles survive `clear_routes`.

### Testing
- **test**: `cargo fmt --all`, `cargo clippy --all-targets --workspace -- -D warnings`, and `cargo test --workspace` are clean — 384 passed. New coverage: DB migration round-trips and legacy-UPSERT preservation, `resolve_model_for` fallbacks, 4xx qualification boundaries, per-route model delivery to each upstream, and the duplicate-`message_start` regression.

## v0.9.1 — 2026-11-03

### Fixes
- **fix(proxy)**: the final failover response now preserves the upstream error body and `Retry-After` header instead of returning a bare status — a 429 like `budget_exceeded` finally reaches the client, so tools no longer look "hung" while blindly retrying an exhausted key (`forward.rs`).
- **fix(core)**: keyring reads run on a worker thread with a slow-read hint — if macOS is waiting on a Keychain authorization dialog (common right after a self-update re-signs the binary), the CLI says so after 3s instead of hanging silently. Reads are never aborted, so a slow read can't be misreported as a missing key (`secrets.rs`).
- **fix(self-update)**: the new binary is staged in the same directory and atomically renamed into place (no truncate-in-place window), and a symlinked install (e.g. `/usr/local/bin/xfade` → dev `target/release/xfade`) replaces the link itself rather than writing through to the link target.

### Testing
- **test**: `v2-test.sh` gains a single-route 429 case asserting the error body and `Retry-After` reach the client.

## v0.9.0 — 2026-10-29

### New
- **feat(cli)**: instant-launch subcommands — `xfade <tool> [name] [--model M] [--base-url U] [--key K] [-- <args>]`. The tool name is the subcommand (a shorthand for `xfade run`); the provider is resolved on the spot, unregistered presets auto-create (third-party presets may use the global API key), `--model` without a name reverse-looks-up a matching preset/provider, and `name --base-url --key` registers an ad-hoc provider. All one-off overrides are never persisted and never touch the tool's config. Subcommands exist for all 9 tools; injection is verified for **claude** (env), **aider** (env), **codex** (`-c model_providers.<id>.*` overrides + `env_key` → `XFADE_CODEX_KEY`, plus `--disable apps`) and **opencode** (inline `OPENCODE_CONFIG_CONTENT`) — codex-cli 0.155.0 / opencode 1.18.31 real-machine verified with zero writes to the real config homes. pi ignores env overrides for custom providers, so pi (and omp/cline/hermes/openclaw) point at `xfade use`.
- **feat(core)**: session identity for proxied conversations — the opener (system + first user turn) is hashed into a fingerprint; requests within a 30-minute sticky window reuse the same session id (`X-Xfade-Session-Id` response header). No prompt text is stored (only a truncated opener preview). New `sessions` / `handovers` tables (eviction-isolated from the 10k request-log cap) plus `PRAGMA busy_timeout` for cross-process writes.
- **feat(cli)**: unified session view — `xfade sessions` lists conversations (tool/provider/tokens/status), `xfade sessions show <id>` shows one session plus its model-switch timeline, `xfade stats --by session` aggregates per session. Model switches via `xfade use` and `xfade proxy use --model` land on the timeline and are backfilled from the next matching request.
- **feat(core)**: `xfade run` with an official provider + `--model` (via the instant syntax) now injects the model-class env var instead of silently dropping the override.
- **feat(proxy)**: Smart Fader — intent-aware tiered routing, off by default, enabled with `xfade proxy smart on`. Requests are classified by pure keyword rules (light intents: error triage / tests / static checks / small refactors → local-first; heavy intents: big refactors / architecture → cloud-first; unknown → configured order). Tiers come from `extra.tier` with a loopback-base_url heuristic (Ollama / LM Studio / MLX). Within a bucket, providers order by recent health (error rate then latency) from a 30s-TTL stats snapshot. Circuit breakers and failover semantics are unchanged, and the fader is read from the DB per request so the toggle reaches a running daemon immediately.
- **fix(proxy)**: a route `--model` override now rewrites the `model` field on the chat→chat passthrough path too (previously only protocol-conversion paths applied it), so model overrides finally reach local OpenAI-compatible runtimes. The failover loop also prepares bodies per route, paving the way for per-tier model overrides.
- **feat(core)**: project analyzer — language fingerprint (manifest scan, no parsing) and git pulse (branch/head/recent subjects), cached in a new `repo_maps` table keyed by a manifest fingerprint. Consumers: `xfade project` prints the cwd fingerprint + git pulse, `xfade serve` prewarms the cwd at startup, and `xfade proxy status` shows the latest repo map.

### Fixes
- **fix(proxy)**: hardening — failover body cache (no re-serialization per route), protocol conversion skipped on passthrough paths, prompt extraction skipped when the fader is off, loopback host matching is exact (fixes `127.0.0.1.evil.com` false positive), `clear_routes` preserves `smart_enabled`, and intent keywords use word boundaries.
- **fix(run)**: bare aider model names are prefixed with `openai/` so litellm resolves them against the injected base URL.

### Testing
- **test**: release test plan (`docs/testing-plan-v2-2026-10-14.md`) + real-binary acceptance script (`scripts/v2-test.sh`) — 27 assertions against local double sinks, plus 5 assertions over real dual links via `XFADE_TEST_BASEURL/KEY/MODEL`.

## v0.8.4 — 2026-09-24

### New
- **feat(cli)**: `xfade run <id> [--tool <t>] [-- <args>]` — one-off launch of a tool with a provider injected through environment variables only; on-disk configs stay untouched, so the active setup is preserved. Supported for env-driven tools (claude, aider); config-file tools get a clear error pointing at `xfade use`. Official providers launch the tool as-is. Tool args after `--` and the child's exit code are passed through.
- **docs**: `xfade.sh` one-line installer is now live end-to-end (`curl -fsSL https://xfade.sh | sh` → Cloudflare edge redirect → GitHub raw install.sh), verified by installing v0.8.3 from a clean environment.

### Fixes
- **fix(cli)**: `xfade run` on Windows resolves npm-style `.cmd`/`.bat` shims via `PATH` + `PATHEXT` (`CreateProcess` only resolves `.exe`), so `claude` installed through npm launches correctly.
- **fix(core)**: the claude env contract (`ANTHROPIC_BASE_URL` `/v1` handling, per-slot `ANTHROPIC_DEFAULT_*_MODEL` precedence) is now a single shared implementation used by both `xfade use` (settings.json) and `xfade run` (process env) — the two paths can't drift; `use` also clears stale per-slot vars from a previous provider before inserting.

## v0.8.3 — 2026-09-23

### New
- **feat(cli)**: TUI visual identity — the `◀ xfade ▶` wordmark and the crossfader track render as a cyan→magenta truecolor gradient (gated on `COLORTERM`; two-tone ANSI fallback on non-truecolor terminals, no color under `NO_COLOR`).
- **feat(cli)**: open animation — the header gradients fade in while the knob glides from center to the active provider's side; any key press drops the slow glide so mid-intro switches stay snappy.
- **feat(cli)**: `Ctrl+C` quits the TUI cleanly (raw mode turns SIGINT into a key event that was previously swallowed).

### Fixes
- **fix(cli)**: terminal resize now repaints immediately, and shrinking below 30×13 shows a "terminal too small" notice instead of a truncated layout.
- **fix(cli)**: the switch flash (inverted knob, white route) now clears after its 450ms window instead of sticking until the next keypress.
- **fix(cli)**: the selected row uses reverse video — theme-independent and monochrome-safe.

### Performance
- **perf(cli)**: idle redraws eliminated — the TUI repaints only on input, probe results, or animation instead of a fixed cadence.

## v0.8.2 — 2026-09-22

### New
- **feat(core)**: Hermes Agent (`hermes`) adapter — writes a `model:` block (provider: custom / default / base_url / api_key) to `~/.hermes/config.yaml`; switching back to official restores the captured OAuth `model:` block.
- **feat(core)**: OpenClaw (`openclaw`) adapter — writes a custom provider under `models.providers.xfade` (baseUrl / apiKey / api / models[]) and pins `agents.defaults.model.primary` to `xfade/<model>`; reads JSON5 configs (comments, trailing commas, unquoted keys); switching back to official removes the provider and restores the captured primary.
- **feat(presets)**: OpenRouter / Kimi / DeepSeek presets + local proxy (`http://127.0.0.1:24860/v1`) for Hermes and OpenClaw.
- **feat(gui)**: Cline (previously missing) and Hermes / OpenClaw added to the provider-management UI.
- **feat(self-update)**: hint `sudo xfade self-update` when the Homebrew-installed binary can't be replaced (root-owned `/opt/homebrew/bin`).

## v0.8.1 — 2026-09-21

### Fixes
- **fix(codex)**: third-party providers now write `requires_openai_auth = true` — Codex ≥0.155 treats a provider with neither `env_key` nor `requires_openai_auth` as unauthenticated and drops the Authorization header (upstream 401 "No api key passed in").
- **fix(daemon)**: `xfade serve install` no longer deletes the plist it just wrote (the old `unload()` removed the file, so `load()` failed with "daemon not installed"); `serve status` now prints the host.

### New
- **feat(opencode)**: accept `--set model=<id>` shorthand (synthesizes the `models` object) alongside the verbose `--set 'models={...}'` form.

## v0.8.0 — 2026-09-21

### New
- **feat(cli)**: crossfader TUI is now the default facade — bare `xfade` opens it (per-tool tabs, provider health badges, parallel probe-all, inline edit). Non-TTY environments degrade to a plain list, so scripts stay safe. Previously bare `xfade` printed help.
- **feat(cli)**: Claude Code per-slot models — `--opus-model` / `--sonnet-model` / `--haiku-model` on `add`/`edit` (written as `ANTHROPIC_DEFAULT_*_MODEL`); rejected on non-Claude tools instead of being silently ignored.

### Fixes & refactor
- **feat(core)**: integration fixes across the seven supported clients + core audit refactor.

### Docs
- **docs**: README (EN/zh-CN) now documents the TUI, `xfade self-update`, and `xfade config`; fixed the `presets` reference (the `--tool` flag never existed).

## v0.7.0 — 2026-09-14

### New tools
- **feat(core)**: Pi / Oh My Pi (`pi`, `omp`) + Aider (`aider`) adapters (6 tools total).
- **feat(core)**: shared "general" config (`config.json`): secrets backend, global `base_url`/`model`/`api`, and a global API key; CLI `xfade config [set]`.
- **feat(core)**: `Core::update_config` (persist global config; empty value clears the field).

### GUI
- **feat(gui)**: Settings page (secrets backend + shared base_url/model/api + global API key).
- **feat(gui)**: Providers page now lists all 6 tools (was 3); `ToolKind` type covers pi/oh-my-pi/aider.

### Packaging
- **feat**: `scripts/install.sh` one-line installer (`curl -fsSL https://xfade.sh | sh`, macOS/Linux).

### Docs
- **docs**: `docs/cursor.md` (Cursor takeover); `getting-started.md` / `api.md` updated for the new tools + global config.

## v0.6.0 — 2026-07-29

### Tech debt
- **fix(core)**: codex apply removes official OAuth `tokens` + sets `preferred_auth_method=apikey`, preventing Authorization hijacking.
- **fix(core)**: stats errors now count `status=0` (upstream connection failures).
- **feat(core)**: codex apply scans the whole file for deprecated `wire_api="chat"` and warns.

### Packaging & release
- **chore**: workspace `[workspace.package]` metadata (v0.6.0, license MIT OR Apache-2.0).
- **ci**: CI workflow (fmt/clippy/test + frontend tsc/vitest); release workflow (tag-triggered multi-platform CLI binaries + macOS GUI .dmg + checksums + GitHub Release).
- **feat(gui)**: `xfade` bundled into the .app as a Tauri sidecar; the GUI self-installs the daemon via `tauri-plugin-shell` (solves the Finder PATH issue).
- **feat**: Homebrew formula (standalone tap `homebrew-xfade`).
- `core::daemon::install` is idempotent (unload-then-load).
- `RELEASE.md` packaging/release guide.

### Docs
- README restructure; added `docs/architecture.md`, `docs/getting-started.md`, `docs/api.md`, `CHANGELOG.md`.

## v0.5.0 — 2026-07-28

- **feat(core)**: `ProxyService` gains `host/port` fields + `with_host_port` builder.
- **refactor(core)**: extracted a shared `auth_guard` middleware (`/health` is auth-free, `/v1/*` and `/__xfade/status` share the check).
- **feat(core)**: `GET /__xfade/status` admin endpoint + `CircuitDto` moved down; `core::daemon` (DaemonConfig + daemon.json + launchctl load/unload).
- **feat(cli)**: `xfade serve install/uninstall/status/stop` (launchd-resident + RunAtLoad + KeepAlive).
- **feat(gui)**: `daemon_ctl` replaces the embedded `proxy_ctl` (HTTP status query + launchctl control); system tray (close-to-tray + per-tool quick switch + start/stop proxy) + `tauri-plugin-autostart` boot autostart.

## v0.4.0 — 2026-07-28

- **feat(core)**: `Core: Clone` (`Arc<dyn SecretStore>`); `serve_with_shutdown` graceful shutdown; serde derive for `RequestLog/StatsRow/StatsGroupBy/Preset`.
- **feat(gui)**: Tauri v2 desktop GUI (React + TS + Vite + Tailwind), four pages Providers/Proxy/Stats/Logs; 18 Tauri commands calling Core directly; the proxy is embedded in-process.

## v0.3.0 — 2026-07-27

- **feat(core)**: Anthropic→OpenAI protocol conversion (tool_calls aggregated and re-chunked as `input_json_delta`).
- `proxy_state` gains `model_override`, `target_protocol` (chat/messages).

## v0.2.0 — 2026-07-26

- **feat**: local proxy `xfade serve` (axum + reqwest + SSE streaming passthrough).
- Route failover + circuit breaking (FAIL_THRESHOLD=3, COOLDOWN=60s).
- `xfade proxy use/status/clear` + `xfade stats`; `request_logs` + `proxy_state` tables.

## v0.1.0 — 2026-07-24

- **feat**: provider-switching CLI (add/ls/use/current/edit/rm/presets/import/backup/completion).
- Three adapters (claude_code/codex/opencode) + system-keyring key storage + backup rotation before switching.
- `xfade-core` library (rusqlite Mutex/Send+Sync).
