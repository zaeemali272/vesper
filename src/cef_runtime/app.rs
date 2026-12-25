//! App, browser-process handler, window delegate, and the entry points
//! main.rs calls: `run_cef_browser` / `run_cef_subprocess`.

use std::path::PathBuf;
use std::sync::{Arc, mpsc};

use cef::rc::Rc as _;
use cef::{
    App, BrowserProcessHandler, BrowserSettings, BrowserView, CefString, CommandLine, DockingMode,
    ImplApp, ImplBrowserProcessHandler, ImplCommandLine, ImplOverlayController, ImplPanel,
    ImplPanelDelegate, ImplViewDelegate, ImplWindow, ImplWindowDelegate, LinuxWindowProperties,
    Rect, Settings, ShowState, ThreadId, View, Window, WindowDelegate, WrapApp,
    WrapBrowserProcessHandler, WrapWindowDelegate, args::Args, browser_view_create,
    execute_process, initialize, panel_create, post_task, quit_message_loop, run_message_loop,
    shutdown, window_create_top_level, wrap_app, wrap_browser_process_handler,
    wrap_window_delegate,
};
use directories::ProjectDirs;

use crate::ipc::{self, AppContext, TabRef, UiCommand};
use crate::privacy::PrivacyEngine;
use crate::theme::Theme;
use crate::workspace::BrowserState;

use super::commands::{self, CommandTask};
use super::dev_reload;
use super::handlers::VesperClient;
use super::layout::{
    ContentDelegate, DrawerDelegate, HoverDelegate, SidebarDelegate, TopbarDelegate, apply_layout,
};
use super::shell::{self, Shell, TabView};
use super::{CHROME_PORT, parse_hex_argb};

/// What the window needs before core state is reachable: the initially
/// active tab (only its view is created at startup; the rest sleep until
/// first activation), layout inputs, and the data directory.
#[derive(Clone)]
struct InitialState {
    active_tab: Option<TabRef>,
    layout: String,
    auto_hide: String,
    split: Option<(TabRef, TabRef)>,
    data_dir: PathBuf,
    frame_bg: u32,
    dark_mode: bool,
}

impl Default for InitialState {
    fn default() -> Self {
        Self {
            active_tab: None,
            layout: "collapsed".into(),
            auto_hide: "none".into(),
            split: None,
            data_dir: std::env::temp_dir().join("vesper-data"),
            frame_bg: parse_hex_argb("#0c0f10"),
            dark_mode: true,
        }
    }
}

wrap_window_delegate! {
    struct VesperWindowDelegate {
        topbar_view: BrowserView,
        chrome_view: BrowserView,
        // (drawer, popup) floating overlay views
        overlay_panels: (BrowserView, BrowserView),
        // (hover strips: sidebar/topbar edge)
        overlay_views: (BrowserView, BrowserView),
        initial_view: Option<BrowserView>,
        initial_context: Option<cef::RequestContext>,
        initial: InitialState,
    }

    impl ViewDelegate {}

    impl PanelDelegate {}

    impl WindowDelegate {
        fn on_window_created(&self, window: Option<&mut Window>) {
            let Some(window) = window else { return };
            let (Some(body_panel), Some(content_panel)) =
                (panel_create(None), panel_create(None))
            else {
                return;
            };

            let mut top_v: View = (&self.topbar_view).into();
            let mut body_v: View = (&body_panel).into();
            let mut chrome_v: View = (&self.chrome_view).into();
            let mut content_v: View = (&content_panel).into();

            body_panel.add_child_view(Some(&mut chrome_v));
            body_panel.add_child_view(Some(&mut content_v));
            window.add_child_view(Some(&mut top_v));
            window.add_child_view(Some(&mut body_v));

            // Floating drawer overlay: overlaps page content, docked
            // CUSTOM so we position it ourselves (layout::position_drawer).
            // Starts hidden; DrawerExpand toggles visibility only.
            let mut drawer_v: View = (&self.overlay_panels.0).into();
            let drawer_overlay =
                window.add_overlay_view(Some(&mut drawer_v), DockingMode::CUSTOM, 1);
            if let Some(overlay) = &drawer_overlay {
                overlay.set_visible(0);
            }
            let mut popup_v: View = (&self.overlay_panels.1).into();
            let popup_overlay =
                window.add_overlay_view(Some(&mut popup_v), DockingMode::CUSTOM, 1);
            if let Some(overlay) = &popup_overlay {
                overlay.set_visible(0);
            }
            // Invisible edge hover targets for auto-hide (see layout.rs).
            let mut hover_side_v: View = (&self.overlay_views.0).into();
            let hover_sidebar_overlay =
                window.add_overlay_view(Some(&mut hover_side_v), DockingMode::CUSTOM, 1);
            let mut hover_top_v: View = (&self.overlay_views.1).into();
            let hover_topbar_overlay =
                window.add_overlay_view(Some(&mut hover_top_v), DockingMode::CUSTOM, 1);
            // Native 14px RGBA corner masks rounding the content corners
            // (layout.rs positions/recolours them; hidden in PiP/fullscreen).
            // NOTE: moving these before the drawer/popup overlays was
            // tried in Round 7 and did NOT fix the black wedge in the
            // menu's top-right corner (pixel-identical before/after).
            // The actual fix is in layout.rs: position_corners hides any
            // mask whose square overlaps an open popup/drawer view.
            let corner_buttons: [Option<cef::LabelButton>; 4] = std::array::from_fn(|i| {
                super::layout::create_corner_button(i, self.initial.frame_bg)
            });
            let corner_overlays: [Option<cef::OverlayController>; 4] =
                std::array::from_fn(|i| {
                    let btn = corner_buttons[i].as_ref()?;
                    let mut v: View = btn.into();
                    window.add_overlay_view(Some(&mut v), DockingMode::CUSTOM, 0)
                });

            let mut shell = Shell {
                window: window.clone(),
                body_panel,
                content_panel,
                topbar_view: self.topbar_view.clone(),
                chrome_view: self.chrome_view.clone(),
                drawer_view: self.overlay_panels.0.clone(),
                drawer_overlay,
                popup_view: self.overlay_panels.1.clone(),
                popup_overlay,
                popup_kind: String::new(),
                popup_bg: None,
                permission_prompt: None,
                permission_ext_install: None,
                drawer_bg: None,
                popup_h: 0,
                popup_x: 0,
                popup_y: 0,
                popup_w: 0,
                drawer_h: 0,
                hover_sidebar_overlay,
                hover_topbar_overlay,
                corner_buttons,
                corner_overlays,
                tabs: Default::default(),
                shown: Vec::new(),
                active_tab: None,
                split: self
                    .initial
                    .split
                    .as_ref()
                    .map(|((a, _, _), (b, _, _))| (a.clone(), b.clone())),
                contexts: Default::default(),
                zoom: Default::default(),
                pending_close: Vec::new(),
                layout: self.initial.layout.clone(),
                auto_hide: self.initial.auto_hide.clone(),
                hover_sidebar: false,
                hover_topbar: false,
                drawer_open: false,
                drawer_visible: false,
                reveal: false,
                suggest_h: 0,
                pip: false,
                pip_saved_bounds: None,
                fullscreen: false,
                data_dir: self.initial.data_dir.clone(),
                frame_bg: self.initial.frame_bg,
            };

            if let (Some(ctx), Some((_, workspace_id, _))) =
                (&self.initial_context, &self.initial.active_tab)
            {
                shell.contexts.insert(workspace_id.clone(), ctx.clone());
            }
            if let (Some(view), Some((tab_id, workspace_id, _))) =
                (&self.initial_view, &self.initial.active_tab)
            {
                shell.tabs.insert(
                    tab_id.clone(),
                    TabView {
                        view: view.clone(),
                        workspace_id: workspace_id.clone(),
                        attached: false,
                    },
                );
                shell.active_tab = Some(tab_id.clone());
            }
            if let Some(((a, a_ws, a_url), (b, b_ws, b_url))) = &self.initial.split {
                shell.ensure_tab(a, a_ws, a_url);
                shell.ensure_tab(b, b_ws, b_url);
            }
            shell.show_tabs();
            apply_layout(&mut shell);
            shell::install(shell);
            // Startup tab materialisation can queue a close (workspace
            // move); drain it now the shell lock is released.
            commands::drain_pending_close();

            window.set_title(Some(&CefString::from("Vesper")));
            window.show();
            // Deferred startup: maximize + force-load restored tab once
            // Wayland has mapped the window (calling window.maximize()
            // synchronously before mapping flips CEF's is_maximized=1
            // while Hyprland keeps the window floating at 1400x860).
            let (tab_id, url) = self
                .initial
                .active_tab
                .as_ref()
                .map(|(id, _, url)| (id.clone(), url.clone()))
                .unwrap_or_default();
            commands::post_startup(tab_id, url);
        }

        fn on_window_destroyed(&self, _window: Option<&mut Window>) {
            shell::uninstall();
            quit_message_loop();
        }

        fn on_window_bounds_changed(&self, window: Option<&mut Window>, _new_bounds: Option<&Rect>) {
            // May fire synchronously from set_bounds while the shell lock
            // is held: only read the window, post any state sync.
            if let Some(win) = window {
                commands::post_sync_fullscreen(win.is_fullscreen() != 0);
                commands::post_relayout();
            }
        }

        fn can_resize(&self, _window: Option<&mut Window>) -> ::std::os::raw::c_int { 1 }
        fn can_maximize(&self, _window: Option<&mut Window>) -> ::std::os::raw::c_int { 1 }
        fn can_minimize(&self, _window: Option<&mut Window>) -> ::std::os::raw::c_int { 1 }
        fn can_close(&self, _window: Option<&mut Window>) -> ::std::os::raw::c_int { 1 }

        fn initial_bounds(&self, _window: Option<&mut Window>) -> Rect {
            Rect { x: 60, y: 40, width: 1400, height: 860 }
        }

        fn initial_show_state(&self, _window: Option<&mut Window>) -> ShowState {
            ShowState::MAXIMIZED
        }

        fn linux_window_properties(
            &self,
            _window: Option<&mut Window>,
            properties: Option<&mut LinuxWindowProperties>,
        ) -> ::std::os::raw::c_int {
            if let Some(props) = properties {
                // `cef-rs` only preserves `Borrowed` CefStrings when
                // `WrapParamRef<LinuxWindowProperties>` writes back to C;
                // `CefString::from(&str)` creates a `Clear` variant that
                // zeroes out on drop and sends an empty app_id to Wayland.
                static APP_ID: [u16; 6] = [
                    b'v' as u16,
                    b'e' as u16,
                    b's' as u16,
                    b'p' as u16,
                    b'e' as u16,
                    b'r' as u16,
                ];
                let borrowed = || {
                    CefString::from(cef::sys::_cef_string_utf16_t {
                        str_: APP_ID.as_ptr().cast_mut(),
                        length: APP_ID.len(),
                        dtor: None,
                    })
                };
                props.wayland_app_id = borrowed();
                props.wm_class_class = borrowed();
                props.wm_class_name = borrowed();
                return 1;
            }
            0
        }
    }
}

wrap_browser_process_handler! {
    struct VesperBrowserProcessHandler {
        initial: InitialState,
    }

    impl BrowserProcessHandler {
        fn on_context_initialized(&self) {
            let settings = BrowserSettings {
                background_color: self.initial.frame_bg,
                ..Default::default()
            };

            // Chrome views use the global context (empty tab/workspace ids).
            let mut topbar_client = VesperClient::new(String::new(), String::new());
            let mut chrome_client = VesperClient::new(String::new(), String::new());
            let mut drawer_client = VesperClient::new(String::new(), String::new());
            let mut popup_client = VesperClient::new(String::new(), String::new());
            let topbar_url =
                CefString::from(format!("http://127.0.0.1:{CHROME_PORT}/?role=topbar").as_str());
            let chrome_url =
                CefString::from(format!("http://127.0.0.1:{CHROME_PORT}/?role=sidebar").as_str());
            let drawer_url =
                CefString::from(format!("http://127.0.0.1:{CHROME_PORT}/?role=drawer").as_str());
            let popup_url =
                CefString::from(format!("http://127.0.0.1:{CHROME_PORT}/?role=popup").as_str());
            let mut topbar_delegate = TopbarDelegate::new();
            let mut sidebar_delegate = SidebarDelegate::new();
            let mut drawer_delegate = DrawerDelegate::new();
            let mut popup_delegate = DrawerDelegate::new();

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
            // Transparent browser background: the floating panel's
            // rounded corners must show the page, not a black rectangle.
            let overlay_settings = BrowserSettings {
                background_color: 0,
                ..Default::default()
            };
            let drawer_view = browser_view_create(
                Some(&mut drawer_client),
                Some(&drawer_url),
                Some(&overlay_settings),
                None,
                None,
                Some(&mut drawer_delegate),
            );
            let popup_view = browser_view_create(
                Some(&mut popup_client),
                Some(&popup_url),
                Some(&overlay_settings),
                None,
                None,
                Some(&mut popup_delegate),
            );

            // Transparent edge hover strips for auto-hide reveal.
            let hover_settings = BrowserSettings {
                background_color: 0,
                ..Default::default()
            };
            let mut hover_side_client = VesperClient::new(String::new(), String::new());
            let mut hover_top_client = VesperClient::new(String::new(), String::new());
            let mut hover_side_delegate = HoverDelegate::new();
            let mut hover_top_delegate = HoverDelegate::new();
            let hover_sidebar_view = browser_view_create(
                Some(&mut hover_side_client),
                Some(&CefString::from(
                    format!("http://127.0.0.1:{CHROME_PORT}/?role=hover&panel=sidebar").as_str(),
                )),
                Some(&hover_settings),
                None,
                None,
                Some(&mut hover_side_delegate),
            );
            let hover_topbar_view = browser_view_create(
                Some(&mut hover_top_client),
                Some(&CefString::from(
                    format!("http://127.0.0.1:{CHROME_PORT}/?role=hover&panel=topbar").as_str(),
                )),
                Some(&hover_settings),
                None,
                None,
                Some(&mut hover_top_delegate),
            );

            // Only the active tab gets a view at startup; other tabs are
            // sleeping and materialize on first activation. Its workspace
            // profile context is created by the shell on demand — but the
            // view needs it now, so build a throwaway shell-less context
            // through the same path logic.
            let mut initial_context = None;
            let initial_view = self.initial.active_tab.as_ref().and_then(
                |(tab_id, workspace_id, url)| {
                    let mut client =
                        VesperClient::new(tab_id.clone(), workspace_id.clone());
                    let mut delegate = ContentDelegate::new();
                    initial_context = create_workspace_context(
                        &self.initial.data_dir,
                        workspace_id,
                    );
                    let bv = browser_view_create(
                        Some(&mut client),
                        Some(&CefString::from(url.as_str())),
                        Some(&settings),
                        None,
                        initial_context.as_mut(),
                        Some(&mut delegate),
                    );
                    if bv.is_some() {
                        bv
                    } else {
                        // In CEF Chrome-runtime with RuntimeStyle::ALLOY, a
                        // freshly created RequestContext can cause
                        // browser_view_create to return None inside
                        // on_context_initialized. Fall back to the global
                        // context so the restored tab is never blank.
                        // Loud on purpose: the restored tab is running
                        // outside its workspace profile.
                        eprintln!(
                            "[vesper] workspace {workspace_id}: custom RequestContext refused at startup, restored tab {tab_id} falling back to the GLOBAL profile"
                        );
                        initial_context = None;
                        let mut fallback_client =
                            VesperClient::new(tab_id.clone(), workspace_id.clone());
                        let mut fallback_delegate = ContentDelegate::new();
                        browser_view_create(
                            Some(&mut fallback_client),
                            Some(&CefString::from(url.as_str())),
                            Some(&settings),
                            None,
                            None,
                            Some(&mut fallback_delegate),
                        )
                    }
                },
            );

            // Which chrome views failed to create, for the else branch
            // below: one failed view used to abort the whole window
            // silently. Borrowed here, before the if-let moves them.
            let missing_views: Vec<&str> = [
                ("topbar", topbar_view.is_none()),
                ("chrome", chrome_view.is_none()),
                ("drawer", drawer_view.is_none()),
                ("popup", popup_view.is_none()),
                ("hover_sidebar", hover_sidebar_view.is_none()),
                ("hover_topbar", hover_topbar_view.is_none()),
            ]
            .iter()
            .filter(|(_, missing)| *missing)
            .map(|(name, _)| *name)
            .collect();
            if let (
                Some(topbar_view),
                Some(chrome_view),
                Some(drawer_view),
                Some(popup_view),
                Some(hover_sidebar_view),
                Some(hover_topbar_view),
            ) = (
                topbar_view,
                chrome_view,
                drawer_view,
                popup_view,
                hover_sidebar_view,
                hover_topbar_view,
            ) {
                let mut delegate = VesperWindowDelegate::new(
                    topbar_view,
                    chrome_view,
                    (drawer_view, popup_view),
                    (hover_sidebar_view, hover_topbar_view),
                    initial_view,
                    initial_context,
                    self.initial.clone(),
                );
                let _ = window_create_top_level(Some(&mut delegate));
            } else {
                eprintln!(
                    "[vesper] window creation aborted: missing chrome views: {}",
                    missing_views.join(", ")
                );
            }
        }
    }
}

/// Same profile path the shell uses; duplicated call avoided by sharing
/// `shell::workspace_profile_path`. CEF returns the same context for the
/// same cache_path, and the shell caches its own handle later.
fn create_workspace_context(
    data_dir: &std::path::Path,
    workspace_id: &str,
) -> Option<cef::RequestContext> {
    let cache_path = shell::workspace_profile_path(data_dir, workspace_id);
    let _ = std::fs::create_dir_all(&cache_path);
    let settings = cef::RequestContextSettings {
        cache_path: CefString::from(cache_path.to_string_lossy().as_ref()),
        persist_session_cookies: 1,
        ..Default::default()
    };
    cef::request_context_create_context(Some(&settings), None)
}

wrap_app! {
    struct VesperApp {
        initial: InitialState,
    }

    impl App {
        fn on_before_command_line_processing(
            &self,
            _process_type: Option<&CefString>,
            command_line: Option<&mut CommandLine>,
        ) {
            let Some(cmd) = command_line else { return };
            // Conservative defaults: no forced GL backend, no GPU blocklist
            // override. Dark mode follows the Vesper theme so native
            // context menus and prefers-color-scheme match the chrome
            // (light menus/pages under a dark theme was a bug).
            let mut features = "WebUIDarkMode,OverlayScrollbar,TouchpadOverscrollHistoryNavigation,WaylandFractionalScaleV1"
                .to_string();
            if std::env::var_os("VESPER_GPU_TWEAKS").is_some() {
                features.push_str(",VaapiVideoDecoder");
                cmd.append_switch(Some(&CefString::from("enable-gpu-rasterization")));
            }
            cmd.append_switch_with_value(
                Some(&CefString::from("enable-features")),
                Some(&CefString::from(features.as_str())),
            );
            if self.initial.dark_mode {
                cmd.append_switch(Some(&CefString::from("force-dark-mode")));
            }
            #[cfg(target_os = "linux")]
            cmd.append_switch_with_value(
                Some(&CefString::from("ozone-platform-hint")),
                Some(&CefString::from("auto")),
            );
            // Unpacked extensions: every folder with a manifest.json in
            // <data_dir>/extensions is loaded at startup. CEF has no
            // Chrome Web Store install flow (no extension API in cef-rs),
            // so one-click store installs cannot work in any CEF browser;
            // unpacked loading is the supported route.
            let ext_dir = self.initial.data_dir.join("extensions");
            if let Ok(entries) = std::fs::read_dir(&ext_dir) {
                let mut paths: Vec<String> = entries
                    .flatten()
                    .map(|e| e.path())
                    .filter(|path| {
                        path.join("manifest.json").exists()
                            && !path.join(crate::extensions::DISABLED_MARKER).exists()
                    })
                    .map(|path| path.to_string_lossy().into_owned())
                    .collect();
                paths.sort();
                if !paths.is_empty() {
                    cmd.append_switch_with_value(
                        Some(&CefString::from("load-extension")),
                        Some(&CefString::from(paths.join(",").as_str())),
                    );
                }
            }
            if std::env::var_os("VESPER_SW_RENDER").is_some() {
                cmd.append_switch(Some(&CefString::from("disable-gpu")));
                cmd.append_switch(Some(&CefString::from("disable-gpu-compositing")));
            }
        }

        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            Some(VesperBrowserProcessHandler::new(self.initial.clone()))
        }
    }
}

pub fn run_cef_subprocess() -> Option<i32> {
    let _ = cef::api_hash(cef::sys::CEF_API_VERSION_LAST, 0);
    let args = Args::new();
    let mut app = VesperApp::new(InitialState::default());
    let sub_exit = execute_process(
        Some(args.as_main_args()),
        Some(&mut app),
        std::ptr::null_mut(),
    );
    if sub_exit >= 0 { Some(sub_exit) } else { None }
}

pub fn run_cef_browser(
    start_url: &str,
    privacy: PrivacyEngine,
    theme: Theme,
    state: BrowserState,
) -> i32 {
    let _ = cef::api_hash(cef::sys::CEF_API_VERSION_LAST, 0);
    let args = Args::new();

    let data_dir = ProjectDirs::from("org", "vesper", "Vesper")
        .map(|d| d.data_dir().to_path_buf())
        .unwrap_or_else(|| std::env::temp_dir().join("vesper-data"));
    let _ = std::fs::create_dir_all(&data_dir);
    migrate_legacy_profiles(&data_dir);
    let session_path = data_dir.join("session.json");

    let active_tab = state.active_tab().map(|tab| {
        let url = if start_url.is_empty() {
            tab.url.clone()
        } else {
            start_url.to_string()
        };
        (tab.id.clone(), state.active_workspace_id.clone(), url)
    });
    let initial = InitialState {
        active_tab,
        layout: state.layout.clone(),
        auto_hide: state.auto_hide.clone(),
        split: state.split_tab_ids.as_ref().and_then(|(a, b)| {
            let member = |tab_id: &str| {
                state.workspace_of_tab(tab_id).and_then(|ws| {
                    ws.tabs
                        .iter()
                        .find(|t| t.id == tab_id)
                        .map(|t| (t.id.clone(), ws.id.clone(), t.url.clone()))
                })
            };
            Some((member(a)?, member(b)?))
        }),
        data_dir: data_dir.clone(),
        // Match the palette ui/app.js renders for state.theme_mode so
        // window/content_panel/right+bottom frame strips/corner masks
        // match sidebar and topbar from the very first frame (instead of
        // picking up an unrelated zenith/colors.json background).
        frame_bg: parse_hex_argb(&Theme::palette(&state.theme_mode, &state.accent).background),
        dark_mode: state.theme_mode != "light",
    };

    let mut app = VesperApp::new(initial.clone());
    let sub_exit = execute_process(
        Some(args.as_main_args()),
        Some(&mut app),
        std::ptr::null_mut(),
    );
    if sub_exit >= 0 {
        return sub_exit;
    }

    // Core: IPC server (chrome UI + live-event application) on 7879, and
    // the UiCommand channel forwarded onto the CEF UI thread as tasks.
    let (cmd_tx, cmd_rx) = mpsc::channel::<UiCommand>();
    let ctx = Arc::new(AppContext::new(
        privacy,
        theme,
        state,
        Some(session_path),
        Some(cmd_tx),
        data_dir.clone(),
    ));
    std::thread::spawn(move || {
        if let Err(err) = ipc::serve(ctx, CHROME_PORT) {
            eprintln!("Vesper IPC server failed: {err}");
        }
    });
    std::thread::spawn(move || {
        while let Ok(cmd) = cmd_rx.recv() {
            let mut task = CommandTask::new(cmd);
            let _ = post_task(ThreadId::UI, Some(&mut task));
        }
    });

    // Dev mode: watch ui/ and reload the chrome views live on change.
    // Rust changes still need a rebuild + restart — this only covers
    // the HTML/CSS/JS chrome.
    if dev_reload::dev_mode_enabled() {
        dev_reload::spawn_dev_reload_watcher();
    }

    let root_cache = data_dir.join("cef_cache");
    let profile_cache = root_cache.join("default");
    let _ = std::fs::create_dir_all(&profile_cache);

    let settings = Settings {
        // Sandbox on by default. VESPER_NO_SANDBOX=1 is the escape hatch
        // for environments without unprivileged user namespaces (some
        // NixOS/hardened setups), where CEF otherwise fails to start.
        no_sandbox: if std::env::var_os("VESPER_NO_SANDBOX").is_some() {
            1
        } else {
            0
        },
        persist_session_cookies: 1,
        background_color: initial.frame_bg,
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

/// One-time migration: profiles used to live at cef_cache/profiles/<id>
/// (invalid under Chrome-runtime CEF, which needs direct children of
/// root_cache_path) and now live at cef_cache/space-<id>. Move the old
/// profile (cookies/logins) over so users are not signed out everywhere.
fn migrate_legacy_profiles(data_dir: &std::path::Path) {
    let legacy_root = data_dir.join("cef_cache").join("profiles");
    let Ok(entries) = std::fs::read_dir(&legacy_root) else {
        return;
    };
    for entry in entries.flatten() {
        let old = entry.path();
        if !old.is_dir() {
            continue;
        }
        let Some(name) = old.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let new = data_dir.join("cef_cache").join(format!("space-{name}"));
        let old_has_cookies =
            old.join("Network").join("Cookies").exists() || old.join("Cookies").exists();
        if !old_has_cookies {
            continue;
        }
        if new.exists() {
            // Keep the fresh profile aside rather than deleting it.
            let backup = data_dir
                .join("cef_cache")
                .join(format!("space-{name}.pre-migration"));
            if backup.exists() {
                continue;
            }
            if std::fs::rename(&new, &backup).is_err() {
                continue;
            }
        }
        let _ = std::fs::rename(&old, &new);
    }
}
