#!/usr/bin/env bash
set -euo pipefail

# Outbound network call-site guard (W2-3 / T2 zero-telemetry pledge).
# Fails if any non-test Rust file under crates/core/src or crates/cli/src
# constructs an outbound HTTP/TCP client outside the reviewed allowlist.
# When adding a legitimate new outbound call site, update BOTH this allowlist
# AND the Outbound Network Inventory table in README.md / README.zh-CN.md.

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
XFADE_ROOT="$ROOT_DIR" python3 - <<'PY'
import os
import pathlib
import re
import sys

ROOT = pathlib.Path(os.environ["XFADE_ROOT"])

# Exact allowlist of production files permitted to make outbound HTTP/TCP calls.
ALLOWLIST = {
    # User-configured upstream inference forwarding
    "crates/core/src/proxy/mod.rs",
    # User-configured provider /v1/models catalog probe
    "crates/core/src/service/catalog.rs",
    # Explicit `xfade self-update` -> GitHub Releases API & asset download
    "crates/cli/src/commands/system.rs",
    # Explicit `xfade pricing sync` -> OpenRouter models API or --url
    "crates/core/src/proxy/pricing_sync.rs",
    # Explicit `xfade model-map sync` -> OpenRouter models API or --url
    "crates/core/src/model_map_templates/sync.rs",
    # Loopback-only (127.0.0.1) daemon health/status probes
    "crates/core/src/daemon_spawner.rs",
    "crates/cli/src/commands/security.rs",
    "crates/cli/src/commands/dispatch.rs",
}

PATTERN = re.compile(
    r"(reqwest::Client::|reqwest::get\s*\(|reqwest::blocking|"
    r"TcpStream::connect|ureq::|hyper::|isahc::|surf::)"
)

CFG_TEST_RE = re.compile(r"^\s*#\[\s*cfg\s*\(\s*test\s*\)\s*\]")

def is_test_file(rel: str) -> bool:
    name = pathlib.PurePosixPath(rel).name
    return (
        name == "tests.rs"
        or name == "testsupport.rs"
        or name.endswith("_test.rs")
        or "/tests/" in rel
    )

def iter_non_test_lines(path: pathlib.Path):
    """Yield (lineno, line) skipping `#[cfg(test)] mod ... { ... }` blocks."""
    lines = path.read_text(encoding="utf-8").splitlines()
    i = 0
    while i < len(lines):
        line = lines[i]
        if CFG_TEST_RE.match(line):
            # Look ahead to find the opening brace of a test module/fn.
            j = i + 1
            while j < len(lines) and "{" not in lines[j] and ";" not in lines[j]:
                j += 1
            if j < len(lines) and "{" in lines[j] and ";" not in lines[j].split("{", 1)[0]:
                depth = 0
                k = j
                while k < len(lines):
                    depth += lines[k].count("{") - lines[k].count("}")
                    k += 1
                    if depth <= 0:
                        break
                i = k
                continue
            i = j + 1
            continue
        yield i + 1, line
        i += 1

violations = []
seen_allowed = set()

for base in ("crates/core/src", "crates/cli/src"):
    base_path = ROOT / base
    for rs in sorted(base_path.rglob("*.rs")):
        rel = rs.relative_to(ROOT).as_posix()
        if is_test_file(rel):
            continue
        for lineno, line in iter_non_test_lines(rs):
            stripped = line.lstrip()
            if stripped.startswith("//"):
                continue
            if PATTERN.search(line):
                if rel in ALLOWLIST:
                    seen_allowed.add(rel)
                else:
                    violations.append(f"  {rel}:{lineno}: {stripped}")

if violations:
    print("ERROR: unreviewed outbound network call site(s) detected:", file=sys.stderr)
    for v in violations:
        print(v, file=sys.stderr)
    print(
        "\nUpdate scripts/ci/outbound-guard.sh AND the Outbound Network Inventory "
        "in README.md / README.zh-CN.md before adding new outbound calls.",
        file=sys.stderr,
    )
    sys.exit(1)

stale = sorted(ALLOWLIST - seen_allowed)
if stale:
    print("WARNING: allowlisted file(s) no longer match outbound patterns:", file=sys.stderr)
    for s in stale:
        print(f"  {s}", file=sys.stderr)

print(f"outbound-guard: PASS ({len(seen_allowed)} allowlisted production file(s))")
PY
