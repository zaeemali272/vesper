# Contributing to Vesper

Vesper is a fast, privacy-first desktop browser: Zen Browser's layout
(compact auto-hiding vertical sidebar, collapsed rail, split view) on
Chromium/CEF, with Brave's `adblock-rust` doing network + cosmetic
filtering. Rust core in `src/`, HTML/CSS/JS chrome in `ui/`.

Thanks for helping. This guide covers setup, the checks every PR must
pass, and the standing UI rules — please read the UI rules before
touching the chrome; they are settled decisions, not preferences to
re-litigate in a PR.

## Setup

### NixOS (the maintainer's setup)

```fish
git clone https://github.com/zaeemali272/vesper.git
cd vesper
nix develop   # flake.nix devShell: Rust + CEF runtime libraries
cargo build --release --features cef
```

The checked-in `.cargo/config.toml` passes
`-Wl,--allow-shlib-undefined`, which libcef needs on Nix (some symbols
resolve at runtime). A plain build picks it up — don't remove it, and
don't work around it with ad-hoc `RUSTFLAGS`.

### Generic Linux

1. Install a stable Rust toolchain (rustup is fine) with `rustfmt` and
   `clippy` components.
2. Install the CEF build dependencies. On Debian/Ubuntu they are the
   packages installed in `.github/workflows/release.yml` (`cmake`,
   `ninja-build`, `pkg-config`, `libglib2.0-dev`, `libnss3-dev`,
   `libnspr4-dev`, `libasound2-dev`, `libdbus-1-dev`, `libatk1.0-dev`,
   `libatk-bridge2.0-dev`, `libcups2-dev`, `libdrm-dev`, `libgbm-dev`,
   `libxkbcommon-dev`, `libxcomposite-dev`, `libxdamage-dev`,
   `libxfixes-dev`, `libxrandr-dev`, `libpango1.0-dev`,
   `libcairo2-dev`, `libwayland-dev`). Use the equivalents on other
   distributions.
3. Build and run:

```bash
cargo build --release --features cef
cargo run --features cef -- --cef --url https://duckduckgo.com
```

Run the binary from the directory containing the CEF `.pak`/`.so` files
the `cef` crate downloads into `target/`.

### Working on the chrome UI only

You don't need CEF to iterate on `ui/`:

```bash
cargo run -- --serve --port 7878
# Open http://127.0.0.1:7878/?role=sidebar  (248px wide)
#  or  http://127.0.0.1:7878/?role=topbar   (46px tall)
```

This hot-reloads `ui/` from disk in any browser. Note it cannot prove
native-window behaviour (popups, corners, PiP, fullscreen) — those need
the real CEF build and a screenshot.

### Sandbox

The CEF sandbox is **on by default** and must stay that way.
`VESPER_NO_SANDBOX=1` is an escape hatch only for systems without
unprivileged user namespaces where CEF fails to start; never make it
the default or suggest it as a general fix. Other escape hatches:
`VESPER_GPU_TWEAKS=1` (GPU rasterization + VAAPI; try if video is
choppy, leave off if it tears) and `VESPER_SW_RENDER=1` (software
rendering, for debugging GPU issues).

## Checks before opening a PR

Run exactly what CI (`.github/workflows/release.yml`) runs:

```bash
cargo fmt --check
cargo test
cargo clippy --all-targets -- -D warnings
cargo clippy --features cef --all-targets -- -D warnings
```

If you changed UI, also build the native window
(`cargo build --release --features cef`), run it, and attach
before/after screenshots to the PR. UI fixes are only "done" when they
are visible in a screenshot — code that looks right is not proof.

## Project layout

- `src/main.rs` — entry point, CLI modes (`--cef`, `--serve`, `--update-filters`)
- `src/ipc.rs` — loopback IPC server, per-session token auth, Host/Origin
  checks, state/version sync, live events. Treat this as a security
  boundary: never weaken the token/Host/Origin checks.
- `src/workspace.rs` — profiles/tabs/history/session model (atomic save + backup)
- `src/privacy.rs` — `adblock-rust` engine (disk-cached), HTTPS upgrade,
  tracking-parameter stripping
- `src/filters.rs` — filter-list download/cache
- `src/extensions.rs` — Vesper's own extension installer (CRX download/unpack)
- `src/theme.rs` — chrome palette
- `src/cef_runtime.rs` + `src/cef_runtime/` — CEF shell: multi-tab
  BrowserViews, per-profile `RequestContext`s, layout engine, handlers, commands
- `ui/` — browser chrome (`index.html`, `styles.css`, `app.js`)

## Standing UI rules

These come from the maintainer's daily use. A PR that breaks one will
be asked to change, however clean the code is:

- **Zen layout, preserved.** Rounded borders and inner corners
  everywhere — all four content-frame joins curved, one unified themed
  frame, no gap/margin, aligned and centred. Pointy inner corners are
  a bug.
- **Popups float.** Menus/popups/drawer float over the page, pop up
  from the bottom, are exact-size with rounded clipped corners, and
  close on outside click / Esc. No see-through or square frames, and
  no drop-shadows that paint square corners.
- **Auto-hide means hidden.** Completely hidden; edge hover reveals at
  the previous collapsed/full size.
- **One button, one place.** No duplicate controls across topbar and
  sidebar; buttons are dynamic per layout. Settings + adblock live at
  the sidebar bottom (in horizontal layout, in the three-dot menu).
  No miniplayer; three-dot menu instead of a fullscreen icon.
- **Tabs never reload on click.** Click/double-click on a tab must not
  reload it. Tab close/new/switch is instant and optimistic. Inactive
  tabs stay attached but invisible so history/scroll/form/media state
  and background playback survive switching.
- **No spaces UI.** No Personal/Work spaces — a single section; the
  profile backend stays dormant in the UI.
- **Themes:** Auto / Dark / AMOLED / Light plus accents; dark follows
  the system for menus and pages. Favicons have no background tile.
- **Motion with restraint:** progress bar, spinners, skeletons and
  transitions, all respecting reduced-motion.
- **Scrollbar:** thin, rounded, Zen/Firefox-style everywhere. (In
  Chromium 121+, `scrollbar-width: thin` disables
  `::-webkit-scrollbar*` — don't reintroduce it.)
- **Address bar:** Alt+D focuses it with no selection box, cursor only.
  Full standard shortcuts; video double-click is true screen
  fullscreen.
- **Design language:** premium, minimal, flat, modern, one consistent
  colour scheme, professional icons. No emoji UI, no generic
  gradient/hero-card templates, no beige/yellow palettes, no wonky
  hand-drawn icons. "Add detailing" means small UI details only, never
  a redesign.

## Privacy and security ground rules

- Zero telemetry, no sponsored anything, no phoning home. New network
  calls need a clear, user-visible reason.
- Never interpolate titles/names/URLs into `innerHTML` in the chrome —
  DOM APIs + `textContent` only.
- Keep the sandbox on (above) and the IPC auth intact.
- Report security issues privately — see [SECURITY.md](SECURITY.md).

## Pull requests

- One logical change per PR; keep diffs surgical and preserve the
  existing design unless the issue asks for a design change.
- Fill in the PR template, including which checks you ran and, for UI
  changes, screenshots.
- New to the codebase? Look for issues labelled `good first issue`.

## Code of conduct

Be decent: see [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md).

## License

By contributing you agree your contributions are licensed under the
MIT License — see [LICENSE](LICENSE).
