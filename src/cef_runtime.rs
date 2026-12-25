//! CEF runtime: window, chrome views, one content BrowserView per tab,
//! per-workspace RequestContexts, and the UiCommand executor.
//!
//! Tab/space state lives in core (`crate::workspace` + `crate::ipc`); this
//! module only mirrors it as views. Core sends `ipc::UiCommand`s, CEF sends
//! `ipc::LiveEvent`s back. Never invent tab state here.
//!
//! Split into submodules under `src/cef_runtime/`:
//! - `shell`    — the global Shell state, tab views, request contexts
//! - `layout`   — layout/auto-hide/drawer sizing + view delegates
//! - `commands` — UiCommand execution on the CEF UI thread
//! - `handlers` — CEF client handlers (display, keyboard, privacy, ...)
//! - `dev_reload` — dev-mode watcher: reload chrome views on ui/ edits
//! - `app`      — App/BrowserProcessHandler/WindowDelegate + entry points

mod app;
mod commands;
mod dev_reload;
mod handlers;
mod layout;
mod screen;
pub(crate) mod shell;

pub use app::{run_cef_browser, run_cef_subprocess};

/// Port the chrome UI (sidebar/topbar) is served on by `ipc::serve`.
pub(crate) const CHROME_PORT: u16 = 7879;

/// True for our own chrome UI URLs; never block/sanitize/report those.
pub(crate) fn is_chrome_url(url: &str) -> bool {
    url.starts_with(&format!("http://127.0.0.1:{CHROME_PORT}"))
        || url.starts_with(&format!("http://localhost:{CHROME_PORT}"))
        || url.starts_with(&format!("http://[::1]:{CHROME_PORT}"))
}

/// Parse `#rrggbb` into CEF's ARGB u32. Falls back to a dark surface.
pub(crate) fn parse_hex_argb(hex: &str) -> u32 {
    let clean = hex.trim().trim_start_matches('#');
    if clean.len() == 6
        && let Ok(rgb) = u32::from_str_radix(clean, 16)
    {
        return 0xFF00_0000 | rgb;
    }
    0xFF14_181A
}
