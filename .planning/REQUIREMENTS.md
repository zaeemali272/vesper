# Vesper Browser — Requirements

## Privacy & Security
- **PRIV-01**: Block known ad/tracker domains before network requests leave the process via `adblock-rust`.
- **PRIV-02**: Upgrade `http://` URLs to `https://` by default (exempting `localhost` and `127.0.0.1`).
- **PRIV-03**: Strip known tracking query parameters (`utm_*`, `fbclid`, `gclid`, `dclid`, `igshid`, `si`, etc.) on navigation.
- **PRIV-04**: Zero built-in telemetry, crash-report phoning home, or sponsored tiles.
- **PRIV-05**: Isolate cookies/storage per workspace via separate `CefRequestContext` instances.

## UI & Ergonomics
- **UI-01**: Auto-hiding compact vertical sidebar (`Ctrl+B`) that expands smoothly on hover.
- **UI-02**: Workspace switcher with per-workspace accent colors and tab isolation.
- **UI-03**: Floating command/URL bar (`Ctrl+L` / `Ctrl+T`) with instant search/URL normalization.
- **UI-04**: Side-by-side split view (`Ctrl+\` or `Ctrl+Enter` from command bar).

## Performance & Portability
- **PERF-01**: Native Rust core (`PrivacyEngine`, `BrowserState`) with zero-copy/fast filter matching.
- **PERF-02**: Sleep idle background tabs to keep memory footprint low.
- **PORT-01**: Standard XDG/AppData directories via `directories` crate; no distro-specific dependencies.
