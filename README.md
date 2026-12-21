# Vesper

Cross-platform privacy-first browser combining **Zen's vertical-tab & workspace UI** with **Brave's speed and native Rust adblocking** (`adblock-rust` + Chromium/CEF).

## Supported Platforms
- **Linux** (Wayland & X11 across any distro)
- **Windows** (10/11)

## Project Layout
- `src/` — Rust core (`main.rs`, `privacy.rs`, `filters.rs`, `ipc.rs`, `workspace.rs`, `theme.rs`, `cef_shell.rs`, `cef_runtime.rs`)
- `ui/` — Browser chrome UI (`index.html`, `styles.css`, `app.js`)

## Development & UI Preview
```bash
# Run unit tests
cargo test

# Print core diagnostics
cargo run

# Preview the UI in any browser (live-reloads ui/ from disk on refresh)
cargo run -- --serve --port 7878
# Open http://127.0.0.1:7878

# Download/update EasyList & EasyPrivacy filter lists atomically
cargo run -- --update-filters

# Build & run with native Chromium/CEF window
cargo run --features cef -- --cef --url https://duckduckgo.com
```

## Notes for UI Testing
- In `--serve` mode, `src/ipc.rs` reads `ui/index.html`, `ui/styles.css`, and `ui/app.js` directly from disk when present (falling back to embedded `include_str!()` copies), so CSS/JS/HTML changes apply on refresh without recompiling.
- All `/api/*` endpoints for state, workspaces/spaces, tabs, split-view, pinned sites, bookmarks, layout/auto-hide, privacy toggles, and `/api/sanitize` work live in `--serve` mode.
