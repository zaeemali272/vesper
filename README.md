# Vesper

A fast, privacy-first desktop browser: **Zen Browser's layout** (compact
auto-hiding vertical sidebar, collapsed rail, spaces, split view) on
**Chromium/CEF** with **Brave's `adblock-rust`** doing network + cosmetic
filtering. Rust core, HTML/CSS/JS chrome.

## Features

- Layouts: vertical, horizontal, hybrid, and Zen-style collapsed rail —
  with auto-hide (sidebar / top bar / all / zen) and hover reveal
- Spaces (workspaces) with **isolated profiles**: each space gets its own
  CEF `RequestContext`, so cookies/storage/cache never leak between spaces
- Real multi-tab: one BrowserView per tab, inactive tabs stay attached
  but invisible so history/scroll/form/media state is preserved and
  background tabs keep running (loading, audio, timers) like Chrome;
  restored tabs sleep until first activation; split view side by side
- Extensions: unpacked extensions load from `<data_dir>/extensions/`
  (drop a folder containing `manifest.json` there and restart). Chrome
  Web Store one-click installs are not possible in CEF — it has no Web
  Store install flow — so unpacked loading is the supported route
- Privacy: EasyList + EasyPrivacy + uBlock filters via `adblock-rust`
  (network blocking + cosmetic element hiding), HTTPS upgrade (localhost
  and LAN exempt), tracking-parameter stripping on navigations, zero
  telemetry, no sponsored anything
- Session restore, persisted history, bookmarks, pinned sites, downloads,
  find-in-page, per-tab zoom, PiP, fullscreen
- Shortcuts: Ctrl+T/W/Tab/Shift+Tab/Shift+T/1-9, Ctrl+L, Ctrl+F, Ctrl+B
  (collapsed), Ctrl+\ (split), Alt+Left/Right, F11
- The chrome talks to the core over a loopback-only IPC server guarded by a
  per-session token, Host and Origin checks

## Supported platforms

- **Linux** (Wayland & X11)
- **Windows** (10/11)

## Development

```bash
# Unit + IPC tests, lint
cargo test
cargo clippy --all-targets -- -D warnings
cargo clippy --features cef --all-targets -- -D warnings

# Preview the chrome UI in any browser (hot-reloads ui/ from disk)
cargo run -- --serve --port 7878
# Open http://127.0.0.1:7878/?role=sidebar  (248px wide)
#  or  http://127.0.0.1:7878/?role=topbar   (46px tall)

# Download/update filter lists (EasyList, EasyPrivacy, uBlock)
cargo run -- --update-filters

# Build & run the native Chromium/CEF window
cargo run --features cef -- --cef --url https://duckduckgo.com
```

On NixOS, use a dev shell with the CEF runtime libraries available
(`nss`, `alsa-lib`, `libGL`, `mesa`, `libxkbcommon`, X11/Wayland libs) and
run the binary from the directory containing the CEF `.pak`/`.so` files
the `cef` crate downloads into `target/`.

### Environment escape hatches

- `VESPER_NO_SANDBOX=1` — disable the CEF sandbox (only if your system
  lacks unprivileged user namespaces and CEF fails to start)
- `VESPER_GPU_TWEAKS=1` — enable GPU rasterization + VAAPI video decode
  features (try this if video playback is choppy; leave off if it tears)
- `VESPER_SW_RENDER=1` — software rendering (debugging GPU issues)

## Project layout

- `src/main.rs` — entry point, CLI modes (`--cef`, `--serve`, `--update-filters`)
- `src/ipc.rs` — loopback IPC server, token auth, state/version sync, live events
- `src/workspace.rs` — spaces/tabs/history/session model (atomic save + backup)
- `src/privacy.rs` — `adblock-rust` engine (disk-cached), HTTPS upgrade, param stripping
- `src/filters.rs` — filter-list download/cache
- `src/theme.rs` — chrome palette (+ optional Zenith sync)
- `src/cef_runtime.rs` + `src/cef_runtime/` — CEF shell: multi-tab views,
  per-space profiles, layout engine, handlers, commands
- `ui/` — browser chrome (index.html, styles.css, app.js)
