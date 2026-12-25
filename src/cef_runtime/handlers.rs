//! CEF client handlers. Each content client knows its tab_id +
//! workspace_id; chrome clients carry empty ids and never report page
//! events. Tab state mutations go to core via `ipc::send_live_event`.

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use cef::rc::Rc as _;
use cef::{
    BeforeDownloadCallback, Browser, BrowserSettings, Callback, CefString, Client,
    ContextMenuHandler, ContextMenuMediaType, ContextMenuParams, DictionaryValue, DisplayHandler,
    DownloadHandler, DownloadItem, DownloadItemCallback, Errorcode, EventFlags, FindHandler,
    FocusHandler, Frame, ImplBeforeDownloadCallback, ImplBrowser, ImplBrowserHost, ImplClient,
    ImplContextMenuHandler, ImplContextMenuParams, ImplDisplayHandler, ImplDownloadHandler,
    ImplDownloadItem, ImplFindHandler, ImplFocusHandler, ImplFrame, ImplKeyboardHandler,
    ImplLifeSpanHandler, ImplLoadHandler, ImplMediaAccessCallback, ImplMenuModel,
    ImplPermissionHandler, ImplPermissionPromptCallback, ImplRequest, ImplRequestHandler,
    ImplResourceRequestHandler, KeyEvent, KeyEventType, KeyboardHandler, LifeSpanHandler,
    LoadHandler, MediaAccessCallback, MenuId, MenuModel, PermissionHandler,
    PermissionPromptCallback, PermissionRequestResult, Point, PopupFeatures, Request,
    RequestHandler, ResourceRequestHandler, ResourceType, ReturnValue, TransitionType, WindowInfo,
    WindowOpenDisposition, WrapClient, WrapContextMenuHandler, WrapDisplayHandler,
    WrapDownloadHandler, WrapFindHandler, WrapFocusHandler, WrapKeyboardHandler,
    WrapLifeSpanHandler, WrapLoadHandler, WrapPermissionHandler, WrapRequestHandler,
    WrapResourceRequestHandler, wrap_client, wrap_context_menu_handler, wrap_display_handler,
    wrap_download_handler, wrap_find_handler, wrap_focus_handler, wrap_keyboard_handler,
    wrap_life_span_handler, wrap_load_handler, wrap_permission_handler, wrap_request_handler,
    wrap_resource_request_handler,
};
use directories::UserDirs;

use crate::ipc::{
    ADBLOCK_ENABLED, BLOCKED_COUNT, DOWNLOADS, DownloadEntry, FIND_RESULTS, HTTPS_ONLY_ENABLED,
    LiveEvent, PENDING_PERMISSION, STRIP_PARAMS_ENABLED, permission_decision, send_live_event,
    shared_privacy, site_allowlisted,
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
            Some(VesperLoadHandler::new(self.tab_id.clone()))
        }
        fn request_handler(&self) -> Option<RequestHandler> {
            Some(VesperRequestHandler::new())
        }
        fn focus_handler(&self) -> Option<FocusHandler> {
            Some(VesperFocusHandler::new(self.tab_id.clone()))
        }
        fn find_handler(&self) -> Option<FindHandler> {
            Some(VesperFindHandler::new(self.tab_id.clone()))
        }
        fn permission_handler(&self) -> Option<PermissionHandler> {
            Some(VesperPermissionHandler::new())
        }
        fn context_menu_handler(&self) -> Option<ContextMenuHandler> {
            Some(VesperContextMenuHandler::new(
                self.tab_id.clone(),
                self.workspace_id.clone(),
            ))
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
            // uBlock-style per-site toggle: allowlisted sites load
            // everything (frame URL checked again below via source).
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
            if site_allowlisted(source) {
                return ReturnValue::CONTINUE;
            }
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
        fn on_before_browse(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            user_gesture: ::std::os::raw::c_int,
            _is_redirect: ::std::os::raw::c_int,
        ) -> ::std::os::raw::c_int {
            // vesper://install-extension/<id> from the Web Store banner:
            // install into Vesper itself, never hand off to Chromium.
            // This is a privileged action: a bare navigation (redirect,
            // iframe, deceptive link) must never install anything
            // silently. Require a real user gesture, a well-formed
            // Web Store id, and an explicit confirmation in the chrome
            // UI (see `ipc::request_extension_install`) before
            // anything is downloaded.
            if let Some(req) = request {
                let url = CefString::from(&req.url()).to_string();
                if let Some(id) = url.strip_prefix("vesper://install-extension/") {
                    let id = id.trim_matches('/').to_string();
                    if user_gesture != 0
                        && crate::extensions::is_valid_extension_id(&id)
                    {
                        crate::ipc::request_extension_install(id);
                    }
                    return 1;
                }
            }
            0
        }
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

/// Zen/Firefox scrollbar: native Chromium scrollbar hidden on the main
/// scroller, replaced by a thin floating rounded thumb that fades out;
/// inner scroll containers get thin rounded thumbs, transparent tracks,
/// no buttons — never the thick grey Chromium bar.
const FLOAT_THUMB_JS: &str = r#"(() => {
  if (window.__vesperFloatThumbInit) return;
  window.__vesperFloatThumbInit = true;
  const style = document.createElement('style');
  style.id = 'vesper-scrollbar';
  style.textContent =
    'html { scrollbar-width: none !important; }' +
    'html::-webkit-scrollbar, body::-webkit-scrollbar { width: 0 !important; height: 0 !important; display: none !important; }' +
    '*::-webkit-scrollbar { width: 7px; height: 7px; background: transparent; }' +
    '*::-webkit-scrollbar-track, *::-webkit-scrollbar-corner { background: transparent; }' +
    '*::-webkit-scrollbar-button { display: none; width: 0; height: 0; }' +
    '*::-webkit-scrollbar-thumb { background: rgba(150,150,160,0.55); border-radius: 999px;' +
    ' border: 1px solid transparent; background-clip: padding-box; min-height: 40px; }' +
    '*::-webkit-scrollbar-thumb:hover { background: rgba(170,170,180,0.8);' +
    ' border: 1px solid transparent; background-clip: padding-box; }';
  (document.head || document.documentElement).appendChild(style);
  let thumb = null, hideTimer = null;
  const ensureThumb = () => {
    if (thumb && thumb.isConnected) return thumb;
    thumb = document.getElementById('vesper-float-thumb');
    if (!thumb && document.documentElement) {
      thumb = document.createElement('div');
      thumb.id = 'vesper-float-thumb';
      thumb.style.cssText = 'position:fixed;top:0;right:3px;width:6px;border-radius:999px;' +
        'background:rgba(150,150,160,0.65);pointer-events:none;z-index:2147483646;' +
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
  setInterval(() => {
    if (!document.getElementById('vesper-scrollbar')) {
      (document.head || document.documentElement).appendChild(style);
    }
  }, 2000);
  window.addEventListener('scroll', () => updateThumb(true), { passive: true });
  window.addEventListener('wheel', () => updateThumb(true), { passive: true });
  window.addEventListener('resize', () => updateThumb(false), { passive: true });
})();"#;

const WEBSTORE_JS: &str = r#"(() => {
  if (window.__vesperWebStore) return;
  const m = location.pathname.match(/\/detail\/[^/]+\/([a-p]{32})/);
  if (!m) return;
  window.__vesperWebStore = true;
  const id = m[1];
  const bar = document.createElement('div');
  bar.style.cssText = 'position:fixed;left:50%;transform:translateX(-50%);bottom:22px;z-index:2147483647;' +
    'background:#10151a;color:#f2f5f3;border:1px solid rgba(255,255,255,0.16);border-radius:14px;' +
    'padding:12px 16px;display:flex;gap:14px;align-items:center;font:14px system-ui;box-shadow:0 12px 40px rgba(0,0,0,0.45)';
  const label = document.createElement('span');
  label.textContent = 'Install this extension in Vesper';
  const btn = document.createElement('button');
  btn.textContent = 'Install in Vesper';
  btn.style.cssText = 'background:#8fd0a8;color:#0c0f10;border:0;border-radius:9px;padding:8px 14px;font-weight:600;cursor:pointer';
  btn.onclick = () => { btn.textContent = 'Installing... restart Vesper to activate'; location.href = 'vesper://install-extension/' + id; };
  const close = document.createElement('button');
  close.textContent = 'Dismiss';
  close.style.cssText = 'background:transparent;color:#9aa7a0;border:0;cursor:pointer';
  close.onclick = () => bar.remove();
  bar.append(label, btn, close);
  document.body.appendChild(bar);
  // Stop the store's own install button handing off to system Chromium.
  document.addEventListener('click', (e) => {
    const t = e.target.closest('button');
    if (t && /add to chrome|install/i.test(t.textContent || '') && t !== btn) {
      e.preventDefault(); e.stopPropagation();
      location.href = 'vesper://install-extension/' + id;
    }
  }, true);
})();"#;

fn inject_page_styles(frame: &Frame, url: &str) {
    frame.execute_java_script(Some(&CefString::from(FLOAT_THUMB_JS)), None, 0);
    if url.contains("chromewebstore.google.com") || url.contains("chrome.google.com/webstore") {
        frame.execute_java_script(Some(&CefString::from(WEBSTORE_JS)), None, 0);
    }
    if !ADBLOCK_ENABLED.load(Ordering::Relaxed) || site_allowlisted(url) {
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
    struct VesperLoadHandler {
        tab_id: String,
    }

    impl LoadHandler {
        fn on_loading_state_change(
            &self,
            _browser: Option<&mut Browser>,
            is_loading: ::std::os::raw::c_int,
            _can_go_back: ::std::os::raw::c_int,
            _can_go_forward: ::std::os::raw::c_int,
        ) {
            if self.tab_id.is_empty() {
                return;
            }
            send_live_event(LiveEvent::LoadingChanged {
                tab_id: self.tab_id.clone(),
                loading: is_loading != 0,
            });
        }

        fn on_load_start(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _transition_type: TransitionType,
        ) {
            let Some(frame) = frame else { return };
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
            let url = CefString::from(&frame.url()).to_string();
            if url.is_empty() || is_chrome_url(&url) {
                return;
            }
            inject_page_styles(frame, &url);
        }

        fn on_load_error(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            error_code: Errorcode,
            error_text: Option<&CefString>,
            failed_url: Option<&CefString>,
        ) {
            let Some(frame) = frame else { return };
            if frame.is_main() == 0 || self.tab_id.is_empty() {
                return;
            }
            let code = error_code.get_raw();
            // -3 = aborted (user navigation / our own redirects): not an error.
            if code == -3 {
                return;
            }
            let url = failed_url.map(|u| u.to_string()).unwrap_or_default();
            if url.is_empty() || url.starts_with("data:") || is_chrome_url(&url) {
                return;
            }
            let text = error_text.map(|t| t.to_string()).unwrap_or_default();
            let esc = |v: &str| {
                v.replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;")
                    .replace('"', "&quot;")
                    .replace('\'', "&#39;")
            };
            let (title, hint) = match code {
                -105 | -106 => (
                    "This site can't be reached",
                    "Check the address, or your internet connection.",
                ),
                -107 | -212..=-200 => (
                    "Your connection is not private",
                    "The site's certificate could not be verified.",
                ),
                -102 => ("Connection refused", "The site refused the connection."),
                -118 => ("Connection timed out", "The site took too long to respond."),
                _ => ("This page couldn't load", "Something went wrong loading this page."),
            };
            let html = format!(
                "<!doctype html><html><head><meta charset='utf-8'><title>{title}</title>                 <style>body{{background:#0c0f10;color:#e8ecea;font-family:system-ui,sans-serif;                 display:grid;place-items:center;min-height:100vh;margin:0}}                 main{{max-width:520px;padding:32px}}                 h1{{font-size:26px;margin:0 0 10px}}p{{color:#9aa5a0;line-height:1.55}}                 code{{color:#8fd0a8;word-break:break-all}}                 a{{display:inline-block;margin-top:18px;background:#8fd0a8;color:#0c0f10;                 padding:10px 18px;border-radius:10px;text-decoration:none;font-weight:600}}                 small{{display:block;margin-top:16px;color:#5f6a66}}</style></head>                 <body><main><h1>{title}</h1><p>{hint}</p><p><code>{}</code></p>                 <a href='{}'>Try again</a><small>{} ({code})</small></main></body></html>",
                esc(&url),
                esc(&url),
                esc(&text),
            );
            let encoded = html
                .bytes()
                .map(|b| match b {
                    b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                        (b as char).to_string()
                    }
                    _ => format!("%{b:02X}"),
                })
                .collect::<String>();
            frame.load_url(Some(&CefString::from(
                format!("data:text/html;charset=utf-8,{encoded}").as_str(),
            )));
        }
    }
}

// ---------------------------------------------------------------- focus

wrap_focus_handler! {
    struct VesperFocusHandler {
        tab_id: String,
    }

    impl FocusHandler {
        fn on_got_focus(&self, _browser: Option<&mut Browser>) {
            // Clicking page content closes floating menu/suggestions/
            // drawer (outside-click). Chrome views have empty tab_id.
            if !self.tab_id.is_empty() {
                commands::post_close_overlays();
            }
        }
    }
}

// ---------------------------------------------------------------- find

wrap_find_handler! {
    struct VesperFindHandler {
        tab_id: String,
    }

    impl FindHandler {
        fn on_find_result(
            &self,
            _browser: Option<&mut Browser>,
            _identifier: ::std::os::raw::c_int,
            count: ::std::os::raw::c_int,
            _selection_rect: Option<&cef::Rect>,
            active_match_ordinal: ::std::os::raw::c_int,
            _final_update: ::std::os::raw::c_int,
        ) {
            // Per-tab results: the chrome shows the counts for the tab
            // being viewed, not whichever tab searched last.
            if let Ok(mut results) = FIND_RESULTS.lock() {
                results.insert(self.tab_id.clone(), (count, active_match_ordinal));
            }
        }
    }
}

// ---------------------------------------------------------------- permissions

/// The one pending permission callback (media or generic prompt).
pub(crate) enum PendingCallback {
    Media(MediaAccessCallback, u32),
    Prompt(PermissionPromptCallback),
}
// SAFETY: only touched on the CEF UI thread via command tasks.
unsafe impl Send for PendingCallback {}

/// A prompt queue for site permissions: the chrome shows one banner at a
/// time, but a second prompt arriving while one is pending must wait its
/// turn instead of silently denying the first (the old single-slot
/// behaviour). The queue is generic over the payload so the discipline
/// (offer / advance / cap) is unit-testable without a CEF callback.
pub(crate) const MAX_QUEUED_PROMPTS: usize = 8;

pub(crate) enum OfferOutcome {
    /// Shown immediately (the banner slot was free).
    Installed,
    /// Waiting behind the current prompt.
    Queued,
    /// Queue full: the caller must deny the prompt right away.
    Denied,
}

pub(crate) struct PromptQueue<T> {
    current: Option<(String, String, T)>,
    queued: std::collections::VecDeque<(String, String, T)>,
}

impl<T> PromptQueue<T> {
    pub(crate) const fn new() -> Self {
        Self {
            current: None,
            queued: std::collections::VecDeque::new(),
        }
    }

    /// Offer a prompt. Returns the outcome plus the payload back only
    /// when it was denied (queue full) so the caller can deny it.
    pub(crate) fn offer(
        &mut self,
        origin: String,
        label: String,
        payload: T,
    ) -> (OfferOutcome, Option<T>) {
        if self.current.is_none() {
            self.current = Some((origin, label, payload));
            (OfferOutcome::Installed, None)
        } else if self.queued.len() < MAX_QUEUED_PROMPTS {
            self.queued.push_back((origin, label, payload));
            (OfferOutcome::Queued, None)
        } else {
            (OfferOutcome::Denied, Some(payload))
        }
    }

    /// Resolve the current prompt and advance the next queued one into
    /// the banner slot. Returns the resolved prompt's payload, if any.
    pub(crate) fn resolve_current(&mut self) -> Option<T> {
        let (_, _, payload) = self.current.take()?;
        self.current = self.queued.pop_front();
        Some(payload)
    }

    pub(crate) fn current(&self) -> Option<(&str, &str)> {
        self.current
            .as_ref()
            .map(|(origin, label, _)| (origin.as_str(), label.as_str()))
    }
}

pub(crate) static PERMISSION_QUEUE: std::sync::Mutex<PromptQueue<PendingCallback>> =
    std::sync::Mutex::new(PromptQueue::new());

fn deny_callback(callback: PendingCallback) {
    match callback {
        PendingCallback::Media(cb, _) => cb.cont(0),
        PendingCallback::Prompt(cb) => cb.cont(PermissionRequestResult::DENY),
    }
}

/// Offer a new prompt to the queue: shown at once if the banner slot is
/// free, queued behind the current prompt otherwise, denied right away
/// if the queue is full (fail closed, never strand a callback).
fn install_permission_prompt(origin: String, label: String, callback: PendingCallback) {
    let Ok(mut queue) = PERMISSION_QUEUE.lock() else {
        // Lock poisoned: fail closed rather than strand the request.
        deny_callback(callback);
        return;
    };
    let (outcome, denied) = queue.offer(origin.clone(), label.clone(), callback);
    match outcome {
        OfferOutcome::Installed => {
            if let Ok(mut pending) = PENDING_PERMISSION.lock() {
                *pending = Some((origin, label));
            }
        }
        OfferOutcome::Queued => {}
        OfferOutcome::Denied => {
            // The offer handed the callback back; deny it now instead of
            // dropping it unanswered (the requester must never hang).
            if let Some(callback) = denied {
                deny_callback(callback);
            }
        }
    }
}

/// Label for a media-access request (cef_media_access_permission_types_t):
/// DEVICE_AUDIO_CAPTURE = 1<<0, DEVICE_VIDEO_CAPTURE = 1<<1,
/// DESKTOP_AUDIO_CAPTURE = 1<<2, DESKTOP_VIDEO_CAPTURE = 1<<3. The old
/// code read these bits through the generic-permission table, so a
/// camera request was labelled "pan/tilt/zoom" and a desktop-capture
/// request "location".
fn media_permission_label(bits: u32) -> String {
    let mut parts = Vec::new();
    if bits & (1 << 0) != 0 {
        parts.push("microphone");
    }
    if bits & (1 << 1) != 0 {
        parts.push("camera");
    }
    if bits & (1 << 2) != 0 {
        // "system audio" reads better in the banner ("wants to use your
        // system audio") than the CEF constant name "desktop audio".
        parts.push("system audio");
    }
    if bits & (1 << 3) != 0 {
        // "screen" reads better than "desktop video" ("wants to use your
        // screen") and is accurate: CEF captures the whole screen (see
        // the screen-share note in the audit — there is no source picker
        // in Alloy mode, so a capture is always the entire screen).
        parts.push("screen");
    }
    if parts.is_empty() {
        "device access".to_string()
    } else {
        parts.join(" and ")
    }
}

/// Label for a generic permission prompt (cef_permission_request_types_t,
/// vendored in the cef-dll-sys headers). Labels are noun phrases that read
/// naturally after "your" in the banner ("wants to use your location").
/// The old code only decoded bits 0-6 of this table, so a geolocation
/// prompt (bit 8) fell through to the nonsense "a device permission".
fn permission_prompt_label(bits: u32) -> String {
    const LABELS: &[(u32, &str)] = &[
        (0, "augmented reality"),
        (1, "camera pan/tilt/zoom"),
        (2, "camera"),
        (3, "captured surface control"),
        (4, "clipboard"),
        (5, "top-level storage access"),
        (6, "disk quota"),
        (7, "local fonts"),
        (8, "location"),
        (9, "hand tracking"),
        (10, "identity provider"),
        (11, "idle detection"),
        (12, "microphone"),
        (13, "MIDI"),
        (14, "multiple downloads"),
        (15, "notifications"),
        (16, "keyboard lock"),
        (17, "pointer lock"),
        (18, "protected media identifier"),
        (19, "protocol handler registration"),
        (20, "storage access"),
        (21, "virtual reality"),
        (22, "web app installation"),
        (23, "window management"),
        (24, "file system access"),
        (25, "local network access"),
        (26, "local network"),
        (27, "loopback network"),
        (28, "sensors"),
        (29, "ambient login"),
    ];
    let parts: Vec<&str> = LABELS
        .iter()
        .filter(|(bit, _)| bits & (1 << bit) != 0)
        .map(|(_, label)| *label)
        .collect();
    if parts.is_empty() {
        "device access".to_string()
    } else {
        parts.join(" and ")
    }
}

wrap_permission_handler! {
    struct VesperPermissionHandler {}

    impl PermissionHandler {
        fn on_request_media_access_permission(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut MediaAccessCallback>,
        ) -> ::std::os::raw::c_int {
            let Some(callback) = callback else { return 0 };
            let origin = requesting_origin.map(|o| o.to_string()).unwrap_or_default();
            let label = media_permission_label(requested_permissions);
            if let Some(allow) = permission_decision(&origin, &label) {
                callback.cont(if allow { requested_permissions } else { 0 });
                return 1;
            }
            install_permission_prompt(
                origin,
                label,
                PendingCallback::Media(callback.clone(), requested_permissions),
            );
            1
        }

        fn on_show_permission_prompt(
            &self,
            _browser: Option<&mut Browser>,
            _prompt_id: u64,
            requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut PermissionPromptCallback>,
        ) -> ::std::os::raw::c_int {
            let Some(callback) = callback else { return 0 };
            let origin = requesting_origin.map(|o| o.to_string()).unwrap_or_default();
            let label = permission_prompt_label(requested_permissions);
            if let Some(allow) = permission_decision(&origin, &label) {
                callback.cont(if allow {
                    PermissionRequestResult::ACCEPT
                } else {
                    PermissionRequestResult::DENY
                });
                return 1;
            }
            install_permission_prompt(origin, label, PendingCallback::Prompt(callback.clone()));
            1
        }
    }
}

/// Resolve the pending permission prompt from the chrome UI decision,
/// then advance the next queued prompt (if any) into the banner slot.
pub(crate) fn resolve_permission(allow: bool) {
    let (resolved, next) = PERMISSION_QUEUE
        .lock()
        .map(|mut queue| {
            let resolved = queue.resolve_current();
            let next = queue
                .current()
                .map(|(origin, label)| (origin.to_string(), label.to_string()));
            (resolved, next)
        })
        .unwrap_or((None, None));
    match resolved {
        Some(PendingCallback::Media(cb, bits)) => {
            cb.cont(if allow { bits } else { 0 });
        }
        Some(PendingCallback::Prompt(cb)) => {
            cb.cont(if allow {
                PermissionRequestResult::ACCEPT
            } else {
                PermissionRequestResult::DENY
            });
        }
        None => {}
    }
    // Show the next queued prompt in the banner, or clear it when the
    // queue is empty. (/api/permission already took the resolved
    // prompt's (origin, label) for the remembered decision.)
    if let Ok(mut pending) = PENDING_PERMISSION.lock() {
        *pending = next;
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
            // Percent 100 means every byte arrived even if CEF never
            // fires a final completion update; without this the shelf
            // sat at "Downloading … · 100%" forever.
            let complete = item.is_complete() != 0 || pct >= 100;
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
            if ctrl && key == 0x57 && !shift {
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
            if ctrl && key == 0x4E {
                return shortcut(if shift { "private-tab" } else { "new-tab" });
            }
            if ctrl && shift && key == 0x41 {
                return shortcut("tab-search"); // Ctrl+Shift+A
            }
            if ctrl && key == 0x44 {
                return shortcut("bookmark"); // Ctrl+D
            }
            if ctrl && key == 0x48 {
                return shortcut("open-history"); // Ctrl+H
            }
            if ctrl && key == 0x4A && !shift {
                return shortcut("open-downloads"); // Ctrl+J
            }
            if ctrl && key == 0x21 {
                return shortcut("cycle-prev"); // Ctrl+PgUp
            }
            if ctrl && key == 0x22 {
                return shortcut("cycle-next"); // Ctrl+PgDn
            }
            if ctrl && (key == 0x45 || key == 0x4B) {
                with_shell(|s| commands::focus_search_bar(s, true)); // Ctrl+E/K
                return 1;
            }
            if alt && key == 0x44 {
                // Alt+D: caret at the end, nothing selected.
                with_shell(|s| commands::focus_search_bar(s, false));
                return 1;
            }
            if ctrl && key == 0x47 {
                // Ctrl+G find next, Ctrl+Shift+G find previous
                with_shell(|s| commands::find_step(s, !shift));
                return 1;
            }
            if key == 0x72 {
                // F3 / Shift+F3
                with_shell(|s| commands::find_step(s, !shift));
                return 1;
            }
            if ctrl && key == 0x50 {
                with_shell(commands::print_active); // Ctrl+P
                return 1;
            }
            if ctrl && key == 0x53 {
                with_shell(commands::save_active); // Ctrl+S
                return 1;
            }
            if ctrl && key == 0x55 {
                with_shell(commands::view_source_active); // Ctrl+U
                return 1;
            }
            if (ctrl && shift && (key == 0x49 || key == 0x4A)) || key == 0x7B {
                with_shell(commands::devtools_active); // Ctrl+Shift+I/J, F12
                return 1;
            }
            if ctrl && shift && key == 0x57 {
                with_shell(commands::close_window); // Ctrl+Shift+W
                return 1;
            }
            if ctrl && key == 0x51 {
                with_shell(commands::close_window); // Ctrl+Q
                return 1;
            }
            if alt && key == 0x50 {
                with_shell(commands::pip_active); // Alt+P picture-in-picture
                return 1;
            }
            if alt && key == 0x24 {
                return shortcut("new-tab"); // Alt+Home
            }
            if key == 0x1B {
                commands::post_close_overlays();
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
                // Ctrl+L: focus the address bar with everything selected.
                with_shell(|s| commands::focus_search_bar(s, true));
                return 1;
            }
            0
        }
    }
}

// ---------------------------------------------------------------- context menu

// Custom command ids offset from MENU_ID_USER_FIRST (26500). We implement
// every item ourselves instead of relying on CEF's default handling of
// the standard ids, so behaviour is identical in alloy chrome/content.
const MENU_BACK: i32 = 0;
const MENU_FORWARD: i32 = 1;
const MENU_RELOAD: i32 = 2;
const MENU_OPEN_LINK: i32 = 3;
const MENU_COPY_LINK: i32 = 4;
const MENU_OPEN_IMAGE: i32 = 5;
const MENU_COPY_IMAGE: i32 = 6;
const MENU_CUT: i32 = 7;
const MENU_COPY: i32 = 8;
const MENU_PASTE: i32 = 9;
const MENU_SELECT_ALL: i32 = 10;
const MENU_NEW_TAB: i32 = 11;
const MENU_TOGGLE_SPLIT: i32 = 12;
const MENU_TOGGLE_COLLAPSED: i32 = 13;
const MENU_SETTINGS: i32 = 14;
const MENU_VIEW_SOURCE: i32 = 15;
const MENU_INSPECT: i32 = 16;

fn menu_id(offset: i32) -> i32 {
    MenuId::USER_FIRST.get_raw() as i32 + offset
}

fn add_item(model: &MenuModel, offset: i32, label: &str, enabled: bool) {
    model.add_item(menu_id(offset), Some(&CefString::from(label)));
    if !enabled {
        model.set_enabled(menu_id(offset), 0);
    }
}

/// No clipboard API in cef-rs bindings: copy via a temporary textarea +
/// execCommand, which works on http pages too (navigator.clipboard
/// needs a secure context). JSON-escaped so URLs can't break out.
fn copy_text(frame: &Frame, text: &str) {
    let Ok(json) = serde_json::to_string(text) else {
        return;
    };
    let js = format!(
        "(() => {{ const ta = document.createElement('textarea'); \
         ta.value = {json}; ta.style.position = 'fixed'; ta.style.opacity = '0'; \
         document.body.appendChild(ta); ta.select(); \
         try {{ document.execCommand('copy'); }} catch (e) {{}} \
         ta.remove(); }})();"
    );
    frame.execute_java_script(Some(&CefString::from(js.as_str())), None, 0);
}

wrap_context_menu_handler! {
    struct VesperContextMenuHandler {
        tab_id: String,
        workspace_id: String,
    }

    impl ContextMenuHandler {
        fn on_before_context_menu(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            params: Option<&mut ContextMenuParams>,
            model: Option<&mut MenuModel>,
        ) {
            let (Some(params), Some(model)) = (params, model) else {
                return;
            };
            model.clear();
            let is_chrome = self.tab_id.is_empty();
            let link_url = CefString::from(&params.link_url()).to_string();
            let source_url = CefString::from(&params.source_url()).to_string();
            let selection = CefString::from(&params.selection_text()).to_string();
            let editable = params.is_editable() != 0;
            let is_image = params.media_type() == ContextMenuMediaType::IMAGE
                && !source_url.is_empty();

            if is_chrome {
                // Sidebar/topbar/drawer menu. Edit items first when the
                // click was in a text field (e.g. the URL input).
                if editable {
                    add_item(model, MENU_CUT, "Cut", !selection.is_empty());
                    add_item(model, MENU_COPY, "Copy", !selection.is_empty());
                    add_item(model, MENU_PASTE, "Paste", true);
                    add_item(model, MENU_SELECT_ALL, "Select all", true);
                    model.add_separator();
                } else if !selection.is_empty() {
                    add_item(model, MENU_COPY, "Copy", true);
                    model.add_separator();
                }
                add_item(model, MENU_NEW_TAB, "New tab", true);
                add_item(model, MENU_TOGGLE_COLLAPSED, "Toggle collapsed sidebar", true);
                add_item(model, MENU_TOGGLE_SPLIT, "Toggle split view", true);
                model.add_separator();
                add_item(model, MENU_SETTINGS, "Settings", true);
                return;
            }

            let can_back = browser.as_ref().map(|b| b.can_go_back() != 0).unwrap_or(false);
            let can_forward = browser
                .as_ref()
                .map(|b| b.can_go_forward() != 0)
                .unwrap_or(false);
            add_item(model, MENU_BACK, "Back", can_back);
            add_item(model, MENU_FORWARD, "Forward", can_forward);
            add_item(model, MENU_RELOAD, "Reload", true);

            let mut needs_separator = true;
            if !link_url.is_empty() {
                if needs_separator {
                    model.add_separator();
                    needs_separator = false;
                }
                add_item(model, MENU_OPEN_LINK, "Open link in new tab", true);
                add_item(model, MENU_COPY_LINK, "Copy link address", true);
            }
            if is_image {
                if needs_separator {
                    model.add_separator();
                    needs_separator = false;
                }
                add_item(model, MENU_OPEN_IMAGE, "Open image in new tab", true);
                add_item(model, MENU_COPY_IMAGE, "Copy image address", true);
            }
            if editable {
                if needs_separator {
                    model.add_separator();
                }
                add_item(model, MENU_CUT, "Cut", !selection.is_empty());
                add_item(model, MENU_COPY, "Copy", !selection.is_empty());
                add_item(model, MENU_PASTE, "Paste", true);
                add_item(model, MENU_SELECT_ALL, "Select all", true);
            } else if !selection.is_empty() {
                if needs_separator {
                    model.add_separator();
                }
                add_item(model, MENU_COPY, "Copy", true);
            }

            model.add_separator();
            add_item(model, MENU_NEW_TAB, "New tab", true);
            add_item(model, MENU_TOGGLE_SPLIT, "Toggle split view", true);
            model.add_separator();
            add_item(model, MENU_SETTINGS, "Settings", true);
            add_item(model, MENU_VIEW_SOURCE, "View page source", true);
            add_item(model, MENU_INSPECT, "Inspect", true);
        }

        fn on_context_menu_command(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            params: Option<&mut ContextMenuParams>,
            command_id: ::std::os::raw::c_int,
            _event_flags: EventFlags,
        ) -> ::std::os::raw::c_int {
            let offset = command_id - MenuId::USER_FIRST.get_raw() as i32;
            let link_url = params
                .as_ref()
                .map(|p| CefString::from(&p.link_url()).to_string())
                .unwrap_or_default();
            let source_url = params
                .as_ref()
                .map(|p| CefString::from(&p.source_url()).to_string())
                .unwrap_or_default();
            let page_url = params
                .as_ref()
                .map(|p| CefString::from(&p.page_url()).to_string())
                .unwrap_or_default();

            // Open in a new tab in this tab's space; chrome views have no
            // workspace, so fall back to a plain new tab there.
            let open_tab = |url: String| {
                if self.workspace_id.is_empty() {
                    send_live_event(LiveEvent::Shortcut("new-tab".to_string()));
                } else {
                    send_live_event(LiveEvent::OpenTab {
                        workspace_id: self.workspace_id.clone(),
                        url,
                    });
                }
            };

            match offset {
                MENU_BACK => {
                    if let Some(b) = browser {
                        b.go_back();
                    }
                }
                MENU_FORWARD => {
                    if let Some(b) = browser {
                        b.go_forward();
                    }
                }
                MENU_RELOAD => {
                    if let Some(b) = browser {
                        b.reload();
                    }
                }
                MENU_OPEN_LINK => open_tab(link_url),
                MENU_OPEN_IMAGE => open_tab(source_url),
                MENU_COPY_LINK => {
                    if let Some(f) = frame {
                        copy_text(f, &link_url);
                    }
                }
                MENU_COPY_IMAGE => {
                    if let Some(f) = frame {
                        copy_text(f, &source_url);
                    }
                }
                MENU_CUT => {
                    if let Some(f) = frame {
                        f.cut();
                    }
                }
                MENU_COPY => {
                    if let Some(f) = frame {
                        f.copy();
                    }
                }
                MENU_PASTE => {
                    if let Some(f) = frame {
                        f.paste();
                    }
                }
                MENU_SELECT_ALL => {
                    if let Some(f) = frame {
                        f.select_all();
                    }
                }
                MENU_NEW_TAB => {
                    send_live_event(LiveEvent::Shortcut("new-tab".to_string()));
                }
                MENU_TOGGLE_SPLIT => {
                    send_live_event(LiveEvent::Shortcut("toggle-split".to_string()));
                }
                MENU_TOGGLE_COLLAPSED => {
                    send_live_event(LiveEvent::Shortcut("toggle-collapsed".to_string()));
                }
                MENU_SETTINGS => {
                    send_live_event(LiveEvent::Shortcut("open-settings".to_string()));
                }
                MENU_VIEW_SOURCE => {
                    if !page_url.is_empty() {
                        open_tab(format!("view-source:{page_url}"));
                    }
                }
                MENU_INSPECT => {
                    let point = params.as_ref().map(|p| Point {
                        x: p.xcoord(),
                        y: p.ycoord(),
                    });
                    if let Some(host) = browser.and_then(|b| b.host()) {
                        host.show_dev_tools(None, None, None, point.as_ref());
                    }
                }
                _ => return 0,
            }
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_queue_installs_first_queues_rest_and_advances() {
        let mut queue: PromptQueue<u32> = PromptQueue::new();
        let (outcome, denied) = queue.offer("https://a.example".into(), "camera".into(), 1);
        assert!(matches!(outcome, OfferOutcome::Installed));
        assert!(denied.is_none());
        let (outcome, denied) = queue.offer("https://b.example".into(), "microphone".into(), 2);
        assert!(matches!(outcome, OfferOutcome::Queued));
        assert!(denied.is_none());
        assert_eq!(queue.current(), Some(("https://a.example", "camera")));
        assert_eq!(queue.resolve_current(), Some(1));
        assert_eq!(queue.current(), Some(("https://b.example", "microphone")));
        assert_eq!(queue.resolve_current(), Some(2));
        assert_eq!(queue.current(), None);
        assert_eq!(queue.resolve_current(), None);
    }

    #[test]
    fn prompt_queue_denies_when_full() {
        let mut queue: PromptQueue<u32> = PromptQueue::new();
        let (outcome, _) = queue.offer("https://a.example".into(), "camera".into(), 0);
        assert!(matches!(outcome, OfferOutcome::Installed));
        for i in 1..=MAX_QUEUED_PROMPTS {
            let (outcome, denied) =
                queue.offer(format!("https://{i}.example"), "camera".into(), i as u32);
            assert!(matches!(outcome, OfferOutcome::Queued));
            assert!(denied.is_none());
        }
        let (outcome, denied) = queue.offer("https://overflow.example".into(), "camera".into(), 99);
        assert!(matches!(outcome, OfferOutcome::Denied));
        assert_eq!(denied, Some(99));
    }

    #[test]
    fn media_label_uses_media_access_bits() {
        // cef_media_access_permission_types_t: audio=1<<0, video=1<<1,
        // desktop audio=1<<2, desktop video=1<<3. The old shared table
        // mislabelled a camera request as "pan/tilt/zoom".
        assert_eq!(media_permission_label(1), "microphone");
        assert_eq!(media_permission_label(2), "camera");
        assert_eq!(media_permission_label(3), "microphone and camera");
        assert_eq!(media_permission_label(8), "screen");
        assert_eq!(media_permission_label(4), "system audio");
        assert_eq!(media_permission_label(12), "system audio and screen");
        assert_eq!(media_permission_label(0), "device access");
    }

    #[test]
    fn prompt_label_decodes_generic_bits() {
        // cef_permission_request_types_t: geolocation is bit 8, camera
        // stream bit 2, notifications bit 15. The old table only read
        // bits 0-6, so geolocation fell through to "a device permission".
        assert_eq!(permission_prompt_label(1 << 8), "location");
        assert_eq!(permission_prompt_label(1 << 2), "camera");
        assert_eq!(permission_prompt_label(1 << 15), "notifications");
        assert_eq!(
            permission_prompt_label((1 << 12) | (1 << 2)),
            "camera and microphone"
        );
        assert_eq!(permission_prompt_label(1 << 1), "camera pan/tilt/zoom");
        assert_eq!(permission_prompt_label(0), "device access");
    }
}
