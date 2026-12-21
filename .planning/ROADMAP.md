# Vesper Browser — Roadmap

## Phase 1: Core Architecture & Privacy Engine [DONE]
- [x] Rust crate (`adblock 0.13.6`, `directories`, `url`, `serde`, `serde_json`)
- [x] `PrivacyEngine` (adblock-rust + HTTPS-Only + tracking param stripping)
- [x] `BrowserState` / `Workspace` / `Tab` / split-view state model
- [x] `Theme` with cross-platform defaults + optional Zenith sync

## Phase 2: Zen-Style WebUI Chrome Prototype [DONE]
- [x] Auto-hiding compact vertical sidebar (`ui/index.html`, `ui/styles.css`, `ui/app.js`)
- [x] Workspace switcher with per-workspace accent colors
- [x] Floating command/URL bar (`Ctrl+L` / `Ctrl+T`) & split-view layout

## Phase 3: IPC Bridge, Local Chrome Host & Core Polish [DONE]
- [x] Clean up unused-code warnings by wiring `PrivacyEngine`, `BrowserState`, and `Theme` into a local JSON-RPC / HTTP+IPC bridge (`src/ipc.rs`)
- [x] Serve `ui/` and expose endpoints/commands for URL sanitization, tracker-check stats, workspace switching, and theme JSON
- [x] Add unit/integration tests for IPC roundtrips and workspace mutations

## Phase 4: CEF Engine Integration (`cef-rs`)
- [x] `CefBridge` hook layer (`src/cef_shell.rs`) mapping `PrivacyEngine::should_block` & `sanitize_url` + per-workspace `profiles/<id>` isolation
- [x] Native Chromium/CEF 158 runtime & window (`src/cef_runtime.rs` with `--features cef --cef --url ...`) hooking `adblock-rust` + HTTPS-Only + param stripping into `OnBeforeResourceLoad`
- [x] Wire Zen-style WebUI chrome (`ui/`) alongside multi-tab CEF `BrowserView`s & background tab sleeping (inactive views detached + was_hidden, restored tabs load lazily)
- [x] Per-space `RequestContext` profile isolation, split view, popup-to-new-tab, full shortcut set

## Phase 5: Filter Lists & Cross-Platform CI
- [x] `FilterManager` (`src/filters.rs`) loading `data_dir/filters/*.txt` + `--update-filters`
- [x] GitHub Actions CI/release workflow (`.github/workflows/release.yml`) for Linux `.tar.gz` and Windows `.zip`
