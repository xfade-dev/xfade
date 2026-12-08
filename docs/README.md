# xfade Documentation

This directory contains **public, evergreen documentation** for `xfade` users and contributors, plus versioned release notes.

## Contents

| File | Audience | Purpose |
|---|---|---|
| [getting-started.md](getting-started.md) | Users | Per-tool setup (`claude-code`, `codex`, `open-code`, `pi`, `oh-my-pi`, `aider`) and proxy quickstart |
| [cursor.md](cursor.md) | Users | Cursor gateway integration and hot-switching guide |
| [api.md](api.md) | Users / Integrators | Proxy HTTP endpoints, CLI reference, and SQLite schema |
| [architecture.md](architecture.md) | Contributors | Workspace layout, data model, request flow, and test layers |
| [design-decisions.md](design-decisions.md) | Contributors | Key architectural decisions and explicit non-goals |
| [release-notes/](release-notes/) | Users | Per-version release notes (`vX.Y.Z.md`), 1:1 with `CHANGELOG.md` |

## Documentation Boundaries

- **Keep here**: evergreen user guides, integration docs, architecture/API references, design decisions, and `release-notes/vX.Y.Z.md`.
- **Do not commit here**: dated or environment-specific test plans, test reports, root-cause analyses (RCAs), handoffs, or internal backlogs. Those belong in the private sibling repository (`../xfade-internal`).
