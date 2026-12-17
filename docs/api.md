# API reference

## `GET /__xfade/status`

Queries the proxy daemon run state, route config, and per-provider circuit status.

- **Auth**: if the daemon set an `auth_token`, `Authorization: Bearer <token>`, `x-api-key: <token>`, or a valid per-tool `xfade-local-*` token is required; otherwise it's open. `/health` is auth-free. A non-loopback `--host` requires a token. On a loopback listener, requests with a non-loopback `Host` or `Origin` header get `403` (DNS-rebinding / cross-site defense).
- **Response** `200`:

```json
{
  "running": true,
  "host": "127.0.0.1",
  "port": 24860,
  "auth_enabled": true,
  "routes": ["yy", "bak"],
  "model_override": "gpt-5.6-luna",
  "target_protocol": "chat",
  "models_merge": false,
  "version": "0.19.0",
  "circuits": [
    { "provider_id": "claude/yy", "fails": 2, "cooldown_remaining_secs": null, "state": "Closed" },
    { "provider_id": "claude/bak", "fails": 5, "cooldown_remaining_secs": 12, "state": "Open" }
  ]
}
```

Fields:
- `running`: always `true` when the endpoint responds.
- `circuits[].state`: `"Closed" | "Open" | "HalfOpen"`.
- `circuits[].cooldown_remaining_secs`: remaining cooldown seconds; `null` means not cooling down.
- `routes`: primary→fallback order; `model_override` `null` means passthrough.

## Proxy endpoints

| Method | Path | Description |
|---|---|---|
| `GET` | `/health` | Liveness probe (auth-free), returns `{"status":"ok","app":"xfade","version":"..."}` |
| `POST` | `/v1/chat/completions` | OpenAI Chat Completions |
| `POST` | `/v1/responses` | OpenAI Responses API |
| `POST` | `/v1/messages` | Anthropic Messages API |
| `GET` | `/v1/models` | Model list passthrough (or aggregated across routes when `models-merge` is on) |
| `GET` / `POST` | `/v1beta/models`, `/v1beta/models/{*rest}` | Google Gemini `generateContent` / `streamGenerateContent` / model listing |
| `GET` | `/__xfade/status` | Daemon status & circuit breaker state |

`/v1/*` and `/v1beta/models*` go through `host_origin_guard` + `auth_guard` + route resolution + failover + protocol conversion. Streaming responses use pre-commit TTFT/error gating and an 8KB head/tail buffer for usage extraction.

## CLI command reference

```text
xfade add <id> --tool <t> [--base-url URL] [--key KEY] [--protocol chat|messages|responses|gemini] [--official] [--set 'json']
xfade ls [--tool <t>]
xfade use <id> --tool <t> [--direct]
xfade current
xfade edit <id> --tool <t> [--base-url URL] [--key KEY] [--protocol P] [--set 'json']
xfade rm <id> --tool <t>
xfade presets [--tool <t>]
xfade import --tool <t>
xfade backup ls --tool <t>
xfade backup restore --tool <t> <file>
xfade completion <shell>
xfade tui
xfade status
xfade project
xfade self-update

xfade run <provider> --tool <t> [-- <args>...]
xfade <claude|codex|opencode|aider|agy> [<provider>] [--model M] [--base-url URL] [--key KEY] [--direct] [-- <args>...]
# default: in-process temp gateway + virtual token (no raw key in child env)
# --direct: legacy raw-key inject; official OAuth providers always skip the gateway

xfade config                       # view global config
xfade config set <key> <value>     # key: secrets|base_url|model|api|api_key|keychain_allow_all|require_client_token|ttft_timeout_secs|idle_timeout_secs
xfade config set require_client_token true   # reject requests without a valid xfade-local-<tool>-* token (restart daemon to apply)

xfade serve [--port 24860] [--host 127.0.0.1] [--auth-token T | --auth-token-file PATH] [--ttft-timeout S]
xfade serve install [--port --host --auth-token]
xfade serve uninstall | stop | status | restart

xfade proxy use a b [--model M] [--route-model <id>=<model>] [--target chat|messages]
xfade proxy status | clear
xfade proxy smart on|off
xfade proxy failover-4xx on|off
xfade proxy models-merge on|off
xfade proxy handover-inject on|off
xfade proxy routing-v2 on|off|status

xfade route list [--tool <t>] [--offline] [--json]
xfade route explain <model> [--tool <t>] [--offline] [--json]
xfade route apply <preset> [--tool <t>] [--provider ID] [--replace | --replace-all] [--yes]
xfade route suggest [--tool <t>] [--strategy cost_first|quality_first|local_fast_cloud_flagship] [--yes] [--json]
xfade route remove <tier> <provider> [--tool <t>] [--yes]
xfade route undo [--tool <t>] [--snapshot ID] [--yes]
xfade route exec-diff [--tool <t>] [--days N] [--json]
xfade catalog refresh [--provider ID]

xfade model-map ls | set | rm | clear
xfade model-map template ls | apply
xfade model-map profile ls | save | use | rm
xfade model-map sync [--url URL] [--dry-run] [--reset]

xfade pricing list | set | rm | sync
xfade stats [--since 7d] [--by provider|model|session]
xfade sessions [--tool <t>] [--limit N]
xfade handover [--tool <t>] [--session ID]
xfade doctor [--security] [--fix] [--strict]
xfade audit [--limit N] [--tool <t>] [--export] [--format json|csv]
xfade egress policy [registered|unrestricted] | add <domain> | rm <domain> | ls
```

`<tool>` ∈ `claude | codex | opencode | pi | omp | aider | cline | hermes | openclaw | agy` (with aliases `claude-code`, `open-code`, `oh-my-pi`, `open-claw`, `antigravity`).

## GUI invoke commands

Registered in `crates/gui/src-tauri/src/lib.rs` (52 commands):

- **Providers & Config**: `list_providers`, `add_provider`, `update_provider`, `remove_provider`, `use_provider`, `is_tool_direct`, `current_provider`, `list_presets`, `import_provider`, `list_backups`, `restore_backup`, `get_config`, `set_config`
- **Proxy & Stats**: `get_proxy_flags`, `set_proxy_flags`, `proxy_start`, `proxy_stop`, `proxy_restart`, `proxy_status`, `get_routes`, `set_routes`, `clear_routes`, `get_tool_routes`, `set_tool_routes`, `stats`, `recent_logs`
- **Probing**: `probe_provider_latency`, `probe_provider_models`, `probe_models_adhoc`, `refresh_provider_catalog`
- **Legacy Model Map / Templates / Profiles**: `get_model_map`, `set_model_mapping`, `remove_model_mapping`, `set_models_merge`, `list_model_map_templates`, `sync_model_map_templates`, `preview_model_map_template`, `apply_model_map_template`, `list_model_map_profiles`, `save_model_map_profile`, `switch_model_map_profile`, `delete_model_map_profile`
- **Tier Routing v2**: `get_routing_matrix`, `explain_route`, `build_preset_plan`, `suggest_route_plan`, `preview_route_plan`, `commit_route_plan`, `undo_route_change`, `list_model_overrides`
- **Security**: `security_doctor`, `security_doctor_fix`
