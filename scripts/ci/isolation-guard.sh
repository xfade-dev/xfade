#!/usr/bin/env bash
set -euo pipefail

# Isolation guardrail for `cargo test`:
# 1. Poison both ~/.config/xfade and macOS ~/Library/Application Support/xfade
#    with corrupt JSON and stale snapshots inside a sandbox HOME.
# 2. Run workspace tests with daemon-spawning / launchctl disabled.
# 3. Verify poisoned files were not modified and port 24860 was never bound.

SANDBOX_HOME="$(mktemp -d)"
trap 'rm -rf "$SANDBOX_HOME"' EXIT

PRIMARY_DIR="$SANDBOX_HOME/.config/xfade"
LEGACY_DIR="$SANDBOX_HOME/Library/Application Support/xfade"
mkdir -p "$PRIMARY_DIR" "$LEGACY_DIR"

for dir in "$PRIMARY_DIR" "$LEGACY_DIR"; do
  printf '{not valid json!!!' > "$dir/model_map_templates.json"
  printf '{not valid json!!!' > "$dir/presets.json"
done

hash_file() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print $1}'
  else
    shasum -a 256 "$1" | awk '{print $1}'
  fi
}

H1="$(hash_file "$PRIMARY_DIR/model_map_templates.json")"
H2="$(hash_file "$PRIMARY_DIR/presets.json")"
H3="$(hash_file "$LEGACY_DIR/model_map_templates.json")"
H4="$(hash_file "$LEGACY_DIR/presets.json")"

if [ -z "${RUSTUP_HOME:-}" ] && command -v rustup >/dev/null 2>&1; then
  export RUSTUP_HOME="$(rustup show home)"
fi
if [ -z "${CARGO_HOME:-}" ] && [ -n "${HOME:-}" ] && [ -d "$HOME/.cargo" ]; then
  export CARGO_HOME="$HOME/.cargo"
fi
export HOME="$SANDBOX_HOME"
export XFADE_HOME="$SANDBOX_HOME"
export USERPROFILE="$SANDBOX_HOME"
export XDG_CONFIG_HOME="$SANDBOX_HOME/.config"
export XFADE_SECRETS=file
export XFADE_TEST_SKIP_SPAWN=1
export XFADE_TEST_SKIP_LAUNCHCTL=1
export XFADE_TEST_NO_DAEMON_RESTART=1

PREEXISTING_24860=0
if command -v nc >/dev/null 2>&1 && nc -z 127.0.0.1 24860 >/dev/null 2>&1; then
  PREEXISTING_24860=1
fi

cargo test --workspace --exclude xfade-desktop

if [ "$PREEXISTING_24860" -eq 0 ]; then
  if command -v nc >/dev/null 2>&1 && nc -z 127.0.0.1 24860 >/dev/null 2>&1; then
    echo "ERROR: port 24860 is listening after cargo test!" >&2
    exit 1
  fi
else
  echo "isolation-guard: port 24860 was already listening before tests; skipping post-test port check"
fi

[ "$(hash_file "$PRIMARY_DIR/model_map_templates.json")" = "$H1" ]
[ "$(hash_file "$PRIMARY_DIR/presets.json")" = "$H2" ]
[ "$(hash_file "$LEGACY_DIR/model_map_templates.json")" = "$H3" ]
[ "$(hash_file "$LEGACY_DIR/presets.json")" = "$H4" ]

echo "isolation-guard: PASS"
