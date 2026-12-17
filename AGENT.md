# AGENT.md

Guidance for AI agents working on this repository.

## What this is

xfade is a local model gateway for AI coding tools (Claude Code / Codex / OpenCode / Pi / Oh My Pi / Aider / Cline / Hermes Agent / OpenClaw / Antigravity): it switches API providers without exposing bare keys in tool configs and exposes a local proxy with OpenAI/Anthropic-compatible endpoints, failover routing, protocol conversion, and a resident daemon.

Rust workspace, single binary (`xfade` CLI) + optional Tauri GUI.

## Layout

```
crates/
  core/            # library: models, adapters, proxy, store, service, run
  cli/             # xfade binary: command dispatch + TUI
  gui/src-tauri/   # Tauri desktop app (auxiliary, not the core narrative)
docs/              # public docs (README, architecture, getting-started, api, cursor, design-decisions, release-notes)
scripts/install.sh # one-line installer (served via xfade.sh)
homebrew/          # formula template (mirrored to the standalone tap repo)
```

## Build / test / lint

```bash
export PATH="$HOME/.cargo/bin:$PATH"   # rustup toolchain may not be on PATH
just check                             # fmt-check + clippy + headless tests (XFADE_SECRETS=file)
just preflight                         # check + clean working tree + version sync
just clean                             # clean Cargo build artifacts
cargo build --release -p xfade         # binary at target/release/xfade
cargo test                             # full test suite
cargo clippy --all-targets --workspace -- -D warnings
cargo fmt --all
```

GUI: `bash crates/gui/build-sidecar.sh` first, then `cd crates/gui && npx tauri dev`.

## Conventions

- **Adapters** implement `ToolAdapter` (`crates/core/src/adapters/`): `apply`,
  `read_current`, `capture_original_state`. A switch must back up the tool's
  config first and, on switching back to official, restore the captured original.
  Config writes go through `atomic_write` (temp + rename) + a `backups/` dir.
- **Two provider-env paths must stay in sync**: `apply` (writes the tool's config
  file) and `run_env` (`xfade run`, process env). The claude contract is shared via
  `claude_env_pairs` in `adapters/claude_code.rs`; if you change one, change both.
- **Tests first** for new behavior (TDD). Adapters use `tempfile::tempdir()` +
  a fake HOME; see existing adapter tests for the pattern.
- **Headless shells** fail the keyring backend (`User interaction is not allowed`);
  test with `xfade config set secrets file` (or `XFADE_SECRETS=file`).
- `cargo fmt` and clippy must be clean before a change is done.
- **Release & Update sync**: Whenever bumping a version or publishing an update, always update `CHANGELOG.md` **and** `docs/release-notes/vX.Y.Z.md` in sync (see `RELEASE.md`).
- **Git / Commit hygiene**:
  - Use `xfade team <core@xfade.dev>` as commit author and committer (`user.name` / `user.email`); do not commit with personal identities.
  - NEVER push a commit containing `Co-authored-by:` or AI/agent metadata trailers (such as `Amp-Thread-ID`, Amp, Claude, Cursor, Aider, or other bot trailers). Always inspect `git log -n 1 --format=fuller` before pushing; if the agent harness auto-injects trailers into `git commit`, rebuild the commit cleanly with `git commit-tree` + `git reset --soft` before pushing.
  - Merge branches/PRs locally (`git merge --no-ff` + `git push`) rather than via the GitHub Web UI so merge commits keep `xfade team <core@xfade.dev>`.

## Docs & Knowledge Base

### Public repository (`docs/`, root docs)

- **Scope**: Keep only public, evergreen user/contributor documentation and release records in the repo:
  - Root: `README.md`, `README.zh-CN.md`, `CONTRIBUTING.md`, `SECURITY.md`, `CHANGELOG.md`, `RELEASE.md`.
  - `docs/`: `README.md` (index), `getting-started.md`, `cursor.md`, `api.md`, `architecture.md`, `design-decisions.md`, `demo.gif`, and `release-notes/vX.Y.Z.md`.
- **Release notes sync (mandatory on every update)**: Whenever releasing a new version or updating `CHANGELOG.md`, **always** create/update `docs/release-notes/vX.Y.Z.md` in the same change so every entry in `CHANGELOG.md` and every `v*` git tag has a matching `docs/release-notes/vX.Y.Z.md` file (see `RELEASE.md`).
- **Prohibited in `docs/`**: Do **not** commit dated or environment-specific test plans, test execution reports, RCAs, handoff notes, or internal planning/backlog docs into `docs/`.

### Internal repository (`../xfade-internal`)

- **Location**: xfade-related repositories live as sibling directories under the same parent directory (`../xfade-internal` relative to the `xfade` repository root across environments).
- **Single source of truth** for internal engineering docs (never committed to the public `xfade` repo):
  - `diagnosis/` — incident root-cause analyses, troubleshooting notes, and environment test reports (`diagnosis-YYYY-MM-DD-<slug>.md`)
  - `handoff/` — cross-session / cross-agent handoffs (`handoff-YYYY-MM-DD-<slug>.md`)
  - `plan/` — test plans, design/rollout plans (`plan-YYYY-MM-DD-<slug>.md`)
  - `backlog/` — deferred work items and trigger conditions (`backlog-YYYY-MM-DD-<slug>.md`)
  - `inbox/` — unsorted drafts before classification
  - `archive/` — resolved/superseded docs no longer actively referenced
- **Conventions** (see `../xfade-internal/README.md` and `../xfade-internal/templates/`):
  - Use YAML frontmatter (`type`, `date`, `status`: `open` | `resolved` | `superseded` | `unclassified`; plus `related_commit` / `related_tests` when resolved).
  - When closing a `diagnosis` or `handoff`, record the conclusion, commit hash, and verification command/tests, update `status: resolved`, and keep `../xfade-internal/README.md` index tables in sync.
  - Never record plaintext API keys, tokens, or secrets in any doc.
