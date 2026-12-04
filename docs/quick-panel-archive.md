# Quick Panel Archive

The YSync Quick panel was separated from the stable desktop application on
2026-12-04.

The authoritative source snapshot is:

- tag `quick-panel-archive-2026-12-04`
- branch `archive/quick-panel-4b17fa7`
- commit `4b17fa7`

Reference files live in `desktop/archive/quick-panel/`. They are intentionally
outside the Tauri UI and Rust module trees so they are not compiled, bundled, or
started by the main app.

The main desktop app keeps the management center, clipboard history, fixed
phrase management, snippet sync, device connections, files, notifications, AI,
and cloud features. It no longer registers Alt+V, takes over Win+V, exposes
Quick settings, or includes a Quick tray entry.

See `desktop/archive/quick-panel/README.md` for the archive contents and
re-enable checklist.
