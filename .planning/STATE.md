# Vesper Browser — State

- **Current Phase**: Phase 4 complete on branch `fix/p0-security-ui-multitab` — multi-tab CEF shell + per-space profiles; awaiting owner smoke test on NixOS before merge
- **Completed**: Phase 1 (Core), Phase 2 (Zen UI), Phase 3 (IPC bridge), Phase 4 (CEF multi-tab + spaces isolation + split view), Phase 5 foundations (filters, CI)
- **2026-12-21 fix pass** (review-driven): IPC token/Host/Origin auth, chrome XSS fix, live tab URL/title sync, persisted history, closed-tab reopen, popup-to-new-tab, full shortcut set, versioned state sync (no 1s full re-render), shared disk-cached adblock engine with live filter reload, cosmetic filtering via adblock-rust, main-frame-only URL sanitizing, sandbox on by default, GPU switches gated behind env, UI overhaul (collapsed drawer, horizontal settings/find, one palette, responsive topbar), cef_runtime split into modules
- **Last Verified Checks** (Merlin VM, no display):
  - `cargo test`: 17 passed
  - `cargo clippy --all-targets -- -D warnings`: clean
  - `cargo clippy --features cef --all-targets -- -D warnings`: clean
  - UI screenshots verified for vertical/horizontal/hybrid/collapsed + drawer
  - CEF window runtime: NOT verified here — owner smoke test on NixOS pending (sandbox, video/GPU, Wayland PiP/fullscreen, space isolation)
