# YSync Quick Panel Archive

Archived on 2026-12-04 because automatic paste and window focus behavior need
more design and testing before Quick can be part of the stable desktop build.

## Frozen snapshot

- Commit: `4b17fa7 fix: make quick paste non-activating and stable`
- Branch: `archive/quick-panel-4b17fa7`
- Tag: `quick-panel-archive-2026-12-04`

Use the tag or branch when a complete, runnable snapshot is needed. The files
in this directory are kept in `main` for reference only and are not compiled,
bundled, registered as shortcuts, or started with the desktop app.

## Archived files

- `quick_panel.rs`: independent WebView window, focus handoff, and paste injection.
- `win_v_hook.rs`: optional Win+V low-level keyboard hook.
- `window_tracker.rs`: foreground-window tracking used by Quick.
- `ui/quick.html`, `ui/quick.css`, and `ui/quick.js`: Quick panel frontend.

Quick's HTML also uses the shared main UI assets `style.css`, `shell.css`,
`snippets.js`, and `logo.png` from `desktop/app/ui`. Those shared assets remain
in the main app because the clipboard manager still uses them.

## Main-app separation

The main desktop app no longer:

- compiles the Quick controller or Win+V hook;
- registers Alt+V or takes over Win+V;
- shows Quick in the tray;
- exposes Quick or Win+V settings;
- handles Quick window lifecycle events or invokes Quick-only Tauri commands.

Fixed phrase management and encrypted PC-to-PC snippet sync remain in the main
management center. They are independent of the archived Quick window.

## Re-enable checklist

1. Restore the frozen branch or manually return the archived files to
   `desktop/app/src` and `desktop/app/ui`.
2. Re-add module declarations, Tauri commands, tray/hotkey entries, and window
   lifecycle handling in `desktop/app/src/main.rs`.
3. Re-add `quick_hotkey` and Win+V settings only after the focus/paste contract
   is stable.
4. Re-test mouse paste, Shift+click copy-only, keyboard search, Esc focus
   restoration, Alt+V, Win+V, and repeated open/close stress.
5. Build and install a separate experimental desktop package before merging.
