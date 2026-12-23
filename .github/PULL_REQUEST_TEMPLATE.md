## What this changes

<!-- One logical change per PR. Link the issue it addresses, e.g. Fixes #12 -->

## Why

<!-- The problem this solves, in a sentence or two -->

## Checks run

- [ ] `cargo fmt --check`
- [ ] `cargo test`
- [ ] `cargo clippy --all-targets -- -D warnings`
- [ ] `cargo clippy --features cef --all-targets -- -D warnings`
- [ ] Built the native window: `cargo build --release --features cef`

## UI changes (delete if none)

<!-- Before/after screenshots of the real CEF window. The --serve
     preview alone does not prove native behaviour (popups, corners,
     PiP, fullscreen). Confirm the standing UI rules in CONTRIBUTING.md
     still hold: rounded inner corners, floating exact-size popups
     closing on outside click/Esc, one button one place, tab click
     never reloads, no spaces UI. -->

- [ ] Screenshots attached
- [ ] Standing UI rules (CONTRIBUTING.md) still hold

## Notes for the reviewer

<!-- Anything risky, untested, or needing a visual check on NixOS/Wayland -->
