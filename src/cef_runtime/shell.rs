//! Global shell state: window/panels, one BrowserView per tab, one
//! RequestContext per workspace. Everything here is touched only on the
//! CEF UI thread (command tasks + window delegate); the Mutex exists so
//! handler callbacks can reach it, and the unsafe Send/Sync impls mirror
//! the previous single-view runtime.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;

use cef::{
    BrowserSettings, BrowserView, CefString, ImplBrowser, ImplBrowserHost, ImplBrowserView,
    ImplPanel, ImplView, OverlayController, Panel, RequestContext, RequestContextSettings, View,
    Window, browser_view_create, request_context_create_context,
};

use super::handlers::VesperClient;
use super::layout::ContentDelegate;

pub(crate) struct TabView {
    pub view: BrowserView,
    pub workspace_id: String,
    /// Whether the view has been added to the content panel. Views are
    /// NEVER removed from the panel while the tab lives: detaching a
    /// BrowserView (plus was_hidden) destroys/pauses the page in CEF, so
    /// switching back used to reload the tab from scratch and background
    /// tabs stopped working. Inactive tabs stay attached but invisible,
    /// exactly like Chrome's tab strip.
    pub attached: bool,
}

pub(crate) struct Shell {
    pub window: Window,
    pub body_panel: Panel,
    pub content_panel: Panel,
    pub topbar_view: BrowserView,
    pub chrome_view: BrowserView,
    /// Floating settings drawer (?role=drawer), shown as a window
    /// overlay overlapping content — never part of the layout, so
    /// opening it cannot expand the collapsed rail or top bar.
    pub drawer_view: BrowserView,
    pub drawer_overlay: Option<OverlayController>,
    /// Floating popup overlay (?role=popup): three-dot menu and
    /// address-bar suggestions float over the page, never resizing it.
    pub popup_view: BrowserView,
    pub popup_overlay: Option<OverlayController>,
    pub popup_kind: String,
    /// Page colour sampled from the screen under the overlay's corner
    /// just before it opens (`#rrggbb`). The popup page paints its
    /// background this colour so its rounded corners blend with the
    /// page beneath — windowed CEF surfaces are opaque, so a
    /// transparent page background shows Blink's dark canvas instead
    /// of the page. When sampling is unavailable (Wayland) the theme
    /// background is used instead — see `sample_overlay_bg`.
    pub popup_bg: Option<String>,
    /// Which prompt the open permission card is showing: the pending
    /// permission (origin, label) and/or extension-install id
    /// snapshotted when the card opened. Closing the card denies
    /// exactly these — the identity guard in `set_popup_visible`
    /// keeps an already-answered prompt (or the next queued one)
    /// from being denied by mistake.
    pub permission_prompt: Option<(String, String)>,
    pub permission_ext_install: Option<String>,
    /// Same, for the drawer overlay (sampled at its top-left corner).
    pub drawer_bg: Option<String>,
    pub popup_h: i32,
    /// Cursor position the tab context menu is anchored at (the
    /// topbar tab menu has no in-view element to position from).
    pub popup_x: i32,
    pub popup_y: i32,
    /// Width posted by the chrome for popups that size themselves
    /// (address-bar suggestions anchor under the URL form; the
    /// download shelf sizes to its text). 0 = let layout decide.
    pub popup_w: i32,
    /// Height the drawer view measured for its content (0 = the
    /// 500px default). The drawer sizes to its panel instead of
    /// always opening at full height with dead space below.
    pub drawer_h: i32,
    /// Invisible 5px edge overlays that catch hover when auto-hide has
    /// hidden the sidebar/topbar completely (0px — no squished strip).
    pub hover_sidebar_overlay: Option<OverlayController>,
    pub hover_topbar_overlay: Option<OverlayController>,
    /// Native 14px RGBA corner-mask overlays (tl, tr, bl, br) that round
    /// the page content corners Zen-style without spawning renderer
    /// processes or relying on BrowserView overlay alpha.
    pub corner_buttons: [Option<cef::LabelButton>; 4],
    pub corner_overlays: [Option<OverlayController>; 4],
    /// Live tab views by tab_id. Inactive views stay attached to the
    /// content panel but invisible, so per-tab history/scroll/form/
    /// media state survives switching and background tabs keep running
    /// (loading, audio, timers) like a real browser.
    pub tabs: HashMap<String, TabView>,
    /// Tab ids currently attached to the content panel, in order
    /// (1 normally, 2 in split view).
    pub shown: Vec<String>,
    pub active_tab: Option<String>,
    pub split: Option<(String, String)>,
    /// One isolated profile (cookies/storage/cache) per workspace.
    pub contexts: HashMap<String, RequestContext>,
    pub zoom: HashMap<String, f64>,
    /// Browsers queued for closing by `destroy_tab`, drained only after
    /// the shell lock is released (`commands::drain_pending_close`):
    /// `close_browser` can fire callbacks that re-enter the shell, which
    /// deadlocked Ctrl+W when called with the lock held.
    pub pending_close: Vec<cef::BrowserHost>,
    // Layout inputs, kept separate so transient states (drawer, focus
    // reveal, PiP, fullscreen) never overwrite the persisted choices.
    pub layout: String,
    pub auto_hide: String,
    pub hover_sidebar: bool,
    pub hover_topbar: bool,
    pub drawer_open: bool,
    /// Whether the drawer overlay is currently shown. Guards the
    /// page-colour sampling in `set_drawer_visible` to the closed→open
    /// transition: re-positioning an already-open drawer (e.g. when
    /// the drawer page posts its measured height) must not re-sample,
    /// or it would read the drawer itself and paint the corners dark.
    pub drawer_visible: bool,
    /// Transient reveal of an auto-hidden bar (Ctrl+L / find). Cleared on
    /// hover-out or navigation; never writes back to `auto_hide`.
    pub reveal: bool,
    /// Extra top-bar height while address suggestions are open.
    pub suggest_h: i32,
    pub pip: bool,
    pub pip_saved_bounds: Option<cef::Rect>,
    pub fullscreen: bool,
    pub data_dir: PathBuf,
    pub frame_bg: u32,
}

// SAFETY: CEF views are only accessed on the CEF UI thread; the Mutex
// serializes handler callbacks against command tasks.
unsafe impl Send for Shell {}
unsafe impl Sync for Shell {}

static SHELL: Mutex<Option<Shell>> = Mutex::new(None);

pub(crate) fn install(shell: Shell) {
    if let Ok(mut guard) = SHELL.lock() {
        *guard = Some(shell);
    }
}

pub(crate) fn uninstall() {
    if let Ok(mut guard) = SHELL.try_lock() {
        *guard = None;
    }
}

/// Run `f` with the shell if the window exists yet.
pub(crate) fn with_shell<R>(f: impl FnOnce(&mut Shell) -> R) -> Option<R> {
    let mut guard = SHELL.lock().ok()?;
    guard.as_mut().map(f)
}

/// Direct-child profile directory under `<data_dir>/cef_cache` (as CEF's
/// Chrome runtime requires for `RequestContextSettings.cache_path` under
/// `Settings.root_cache_path`). Prefixed with `space-` so a workspace id can
/// never collide with Chromium's own subdirectories (`Default`, etc.).
pub(crate) fn workspace_profile_path(data_dir: &std::path::Path, workspace_id: &str) -> PathBuf {
    let safe: String = workspace_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let safe = if safe.is_empty() {
        "default".into()
    } else {
        safe
    };
    data_dir.join("cef_cache").join(format!("space-{safe}"))
}

impl Shell {
    pub fn active_browser(&self) -> Option<cef::Browser> {
        let tab_id = self.active_tab.as_ref()?;
        self.tabs.get(tab_id)?.view.browser()
    }

    /// Get or create the isolated RequestContext for a workspace.
    /// Cache path: `<data_dir>/cef_cache/space-<workspace_id>`, a direct
    /// child of `Settings.root_cache_path` as Chrome-runtime CEF requires.
    pub fn context_for(&mut self, workspace_id: &str) -> Option<RequestContext> {
        if let Some(ctx) = self.contexts.get(workspace_id) {
            return Some(ctx.clone());
        }
        let cache_path = workspace_profile_path(&self.data_dir, workspace_id);
        let _ = std::fs::create_dir_all(&cache_path);
        let settings = RequestContextSettings {
            cache_path: CefString::from(cache_path.to_string_lossy().as_ref()),
            persist_session_cookies: 1,
            ..Default::default()
        };
        let ctx = request_context_create_context(Some(&settings), None)?;
        self.contexts.insert(workspace_id.to_string(), ctx.clone());
        Some(ctx)
    }

    /// Create a content BrowserView for a tab in its workspace profile.
    pub fn create_tab_view(
        &mut self,
        tab_id: &str,
        workspace_id: &str,
        url: &str,
    ) -> Option<BrowserView> {
        let mut client = VesperClient::new(tab_id.to_string(), workspace_id.to_string());
        let settings = BrowserSettings {
            background_color: self.frame_bg,
            ..Default::default()
        };
        let mut context = if tab_id.starts_with("privtab") {
            // Private tab: in-memory profile, nothing persisted.
            let settings = RequestContextSettings {
                cache_path: CefString::from(""),
                persist_session_cookies: 0,
                ..Default::default()
            };
            request_context_create_context(Some(&settings), None)
        } else {
            self.context_for(workspace_id)
        };
        let mut delegate = ContentDelegate::new();
        let bv = browser_view_create(
            Some(&mut client),
            Some(&CefString::from(url)),
            Some(&settings),
            None,
            context.as_mut(),
            Some(&mut delegate),
        );
        if bv.is_some() {
            return bv;
        }
        // CEF refused the custom context: never silently de-isolate a
        // tab. A private tab fails closed — its cookies/state must never
        // land in the shared profile. A workspace tab keeps the old
        // global-context fallback (freshly created contexts are refused
        // under RuntimeStyle::ALLOY), but now logs loudly so a broken
        // workspace profile is visible instead of silent.
        if tab_id.starts_with("privtab") {
            eprintln!(
                "[vesper] private tab {tab_id}: custom context refused, failing closed (no fallback to shared profile)"
            );
            return None;
        }
        eprintln!(
            "[vesper] workspace {workspace_id}: custom RequestContext refused, tab {tab_id} falling back to the GLOBAL profile (workspace isolation lost for this tab)"
        );
        let mut fallback_client = VesperClient::new(tab_id.to_string(), workspace_id.to_string());
        let mut fallback_delegate = ContentDelegate::new();
        browser_view_create(
            Some(&mut fallback_client),
            Some(&CefString::from(url)),
            Some(&settings),
            None,
            None,
            Some(&mut fallback_delegate),
        )
    }

    /// Ensure a view exists for `tab_id`, creating it (loading `url`) if
    /// this tab was sleeping. Returns true if a new view was created.
    pub fn ensure_tab(&mut self, tab_id: &str, workspace_id: &str, url: &str) -> bool {
        if let Some(existing) = self.tabs.get(tab_id) {
            if existing.workspace_id == workspace_id {
                return false;
            }
            // Tab moved to another workspace: its view belongs to the old
            // profile, so destroy and recreate it in the right one.
            self.destroy_tab(tab_id);
        }
        match self.create_tab_view(tab_id, workspace_id, url) {
            Some(view) => {
                // Attach immediately (invisible until show_tabs) so the
                // page starts loading in the background right away.
                let mut v: View = (&view).into();
                v.set_visible(0);
                self.content_panel.add_child_view(Some(&mut v));
                self.tabs.insert(
                    tab_id.to_string(),
                    TabView {
                        view,
                        workspace_id: workspace_id.to_string(),
                        attached: true,
                    },
                );
                true
            }
            None => false,
        }
    }

    /// Show the visible tab view(s): the split pair side by side,
    /// otherwise just the active tab. Every live tab view stays attached
    /// to the content panel; inactive ones are only made invisible.
    /// We deliberately never call was_hidden(1): that tells the page it
    /// is hidden (Page Visibility), pausing video/search/timers and
    /// killing background work. An invisible-but-attached view keeps
    /// running like a background Chrome tab.
    pub fn show_tabs(&mut self) {
        let visible: Vec<String> = match &self.split {
            Some((a, b)) if self.tabs.contains_key(a) && self.tabs.contains_key(b) => {
                vec![a.clone(), b.clone()]
            }
            _ => match &self.active_tab {
                Some(id) if self.tabs.contains_key(id) => vec![id.clone()],
                _ => self
                    .split
                    .as_ref()
                    .and_then(|(a, b)| {
                        if self.tabs.contains_key(a) {
                            Some(vec![a.clone()])
                        } else if self.tabs.contains_key(b) {
                            Some(vec![b.clone()])
                        } else {
                            None
                        }
                    })
                    .unwrap_or_default(),
            },
        };

        // Attach any view created before the shell existed (startup tab).
        let unattached: Vec<String> = self
            .tabs
            .iter()
            .filter(|(_, t)| !t.attached)
            .map(|(id, _)| id.clone())
            .collect();
        for id in unattached {
            if let Some(tab) = self.tabs.get_mut(&id) {
                let mut view: View = (&tab.view).into();
                view.set_visible(0);
                self.content_panel.add_child_view(Some(&mut view));
                tab.attached = true;
            }
        }

        // Visible tabs first, in order (split: left, right), then toggle
        // visibility. Reordering keeps views attached; removing and
        // re-adding would destroy the page.
        for (index, id) in visible.iter().enumerate() {
            if let Some(tab) = self.tabs.get(id) {
                let mut view: View = (&tab.view).into();
                self.content_panel
                    .reorder_child_view(Some(&mut view), index as i32);
            }
        }
        let all_ids: Vec<String> = self.tabs.keys().cloned().collect();
        for id in &all_ids {
            if let Some(tab) = self.tabs.get(id) {
                let view: View = (&tab.view).into();
                let is_visible = visible.contains(id);
                view.set_visible(if is_visible { 1 } else { 0 });
                if is_visible && let Some(host) = tab.view.browser().and_then(|b| b.host()) {
                    host.was_hidden(0);
                }
            }
        }
        self.shown = visible;

        // Per-tab zoom, applied on every show (browser may have been
        // created after the zoom level was stored).
        for id in &self.shown.clone() {
            let level = self.zoom.get(id).copied().unwrap_or(0.0);
            if level != 0.0
                && let Some(host) = self
                    .tabs
                    .get(id)
                    .and_then(|t| t.view.browser())
                    .and_then(|b| b.host())
            {
                host.set_zoom_level(level);
            }
        }

        // The zoom chip shows the tab being viewed: keep the shared
        // percent in sync on every switch, not only on zoom changes.
        if let Some(first) = self.shown.first() {
            let level = self.zoom.get(first).copied().unwrap_or(0.0);
            crate::ipc::ZOOM_PERCENT.store(
                (100.0 * 1.2f64.powf(level)).round() as usize,
                std::sync::atomic::Ordering::Relaxed,
            );
        }
    }

    /// Destroy a tab's view for real (close browser + drop the view).
    /// Remove a tab and return its browser host for closing outside
    /// the shell lock.
    pub fn take_tab_browser(&mut self, tab_id: &str) -> Option<cef::BrowserHost> {
        self.zoom.remove(tab_id);
        if let Some((a, b)) = &self.split
            && (a == tab_id || b == tab_id)
        {
            self.split = None;
        }
        self.shown.retain(|id| id != tab_id);
        if let Some(tab) = self.tabs.get(tab_id)
            && tab.attached
        {
            let mut view: View = (&tab.view).into();
            self.content_panel.remove_child_view(Some(&mut view));
        }
        let host = self
            .tabs
            .remove(tab_id)
            .and_then(|tab| tab.view.browser())
            .and_then(|b| b.host());
        if self.active_tab.as_deref() == Some(tab_id) {
            self.active_tab = None;
        }
        host
    }

    /// Destroy a tab's view for real: take the browser out under the
    /// lock and queue it for closing after the lock is released
    /// (`commands::drain_pending_close`). Closing here used to call
    /// `host.close_browser(1)` while the SHELL mutex was held — the
    /// exact deadlock `DestroyTabTask` exists to avoid.
    pub fn destroy_tab(&mut self, tab_id: &str) {
        if let Some(host) = self.take_tab_browser(tab_id) {
            self.pending_close.push(host);
        }
    }

    pub fn focus_active_content(&self) {
        if let Some(id) = &self.active_tab
            && let Some(tab) = self.tabs.get(id)
        {
            let view: View = (&tab.view).into();
            view.request_focus();
        }
    }
}
