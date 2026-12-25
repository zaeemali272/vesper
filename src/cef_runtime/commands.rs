//! UiCommand execution on the CEF UI thread, plus the direct actions the
//! keyboard handler triggers locally (focus search, zoom, fullscreen).

use cef::rc::Rc as _;
use cef::{
    CefString, ImplBrowser, ImplBrowserHost, ImplBrowserView, ImplCookieManager, ImplFrame,
    ImplPanel, ImplRequestContext, ImplTask, ImplView, ImplWindow, Rect, Task, ThreadId, View,
    WrapTask, cookie_manager_get_global_manager, post_delayed_task, post_task,
    request_context_get_global_context, wrap_task,
};

use crate::ipc::UiCommand;

use super::layout::{apply_layout, set_drawer_visible};
use super::shell::{Shell, with_shell};

wrap_task! {
    pub(crate) struct CommandTask {
        cmd: UiCommand,
    }

    impl Task {
        fn execute(&self) {
            execute_command(&self.cmd);
        }
    }
}

// Posted from display/window callbacks that may fire synchronously while
// the shell lock is held; syncs fullscreen state without re-entering it.
wrap_task! {
    pub(crate) struct SyncFullscreenTask {
        active: bool,
    }

    impl Task {
        fn execute(&self) {
            with_shell(|shell| {
                if shell.fullscreen != self.active {
                    // Element fullscreen (double-click a player) must
                    // take the whole screen, not just the window.
                    set_fullscreen(shell, self.active);
                }
            });
        }
    }
}

wrap_task! {
    pub(crate) struct DestroyTabTask {
        tab_id: String,
    }
    impl Task {
        fn execute(&self) {
            // Take the browser out under the lock, close it after the
            // lock is released: close_browser can fire callbacks that
            // re-enter the shell, which deadlocked Ctrl+W.
            let host = with_shell(|shell| shell.take_tab_browser(&self.tab_id)).flatten();
            if let Some(host) = host {
                host.close_browser(1);
            }
        }
    }
}

pub(crate) fn post_destroy_tab(tab_id: String) {
    let mut task = DestroyTabTask::new(tab_id);
    let _ = post_task(ThreadId::UI, Some(&mut task));
}

/// Close browsers queued by `Shell::destroy_tab`. Must run after the
/// shell lock is released: `close_browser` can fire callbacks that
/// re-enter the shell.
pub(crate) fn drain_pending_close() {
    let hosts = with_shell(|shell| std::mem::take(&mut shell.pending_close)).unwrap_or_default();
    for host in hosts {
        host.close_browser(1);
    }
}

wrap_task! {
    pub(crate) struct CloseOverlaysTask {}
    impl Task {
        fn execute(&self) {
            with_shell(|shell| {
                super::layout::set_popup_visible(shell, "", false);
                shell.popup_kind.clear();
                if shell.drawer_open {
                    shell.drawer_open = false;
                    set_drawer_visible(shell, false);
                }
            });
        }
    }
}

pub(crate) fn post_close_overlays() {
    let mut task = CloseOverlaysTask::new();
    let _ = post_task(ThreadId::UI, Some(&mut task));
}

// Dev mode (`VESPER_DEV=1` / `--dev`): reload the chrome views
// (topbar, sidebar, drawer, popup) so ui/ edits apply live. Runs
// on the CEF UI thread. Content tabs are deliberately NOT reloaded.
// An open menu/drawer closes on reload — acceptable in dev mode;
// the views re-sync their state from /api/state on load.
wrap_task! {
    pub(crate) struct ReloadChromeTask {}
    impl Task {
        fn execute(&self) {
            with_shell(|shell| {
                for view in [
                    &shell.topbar_view,
                    &shell.chrome_view,
                    &shell.drawer_view,
                    &shell.popup_view,
                ] {
                    if let Some(browser) = view.browser() {
                        browser.reload();
                    }
                }
            });
        }
    }
}

pub(crate) fn post_reload_chrome() {
    let mut task = ReloadChromeTask::new();
    let _ = post_task(ThreadId::UI, Some(&mut task));
}

pub(crate) fn post_sync_fullscreen(active: bool) {
    let mut task = SyncFullscreenTask::new(active);
    let _ = post_task(ThreadId::UI, Some(&mut task));
}

// Window resized/maximized: overlays (drawer, hover strips, corner
// masks) are positioned from window bounds, so relayout on change.
wrap_task! {
    pub(crate) struct RelayoutTask {}

    impl Task {
        fn execute(&self) {
            with_shell(|shell| {
                apply_layout(shell);
                for tab in shell.tabs.values() {
                    if let Some(host) = tab.view.browser().and_then(|b| b.host()) {
                        host.was_resized();
                    }
                }
            });
        }
    }
}

pub(crate) fn post_relayout() {
    let mut task = RelayoutTask::new();
    let _ = post_task(ThreadId::UI, Some(&mut task));
}

// Runs one UI-loop turn after window creation: maximize + force-load
// the restored tab. Doing both synchronously in on_window_created was
// unreliable on Hyprland (window stayed floating 1400x860, tab blank)
// because the browser/frame and window state were not settled yet.
wrap_task! {
    pub(crate) struct StartupTask {
        tab_id: String,
        url: String,
    }

    impl Task {
        fn execute(&self) {
            with_shell(|shell| {
                shell.window.maximize();
                apply_layout(shell);
                shell.window.layout();
                if !self.url.is_empty()
                    && let Some(frame) = shell
                        .tabs
                        .get(&self.tab_id)
                        .and_then(|t| t.view.browser())
                        .and_then(|b| b.main_frame())
                {
                    frame.load_url(Some(&CefString::from(self.url.as_str())));
                }
                for tab in shell.tabs.values() {
                    if let Some(host) = tab.view.browser().and_then(|b| b.host()) {
                        host.was_resized();
                    }
                }
            });
        }
    }
}

pub(crate) fn post_startup(tab_id: String, url: String) {
    let mut task = StartupTask::new(tab_id, url);
    let _ = post_delayed_task(ThreadId::UI, Some(&mut task), 150);
}

fn load_in_tab(shell: &mut Shell, tab_id: &str, url: &str) {
    if let Some(browser) = shell.tabs.get(tab_id).and_then(|t| t.view.browser())
        && let Some(frame) = browser.main_frame()
    {
        frame.load_url(Some(&CefString::from(url)));
    }
}

fn activate(shell: &mut Shell, tab_id: &str, workspace_id: &str, url: &str, load: bool, zoom: f64) {
    // Clicking the already-active tab must be a complete no-op: no
    // visibility toggling, no reorder, no focus steal — all of which
    // looked/felt like a reload.
    if !load
        && shell.active_tab.as_deref() == Some(tab_id)
        && shell.shown.iter().any(|id| id == tab_id)
        && shell.tabs.contains_key(tab_id)
    {
        return;
    }
    let created = shell.ensure_tab(tab_id, workspace_id, url);
    if load && !created {
        load_in_tab(shell, tab_id, url);
    }
    if created && zoom != 0.0 {
        // Waking a slept tab: restore its persisted zoom before the
        // view is shown, so show_tabs applies the right level.
        shell.zoom.insert(tab_id.to_string(), zoom);
    }
    shell.active_tab = Some(tab_id.to_string());
    shell.show_tabs();
    apply_layout(shell);
    shell.focus_active_content();
}

pub(crate) fn execute_command(cmd: &UiCommand) {
    with_shell(|shell| match cmd {
        UiCommand::Navigate {
            tab_id,
            workspace_id,
            url,
        } => {
            super::layout::set_popup_visible(shell, "", false);
            shell.popup_kind.clear();
            shell.reveal = false;
            activate(shell, tab_id, workspace_id, url, true, 0.0);
        }
        UiCommand::OpenTab {
            tab_id,
            workspace_id,
            url,
        } => activate(shell, tab_id, workspace_id, url, true, 0.0),
        UiCommand::ActivateTab {
            tab_id,
            workspace_id,
            url,
            zoom,
        } => activate(shell, tab_id, workspace_id, url, false, *zoom),
        UiCommand::SleepTab { tab_id } => {
            // Never discard the visible tab or a split member; the
            // core already filters these, but the shell is the last
            // line of defence against sleeping what the user sees.
            let is_visible = shell.active_tab.as_deref() == Some(tab_id.as_str())
                || shell
                    .split
                    .as_ref()
                    .is_some_and(|(a, b)| a == tab_id || b == tab_id);
            if !is_visible {
                shell.destroy_tab(tab_id);
            }
        }
        UiCommand::TabMenu {
            tab_id,
            pinned,
            x,
            y,
            open,
        } => {
            super::layout::set_tabmenu_visible(shell, tab_id, *pinned, *x, *y, *open);
        }
        UiCommand::CloseTab {
            tab_id,
            activate: next,
        } => {
            // Instant close: hide the closing page and show the next tab
            // FIRST, destroy the closing browser after. Destroying first
            // left the dead page on screen while CEF tore it down.
            if let Some(tab) = shell.tabs.get(tab_id) {
                let view: View = (&tab.view).into();
                view.set_visible(0);
            }
            if let Some((next_id, workspace_id, url)) = next {
                shell.ensure_tab(next_id, workspace_id, url);
                shell.active_tab = Some(next_id.clone());
            } else {
                // No tab to activate: forget the closing tab instead of
                // leaving active_tab pointing at a destroyed view.
                shell.active_tab = None;
            }
            shell.show_tabs();
            apply_layout(shell);
            shell.focus_active_content();
            post_destroy_tab(tab_id.clone());
        }
        UiCommand::SplitView { pair } => {
            shell.split = pair
                .as_ref()
                .map(|((a, _, _), (b, _, _))| (a.clone(), b.clone()));
            if let Some(((a, a_ws, a_url), (b, b_ws, b_url))) = pair {
                // Materialize sleeping members, keep the active tab if it
                // is one of the pair.
                shell.ensure_tab(a, a_ws, a_url);
                shell.ensure_tab(b, b_ws, b_url);
                let active = shell.active_tab.clone().unwrap_or_default();
                if active != *a && active != *b {
                    shell.active_tab = Some(a.clone());
                }
            }
            shell.show_tabs();
            apply_layout(shell);
        }
        UiCommand::SetLayout(mode) => {
            shell.layout = mode.clone();
            apply_layout(shell);
        }
        UiCommand::SetAutoHide(mode) => {
            shell.auto_hide = mode.clone();
            shell.hover_sidebar = false;
            shell.hover_topbar = false;
            shell.reveal = false;
            apply_layout(shell);
        }
        UiCommand::HoverReveal { panel, open } => {
            match panel.as_str() {
                "sidebar" => shell.hover_sidebar = *open,
                "topbar" => shell.hover_topbar = *open,
                _ => {}
            }
            if !open {
                shell.reveal = false;
            }
            if shell.auto_hide != "none" {
                apply_layout(shell);
            }
        }
        UiCommand::DrawerExpand {
            open,
            panel,
            height,
        } => {
            shell.drawer_open = *open;
            if *height > 0 {
                shell.drawer_h = *height;
            }
            apply_layout(shell);
            set_drawer_visible(shell, *open);
            if *open {
                // Load the drawer page with the requested panel in the
                // URL. (Injecting JS was unreliable: the overlay
                // browser may not exist until first shown, so every
                // button opened Settings.)
                let panel = if [
                    "settings",
                    "adblock",
                    "bookmarks",
                    "history",
                    "downloads",
                    "extensions",
                    "permissions",
                ]
                .contains(&panel.as_str())
                {
                    panel.as_str()
                } else {
                    "settings"
                };
                if let Some(frame) = shell.drawer_view.browser().and_then(|b| b.main_frame()) {
                    let bg = match &shell.drawer_bg {
                        Some(hex) => format!("&bg={}", hex.trim_start_matches('#')),
                        None => String::new(),
                    };
                    frame.load_url(Some(&CefString::from(
                        format!(
                            "http://127.0.0.1:{}/?role=drawer&panel={panel}{bg}",
                            super::CHROME_PORT
                        )
                        .as_str(),
                    )));
                }
            }
        }
        UiCommand::SuggestExpand { height } => {
            if shell.suggest_h != *height {
                shell.suggest_h = *height;
                apply_layout(shell);
            }
        }
        UiCommand::Popup {
            kind,
            open,
            height,
            x,
            y,
            width,
        } => {
            if *open {
                // A state-driven pill (the download shelf, the
                // permission card) must never steal the overlay from
                // a menu the user is using; the chrome re-posts on
                // its next poll once the menu closes. And an open
                // permission card is interactive — a download must
                // not steal the overlay from a prompt the user is
                // about to answer.
                let interactive_open = matches!(
                    shell.popup_kind.as_str(),
                    "menu" | "tabsearch" | "suggest" | "tabmenu" | "permission"
                );
                // A re-post of the kind already open is not stealing —
                // it only re-positions (and re-sizes) the card, which
                // is how the permission card corrects its measured
                // height. Only a *different* kind is suppressed.
                if matches!(kind.as_str(), "shelf" | "permission")
                    && interactive_open
                    && kind.as_str() != shell.popup_kind.as_str()
                {
                    return;
                }
                shell.popup_h = *height;
                shell.popup_x = *x;
                shell.popup_y = *y;
                shell.popup_w = *width;
                super::layout::set_popup_visible(shell, kind, true);
            } else {
                // Closing a kind that isn't open must not clear
                // whatever is actually showing.
                if kind.is_empty() || shell.popup_kind == *kind {
                    super::layout::set_popup_visible(shell, kind, false);
                    shell.popup_kind.clear();
                }
            }
        }
        UiCommand::PermissionDecision { allow } => {
            super::handlers::resolve_permission(*allow);
        }
        UiCommand::SetFrameBg(argb) => {
            shell.frame_bg = *argb;
            super::layout::update_corner_images(shell);
            apply_layout(shell);
        }
        UiCommand::NavAction(action) => {
            if action == "pip" {
                pip_active(shell);
            } else {
                nav_action(shell, action);
            }
        }
        UiCommand::Zoom(delta) => zoom_active(shell, *delta),
        UiCommand::Find {
            query,
            forward,
            stop,
        } => {
            if let Some(host) = shell.active_browser().and_then(|b| b.host()) {
                if *stop || query.is_empty() {
                    host.stop_finding(1);
                } else {
                    host.find(
                        Some(&CefString::from(query.as_str())),
                        if *forward { 1 } else { 0 },
                        0,
                        1,
                    );
                }
            }
        }
        UiCommand::FocusSearchBar => focus_search_bar(shell, true),
        UiCommand::TogglePip => toggle_pip(shell),
        UiCommand::ToggleFullscreen => {
            let next = !shell.fullscreen;
            set_fullscreen(shell, next);
        }
        UiCommand::ClearData {
            cache,
            cookies,
            workspaces,
        } => clear_data(shell, *cache, *cookies, workspaces),
    });
    // `destroy_tab` queues browsers for closing instead of closing
    // them under the lock; drain the queue now that it is released.
    drain_pending_close();
}

pub(crate) fn nav_action(shell: &Shell, action: &str) {
    if let Some(browser) = shell.active_browser() {
        match action {
            "back" => browser.go_back(),
            "forward" => browser.go_forward(),
            "reload" => browser.reload(),
            "stop" => browser.stop_load(),
            _ => {}
        }
    }
}

pub(crate) fn find_step(shell: &mut Shell, forward: bool) {
    if let Some(host) = shell.active_browser().and_then(|b| b.host()) {
        host.find(None, if forward { 1 } else { 0 }, 0, 1);
    }
}

pub(crate) fn pip_active(shell: &mut Shell) {
    if let Some(frame) = shell.active_browser().and_then(|b| b.main_frame()) {
        frame.execute_java_script(
            Some(&CefString::from(
                "(() => { const v = document.querySelector('video');                  if (!v) return;                  if (document.pictureInPictureElement) { document.exitPictureInPicture(); }                  else if (v.requestPictureInPicture) { v.requestPictureInPicture().catch(() => {}); } })();",
            )),
            None,
            0,
        );
    }
}

pub(crate) fn print_active(shell: &mut Shell) {
    if let Some(host) = shell.active_browser().and_then(|b| b.host()) {
        host.print();
    }
}

pub(crate) fn save_active(shell: &mut Shell) {
    if let Some(browser) = shell.active_browser()
        && let Some(frame) = browser.main_frame()
    {
        let url = CefString::from(&frame.url()).to_string();
        if let Some(host) = browser.host() {
            host.start_download(Some(&CefString::from(url.as_str())));
        }
    }
}

pub(crate) fn view_source_active(shell: &mut Shell) {
    if let Some(browser) = shell.active_browser()
        && let Some(frame) = browser.main_frame()
    {
        let url = CefString::from(&frame.url()).to_string();
        if !url.starts_with("view-source:") {
            frame.load_url(Some(&CefString::from(
                format!("view-source:{url}").as_str(),
            )));
        }
    }
}

pub(crate) fn devtools_active(shell: &mut Shell) {
    if let Some(host) = shell.active_browser().and_then(|b| b.host()) {
        host.show_dev_tools(None, None, None, None);
    }
}

pub(crate) fn close_window(shell: &mut Shell) {
    shell.window.close();
}

pub(crate) fn zoom_active(shell: &mut Shell, delta: f64) {
    let Some(tab_id) = shell.active_tab.clone() else {
        return;
    };
    let level = if delta == 0.0 {
        0.0
    } else {
        (shell.zoom.get(&tab_id).copied().unwrap_or(0.0) + delta).clamp(-3.0, 4.0)
    };
    shell.zoom.insert(tab_id.clone(), level);
    crate::ipc::ZOOM_PERCENT.store(
        (100.0 * 1.2f64.powf(level)).round() as usize,
        std::sync::atomic::Ordering::Relaxed,
    );
    // Persist the per-tab level so a slept or restarted tab keeps it.
    crate::ipc::send_live_event(crate::ipc::LiveEvent::ZoomChanged { tab_id, level });
    if let Some(host) = shell.active_browser().and_then(|b| b.host()) {
        host.set_zoom_level(level);
    }
}

/// Focus the URL input in whichever chrome bar the layout shows,
/// transiently revealing it if auto-hidden (stored mode untouched).
/// `select_all` selects the whole address (Ctrl+L / Ctrl+E / Ctrl+K);
/// Alt+D instead puts the caret at the end with nothing selected.
pub(crate) fn focus_search_bar(shell: &mut Shell, select_all: bool) {
    shell.reveal = true;
    apply_layout(shell);
    let use_topbar = matches!(shell.layout.as_str(), "horizontal" | "hybrid" | "collapsed");
    let (view, selector) = if use_topbar {
        (&shell.topbar_view, "#topbar-url-input")
    } else {
        (&shell.chrome_view, "#sidebar-url-input")
    };
    let v: View = view.into();
    v.request_focus();
    if let Some(frame) = view.browser().and_then(|b| b.main_frame()) {
        let select_js = if select_all {
            "el.focus(); el.select();"
        } else {
            "el.focus(); const len = el.value.length; el.setSelectionRange(len, len);"
        };
        let js = format!(
            "setTimeout(() => {{ const el = document.querySelector('{selector}'); \
             if (el) {{ {select_js} }} }}, 20);"
        );
        frame.execute_java_script(Some(&CefString::from(js.as_str())), None, 0);
    }
}

/// Open the find bar in the visible chrome bar (same choice as search).
pub(crate) fn open_find_bar(shell: &mut Shell) {
    shell.reveal = true;
    apply_layout(shell);
    let use_topbar = matches!(shell.layout.as_str(), "horizontal" | "hybrid" | "collapsed");
    let view = if use_topbar {
        &shell.topbar_view
    } else {
        &shell.chrome_view
    };
    let v: View = view.into();
    v.request_focus();
    if let Some(frame) = view.browser().and_then(|b| b.main_frame()) {
        frame.execute_java_script(
            Some(&CefString::from(
                "window.openFindBar && window.openFindBar();",
            )),
            None,
            0,
        );
    }
}

fn toggle_pip(shell: &mut Shell) {
    if !shell.pip {
        let bounds = shell.window.bounds();
        shell.pip_saved_bounds = Some(bounds.clone());
        shell.pip = true;
        shell.window.set_always_on_top(1);
        shell.window.set_bounds(Some(&Rect {
            x: bounds.x + bounds.width - 480 - 16,
            y: bounds.y + bounds.height - 270 - 16,
            width: 480,
            height: 270,
        }));
        apply_layout(shell);
    } else {
        shell.pip = false;
        shell.window.set_always_on_top(0);
        if let Some(bounds) = shell.pip_saved_bounds.take() {
            shell.window.set_bounds(Some(&bounds));
        }
        apply_layout(shell);
    }
}

pub(crate) fn set_fullscreen(shell: &mut Shell, active: bool) {
    shell.fullscreen = active;
    shell.window.set_fullscreen(if active { 1 } else { 0 });
    apply_layout(shell);
    if !active {
        // Also leave any page-element fullscreen.
        if let Some(frame) = shell.active_browser().and_then(|b| b.main_frame()) {
            frame.execute_java_script(
                Some(&CefString::from(
                    "if (document.fullscreenElement) { document.exitFullscreen().catch(() => {}); }",
                )),
                None,
                0,
            );
        }
    }
}

fn clear_data(shell: &mut Shell, cache: bool, cookies: bool, workspaces: &[String]) {
    // Materialize contexts for sleeping spaces whose profile already
    // exists on disk, so their cookies/cache are cleared too. Spaces
    // never opened have nothing to clear and get no profile created.
    for workspace_id in workspaces {
        if !shell.contexts.contains_key(workspace_id)
            && super::shell::workspace_profile_path(&shell.data_dir, workspace_id).exists()
        {
            shell.context_for(workspace_id);
        }
    }
    // Never delete cache directories under a running CEF; use the APIs.
    if cookies && let Some(mgr) = cookie_manager_get_global_manager(None) {
        let _ = mgr.delete_cookies(None, None, None);
    }
    if cache && let Some(ctx) = request_context_get_global_context() {
        ctx.clear_http_cache(None);
    }
    for ctx in shell.contexts.values() {
        if cookies && let Some(mgr) = ctx.cookie_manager(None) {
            let _ = mgr.delete_cookies(None, None, None);
        }
        if cache {
            ctx.clear_http_cache(None);
        }
    }
}
