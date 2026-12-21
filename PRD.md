# Vesper Browser PRD

Cross-platform privacy-first browser combining Zen-style UI with Brave-level speed (`adblock-rust` + Chromium/CEF).

## Milestones

- [x] **M0 — Core Architecture & Privacy Engine**
  - Cross-platform Rust crate (`directories`, `adblock`, `url`, `serde`)
  - `PrivacyEngine` with `adblock-rust`, HTTPS-First upgrade, and tracking parameter stripping
  - Isolated `Workspace` / `Tab` / split-view state model
  - Cross-platform `Theme` with optional Zenith `colors.json` sync
- [x] **M1 — Zen-Style WebUI Chrome Prototype (`ui/`)**
  - Compact auto-hiding vertical sidebar
  - Workspace switcher & per-workspace accent colors
  - Floating command/URL bar (`Ctrl+L` / `Ctrl+T`) and split-view layout
- [x] **M2 — CEF Engine Integration (`cef-rs`)**
  - Frameless cross-platform window (Linux Wayland/X11 + Windows)
  - Hook `PrivacyEngine::should_block` & `sanitize_url` into `CefResourceRequestHandler::OnBeforeResourceLoad`
  - Per-workspace `CefRequestContext` cookie/storage isolation
  - Tab sleeping for idle background tabs
- [ ] **M3 — Filter Lists & Cross-Platform CI** (filters + CI done; CEF-bundled release packaging still open)
  - Auto-update EasyList / EasyPrivacy / uBlock filter lists into `data_dir`
  - GitHub Actions builds for Linux (AppImage / `.tar.gz`) and Windows (`.exe` / `.zip`)
