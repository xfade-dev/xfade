# AGENTS.md

xfade is a local model gateway for AI coding tools (Claude Code, Codex, OpenCode, Pi, Oh My Pi, Aider, Cline, Hermes Agent, OpenClaw, Antigravity). It switches API providers without exposing bare keys in tool configs and runs a local OpenAI/Anthropic-compatible proxy with failover routing, protocol conversion, and a resident daemon.

Rust workspace: `crates/core` (library), `crates/cli` (`xfade` binary + TUI), `crates/gui` (optional Tauri desktop app; see [crates/gui/AGENTS.md](crates/gui/AGENTS.md)). See [docs/architecture.md](docs/architecture.md) for architecture details.

## Build, Test & Lint

```bash
export PATH="$HOME/.cargo/bin:$PATH"   # rustup toolchain may not be on PATH

# Targeted inner-loop checks
cargo test -p xfade-core <test_name>
cargo test -p xfade <test_name>

# Workspace quality gates
just check                             # fmt-check + clippy + headless tests (XFADE_SECRETS=file)
just check-clean                       # check + cargo clean (for low-disk environments)
just preflight                         # check + clean working tree + version sync
just isolation                         # CI isolation guard
just e2e                               # builds debug xfade and runs scripts/e2e-test.sh
just redact-check                      # static scan for secrets/local paths in public docs
just clean                             # removes target/ (do not run while Xfade.app runs from target/)

# Release binary & formatting
cargo build --release -p xfade         # outputs target/release/xfade
cargo fmt --all
```

- Headless shells fail the OS keyring backend (`User interaction is not allowed`); run tests and local commands with `XFADE_SECRETS=file` (or `xfade config set secrets file`).
- `just check` excludes `xfade-desktop`; see [crates/gui/AGENTS.md](crates/gui/AGENTS.md) for GUI/sidecar commands.

## Architecture & Key Contracts

- **Adapters** (`crates/core/src/adapters/`): implement `ToolAdapter` (`apply`, `read_current`, `capture_original_state`). Always back up the tool's config first, write via `atomic_write` (temp + rename) + `backups/`, and restore the captured original when switching back to official.
- **Sync both provider-env paths**: `apply` (writes tool config) and `run_env` (`xfade run` process env) must stay in sync. For Claude Code, both share `claude_env_pairs` in `crates/core/src/adapters/claude_code.rs`.
- **Tests first (TDD)** for new behavior. Adapter tests must use `tempfile::tempdir()` and a fake `HOME`.
- **Daemon & sidecar safety**: Desktop hosts call `daemon_spawner::disallow_current_exe_fallback()` so a missing sidecar never causes the GUI binary to spawn itself.

## Git, Release & Docs Boundaries

- **Quality gate**: `cargo fmt` and `clippy -- -D warnings` must pass before finishing a change.
- **Release sync (mandatory)**: Whenever bumping a version or updating `CHANGELOG.md`, create/update `docs/release-notes/vX.Y.Z.md` in the same change so every changelog entry and `v*` tag has a matching release note (see [RELEASE.md](RELEASE.md)).
- **Git / commit hygiene**:
  - Author and committer must be `xfade team <core@xfade.dev>`; do not commit with personal identities.
  - Never push commits containing `Co-authored-by:` or AI/agent trailers (e.g., `Amp-Thread-ID`, Claude, Cursor, Aider). Check `git log -n 1 --format=fuller` before pushing; rebuild cleanly with `git commit-tree` + `git reset --soft` if trailers are injected.
  - Merge branches/PRs locally with `git merge --no-ff` to preserve the commit identity.
- **Public `docs/` boundary**: Keep only evergreen user/contributor docs and `docs/release-notes/vX.Y.Z.md` in this repo. Do not commit dated test plans, execution reports, RCAs, handoffs, or internal backlog notes here.
- **Internal docs (`../xfade-internal`)**: All diagnoses, handoffs, plans, and backlogs live in the sibling `../xfade-internal` repo (see `../xfade-internal/README.md` for directory layout, frontmatter, and closure rules). Never record plaintext API keys, tokens, or secrets in any doc.
