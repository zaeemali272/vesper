use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{mpsc, Mutex};

use cef::rc::Rc as _;
use cef::{
    args::Args, browser_view_create, cookie_manager_get_global_manager, execute_process,
    initialize, panel_create, post_task, quit_message_loop, run_message_loop, shutdown,
    window_create_top_level, wrap_app, wrap_browser_process_handler, wrap_browser_view_delegate,
    wrap_client, wrap_display_handler, wrap_download_handler, wrap_keyboard_handler,
    wrap_life_span_handler, wrap_load_handler, wrap_request_handler,
    wrap_resource_request_handler, wrap_task, wrap_window_delegate, App, AxisAlignment,
    BeforeDownloadCallback, BoxLayoutSettings, Browser, BrowserProcessHandler, BrowserSettings,
    BrowserView, BrowserViewDelegate, Callback, CefString, Client, CommandLine, DictionaryValue,
    DisplayHandler, DownloadHandler, DownloadItem, DownloadItemCallback, Frame, ImplApp,
    ImplBeforeDownloadCallback, ImplBoxLayout, ImplBrowser, ImplBrowserHost,
    ImplBrowserProcessHandler, ImplBrowserView, ImplBrowserViewDelegate, ImplClient,
    ImplCommandLine, ImplCookieManager, ImplDisplayHandler, ImplDownloadHandler,
    ImplDownloadItem, ImplFrame, ImplKeyboardHandler, ImplLifeSpanHandler, ImplLoadHandler,
    ImplPanel, ImplPanelDelegate, ImplRequest, ImplRequestHandler, ImplResourceRequestHandler,
    ImplTask, ImplView, ImplViewDelegate, ImplWindow, ImplWindowDelegate, Insets, KeyEvent,
    KeyEventType, KeyboardHandler, LifeSpanHandler, LoadHandler, Panel, PopupFeatures, Rect,
    Request, RequestHandler, ResourceRequestHandler, ResourceType, ReturnValue, RuntimeStyle,
    Settings, Size, Task, ThreadId, TransitionType, View, Window, WindowDelegate, WindowInfo,
    WindowOpenDisposition, WrapApp, WrapBrowserProcessHandler, WrapBrowserViewDelegate, WrapClient,
    WrapDisplayHandler, WrapDownloadHandler, WrapKeyboardHandler, WrapLifeSpanHandler,
    WrapLoadHandler, WrapRequestHandler, WrapResourceRequestHandler, WrapTask, WrapWindowDelegate,
};
use directories::{ProjectDirs, UserDirs};

use crate::filters::FilterManager;
use crate::ipc::{
    self, AppContext, DownloadEntry, UiCommand, ADBLOCK_ENABLED, BLOCKED_COUNT, DOWNLOADS,
    HTTPS_ONLY_ENABLED, LIVE_PAGE_INFO, STRIP_PARAMS_ENABLED,
};
use crate::privacy::PrivacyEngine;
use crate::theme::Theme;
use crate::workspace::BrowserState;

const CHROME_PORT: u16 = 7879;
const VESPER_DARK_BG: u32 = 0xFF0F_1117;

static PIP_ACTIVE: AtomicBool = AtomicBool::new(false);
static FULLSCREEN_ACTIVE: AtomicBool = AtomicBool::new(false);
static HOVER_SIDEBAR: AtomicBool = AtomicBool::new(false);
static HOVER_TOPBAR: AtomicBool = AtomicBool::new(false);
static SIDEBAR_TARGET_W: AtomicI32 = AtomicI32::new(248);
static TOPBAR_TARGET_H: AtomicI32 = AtomicI32::new(0);
static CURRENT_LAYOUT: Mutex<Option<String>> = Mutex::new(None);
static CURRENT_AUTO_HIDE: Mutex<Option<String>> = Mutex::new(None);
static FRAME_BG: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(VESPER_DARK_BG);
static FRAME_HEX: Mutex<Option<String>> = Mutex::new(None);
static ZOOM_LEVEL: Mutex<f64> = Mutex::new(0.0);

fn parse_hex_argb(hex: &str) -> u32 {
    let clean = hex.trim().trim_start_matches('#');
    if clean.len() == 6 {
        if let Ok(rgb) = u32::from_str_radix(clean, 16) {
            return 0xFF00_0000 | rgb;
        }
    }
    VESPER_DARK_BG
}

struct UiHandles {
    window: Window,
    body_panel: Panel,
    topbar_view: BrowserView,
    chrome_view: BrowserView,
    content_view: BrowserView,
}
unsafe impl Send for UiHandles {}
unsafe impl Sync for UiHandles {}

static UI_HANDLES: Mutex<Option<UiHandles>> = Mutex::new(None);

thread_local! {
    static IO_PRIVACY: RefCell<Option<PrivacyEngine>> = const { RefCell::new(None) };
}

fn with_io_privacy<F, R>(f: F) -> R
where
    F: FnOnce(&PrivacyEngine) -> R,
{
    IO_PRIVACY.with(|cell| {
        let mut slot = cell.borrow_mut();
        let engine = slot.get_or_insert_with(|| {
            let dirs = ProjectDirs::from("org", "vesper", "Vesper");
            let cached = dirs
                .as_ref()
                .map(|d| FilterManager::new(d.data_dir()).load_cached_rules())
                .unwrap_or_default();
            let refs: Vec<&str> = cached.iter().map(String::as_str).collect();
            PrivacyEngine::new(&refs)
        });
        f(engine)
    })
}

fn focus_search_bar(handles: &UiHandles) {
    let layout = CURRENT_LAYOUT
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .unwrap_or_else(|| "vertical".to_string());
    let hide = CURRENT_AUTO_HIDE
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .unwrap_or_else(|| "none".to_string());
    if hide != "none" {
        apply_layout(
            &handles.window,
            &handles.body_panel,
            &handles.topbar_view,
            &handles.chrome_view,
            &handles.content_view,
            &layout,
            "none",
        );
    }
    let use_topbar = layout == "horizontal" || layout == "hybrid" || layout == "collapsed";
    if use_topbar {
        let top_v: View = (&handles.topbar_view).into();
        top_v.request_focus();
        if let Some(b) = handles.topbar_view.browser() {
            if let Some(f) = b.main_frame() {
                f.execute_java_script(
                    Some(&CefString::from(
                        "setTimeout(() => { const el = document.querySelector('#topbar-url-input'); if (el) { el.focus(); el.select(); } }, 20);",
                    )),
                    None,
                    0,
                );
            }
        }
    } else {
        let side_v: View = (&handles.chrome_view).into();
        side_v.request_focus();
        if let Some(b) = handles.chrome_view.browser() {
            if let Some(f) = b.main_frame() {
                f.execute_java_script(
                    Some(&CefString::from(
                        "setTimeout(() => { const el = document.querySelector('#sidebar-url-input'); if (el) { el.focus(); el.select(); } }, 20);",
                    )),
                    None,
                    0,
                );
            }
        }
    }
}

fn apply_layout(
    window: &Window,
    body_panel: &Panel,
    topbar_view: &BrowserView,
    chrome_view: &BrowserView,
    content_view: &BrowserView,
    mode: &str,
    auto_hide: &str,
) {
    let is_borderless = mode == "pip" || mode == "fullscreen";
    if !is_borderless {
        if let Ok(mut g) = CURRENT_LAYOUT.lock() {
            *g = Some(mode.to_string());
        }
        if let Ok(mut g) = CURRENT_AUTO_HIDE.lock() {
            *g = Some(auto_hide.to_string());
        }
    }
    let pad = if is_borderless { 0 } else { 4 };

    let (mut top_h, mut side_w) = match mode {
        "pip" | "fullscreen" => (0, 0),
        "horizontal" => (46, 0),
        "hybrid" => (46, 236),
        "collapsed" => (46, 44),
        _ => (0, 236),
    };

    if !is_borderless {
        let hover_side = HOVER_SIDEBAR.load(Ordering::Relaxed);
        let hover_top = HOVER_TOPBAR.load(Ordering::Relaxed);
        match auto_hide {
            "zen" => {
                side_w = 0;
                top_h = 0;
            }
            "sidebar" if side_w > 0 && !hover_side => side_w = 6,
            "topbar" if top_h > 0 && !hover_top => top_h = 6,
            "all" => {
                if side_w > 0 && !hover_side {
                    side_w = 6;
                }
                if top_h > 0 && !hover_top {
                    top_h = 6;
                }
            }
            _ => {}
        }
    }

    SIDEBAR_TARGET_W.store(side_w, Ordering::Relaxed);
    TOPBAR_TARGET_H.store(top_h, Ordering::Relaxed);

    let outer_settings = BoxLayoutSettings {
        horizontal: 0,
        inside_border_insets: Insets {
            top: pad,
            left: pad,
            bottom: pad,
            right: pad,
        },
        between_child_spacing: if top_h > 0 && !is_borderless { 4 } else { 0 },
        cross_axis_alignment: AxisAlignment::STRETCH,
        ..Default::default()
    };
    let outer_layout = window.set_to_box_layout(Some(&outer_settings));

    let body_settings = BoxLayoutSettings {
        horizontal: 1,
        between_child_spacing: if side_w > 0 && !is_borderless { 4 } else { 0 },
        cross_axis_alignment: AxisAlignment::STRETCH,
        ..Default::default()
    };
    let body_layout = body_panel.set_to_box_layout(Some(&body_settings));

    let bg = FRAME_BG.load(Ordering::Relaxed);
    let win_v: View = window.into();
    win_v.set_background_color(bg);
    let body_bg: View = body_panel.into();
    body_bg.set_background_color(bg);

    let mut top_v: View = topbar_view.into();
    let mut body_v: View = body_panel.into();
    let mut chrome_v: View = chrome_view.into();
    let mut content_v: View = content_view.into();

    top_v.set_size(Some(&Size {
        width: 1400,
        height: top_h,
    }));
    top_v.set_visible(if top_h > 0 { 1 } else { 0 });

    chrome_v.set_size(Some(&Size {
        width: side_w,
        height: 860,
    }));
    chrome_v.set_visible(if side_w > 0 { 1 } else { 0 });

    if let Some(layout) = outer_layout {
        layout.set_flex_for_view(Some(&mut top_v), 0);
        layout.set_flex_for_view(Some(&mut body_v), 1);
    }
    if let Some(layout) = body_layout {
        layout.set_flex_for_view(Some(&mut chrome_v), 0);
        layout.set_flex_for_view(Some(&mut content_v), 1);
    }
    top_v.invalidate_layout();
    chrome_v.invalidate_layout();
    body_bg.invalidate_layout();
    window.layout();
}

fn set_fullscreen_state(handles: &UiHandles, active: bool) {
    FULLSCREEN_ACTIVE.store(active, Ordering::Relaxed);
    handles.window.set_fullscreen(if active { 1 } else { 0 });
    if active {
        apply_layout(
            &handles.window,
            &handles.body_panel,
            &handles.topbar_view,
            &handles.chrome_view,
            &handles.content_view,
            "fullscreen",
            "none",
        );
    } else {
        let mode = CURRENT_LAYOUT
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .unwrap_or_else(|| "vertical".to_string());
        let hide = CURRENT_AUTO_HIDE
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .unwrap_or_else(|| "none".to_string());
        apply_layout(
            &handles.window,
            &handles.body_panel,
            &handles.topbar_view,
            &handles.chrome_view,
            &handles.content_view,
            &mode,
            &hide,
        );
    }
    if let Some(b) = handles.content_view.browser() {
        if let Some(f) = b.main_frame() {
            let js = if active {
                "document.documentElement.classList.add('vesper-fullscreen');"
            } else {
                "document.documentElement.classList.remove('vesper-fullscreen'); if (document.fullscreenElement) { document.exitFullscreen().catch(() => {}); }"
            };
            f.execute_java_script(Some(&CefString::from(js)), None, 0);
        }
    }
}

wrap_task! {
    struct VesperCommandTask {
        cmd: UiCommand,
    }

    impl Task {
        fn execute(&self) {
            let Ok(guard) = UI_HANDLES.lock() else { return };
            let Some(handles) = guard.as_ref() else { return };
            match &self.cmd {
                UiCommand::Navigate(url) => {
                    if let Some(browser) = handles.content_view.browser() {
                        if let Some(frame) = browser.main_frame() {
                            frame.load_url(Some(&CefString::from(url.as_str())));
                        }
                    }
                }
                UiCommand::NavAction(action) => {
                    if let Some(browser) = handles.content_view.browser() {
                        match action.as_str() {
                            "back" => browser.go_back(),
                            "forward" => browser.go_forward(),
                            "reload" => browser.reload(),
                            _ => {}
                        }
                    }
                }
                UiCommand::Zoom(delta) => {
                    if let Some(browser) = handles.content_view.browser() {
                        if let Some(host) = browser.host() {
                            if let Ok(mut z) = ZOOM_LEVEL.lock() {
                                if *delta == 0.0 {
                                    *z = 0.0;
                                } else {
                                    *z = (*z + *delta).clamp(-3.0, 4.0);
                                }
                                host.set_zoom_level(*z);
                            }
                        }
                    }
                }
                UiCommand::Find {
                    query,
                    forward,
                    stop,
                } => {
                    if let Some(browser) = handles.content_view.browser() {
                        if let Some(host) = browser.host() {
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
                }
                UiCommand::FocusSearchBar => {
                    focus_search_bar(handles);
                }
                UiCommand::SetLayout(mode) => {
                    let hide = CURRENT_AUTO_HIDE
                        .lock()
                        .ok()
                        .and_then(|g| g.clone())
                        .unwrap_or_else(|| "none".to_string());
                    apply_layout(
                        &handles.window,
                        &handles.body_panel,
                        &handles.topbar_view,
                        &handles.chrome_view,
                        &handles.content_view,
                        mode,
                        &hide,
                    );
                }
                UiCommand::SetAutoHide(hide) => {
                    HOVER_SIDEBAR.store(false, Ordering::Relaxed);
                    HOVER_TOPBAR.store(false, Ordering::Relaxed);
                    let mode = CURRENT_LAYOUT
                        .lock()
                        .ok()
                        .and_then(|g| g.clone())
                        .unwrap_or_else(|| "vertical".to_string());
                    apply_layout(
                        &handles.window,
                        &handles.body_panel,
                        &handles.topbar_view,
                        &handles.chrome_view,
                        &handles.content_view,
                        &mode,
                        hide,
                    );
                }
                UiCommand::HoverReveal { panel, open } => {
                    if panel == "sidebar" {
                        HOVER_SIDEBAR.store(*open, Ordering::Relaxed);
                    } else if panel == "topbar" {
                        HOVER_TOPBAR.store(*open, Ordering::Relaxed);
                    }
                    let mode = CURRENT_LAYOUT
                        .lock()
                        .ok()
                        .and_then(|g| g.clone())
                        .unwrap_or_else(|| "vertical".to_string());
                    let hide = CURRENT_AUTO_HIDE
                        .lock()
                        .ok()
                        .and_then(|g| g.clone())
                        .unwrap_or_else(|| "none".to_string());
                    if hide != "none" {
                        apply_layout(
                            &handles.window,
                            &handles.body_panel,
                            &handles.topbar_view,
                            &handles.chrome_view,
                            &handles.content_view,
                            &mode,
                            &hide,
                        );
                    }
                }
                UiCommand::TogglePip => {
                    let next = !PIP_ACTIVE.load(Ordering::Relaxed);
                    PIP_ACTIVE.store(next, Ordering::Relaxed);
                    handles.window.set_always_on_top(if next { 1 } else { 0 });
                    if next {
                        apply_layout(
                            &handles.window,
                            &handles.body_panel,
                            &handles.topbar_view,
                            &handles.chrome_view,
                            &handles.content_view,
                            "pip",
                            "none",
                        );
                        handles.window.set_bounds(Some(&Rect {
                            x: 1380,
                            y: 740,
                            width: 480,
                            height: 270,
                        }));
                    } else {
                        apply_layout(
                            &handles.window,
                            &handles.body_panel,
                            &handles.topbar_view,
                            &handles.chrome_view,
                            &handles.content_view,
                            "vertical",
                            "none",
                        );
                        handles.window.set_bounds(Some(&Rect {
                            x: 60,
                            y: 40,
                            width: 1400,
                            height: 860,
                        }));
                    }
                }
                UiCommand::ToggleFullscreen => {
                    let next = !FULLSCREEN_ACTIVE.load(Ordering::Relaxed);
                    set_fullscreen_state(handles, next);
                }
                UiCommand::ClearData { cache, cookies } => {
                    if *cookies {
                        if let Some(mgr) = cookie_manager_get_global_manager(None) {
                            let _ = mgr.delete_cookies(None, None, None);
                        }
                    }
                    if *cache {
                        if let Some(dirs) = ProjectDirs::from("org", "vesper", "Vesper") {
                            let cache_dir = dirs.data_dir().join("cef_cache").join("Cache");
                            let _ = std::fs::remove_dir_all(cache_dir);
                        }
                    }
                }
                UiCommand::UpdateFilters => {
                    std::thread::spawn(|| {
                        if let Some(dirs) = ProjectDirs::from("org", "vesper", "Vesper") {
                            let _ = FilterManager::new(dirs.data_dir()).update_defaults();
                        }
                    });
                }
            }
        }
    }
}

fn map_resource_type(rt: ResourceType) -> &'static str {
    if rt == ResourceType::MAIN_FRAME {
        "document"
    } else if rt == ResourceType::SUB_FRAME {
        "subdocument"
    } else if rt == ResourceType::STYLESHEET {
        "stylesheet"
    } else if rt == ResourceType::SCRIPT {
        "script"
    } else if rt == ResourceType::IMAGE {
        "image"
    } else if rt == ResourceType::XHR {
        "xmlhttprequest"
    } else if rt == ResourceType::MEDIA {
        "media"
    } else {
        "other"
    }
}

wrap_resource_request_handler! {
    struct VesperResourceRequestHandler;

    impl ResourceRequestHandler {
        fn on_before_resource_load(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _callback: Option<&mut Callback>,
        ) -> ReturnValue {
            let Some(req) = request else {
                return ReturnValue::CONTINUE;
            };
            let raw_url = CefString::from(&req.url()).to_string();
            let referrer = CefString::from(&req.referrer_url()).to_string();
            let source = if referrer.is_empty() {
                raw_url.as_str()
            } else {
                referrer.as_str()
            };
            let res_type = map_resource_type(req.resource_type());

            with_io_privacy(|privacy| {
                let sanitize = HTTPS_ONLY_ENABLED.load(Ordering::Relaxed)
                    || STRIP_PARAMS_ENABLED.load(Ordering::Relaxed);
                let final_url = if sanitize {
                    let sanitized = privacy.sanitize_url(&raw_url);
                    if sanitized != raw_url {
                        req.set_url(Some(&CefString::from(sanitized.as_str())));
                    }
                    sanitized
                } else {
                    raw_url.clone()
                };

                if ADBLOCK_ENABLED.load(Ordering::Relaxed)
                    && privacy.should_block(&final_url, source, res_type)
                {
                    BLOCKED_COUNT.fetch_add(1, Ordering::Relaxed);
                    ReturnValue::CANCEL
                } else {
                    ReturnValue::CONTINUE
                }
            })
        }
    }
}

wrap_request_handler! {
    struct VesperRequestHandler;

    impl RequestHandler {
        fn resource_request_handler(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
            _is_navigation: ::std::os::raw::c_int,
            _is_download: ::std::os::raw::c_int,
            _request_initiator: Option<&CefString>,
            _disable_default_handling: Option<&mut ::std::os::raw::c_int>,
        ) -> Option<ResourceRequestHandler> {
            Some(VesperResourceRequestHandler::new())
        }
    }
}

wrap_keyboard_handler! {
    struct VesperKeyboardHandler {}

    impl KeyboardHandler {
        fn on_pre_key_event(
            &self,
            _browser: Option<&mut Browser>,
            event: Option<&KeyEvent>,
            _os_event: Option<&mut cef::sys::XEvent>,
            _is_keyboard_shortcut: Option<&mut ::std::os::raw::c_int>,
        ) -> ::std::os::raw::c_int {
            let Some(ev) = event else { return 0 };
            if ev.type_ != KeyEventType::RAWKEYDOWN {
                return 0;
            }
            // Never swallow Super/Meta keybinds meant for Hyprland/WM.
            const COMMAND_DOWN: u32 = 1 << 7;
            if (ev.modifiers & COMMAND_DOWN) != 0 {
                return 0;
            }
            const SHIFT_DOWN: u32 = 1 << 1;
            const CTRL_DOWN: u32 = 1 << 2;
            const ALT_DOWN: u32 = 1 << 3;
            let ctrl = (ev.modifiers & CTRL_DOWN) != 0;
            let shift = (ev.modifiers & SHIFT_DOWN) != 0;
            let alt = (ev.modifiers & ALT_DOWN) != 0;
            let key = ev.windows_key_code;

            let Ok(guard) = UI_HANDLES.lock() else { return 0 };
            let Some(handles) = guard.as_ref() else { return 0 };

            if alt && key == 0x25 {
                // Alt + Left -> Back
                if let Some(b) = handles.content_view.browser() {
                    b.go_back();
                }
                return 1;
            }
            if alt && key == 0x27 {
                // Alt + Right -> Forward
                if let Some(b) = handles.content_view.browser() {
                    b.go_forward();
                }
                return 1;
            }
            if key == 0x1B && FULLSCREEN_ACTIVE.load(Ordering::Relaxed) {
                // Escape -> Exit both browser and webpage fullscreen
                set_fullscreen_state(handles, false);
                return 0;
            }
            if key == 0x7A {
                // F11 -> Toggle Fullscreen
                let next = !FULLSCREEN_ACTIVE.load(Ordering::Relaxed);
                set_fullscreen_state(handles, next);
                return 1;
            }
            if ctrl && key == 0xBB {
                // Ctrl+= -> Zoom In
                if let Some(b) = handles.content_view.browser() {
                    if let Some(h) = b.host() {
                        if let Ok(mut z) = ZOOM_LEVEL.lock() {
                            *z = (*z + 0.5).clamp(-3.0, 4.0);
                            h.set_zoom_level(*z);
                        }
                    }
                }
                return 1;
            }
            if ctrl && key == 0xBD {
                // Ctrl+- -> Zoom Out
                if let Some(b) = handles.content_view.browser() {
                    if let Some(h) = b.host() {
                        if let Ok(mut z) = ZOOM_LEVEL.lock() {
                            *z = (*z - 0.5).clamp(-3.0, 4.0);
                            h.set_zoom_level(*z);
                        }
                    }
                }
                return 1;
            }
            if ctrl && key == 0x30 {
                // Ctrl+0 -> Reset Zoom
                if let Some(b) = handles.content_view.browser() {
                    if let Some(h) = b.host() {
                        if let Ok(mut z) = ZOOM_LEVEL.lock() {
                            *z = 0.0;
                            h.set_zoom_level(0.0);
                        }
                    }
                }
                return 1;
            }
            if ctrl && key == 0x46 {
                // Ctrl+F -> Open Find in Page bar
                let side_v: View = (&handles.chrome_view).into();
                side_v.request_focus();
                if let Some(b) = handles.chrome_view.browser() {
                    if let Some(f) = b.main_frame() {
                        f.execute_java_script(
                            Some(&CefString::from("window.openFindBar && window.openFindBar();")),
                            None,
                            0,
                        );
                    }
                }
                return 1;
            }
            if ctrl && key == 0x52 || key == 0x74 {
                // Ctrl+R or F5 -> Reload
                if let Some(b) = handles.content_view.browser() {
                    b.reload();
                }
                return 1;
            }
            if ctrl && key == 0x4C && !shift {
                // Ctrl+L -> Focus URL input in visible bar
                focus_search_bar(handles);
                return 1;
            }
            if ctrl && key == 0x54 {
                // Ctrl+T -> New Tab + focus search bar
                let js = "document.querySelector('#new-tab-btn, #topbar-new-tab')?.click()";
                if let Some(b) = handles.chrome_view.browser() {
                    if let Some(f) = b.main_frame() {
                        f.execute_java_script(Some(&CefString::from(js)), None, 0);
                    }
                }
                focus_search_bar(handles);
                return 1;
            }
            if ctrl && key == 0x42 {
                // Ctrl+B -> Toggle Auto-Hide Sidebar
                let layout = CURRENT_LAYOUT
                    .lock()
                    .ok()
                    .and_then(|g| g.clone())
                    .unwrap_or_else(|| "vertical".to_string());
                let cur_hide = CURRENT_AUTO_HIDE
                    .lock()
                    .ok()
                    .and_then(|g| g.clone())
                    .unwrap_or_else(|| "none".to_string());
                let next_hide = if cur_hide == "none" { "sidebar" } else { "none" };
                apply_layout(
                    &handles.window,
                    &handles.body_panel,
                    &handles.topbar_view,
                    &handles.chrome_view,
                    &handles.content_view,
                    &layout,
                    next_hide,
                );
                return 1;
            }
            if ctrl && shift && key == 0x48 {
                // Ctrl+Shift+H -> Hide everything except outer borders
                let layout = CURRENT_LAYOUT
                    .lock()
                    .ok()
                    .and_then(|g| g.clone())
                    .unwrap_or_else(|| "vertical".to_string());
                let cur_hide = CURRENT_AUTO_HIDE
                    .lock()
                    .ok()
                    .and_then(|g| g.clone())
                    .unwrap_or_else(|| "none".to_string());
                let next_hide = if cur_hide == "zen" { "none" } else { "zen" };
                apply_layout(
                    &handles.window,
                    &handles.body_panel,
                    &handles.topbar_view,
                    &handles.chrome_view,
                    &handles.content_view,
                    &layout,
                    next_hide,
                );
                return 1;
            }
            if ctrl && shift && key == 0x4C {
                // Ctrl+Shift+L -> Cycle 4 Zen layouts
                let js = "(() => { const order = ['vertical','horizontal','hybrid','collapsed']; const cur = document.body.dataset.layout || 'vertical'; const next = order[(order.indexOf(cur)+1)%order.length]; document.querySelector(`[data-set-layout=\"${next}\"]`)?.click(); })()";
                if let Some(b) = handles.chrome_view.browser() {
                    if let Some(f) = b.main_frame() {
                        f.execute_java_script(Some(&CefString::from(js)), None, 0);
                    }
                }
                return 1;
            }
            0
        }
    }
}

fn early_style_js() -> String {
    let surface_hex = FRAME_HEX
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .unwrap_or_else(|| "#1b211d".to_string());
    format!(
        r#"(() => {{
  const styleId = 'vesper-early-chrome';
  const css = `
    html:not(.vesper-fullscreen)::after {{
      content: '';
      position: fixed;
      inset: 0;
      border-radius: 10px;
      box-shadow: 0 0 0 14px {surface_hex};
      pointer-events: none;
      z-index: 2147483647;
    }}
    *, *::before, *::after {{
      scrollbar-width: none !important;
    }}
    *::-webkit-scrollbar {{
      display: none !important;
      width: 0 !important;
      height: 0 !important;
    }}
    #vesper-float-thumb {{
      position: fixed;
      top: 0;
      right: 4px;
      width: 6px;
      border-radius: 999px;
      background: rgba(128, 128, 140, 0.45);
      pointer-events: none;
      z-index: 2147483646;
      opacity: 0;
      transition: opacity 0.18s ease, width 0.15s ease;
    }}
    #vesper-float-thumb.visible {{
      opacity: 1;
    }}
  `;
  let st = document.getElementById(styleId);
  if (!st) {{
    st = document.createElement('style');
    st.id = styleId;
    st.textContent = css;
    (document.head || document.documentElement).appendChild(st);
  }}
  if (!window.__vesperFloatThumbInit) {{
    window.__vesperFloatThumbInit = true;
    let thumb = null;
    let hideTimer = null;
    const ensureThumb = () => {{
      if (thumb && thumb.isConnected) return thumb;
      thumb = document.getElementById('vesper-float-thumb');
      if (!thumb && document.documentElement) {{
        thumb = document.createElement('div');
        thumb.id = 'vesper-float-thumb';
        document.documentElement.appendChild(thumb);
      }}
      return thumb;
    }};
    const updateThumb = (show) => {{
      const doc = document.documentElement;
      if (!doc) return;
      const el = ensureThumb();
      if (!el) return;
      const vh = window.innerHeight || doc.clientHeight;
      const sh = Math.max(doc.scrollHeight, document.body ? document.body.scrollHeight : 0);
      if (sh <= vh + 2) {{
        el.classList.remove('visible');
        return;
      }}
      const trackPad = 6;
      const trackH = Math.max(0, vh - trackPad * 2);
      const thumbH = Math.max(28, Math.round((vh / sh) * trackH));
      const maxScroll = sh - vh;
      const scrollY = window.scrollY || doc.scrollTop || 0;
      const top = trackPad + Math.round((scrollY / maxScroll) * (trackH - thumbH));
      el.style.height = thumbH + 'px';
      el.style.transform = 'translateY(' + top + 'px)';
      if (show) {{
        el.classList.add('visible');
        clearTimeout(hideTimer);
        hideTimer = setTimeout(() => el.classList.remove('visible'), 900);
      }}
    }};
    window.addEventListener('scroll', () => updateThumb(true), {{ passive: true }});
    window.addEventListener('wheel', () => updateThumb(true), {{ passive: true }});
    window.addEventListener('resize', () => updateThumb(false), {{ passive: true }});
  }}
}})();"#,
    )
}

const COSMETIC_ADBLOCK_JS: &str = r#"(() => {
  if (window.__vesperShieldInstalled) return;
  window.__vesperShieldInstalled = true;
  const styleId = 'vesper-cosmetic-shield';
  if (!document.getElementById(styleId)) {
    const st = document.createElement('style');
    st.id = styleId;
    st.textContent = `
      ytd-ad-slot-renderer, ytd-promoted-sparkles-web-renderer, ytd-display-ad-renderer,
      ytd-banner-promo-renderer, #masthead-ad, #player-ads, .ytp-ad-overlay-container,
      .ytp-ad-message-container, ins.adsbygoogle, [id^="google_ads_"], [data-ad-slot],
      [aria-label="Sponsored"], .ad-container, .sponsored-card {
        display: none !important;
      }
    `;
    (document.head || document.documentElement).appendChild(st);
  }
  const origOpen = window.open;
  window.open = function(url) {
    if (!url || /doubleclick|googlesyndication|adservice|popads|propellerads/i.test(String(url))) {
      return null;
    }
    return origOpen ? null : null;
  };
  if (location.hostname.includes('youtube.com')) {
    const skipYtAd = () => {
      const player = document.querySelector('#movie_player');
      if (player && player.classList.contains('ad-showing')) {
        const video = player.querySelector('video');
        if (video) {
          video.muted = true;
          video.playbackRate = 16;
          if (Number.isFinite(video.duration) && video.duration > 0.2) {
            video.currentTime = video.duration - 0.05;
          }
        }
        const btns = document.querySelectorAll(
          '.ytp-ad-skip-button, .ytp-skip-ad-button, .ytp-ad-skip-button-modern, button[id^="skip-button"]'
        );
        btns.forEach((b) => b.click());
      }
    };
    const obs = new MutationObserver(skipYtAd);
    obs.observe(document.documentElement, { childList: true, subtree: true, attributes: true });
    setInterval(skipYtAd, 60);
  }
})();"#;

wrap_life_span_handler! {
    struct VesperLifeSpanHandler {}

    impl LifeSpanHandler {
        fn on_before_popup(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _popup_id: ::std::os::raw::c_int,
            target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            user_gesture: ::std::os::raw::c_int,
            _popup_features: Option<&PopupFeatures>,
            _window_info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut ::std::os::raw::c_int>,
        ) -> ::std::os::raw::c_int {
            let url = target_url.map(|u| u.to_string()).unwrap_or_default();
            if user_gesture == 0
                || (ADBLOCK_ENABLED.load(Ordering::Relaxed)
                    && with_io_privacy(|p| p.should_block(&url, &url, "document")))
            {
                BLOCKED_COUNT.fetch_add(1, Ordering::Relaxed);
                return 1;
            }
            if !url.is_empty() {
                if let Some(f) = frame {
                    f.load_url(Some(&CefString::from(url.as_str())));
                }
            }
            1
        }
    }
}

wrap_load_handler! {
    struct VesperLoadHandler {}

    impl LoadHandler {
        fn on_load_start(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _transition_type: TransitionType,
        ) {
            let Some(f) = frame else { return };
            let url = CefString::from(&f.url()).to_string();
            if url.starts_with("http://127.0.0.1:") {
                return;
            }
            let early = early_style_js();
            f.execute_java_script(Some(&CefString::from(early.as_str())), None, 0);
        }

        fn on_load_end(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _http_status_code: ::std::os::raw::c_int,
        ) {
            let Some(f) = frame else { return };
            let url = CefString::from(&f.url()).to_string();
            if url.starts_with("http://127.0.0.1:") {
                return;
            }
            let early = early_style_js();
            f.execute_java_script(Some(&CefString::from(early.as_str())), None, 0);
            if ADBLOCK_ENABLED.load(Ordering::Relaxed) {
                f.execute_java_script(Some(&CefString::from(COSMETIC_ADBLOCK_JS)), None, 0);
            }
        }
    }
}

wrap_display_handler! {
    struct VesperDisplayHandler {}

    impl DisplayHandler {
        fn on_address_change(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            url: Option<&CefString>,
        ) {
            let is_main = frame.map(|f| f.is_main() != 0).unwrap_or(false);
            if !is_main {
                return;
            }
            let Some(u) = url.map(|s| s.to_string()) else { return };
            if u.starts_with("http://127.0.0.1:") || u.is_empty() {
                return;
            }
            if let Ok(mut info) = LIVE_PAGE_INFO.lock() {
                info.0 = u;
            }
        }

        fn on_title_change(&self, browser: Option<&mut Browser>, title: Option<&CefString>) {
            let Some(b) = browser else { return };
            let url = b
                .main_frame()
                .map(|f| CefString::from(&f.url()).to_string())
                .unwrap_or_default();
            if url.starts_with("http://127.0.0.1:") || url.is_empty() {
                return;
            }
            if let Some(t) = title.map(|s| s.to_string()) {
                if let Ok(mut info) = LIVE_PAGE_INFO.lock() {
                    info.1 = t;
                }
            }
        }

        fn on_fullscreen_mode_change(
            &self,
            _browser: Option<&mut Browser>,
            fullscreen: ::std::os::raw::c_int,
        ) {
            if let Ok(guard) = UI_HANDLES.lock() {
                if let Some(handles) = guard.as_ref() {
                    set_fullscreen_state(handles, fullscreen != 0);
                }
            }
        }
    }
}

wrap_download_handler! {
    struct VesperDownloadHandler {}

    impl DownloadHandler {
        fn can_download(
            &self,
            _browser: Option<&mut Browser>,
            _url: Option<&CefString>,
            _request_method: Option<&CefString>,
        ) -> ::std::os::raw::c_int {
            1
        }

        fn on_before_download(
            &self,
            _browser: Option<&mut Browser>,
            _download_item: Option<&mut DownloadItem>,
            suggested_name: Option<&CefString>,
            callback: Option<&mut BeforeDownloadCallback>,
        ) -> ::std::os::raw::c_int {
            let name = suggested_name
                .map(|s| s.to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "download".to_string());
            let dir = UserDirs::new()
                .and_then(|u| u.download_dir().map(|p| p.to_path_buf()))
                .unwrap_or_else(std::env::temp_dir);
            let _ = std::fs::create_dir_all(&dir);
            let full_path = dir.join(&name);
            if let Some(cb) = callback {
                cb.cont(Some(&CefString::from(full_path.to_string_lossy().as_ref())), 0);
            }
            1
        }

        fn on_download_updated(
            &self,
            _browser: Option<&mut Browser>,
            download_item: Option<&mut DownloadItem>,
            _callback: Option<&mut DownloadItemCallback>,
        ) {
            let Some(item) = download_item else { return };
            let name = CefString::from(&item.suggested_file_name()).to_string();
            let pct = item.percent_complete();
            let complete = item.is_complete() != 0;
            if let Ok(mut list) = DOWNLOADS.lock() {
                if let Some(existing) = list.iter_mut().find(|d| d.file_name == name) {
                    existing.percent = pct;
                    existing.complete = complete;
                } else {
                    list.insert(
                        0,
                        DownloadEntry {
                            file_name: name,
                            percent: pct,
                            complete,
                        },
                    );
                    list.truncate(20);
                }
            }
        }
    }
}

wrap_client! {
    struct VesperClient;

    impl Client {
        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(VesperDisplayHandler::new())
        }

        fn download_handler(&self) -> Option<DownloadHandler> {
            Some(VesperDownloadHandler::new())
        }

        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            Some(VesperKeyboardHandler::new())
        }

        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(VesperLifeSpanHandler::new())
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(VesperLoadHandler::new())
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(VesperRequestHandler::new())
        }
    }
}

wrap_browser_view_delegate! {
    struct VesperSidebarDelegate {}

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size {
                width: SIDEBAR_TARGET_W.load(Ordering::Relaxed),
                height: 860,
            }
        }
    }

    impl BrowserViewDelegate {
        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

wrap_browser_view_delegate! {
    struct VesperContentDelegate {}

    impl ViewDelegate {}

    impl BrowserViewDelegate {
        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

wrap_browser_view_delegate! {
    struct VesperTopbarDelegate {}

    impl ViewDelegate {
        fn preferred_size(&self, _view: Option<&mut View>) -> Size {
            Size {
                width: 1400,
                height: TOPBAR_TARGET_H.load(Ordering::Relaxed),
            }
        }
    }

    impl BrowserViewDelegate {
        fn browser_runtime_style(&self) -> RuntimeStyle {
            RuntimeStyle::ALLOY
        }
    }
}

wrap_window_delegate! {
    struct VesperWindowDelegate {
        topbar_view: BrowserView,
        chrome_view: BrowserView,
        content_view: BrowserView,
    }

    impl ViewDelegate {}

    impl PanelDelegate {}

    impl WindowDelegate {
        fn on_window_created(&self, window: Option<&mut Window>) {
            let Some(window) = window else { return };
            let Some(body_panel) = panel_create(None) else { return };

            let mut top_v: View = (&self.topbar_view).into();
            let mut body_v: View = (&body_panel).into();
            let mut sidebar: View = (&self.chrome_view).into();
            let mut content: View = (&self.content_view).into();

            body_panel.add_child_view(Some(&mut sidebar));
            body_panel.add_child_view(Some(&mut content));
            window.add_child_view(Some(&mut top_v));
            window.add_child_view(Some(&mut body_v));

            let initial_layout = CURRENT_LAYOUT
                .lock()
                .ok()
                .and_then(|g| g.clone())
                .unwrap_or_else(|| "vertical".to_string());
            let initial_hide = CURRENT_AUTO_HIDE
                .lock()
                .ok()
                .and_then(|g| g.clone())
                .unwrap_or_else(|| "none".to_string());
            apply_layout(
                window,
                &body_panel,
                &self.topbar_view,
                &self.chrome_view,
                &self.content_view,
                &initial_layout,
                &initial_hide,
            );
            if let Ok(mut guard) = UI_HANDLES.lock() {
                *guard = Some(UiHandles {
                    window: window.clone(),
                    body_panel,
                    topbar_view: self.topbar_view.clone(),
                    chrome_view: self.chrome_view.clone(),
                    content_view: self.content_view.clone(),
                });
            }

            window.set_title(Some(&CefString::from("Vesper Browser")));
            window.show();
        }

        fn on_window_destroyed(&self, _window: Option<&mut Window>) {
            if let Ok(mut guard) = UI_HANDLES.lock() {
                *guard = None;
            }
            quit_message_loop();
        }

        fn on_window_bounds_changed(&self, window: Option<&mut Window>, _new_bounds: Option<&Rect>) {
            let Some(win) = window else { return };
            let is_fs = win.is_fullscreen() != 0;
            if is_fs != FULLSCREEN_ACTIVE.load(Ordering::Relaxed) {
                if let Ok(guard) = UI_HANDLES.lock() {
                    if let Some(handles) = guard.as_ref() {
                        set_fullscreen_state(handles, is_fs);
                    }
                }
            }
        }

        fn can_resize(&self, _window: Option<&mut Window>) -> ::std::os::raw::c_int {
            1
        }

        fn can_maximize(&self, _window: Option<&mut Window>) -> ::std::os::raw::c_int {
            1
        }

        fn can_minimize(&self, _window: Option<&mut Window>) -> ::std::os::raw::c_int {
            1
        }

        fn can_close(&self, _window: Option<&mut Window>) -> ::std::os::raw::c_int {
            1
        }

        fn initial_bounds(&self, _window: Option<&mut Window>) -> Rect {
            Rect {
                x: 0,
                y: 0,
                width: 1400,
                height: 860,
            }
        }
    }
}

wrap_browser_process_handler! {
    struct VesperBrowserProcessHandler {
        start_url: String,
    }

    impl BrowserProcessHandler {
        fn on_context_initialized(&self) {
            let mut topbar_client = VesperClient::new();
            let mut chrome_client = VesperClient::new();
            let mut content_client = VesperClient::new();
            let settings = BrowserSettings {
                background_color: VESPER_DARK_BG,
                ..Default::default()
            };

            let topbar_url =
                CefString::from(format!("http://127.0.0.1:{CHROME_PORT}/?role=topbar").as_str());
            let chrome_url =
                CefString::from(format!("http://127.0.0.1:{CHROME_PORT}/?role=sidebar").as_str());
            let content_url = CefString::from(self.start_url.as_str());
            let mut topbar_delegate = VesperTopbarDelegate::new();
            let mut sidebar_delegate = VesperSidebarDelegate::new();
            let mut content_delegate = VesperContentDelegate::new();

            let topbar_view = browser_view_create(
                Some(&mut topbar_client),
                Some(&topbar_url),
                Some(&settings),
                None,
                None,
                Some(&mut topbar_delegate),
            );
            let chrome_view = browser_view_create(
                Some(&mut chrome_client),
                Some(&chrome_url),
                Some(&settings),
                None,
                None,
                Some(&mut sidebar_delegate),
            );
            let content_view = browser_view_create(
                Some(&mut content_client),
                Some(&content_url),
                Some(&settings),
                None,
                None,
                Some(&mut content_delegate),
            );

            if let (Some(topbar_view), Some(chrome_view), Some(content_view)) =
                (topbar_view, chrome_view, content_view)
            {
                let mut delegate = VesperWindowDelegate::new(topbar_view, chrome_view, content_view);
                let _ = window_create_top_level(Some(&mut delegate));
            }
        }
    }
}

wrap_app! {
    struct VesperApp {
        start_url: String,
    }

    impl App {
        fn on_before_command_line_processing(
            &self,
            _process_type: Option<&CefString>,
            command_line: Option<&mut CommandLine>,
        ) {
            if let Some(cmd) = command_line {
                cmd.append_switch_with_value(
                    Some(&CefString::from("enable-features")),
                    Some(&CefString::from(
                        "TouchpadOverscrollHistoryNavigation,WebUIDarkMode,OverlayScrollbar,FluentOverlayScrollbars,VaapiVideoDecoder",
                    )),
                );
                cmd.append_switch_with_value(
                    Some(&CefString::from("disable-features")),
                    Some(&CefString::from("FluentScrollbar")),
                );
                cmd.append_switch(Some(&CefString::from("force-dark-mode")));
                cmd.append_switch_with_value(
                    Some(&CefString::from("ozone-platform-hint")),
                    Some(&CefString::from("auto")),
                );
                cmd.append_switch_with_value(
                    Some(&CefString::from("use-gl")),
                    Some(&CefString::from("angle")),
                );
                cmd.append_switch_with_value(
                    Some(&CefString::from("use-angle")),
                    Some(&CefString::from("gl")),
                );
                cmd.append_switch(Some(&CefString::from("ignore-gpu-blocklist")));
                cmd.append_switch(Some(&CefString::from("enable-gpu-rasterization")));
                cmd.append_switch(Some(&CefString::from("enable-zero-copy")));
                if std::env::var_os("VESPER_SW_RENDER").is_some() {
                    cmd.append_switch(Some(&CefString::from("disable-gpu")));
                    cmd.append_switch(Some(&CefString::from("disable-gpu-compositing")));
                }
            }
        }

        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            Some(VesperBrowserProcessHandler::new(self.start_url.clone()))
        }
    }
}

pub fn run_cef_subprocess() -> Option<i32> {
    let _ = cef::api_hash(cef::sys::CEF_API_VERSION_LAST, 0);
    let args = Args::new();
    let mut app = VesperApp::new(String::new());
    let sub_exit = execute_process(Some(args.as_main_args()), Some(&mut app), std::ptr::null_mut());
    if sub_exit >= 0 {
        Some(sub_exit)
    } else {
        None
    }
}

pub fn run_cef_browser(start_url: &str) -> i32 {
    let _ = cef::api_hash(cef::sys::CEF_API_VERSION_LAST, 0);
    let args = Args::new();
    let mut app = VesperApp::new(start_url.to_string());

    let sub_exit = execute_process(Some(args.as_main_args()), Some(&mut app), std::ptr::null_mut());
    if sub_exit >= 0 {
        return sub_exit;
    }

    let (cmd_tx, cmd_rx) = mpsc::channel::<UiCommand>();
    let dirs = ProjectDirs::from("org", "vesper", "Vesper");
    let data_dir = dirs
        .as_ref()
        .map(|d| d.data_dir().to_path_buf())
        .unwrap_or_else(|| std::env::temp_dir().join("vesper-data"));
    let session_path = data_dir.join("session.json");
    let mut restored_state = BrowserState::load(&session_path);
    if !start_url.is_empty() && start_url != "https://duckduckgo.com" {
        restored_state.update_active_tab_url(start_url.to_string());
    }
    let effective_start_url = restored_state
        .active_tab_url()
        .unwrap_or_else(|| start_url.to_string());
    if let Ok(mut g) = CURRENT_LAYOUT.lock() {
        *g = Some(restored_state.layout.clone());
    }
    if let Ok(mut g) = CURRENT_AUTO_HIDE.lock() {
        *g = Some(restored_state.auto_hide.clone());
    }
    let theme = Theme::load();
    let frame_bg = parse_hex_argb(&theme.surface);
    FRAME_BG.store(frame_bg, Ordering::Relaxed);
    if let Ok(mut hx) = FRAME_HEX.lock() {
        *hx = Some(theme.surface.clone());
    }
    let mut app = VesperApp::new(effective_start_url.clone());

    std::thread::spawn(move || {
        let cached = FilterManager::new(&data_dir).load_cached_rules();
        let refs: Vec<&str> = cached.iter().map(String::as_str).collect();
        let ctx = AppContext {
            privacy: PrivacyEngine::new(&refs),
            theme,
            state: Mutex::new(restored_state),
            history: Mutex::new(vec![effective_start_url]),
            session_path: Some(session_path),
            cmd_tx: Mutex::new(Some(cmd_tx)),
        };
        let _ = ipc::serve(&ctx, CHROME_PORT);
    });

    std::thread::spawn(move || {
        while let Ok(cmd) = cmd_rx.recv() {
            let mut task = VesperCommandTask::new(cmd);
            let _ = post_task(ThreadId::UI, Some(&mut task));
        }
    });

    let root_cache = ProjectDirs::from("org", "vesper", "Vesper")
        .map(|d| d.data_dir().join("cef_cache"))
        .unwrap_or_else(|| std::env::temp_dir().join("vesper-cef-cache"));
    let profile_cache = root_cache.join("default");
    let _ = std::fs::create_dir_all(&profile_cache);

    let settings = Settings {
        no_sandbox: 1,
        persist_session_cookies: 1,
        background_color: frame_bg,
        root_cache_path: CefString::from(root_cache.to_string_lossy().as_ref()),
        cache_path: CefString::from(profile_cache.to_string_lossy().as_ref()),
        ..Default::default()
    };

    if initialize(
        Some(args.as_main_args()),
        Some(&settings),
        Some(&mut app),
        std::ptr::null_mut(),
    ) == 0
    {
        eprintln!("Failed to initialize CEF");
        return 1;
    }

    run_message_loop();
    shutdown();
    0
}
