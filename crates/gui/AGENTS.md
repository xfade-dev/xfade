# AGENTS.md — Desktop GUI (`crates/gui`)

Guidance for the optional Tauri 2 desktop app (`xfade-desktop`, product name `Xfade`). Root workspace rules still apply; see [../../AGENTS.md](../../AGENTS.md).

## Tech Stack & Package Manager

- Frontend: React 18, TypeScript, Vite, Tailwind CSS, Vitest (`npm`, lockfile: `package-lock.json` — use `npm ci` for clean installs).
- Backend: Tauri 2 + Rust (`src-tauri/`, crate name `xfade-desktop`).

## Commands

Run frontend commands from `crates/gui/`, and `build-sidecar.sh` / `cargo` commands from the repo root:

```bash
# 1. Required before tauri dev/build or cargo test -p xfade-desktop
bash crates/gui/build-sidecar.sh

# 2. Frontend (from crates/gui/)
npm ci
npm run test                           # vitest run
npm run build                          # tsc && vite build (outputs crates/gui/dist)
npx tauri dev
npx tauri build --bundles app          # outputs target/release/bundle/macos/Xfade.app

# 3. Rust backend tests & lint (from repo root)
XFADE_SECRETS=file cargo clippy -p xfade-desktop --all-targets -- -D warnings
XFADE_SECRETS=file cargo test -p xfade-desktop
```

## Boundaries & Gotchas

- **Sidecar build artifact**: `crates/gui/src-tauri/binaries/xfade-<triple>` (gitignored) must exist before building or testing `xfade-desktop`.
- **Do not run long-term from `target/`**: Running `Xfade.app` out of `target/.../bundle/macos/` and later running `just clean` / `cargo clean` deletes the sidecar and breaks the installed LaunchAgent (`ai.xfade.serve`). Install the built `Xfade.app` into `/Applications/Xfade.app`.
- **Sidecar error & relink safety**: In `src-tauri/src/daemon_ctl.rs`, verify the sidecar exists before spawning and include its path in spawn errors. Keep `should_relink_launch_agent` refusing non-existent targets so `repair_stale_launch_agent` never writes a broken plist.
- **Version sync**: `src-tauri/tauri.conf.json` version must match workspace `Cargo.toml` (enforced by `just preflight`).
