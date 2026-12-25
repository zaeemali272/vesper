# Vesper

A fast, privacy-first desktop browser: **Zen Browser's layout** (compact
auto-hiding vertical sidebar, collapsed rail, split view) on
**Chromium/CEF** with **Brave's `adblock-rust`** doing network + cosmetic
filtering. Rust core, HTML/CSS/JS chrome.

## Features

- Layouts: vertical, horizontal, hybrid, and Zen-style collapsed rail —
  with auto-hide (sidebar / top bar / all / zen) and hover reveal
- **Isolated profiles** in the core: each profile gets its own CEF
  `RequestContext`, so cookies/storage/cache never leak between profiles.
  (There is deliberately no Personal/Work spaces UI — one section only.)
- Real multi-tab: one BrowserView per tab, inactive tabs stay attached
  but invisible so history/scroll/form/media state is preserved and
  background tabs keep running (loading, audio, timers) like Chrome;
  restored tabs sleep until first activation; split view side by side
- Extensions: Vesper has its own installer — paste a Chrome Web Store
  link or extension ID and it downloads/unpacks the CRX into Vesper's
  own profile (enable/disable/remove in settings). Unpacked extensions
  in `<data_dir>/extensions/` also load. Note: extension toolbar popups
  are a CEF limitation
- Privacy: EasyList + EasyPrivacy + uBlock filters via `adblock-rust`
  (network blocking + cosmetic element hiding), HTTPS upgrade (localhost
  and LAN exempt), tracking-parameter stripping on navigations, zero
  telemetry, no sponsored anything
- Session restore, persisted history, bookmarks, pinned sites, downloads,
  find-in-page, per-tab zoom, PiP, fullscreen
- Shortcuts: Ctrl+T/W/Tab/Shift+Tab/Shift+T/1-9, Ctrl+L / Alt+D
  (address bar), Ctrl+F, Ctrl+B (collapsed), Ctrl+\ (split),
  Ctrl+Shift+A (tab search), Ctrl+Shift+N (private tab), Alt+P (PiP),
  Alt+Left/Right, F11
- The chrome talks to the core over a loopback-only IPC server guarded by a
  per-session token, Host and Origin checks

## Supported platforms

- **Linux** (Wayland & X11)
- **Windows** (10/11)

## Development

```bash
# Format, unit + IPC tests, lint (same checks as CI)
cargo fmt --check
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
cargo build --release --features cef
cargo run --features cef -- --cef --url https://duckduckgo.com

After `git pull`, rebuild **and restart**: pulling code does not rebuild
the binary, and a running binary keeps serving the UI it was built
with — the menus will look unchanged until you do. The binary prints
which UI it serves at startup (`Vesper chrome UI: ...`): `embedded`
means the copy baked in at build time, `VESPER_UI_DIR` / `exe-relative
ui/` means a directory on disk, which shadows the embedded copy even
after a rebuild — remove a stale `ui/` next to the binary if the log
says the served UI differs from the build stamp.
```

### NixOS

```fish
nix develop   # flake.nix devShell: Rust + CEF runtime libraries
cargo build --release --features cef
```

The checked-in `.cargo/config.toml` already passes
`-Wl,--allow-shlib-undefined`, which libcef needs on Nix (some symbols
resolve at runtime), so a plain build picks it up — don't remove it.

### Generic Linux

Install a stable Rust toolchain plus the CEF build dependencies listed
in `.github/workflows/release.yml` (on Debian/Ubuntu: `cmake`,
`ninja-build`, `pkg-config`, and the `lib*-dev` packages named there),
then run the same `cargo build --release --features cef`. Run the
binary from the directory containing the CEF `.pak`/`.so` files the
`cef` crate downloads into `target/`.

The CEF sandbox is **on by default**; see the escape hatches below.

Contributing? Start with [CONTRIBUTING.md](CONTRIBUTING.md) — it covers
setup, the checks to run, and the standing UI rules.

### Environment escape hatches

- `VESPER_NO_SANDBOX=1` — disable the CEF sandbox (only if your system
  lacks unprivileged user namespaces and CEF fails to start)
- `VESPER_GPU_TWEAKS=1` — enable GPU rasterization + VAAPI video decode
  features (try this if video playback is choppy; leave off if it tears)
- `VESPER_SW_RENDER=1` — software rendering (debugging GPU issues)
- `VESPER_DEV=1` (or `--dev`) — dev mode: watch `ui/` and reload the
  chrome views (topbar, sidebar, drawer, popups) live whenever you
  save a `.html`/`.css`/`.js` file. Content tabs are not reloaded, so
  your pages keep their state; an open menu/drawer closes on reload.
  Rust source changes are NOT covered — they still need
  `cargo build` and a restart. Point `VESPER_UI_DIR` at the `ui/`
  directory you are editing if it is not next to the binary.

## Project layout

- `src/main.rs` — entry point, CLI modes (`--cef`, `--serve`, `--update-filters`)
- `src/ipc.rs` — loopback IPC server, token auth, state/version sync, live events
- `src/workspace.rs` — profiles/tabs/history/session model (atomic save + backup)
- `src/privacy.rs` — `adblock-rust` engine (disk-cached), HTTPS upgrade, param stripping
- `src/filters.rs` — filter-list download/cache
- `src/theme.rs` — chrome palette (+ optional Zenith sync)
- `src/cef_runtime.rs` + `src/cef_runtime/` — CEF shell: multi-tab views,
  per-profile contexts, layout engine, handlers, commands
- `ui/` — browser chrome (index.html, styles.css, app.js)

## License

MIT — see [LICENSE](LICENSE).
