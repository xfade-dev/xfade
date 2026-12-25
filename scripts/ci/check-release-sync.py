#!/usr/bin/env python3
"""Verify release version, Tauri crate/npm alignment, and changelog/release-note sync.

Shared by `just preflight` / `just sync-check` and `.github/workflows/ci.yml`.
Uses only the Python 3.11+ standard library.
"""

from __future__ import annotations

import json
import pathlib
import sys
import tomllib

ROOT = pathlib.Path(__file__).resolve().parents[2]


def major_minor(version: str) -> str:
    parts = version.strip().split(".")
    if len(parts) < 2:
        raise ValueError(f"unexpected version format: {version!r}")
    return f"{parts[0]}.{parts[1]}"


def main() -> int:
    errors: list[str] = []

    cargo_toml = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))
    version: str = cargo_toml["workspace"]["package"]["version"]

    tauri_conf = json.loads(
        (ROOT / "crates/gui/src-tauri/tauri.conf.json").read_text(encoding="utf-8")
    )
    gui_version: str = tauri_conf["version"]
    if version != gui_version:
        errors.append(
            f"Version mismatch: Cargo.toml={version} vs tauri.conf.json={gui_version}"
        )

    cargo_lock = tomllib.loads((ROOT / "Cargo.lock").read_text(encoding="utf-8"))
    lock_packages: dict[str, list[str]] = {}
    for pkg in cargo_lock.get("package", []):
        lock_packages.setdefault(pkg["name"], []).append(pkg["version"])

    for crate in ("xfade", "xfade-core", "xfade-desktop"):
        versions = lock_packages.get(crate, [])
        if versions != [version]:
            errors.append(
                f"Cargo.lock version mismatch for {crate}: expected [{version}], got {versions}"
            )

    tauri_versions = lock_packages.get("tauri", [])
    if len(tauri_versions) != 1:
        errors.append(
            f"Expected exactly one tauri crate version in Cargo.lock, got {tauri_versions}"
        )
    else:
        tauri_ver = tauri_versions[0]
        tauri_mm = major_minor(tauri_ver)
        pkg_lock = json.loads(
            (ROOT / "crates/gui/package-lock.json").read_text(encoding="utf-8")
        )
        npm_packages = pkg_lock.get("packages", {})
        for npm_name in ("@tauri-apps/api", "@tauri-apps/cli"):
            npm_ver = npm_packages.get(f"node_modules/{npm_name}", {}).get("version")
            if not npm_ver:
                errors.append(f"Missing {npm_name} in crates/gui/package-lock.json")
            elif major_minor(npm_ver) != tauri_mm:
                errors.append(
                    f"Tauri minor mismatch: Cargo.lock tauri={tauri_ver} vs "
                    f"package-lock.json {npm_name}={npm_ver} (must share {tauri_mm}.x)"
                )

    changelog = (ROOT / "CHANGELOG.md").read_text(encoding="utf-8")
    if f"## v{version}" not in changelog:
        errors.append(f"CHANGELOG.md is missing section '## v{version}'")

    release_note = ROOT / "docs" / "release-notes" / f"v{version}.md"
    if not release_note.is_file():
        errors.append(f"Missing release notes file: {release_note.relative_to(ROOT)}")

    if errors:
        for err in errors:
            print(f"ERROR: {err}", file=sys.stderr)
        return 1

    tauri_ver = lock_packages["tauri"][0]
    npm_packages = json.loads(
        (ROOT / "crates/gui/package-lock.json").read_text(encoding="utf-8")
    )["packages"]
    print(
        "Release sync OK: "
        f"version={version}, "
        f"tauri={tauri_ver}, "
        f"@tauri-apps/api={npm_packages['node_modules/@tauri-apps/api']['version']}, "
        f"@tauri-apps/cli={npm_packages['node_modules/@tauri-apps/cli']['version']}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
