set shell := ["bash", "-euo", "pipefail", "-c"]
set windows-shell := ["powershell.exe", "-NoLogo", "-Command"]

# Default: list available recipes
default:
    @just --list

# Core quality gate (headless-safe)
check: fmt-check clippy test

fmt-check:
    cargo fmt --all -- --check

clippy:
    cargo clippy --workspace --all-targets --exclude xfade-desktop -- -D warnings

test:
    XFADE_SECRETS=file cargo test --workspace --exclude xfade-desktop

# Isolation & E2E gates (matches CI)
isolation:
    bash scripts/ci/isolation-guard.sh

outbound-check:
    bash scripts/ci/outbound-guard.sh

e2e:
    cargo build -p xfade
    XFADE_BIN=target/debug/xfade bash scripts/e2e-test.sh

# Static scan for plaintext keys, local paths, and deprecated positioning terms (W2-2 / W2-4)
redact-check:
    @! rg -n --max-columns 300 "(--key sk-|sk-ant-[a-zA-Z0-9_-]{20,}|sk-proj-[a-zA-Z0-9_-]{20,}|AIza[0-9A-Za-z_-]{35}|/Users/[a-zA-Z0-9._-]+|/home/[a-zA-Z0-9._-]+|Agent Control Plane|control plane)" README.md README.zh-CN.md AGENTS.md crates/gui/AGENTS.md docs/getting-started.md docs/api.md docs/architecture.md

# Windows cross-check (catches cfg(windows) issues early)
check-win:
    CC_x86_64_pc_windows_gnu=x86_64-w64-mingw32-gcc AR_x86_64_pc_windows_gnu=x86_64-w64-mingw32-ar cargo check -p xfade --target x86_64-pc-windows-gnu

# Clean build artifacts
clean:
    cargo clean

# Pre-release verification
preflight: check
    @test -z "$(git status --porcelain)" || (echo "ERROR: working tree is dirty" && exit 1)
    @python3 -c 'import json, tomllib; c = tomllib.load(open("Cargo.toml", "rb"))["workspace"]["package"]["version"]; g = json.load(open("crates/gui/src-tauri/tauri.conf.json"))["version"]; assert c == g, f"Version mismatch: Cargo.toml={c} vs tauri.conf.json={g}"; print(f"Version sync OK: {c}")'
