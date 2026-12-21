# Vesper Browser — Project Spec

## Vision
**Vesper** is a fast, privacy-first, cross-platform desktop browser combining **Zen Browser's** ergonomic UI (auto-hiding compact vertical sidebar, isolated workspaces, split view, floating command bar) with **Brave-level speed and adblocking** (`adblock-rust` + Chromium/CEF).

## Target Platforms
- **Linux** (any distro, Wayland & X11 — AppImage / `.tar.gz` / Nix)
- **Windows** (Windows 10 / 11 — `.exe` / `.zip`)

## Core Architecture
- **Privacy Engine (`src/privacy.rs`)**: `adblock-rust` (`0.13.6`) network filtering, HTTPS-Only upgrades (except localhost/loopback), and tracking query-parameter stripping (`utm_*`, `fbclid`, `gclid`, etc.).
- **Workspace & Tab State (`src/workspace.rs`)**: Isolated workspaces with per-workspace accent colors, compact sidebar toggle, pinned tabs, and side-by-side split view.
- **Cross-Platform Theme (`src/theme.rs`)**: Built-in dark palette with optional `~/.cache/zenith/colors.json` sync on Linux.
- **WebUI Chrome (`ui/`)**: HTML/CSS/JS browser chrome designed to be hosted in a frameless CEF/WebView shell.
