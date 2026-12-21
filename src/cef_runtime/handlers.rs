//! CEF client handlers. Each content client knows its tab_id +
//! workspace_id; chrome clients carry empty ids and never report page
//! events. Tab state mutations go to core via `ipc::send_live_event`.

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use cef::rc::Rc as _;
use cef::{
    BeforeDownloadCallback, Browser, BrowserSettings, Callback, CefString, Client, DictionaryValue,
    DisplayHandler, DownloadHandler, DownloadItem, DownloadItemCallback, Frame,
    ImplBeforeDownloadCallback, ImplBrowser, ImplClient, ImplDisplayHandler, ImplDownloadHandler,
    ImplDownloadItem, ImplFrame, ImplKeyboardHandler, ImplLifeSpanHandler, ImplLoadHandler,
    ImplRequest, ImplRequestHandler, ImplResourceRequestHandler, KeyEvent, KeyEventType,
    KeyboardHandler, LifeSpanHandler, LoadHandler, PopupFeatures, Request, RequestHandler,
    ResourceRequestHandler, ResourceType, ReturnValue, TransitionType, WindowInfo,
    WindowOpenDisposition, WrapClient, WrapDisplayHandler, WrapDownloadHandler,
    WrapKeyboardHandler, WrapLifeSpanHandler, WrapLoadHandler, WrapRequestHandler,
    WrapResourceRequestHandler, wrap_client, wrap_display_handler, wrap_download_handler,
    wrap_keyboard_handler, wrap_life_span_handler, wrap_load_handler, wrap_request_handler,
    wrap_resource_request_handler,
};
use directories::UserDirs;

use crate::ipc::{
    ADBLOCK_ENABLED, BLOCKED_COUNT, DOWNLOADS, DownloadEntry, HTTPS_ONLY_ENABLED, LiveEvent,
    STRIP_PARAMS_ENABLED, send_live_event, shared_privacy,
};
use crate::privacy::sanitize_with;

use super::commands;
use super::is_chrome_url;
use super::shell::with_shell;

// ---------------------------------------------------------------- client

wrap_client! {
    pub(crate) struct VesperClient {
        tab_id: String,
        workspace_id: String,
    }

    impl Client {
        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(VesperDisplayHandler::new(self.tab_id.clone()))
        }
        fn download_handler(&self) -> Option<DownloadHandler> {
            Some(VesperDownloadHandler::new())
        }
        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            Some(VesperKeyboardHandler::new())
        }
        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(VesperLifeSpanHandler::new(self.workspace_id.clone()))
        }
        fn load_handler(&self) -> Option<LoadHandler> {
            Some(VesperLoadHandler::new())
        }
        fn request_handler(&self) -> Option<RequestHandler> {
            Some(VesperRequestHandler::new())
        }
    }
}

// ---------------------------------------------------------------- display

wrap_display_handler! {
    struct VesperDisplayHandler {
        tab_id: String,
    }

    impl DisplayHandler {
        fn on_address_change(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            url: Option<&CefString>,
        ) {
            if self.tab_id.is_empty() {
                return;
            }
            if frame.map(|f| f.is_main() == 0).unwrap_or(true) {
                return;
            }
            let Some(url) = url.map(|u| u.to_string()) else { return };
            if url.is_empty() || is_chrome_url(&url) {
                return;
            }
            send_live_event(LiveEvent::UrlChanged {
                tab_id: self.tab_id.clone(),
                url,
            });
        }

        fn on_title_change(&self, browser: Option<&mut Browser>, title: Option<&CefString>) {
            if self.tab_id.is_empty() {
                return;
            }
            let url = browser
                .and_then(|b| b.main_frame())
                .map(|f| CefString::from(&f.url()).to_string())
                .unwrap_or_default();
            if url.is_empty() || is_chrome_url(&url) {
                return;
            }
            if let Some(title) = title.map(|t| t.to_string()) {
                send_live_event(LiveEvent::TitleChanged {
                    tab_id: self.tab_id.clone(),
                    title,
                });
            }
        }

        fn on_fullscreen_mode_change(
            &self,
            _browser: Option<&mut Browser>,
            fullscreen: ::std::os::raw::c_int,
        ) {
            // May fire synchronously from set_fullscreen while the shell
            // lock is held: post to the UI thread instead of locking here.
            commands::post_sync_fullscreen(fullscreen != 0);
        }
    }
}

// ---------------------------------------------------------------- lifespan

wrap_life_span_handler! {
    struct VesperLifeSpanHandler {
        workspace_id: String,
    }

    impl LifeSpanHandler {
        fn on_before_popup(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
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
            // Chrome UI popups, script popups without a gesture, and
            // ad/tracker popups are cancelled outright.
            if self.workspace_id.is_empty() || url.is_empty() || user_gesture == 0 {
                if user_gesture == 0 && !url.is_empty() {
                    BLOCKED_COUNT.fetch_add(1, Ordering::Relaxed);
                }
                return 1;
            }
            if ADBLOCK_ENABLED.load(Ordering::Relaxed)
                && let Some(engine) = shared_privacy()
                    && let Ok(engine) = engine.lock()
                        && engine.should_block_with_method(&url, &url, "document", "GET") {
                            BLOCKED_COUNT.fetch_add(1, Ordering::Relaxed);
                            return 1;
                        }
            // Real user popup (target=_blank, Ctrl+click, OAuth): core
            // creates a proper new tab; never hijack the current frame.
            send_live_event(LiveEvent::OpenTab {
                workspace_id: self.workspace_id.clone(),
                url,
            });
            1
        }
    }
}

// ---------------------------------------------------------------- privacy

fn map_resource_type(rt: ResourceType) -> &'static str {
    if rt == ResourceType::MAIN_FRAME {
        "document"
    } else if rt == ResourceType::SUB_FRAME {
        "subdocument"
    } else if rt == ResourceType::STYLESHEET {
        "stylesheet"
    } else if rt == ResourceType::SCRIPT {
        "script"
    } else if rt == ResourceType::IMAGE || rt == ResourceType::FAVICON {
        "image"
    } else if rt == ResourceType::FONT_RESOURCE {
        "font"
    } else if rt == ResourceType::XHR {
        "xmlhttprequest"
    } else if rt == ResourceType::MEDIA {
        "media"
    } else if rt == ResourceType::PING {
        "ping"
    } else if rt == ResourceType::WORKER
        || rt == ResourceType::SHARED_WORKER
        || rt == ResourceType::SERVICE_WORKER
    {
        "other"
    } else if rt == ResourceType::CSP_REPORT {
        "csp_report"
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
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _callback: Option<&mut Callback>,
        ) -> ReturnValue {
            let Some(req) = request else {
                return ReturnValue::CONTINUE;
            };
            let raw_url = CefString::from(&req.url()).to_string();
            if raw_url.is_empty() || is_chrome_url(&raw_url) {
                return ReturnValue::CONTINUE;
            }
            let resource_type = req.resource_type();
            let is_main_frame = resource_type == ResourceType::MAIN_FRAME;

            // Sanitize ONLY main-frame navigations. Subresource URLs stay
            // byte-identical (signed URLs, mixed content, etc.).
            let mut final_url = raw_url.clone();
            if is_main_frame
                && (raw_url.starts_with("http://") || raw_url.starts_with("https://"))
            {
                let https_only = HTTPS_ONLY_ENABLED.load(Ordering::Relaxed);
                let strip = STRIP_PARAMS_ENABLED.load(Ordering::Relaxed);
                if https_only || strip {
                    let sanitized = sanitize_with(&raw_url, https_only, strip);
                    if sanitized != raw_url {
                        req.set_url(Some(&CefString::from(sanitized.as_str())));
                        final_url = sanitized;
                    }
                }
            }

            if !ADBLOCK_ENABLED.load(Ordering::Relaxed) {
                return ReturnValue::CONTINUE;
            }
            // Source is the frame URL (first/third-party determination),
            // falling back to the request URL only when unknown.
            let frame_url = frame
                .map(|f| CefString::from(&f.url()).to_string())
                .unwrap_or_default();
            let source = if frame_url.is_empty() || is_chrome_url(&frame_url) {
                final_url.as_str()
            } else {
                frame_url.as_str()
            };
            let method = CefString::from(&req.method()).to_string();
            let method = if method.is_empty() { "GET" } else { method.as_str() };

            let blocked = shared_privacy()
                .and_then(|engine| engine.lock().ok().map(|e| {
                    e.should_block_with_method(
                        &final_url,
                        source,
                        map_resource_type(resource_type),
                        method,
                    )
                }))
                .unwrap_or(false);
            if blocked {
                BLOCKED_COUNT.fetch_add(1, Ordering::Relaxed);
                ReturnValue::CANCEL
            } else {
                ReturnValue::CONTINUE
            }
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

// ---------------------------------------------------------------- load / cosmetic

/// Floating scrollbar thumb only — no frame overlay, no global scrollbar
/// hiding (both cost paint time and can contribute to tearing).
const FLOAT_THUMB_JS: &str = r#"(() => {
  if (window.__vesperFloatThumbInit) return;
  window.__vesperFloatThumbInit = true;
  let thumb = null, hideTimer = null;
  const ensureThumb = () => {
    if (thumb && thumb.isConnected) return thumb;
    thumb = document.getElementById('vesper-float-thumb');
    if (!thumb && document.documentElement) {
      thumb = document.createElement('div');
      thumb.id = 'vesper-float-thumb';
      thumb.style.cssText = 'position:fixed;top:0;right:4px;width:6px;border-radius:999px;' +
        'background:rgba(128,128,140,0.45);pointer-events:none;z-index:2147483646;' +
        'opacity:0;transition:opacity 0.18s ease;';
      document.documentElement.appendChild(thumb);
    }
    return thumb;
  };
  const updateThumb = (show) => {
    const doc = document.documentElement;
    if (!doc) return;
    const el = ensureThumb();
    if (!el) return;
    const vh = window.innerHeight || doc.clientHeight;
    const sh = Math.max(doc.scrollHeight, document.body ? document.body.scrollHeight : 0);
    if (sh <= vh + 2) { el.style.opacity = '0'; return; }
    const trackPad = 6;
    const trackH = Math.max(0, vh - trackPad * 2);
    const thumbH = Math.max(28, Math.round((vh / sh) * trackH));
    const maxScroll = sh - vh;
    const scrollY = window.scrollY || doc.scrollTop || 0;
    const top = trackPad + Math.round((scrollY / maxScroll) * (trackH - thumbH));
    el.style.height = thumbH + 'px';
    el.style.transform = 'translateY(' + top + 'px)';
    if (show) {
      el.style.opacity = '1';
      clearTimeout(hideTimer);
      hideTimer = setTimeout(() => { el.style.opacity = '0'; }, 900);
    }
  };
  window.addEventListener('scroll', () => updateThumb(true), { passive: true });
  window.addEventListener('wheel', () => updateThumb(true), { passive: true });
  window.addEventListener('resize', () => updateThumb(false), { passive: true });
})();"#;

fn inject_page_styles(frame: &Frame, url: &str) {
    frame.execute_java_script(Some(&CefString::from(FLOAT_THUMB_JS)), None, 0);
    if !ADBLOCK_ENABLED.load(Ordering::Relaxed) {
        return;
    }
    // Real cosmetic filtering: element-hiding rules from the loaded
    // filter lists via adblock-rust, not hardcoded selectors.
    let css = shared_privacy()
        .and_then(|engine| engine.lock().ok().map(|e| e.cosmetic_css(url)))
        .unwrap_or_default();
    if css.is_empty() {
        return;
    }
    let Ok(css_json) = serde_json::to_string(&css) else {
        return;
    };
    let js = format!(
        "(() => {{ let st = document.getElementById('vesper-cosmetic'); \
         if (!st) {{ st = document.createElement('style'); st.id = 'vesper-cosmetic'; \
         (document.head || document.documentElement).appendChild(st); }} \
         st.textContent = {css_json}; }})();"
    );
    frame.execute_java_script(Some(&CefString::from(js.as_str())), None, 0);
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
            let Some(frame) = frame else { return };
            if frame.is_main() == 0 {
                return;
            }
            let url = CefString::from(&frame.url()).to_string();
            if url.is_empty() || is_chrome_url(&url) {
                return;
            }
            inject_page_styles(frame, &url);
        }

        fn on_load_end(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _http_status_code: ::std::os::raw::c_int,
        ) {
            let Some(frame) = frame else { return };
            if frame.is_main() == 0 {
                return;
            }
            let url = CefString::from(&frame.url()).to_string();
            if url.is_empty() || is_chrome_url(&url) {
                return;
            }
            inject_page_styles(frame, &url);
        }
    }
}

// ---------------------------------------------------------------- downloads

/// Basename only, no separators/control chars/leading dots.
fn sanitize_file_name(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = base
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*'))
        .collect();
    let cleaned = cleaned.trim().trim_start_matches('.').trim().to_string();
    if cleaned.is_empty() {
        "download".to_string()
    } else {
        cleaned.chars().take(200).collect()
    }
}

/// Never overwrite: "name.ext", "name (1).ext", ...
fn uniquify(dir: &std::path::Path, name: &str) -> PathBuf {
    let candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let path = std::path::Path::new(name);
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| name.to_string());
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    for n in 1..1000 {
        let candidate = dir.join(format!("{stem} ({n}){ext}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(format!("{stem} ({}){ext}", std::process::id()))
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
            let name = sanitize_file_name(
                &suggested_name.map(|s| s.to_string()).unwrap_or_default(),
            );
            let dir = UserDirs::new()
                .and_then(|u| u.download_dir().map(|p| p.to_path_buf()))
                .unwrap_or_else(std::env::temp_dir);
            let _ = std::fs::create_dir_all(&dir);
            let full_path = uniquify(&dir, &name);
            let file_name = full_path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or(name);
            if let Ok(mut list) = DOWNLOADS.lock() {
                list.insert(
                    0,
                    DownloadEntry {
                        file_name,
                        percent: 0,
                        complete: false,
                        path: full_path.to_string_lossy().into_owned(),
                    },
                );
                list.truncate(20);
            }
            if let Some(cb) = callback {
                cb.cont(
                    Some(&CefString::from(full_path.to_string_lossy().as_ref())),
                    0,
                );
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
            let path = CefString::from(&item.full_path()).to_string();
            let name = sanitize_file_name(
                &CefString::from(&item.suggested_file_name()).to_string(),
            );
            let pct = item.percent_complete();
            let complete = item.is_complete() != 0;
            if let Ok(mut list) = DOWNLOADS.lock() {
                if let Some(existing) = list
                    .iter_mut()
                    .find(|d| (!path.is_empty() && d.path == path) || d.file_name == name)
                {
                    existing.percent = pct;
                    existing.complete = complete;
                    if !path.is_empty() {
                        existing.path = path;
                    }
                } else {
                    list.insert(
                        0,
                        DownloadEntry {
                            file_name: name,
                            percent: pct,
                            complete,
                            path,
                        },
                    );
                    list.truncate(20);
                }
            }
        }
    }
}

// ---------------------------------------------------------------- keyboard

fn shortcut(action: &str) -> ::std::os::raw::c_int {
    send_live_event(LiveEvent::Shortcut(action.to_string()));
    1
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
            // Never swallow Super/Meta keybinds meant for the WM.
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

            // Tab-state shortcuts: core owns the state, CEF just reports.
            if ctrl && key == 0x54 {
                // Ctrl+T new tab, Ctrl+Shift+T reopen closed
                return shortcut(if shift { "reopen-tab" } else { "new-tab" });
            }
            if ctrl && key == 0x57 {
                return shortcut("close-tab"); // Ctrl+W
            }
            if ctrl && key == 0x09 {
                return shortcut(if shift { "cycle-prev" } else { "cycle-next" });
            }
            if ctrl && (0x31..=0x39).contains(&key) {
                return shortcut(&format!("index-{}", key - 0x31)); // Ctrl+1..9
            }
            if ctrl && key == 0x42 {
                return shortcut("toggle-collapsed"); // Ctrl+B
            }
            if ctrl && key == 0xDC {
                return shortcut("toggle-split"); // Ctrl+\
            }

            // Direct local actions.
            if alt && key == 0x25 {
                with_shell(|s| commands::nav_action(s, "back"));
                return 1;
            }
            if alt && key == 0x27 {
                with_shell(|s| commands::nav_action(s, "forward"));
                return 1;
            }
            if key == 0x1B {
                // Esc exits window fullscreen; let the page see it too so
                // element fullscreen exits as well.
                with_shell(|s| {
                    if s.fullscreen {
                        commands::set_fullscreen(s, false);
                    }
                });
                return 0;
            }
            if key == 0x7A {
                // F11
                with_shell(|s| {
                    let next = !s.fullscreen;
                    commands::set_fullscreen(s, next);
                });
                return 1;
            }
            if ctrl && (key == 0xBB || key == 0x6B) {
                with_shell(|s| commands::zoom_active(s, 0.5));
                return 1;
            }
            if ctrl && (key == 0xBD || key == 0x6D) {
                with_shell(|s| commands::zoom_active(s, -0.5));
                return 1;
            }
            if ctrl && key == 0x30 {
                with_shell(|s| commands::zoom_active(s, 0.0));
                return 1;
            }
            if ctrl && key == 0x46 {
                with_shell(commands::open_find_bar);
                return 1;
            }
            if (ctrl && key == 0x52) || key == 0x74 {
                // Ctrl+R or F5 (explicit parens: the old precedence bug)
                with_shell(|s| commands::nav_action(s, "reload"));
                return 1;
            }
            if ctrl && key == 0x4C && !shift {
                with_shell(commands::focus_search_bar);
                return 1;
            }
            0
        }
    }
}
