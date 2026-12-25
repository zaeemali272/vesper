//! Local IPC between the WebUI chrome (`ui/`) and the Rust core.
//!
//! Security model: the server binds to 127.0.0.1 only, rejects non-loopback
//! `Host` headers (DNS rebinding) and cross-site `Origin`s, and every
//! `/api/*` call must carry the per-session token that is injected into the
//! served chrome page. A random website the user visits therefore cannot
//! drive the browser (navigate, clear data, disable adblocking, ...).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use serde::{Deserialize, Serialize};

use crate::extensions;
use crate::filters::FilterManager;
use crate::privacy::PrivacyEngine;
use crate::theme::Theme;
use crate::workspace::{AUTO_HIDE_MODES, BrowserState, LAYOUT_MODES};

const INDEX_HTML: &str = include_str!("../ui/index.html");
const STYLES_CSS: &str = include_str!("../ui/styles.css");
const APP_JS: &str = include_str!("../ui/app.js");

pub static BLOCKED_COUNT: AtomicUsize = AtomicUsize::new(0);
pub static ADBLOCK_ENABLED: AtomicBool = AtomicBool::new(true);
pub static HTTPS_ONLY_ENABLED: AtomicBool = AtomicBool::new(true);
pub static STRIP_PARAMS_ENABLED: AtomicBool = AtomicBool::new(true);
pub static LIVE_PAGE_INFO: Mutex<(String, String)> = Mutex::new((String::new(), String::new()));
pub static DOWNLOADS: Mutex<Vec<DownloadEntry>> = Mutex::new(Vec::new());
pub static FILTER_STATUS: Mutex<String> = Mutex::new(String::new());
/// Tab ids currently loading (for spinners / progress bar in chrome).
pub static LOADING_TABS: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Per-site adblock allowlist (hosts), mirrored from persisted state so
/// the CEF IO thread can check it without touching core state.
pub static ADBLOCK_ALLOWLIST: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// (count, active ordinal) from the CEF find handler.
pub static FIND_RESULT: Mutex<(i32, i32)> = Mutex::new((0, 0));
/// Active tab zoom percent (100 = normal).
pub static ZOOM_PERCENT: AtomicUsize = AtomicUsize::new(100);
/// Pending site permission prompt: (origin, human label).
pub static PENDING_PERMISSION: Mutex<Option<(String, String)>> = Mutex::new(None);
/// Extension install awaiting user confirmation (extension id),
/// requested via a `vesper://install-extension/<id>` navigation.
/// Nothing is downloaded until the user allows it in the chrome UI.
pub static PENDING_EXTENSION_INSTALL: Mutex<Option<String>> = Mutex::new(None);
/// Remembered site permission decisions: "origin|label" -> allow.
pub static PERMISSION_DECISIONS: Mutex<std::collections::BTreeMap<String, bool>> =
    Mutex::new(std::collections::BTreeMap::new());
pub static PERMISSIONS_FILE: Mutex<Option<PathBuf>> = Mutex::new(None);

pub fn load_permission_decisions(data_dir: &std::path::Path) {
    let file = data_dir.join("site-permissions.json");
    if let Ok(text) = std::fs::read_to_string(&file)
        && let Ok(map) = serde_json::from_str::<std::collections::BTreeMap<String, bool>>(&text)
        && let Ok(mut slot) = PERMISSION_DECISIONS.lock()
    {
        *slot = map;
    }
    if let Ok(mut slot) = PERMISSIONS_FILE.lock() {
        *slot = Some(file);
    }
}

/// Restore persisted privacy toggles into the IPC atomics and the
/// shared privacy engine. Called once at startup from `AppContext::new`.
pub fn init_privacy_toggles(state: &BrowserState, privacy: &Arc<Mutex<PrivacyEngine>>) {
    ADBLOCK_ENABLED.store(state.adblock_enabled, Ordering::Relaxed);
    HTTPS_ONLY_ENABLED.store(state.https_only, Ordering::Relaxed);
    STRIP_PARAMS_ENABLED.store(state.strip_params, Ordering::Relaxed);
    if let Ok(mut engine) = privacy.lock() {
        engine.https_only = state.https_only;
        engine.strip_tracking_params = state.strip_params;
    }
}

pub fn remember_permission(origin: &str, label: &str, allow: bool) {
    let snapshot = {
        let Ok(mut slot) = PERMISSION_DECISIONS.lock() else {
            return;
        };
        slot.insert(format!("{origin}|{label}"), allow);
        slot.clone()
    };
    if let Ok(slot) = PERMISSIONS_FILE.lock()
        && let Some(file) = slot.as_ref()
        && let Ok(text) = serde_json::to_string_pretty(&snapshot)
    {
        let _ = std::fs::write(file, text);
    }
}

#[cfg_attr(not(feature = "cef"), allow(dead_code))]
pub fn permission_decision(origin: &str, label: &str) -> Option<bool> {
    PERMISSION_DECISIONS
        .lock()
        .ok()
        .and_then(|slot| slot.get(&format!("{origin}|{label}")).copied())
}
/// Address-bar suggestion query + active index, shared with popup overlay.
pub static SUGGEST_QUERY: Mutex<(String, i32)> = Mutex::new((String::new(), 0));

pub fn host_of(url: &str) -> String {
    url.split("://")
        .nth(1)
        .unwrap_or(url)
        .split(['/', ':', '?', '#'])
        .next()
        .unwrap_or("")
        .trim_start_matches("www.")
        .to_lowercase()
}

#[cfg_attr(not(feature = "cef"), allow(dead_code))]
pub fn site_allowlisted(url_or_host: &str) -> bool {
    let host = host_of(url_or_host);
    !host.is_empty()
        && ADBLOCK_ALLOWLIST
            .lock()
            .map(|list| {
                list.iter()
                    .any(|h| host == *h || host.ends_with(&format!(".{h}")))
            })
            .unwrap_or(false)
}

/// The one shared privacy engine (IPC + CEF IO thread), serialized
/// through a Mutex because adblock-rust's Engine is !Sync. Set once at
/// startup; filter updates swap the engine inside the lock.
pub static SHARED_PRIVACY: Mutex<Option<Arc<Mutex<PrivacyEngine>>>> = Mutex::new(None);

#[cfg_attr(not(feature = "cef"), allow(dead_code))]
pub fn shared_privacy() -> Option<Arc<Mutex<PrivacyEngine>>> {
    SHARED_PRIVACY.lock().ok().and_then(|g| g.clone())
}

/// (tab_id, workspace_id, url) — everything CEF needs to show a tab.
pub type TabRef = (String, String, String);

#[derive(Debug, Clone, Serialize)]
pub struct DownloadEntry {
    pub file_name: String,
    pub percent: i32,
    pub complete: bool,
    pub path: String,
}

/// Commands from the chrome UI / core to the CEF runtime (UI thread).
#[cfg_attr(not(feature = "cef"), allow(dead_code))]
#[derive(Debug, Clone)]
pub enum UiCommand {
    /// Load `url` in the given tab's view (creating it if needed) and show it.
    Navigate {
        tab_id: String,
        workspace_id: String,
        url: String,
    },
    /// Create a view for a new tab and activate it.
    OpenTab {
        tab_id: String,
        workspace_id: String,
        url: String,
    },
    /// Destroy a tab's view; `activate` is the tab to show instead.
    CloseTab {
        tab_id: String,
        activate: Option<TabRef>,
    },
    /// Show an existing tab's view (creating it from `url` if it was slept).
    ActivateTab {
        tab_id: String,
        workspace_id: String,
        url: String,
    },
    /// Show the split pair side by side, or a single tab when `None`.
    /// Each member is (tab_id, workspace_id, url) so a sleeping split
    /// partner's view can be created on demand.
    SplitView {
        pair: Option<(TabRef, TabRef)>,
    },
    SetLayout(String),
    SetAutoHide(String),
    HoverReveal {
        panel: String,
        open: bool,
    },
    /// Transiently expand the collapsed rail / top bar so the drawer fits,
    /// without changing the persisted layout. Restored on close.
    DrawerExpand {
        open: bool,
        /// Which drawer panel to show: settings|bookmarks|history|downloads.
        panel: String,
    },
    /// Grow the top bar view so the address-bar suggestions dropdown
    /// fits (the view is only 46px tall; the dropdown would clip).
    SuggestExpand {
        height: i32,
    },
    PermissionDecision {
        allow: bool,
    },
    Popup {
        kind: String,
        open: bool,
        height: i32,
    },
    NavAction(String),
    Zoom(f64),
    Find {
        query: String,
        forward: bool,
        stop: bool,
    },
    FocusSearchBar,
    TogglePip,
    ToggleFullscreen,
    /// New frame background (ARGB) after a theme change.
    SetFrameBg(u32),
    ClearData {
        cache: bool,
        cookies: bool,
        /// Every workspace id, so sleeping spaces (profile on disk, no
        /// live RequestContext yet) are cleared too.
        workspaces: Vec<String>,
    },
}

/// Events from the CEF runtime back into core state (single source of truth).
#[cfg_attr(not(feature = "cef"), allow(dead_code))]
#[derive(Debug, Clone)]
pub enum LiveEvent {
    UrlChanged {
        tab_id: String,
        url: String,
    },
    TitleChanged {
        tab_id: String,
        title: String,
    },
    /// A page asked for a new tab/window (popup, target=_blank, Ctrl+click).
    OpenTab {
        workspace_id: String,
        url: String,
    },
    LoadingChanged {
        tab_id: String,
        loading: bool,
    },
    /// Keyboard shortcut that mutates tab state: close, cycle-next,
    /// cycle-prev, reopen, new-tab, index-0..8, toggle-split, toggle-collapsed.
    Shortcut(String),
}

static LIVE_TX: Mutex<Option<mpsc::Sender<LiveEvent>>> = Mutex::new(None);

#[cfg_attr(not(feature = "cef"), allow(dead_code))]
pub fn send_live_event(event: LiveEvent) {
    if let Ok(guard) = LIVE_TX.lock()
        && let Some(tx) = guard.as_ref()
    {
        let _ = tx.send(event);
    }
}

/// Queue an extension install for user confirmation. Called from the
/// CEF request handler after the user-gesture + id checks. Keeps the
/// first pending request; later ones are dropped until it is answered.
#[cfg_attr(not(feature = "cef"), allow(dead_code))]
pub fn request_extension_install(id: String) {
    if let Ok(mut slot) = PENDING_EXTENSION_INSTALL.lock()
        && slot.is_none()
    {
        *slot = Some(id);
    }
}

pub struct AppContext {
    pub privacy: Arc<Mutex<PrivacyEngine>>,
    pub theme: Theme,
    pub state: Mutex<BrowserState>,
    pub session_path: Option<PathBuf>,
    pub cmd_tx: Mutex<Option<mpsc::Sender<UiCommand>>>,
    pub token: String,
    pub version: AtomicU64,
    pub data_dir: PathBuf,
}

impl AppContext {
    pub fn new(
        privacy: PrivacyEngine,
        theme: Theme,
        state: BrowserState,
        session_path: Option<PathBuf>,
        cmd_tx: Option<mpsc::Sender<UiCommand>>,
        data_dir: PathBuf,
    ) -> Self {
        let privacy = Arc::new(Mutex::new(privacy));
        if let Ok(mut slot) = SHARED_PRIVACY.lock() {
            *slot = Some(Arc::clone(&privacy));
        }
        if let Ok(mut list) = ADBLOCK_ALLOWLIST.lock() {
            *list = state.adblock_allowlist.clone();
        }
        load_permission_decisions(&data_dir);
        // Restore the persisted privacy toggles (atomics + engine
        // flags); without this a restart silently reset them to on.
        init_privacy_toggles(&state, &privacy);
        Self {
            privacy,
            theme,
            state: Mutex::new(state),
            session_path,
            cmd_tx: Mutex::new(cmd_tx),
            token: generate_token(),
            version: AtomicU64::new(1),
            data_dir,
        }
    }

    fn bump(&self) {
        self.version.fetch_add(1, Ordering::Relaxed);
    }
}

/// 128-bit random session token, hex encoded.
pub fn generate_token() -> String {
    let mut bytes = [0u8; 16];
    #[cfg(unix)]
    {
        use std::io::Read as _;
        if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
            let _ = f.read_exact(&mut bytes);
        }
    }
    if bytes.iter().all(|b| *b == 0) {
        // Fallback: time + pid mixing (still unguessable enough for loopback
        // when combined with the Host/Origin checks).
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let mut x = nanos ^ ((std::process::id() as u128) << 64);
        for b in &mut bytes {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            *b = (x & 0xff) as u8;
        }
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[derive(Serialize)]
struct StateResponse<'a> {
    version: u64,
    theme: &'a Theme,
    state: BrowserState,
}

#[derive(Serialize)]
struct StatsResponse {
    blocked_count: usize,
    adblock_enabled: bool,
    https_only: bool,
    strip_params: bool,
    downloads: Vec<DownloadEntry>,
    live_url: String,
    live_title: String,
    filter_status: String,
    rule_count: usize,
    adblock_allowlist: Vec<String>,
    loading_tabs: Vec<String>,
    find_count: i32,
    find_ordinal: i32,
    zoom_percent: usize,
    pending_permission: Option<(String, String)>,
    pending_extension_install: Option<String>,
    drawer_open: bool,
    suggest_query: String,
    suggest_active: i32,
}

#[derive(Deserialize)]
struct SanitizeRequest {
    url: String,
    #[serde(default)]
    source_url: String,
}

#[derive(Serialize)]
struct SanitizeResponse {
    sanitized_url: String,
    blocked: bool,
}

#[derive(Deserialize)]
struct LayoutRequest {
    mode: String,
}

#[derive(Deserialize)]
struct ThemeRequest {
    #[serde(default)]
    mode: String,
    #[serde(default)]
    accent: String,
}

#[derive(Deserialize)]
struct HoverRevealRequest {
    panel: String,
    open: bool,
}

#[derive(Deserialize)]
struct ActionRequest {
    action: String,
}

#[derive(Deserialize)]
struct PrivacySettingsRequest {
    adblock_enabled: bool,
    https_only: bool,
    strip_params: bool,
}

#[derive(Deserialize)]
struct ClearDataRequest {
    #[serde(default = "default_true")]
    cache: bool,
    #[serde(default = "default_true")]
    cookies: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
struct WorkspaceRequest {
    id: String,
}

#[derive(Deserialize)]
struct BookmarkRequest {
    url: String,
    #[serde(default)]
    title: String,
}

#[derive(Deserialize)]
struct ZoomRequest {
    level: f64,
}

#[derive(Deserialize)]
struct FindRequest {
    #[serde(default)]
    query: String,
    #[serde(default = "default_true")]
    forward: bool,
    #[serde(default)]
    stop: bool,
}

#[derive(Deserialize)]
struct SpaceActionRequest {
    action: String,
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct PinnedActionRequest {
    action: String,
    url: String,
    #[serde(default)]
    title: String,
}

#[derive(Deserialize)]
struct TabActionRequest {
    action: String,
    #[serde(default)]
    tab_id: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    title: String,
}

#[derive(Deserialize)]
struct SplitRequest {
    #[serde(default)]
    tab_id: String,
}

#[derive(Deserialize)]
struct DrawerRequest {
    open: bool,
    #[serde(default)]
    panel: String,
}

fn split_command(state: &BrowserState) -> UiCommand {
    let member = |tab_id: &str| {
        state.workspace_of_tab(tab_id).and_then(|ws| {
            ws.tabs
                .iter()
                .find(|t| t.id == tab_id)
                .map(|t| (t.id.clone(), ws.id.clone(), t.url.clone()))
        })
    };
    let pair = state
        .split_tab_ids
        .as_ref()
        .and_then(|(a, b)| Some((member(a)?, member(b)?)));
    UiCommand::SplitView { pair }
}

fn send_cmd(ctx: &AppContext, cmd: UiCommand) {
    if let Ok(guard) = ctx.cmd_tx.lock()
        && let Some(tx) = guard.as_ref()
    {
        let _ = tx.send(cmd);
    }
}

fn persist_session(ctx: &AppContext, state: &BrowserState) {
    if let Some(path) = &ctx.session_path {
        state.save(path);
    }
}

/// Resolve a chrome UI asset. Secure by default: prefer the `ui/`
/// directory next to the executable (packaged installs), then the
/// embedded copy. The old CWD-first lookup is gone — a crafted
/// `ui/index.html` in the launch directory used to receive the live
/// session token. Live iteration is still possible via an explicit
/// `VESPER_UI_DIR` pointing at the directory holding the assets.
fn load_ui_asset(rel_path: &str, fallback: &str) -> String {
    let name = rel_path.strip_prefix("ui/").unwrap_or(rel_path);
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    if let Ok(dir) = std::env::var("VESPER_UI_DIR")
        && !dir.is_empty()
    {
        candidates.push(std::path::PathBuf::from(dir).join(name));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join("ui").join(name));
    }
    for path in candidates {
        if let Ok(text) = std::fs::read_to_string(path) {
            return text;
        }
    }
    fallback.to_string()
}

fn sanitize_if_enabled(ctx: &AppContext, url: &str) -> String {
    let _ = ctx;
    crate::privacy::sanitize_with(
        url,
        HTTPS_ONLY_ENABLED.load(Ordering::Relaxed),
        STRIP_PARAMS_ENABLED.load(Ordering::Relaxed),
    )
}

fn is_blocked(ctx: &AppContext, url: &str, source: &str) -> bool {
    ADBLOCK_ENABLED.load(Ordering::Relaxed)
        && !site_allowlisted(source)
        && ctx
            .privacy
            .lock()
            .map(|e| e.should_block(url, source, "document"))
            .unwrap_or(false)
}

type Response = (&'static str, &'static str, String);

fn json_ok(body: String) -> Response {
    ("200 OK", "application/json", body)
}

fn bad_request() -> Response {
    (
        "400 Bad Request",
        "application/json",
        r#"{"error":"invalid request"}"#.into(),
    )
}

/// Handle a single HTTP request against the Vesper core state.
/// `query` is the raw query string; `headers` are lower-cased name/value pairs.
pub fn dispatch_request(
    ctx: &AppContext,
    method: &str,
    path: &str,
    query: &str,
    headers: &[(String, String)],
    body: &str,
) -> Response {
    // --- Request authentication -------------------------------------------
    let header = |name: &str| {
        headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    };
    let host_ok = header("host")
        .map(|h| {
            let h = h.trim().to_ascii_lowercase();
            let bare = h.rsplit(':').next_back().unwrap_or("");
            let hostname = if h.starts_with('[') {
                h.split(']').next().unwrap_or("").trim_start_matches('[')
            } else if h.matches(':').count() == 1 {
                h.split(':').next().unwrap_or("")
            } else {
                bare
            };
            matches!(hostname, "127.0.0.1" | "localhost" | "::1")
        })
        .unwrap_or(false);
    if !host_ok {
        return (
            "403 Forbidden",
            "application/json",
            r#"{"error":"bad host"}"#.into(),
        );
    }
    if let Some(origin) = header("origin") {
        // Parse the Origin and compare the host exactly: a prefix check
        // would accept http://127.0.0.1.evil.com as loopback.
        let ok = origin
            .trim()
            .parse::<url::Url>()
            .map(|u| {
                u.scheme() == "http"
                    && matches!(
                        u.host_str(),
                        Some("127.0.0.1") | Some("localhost") | Some("[::1]")
                    )
            })
            .unwrap_or(false);
        if !ok {
            return (
                "403 Forbidden",
                "application/json",
                r#"{"error":"bad origin"}"#.into(),
            );
        }
    }
    if path.starts_with("/api/") {
        let token_ok = header("x-vesper-token") == Some(ctx.token.as_str());
        if !token_ok {
            return (
                "401 Unauthorized",
                "application/json",
                r#"{"error":"missing token"}"#.into(),
            );
        }
    }

    match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => {
            let html = load_ui_asset("ui/index.html", INDEX_HTML)
                .replace("\"__VESPER_TOKEN__\"", &format!("\"{}\"", ctx.token));
            ("200 OK", "text/html; charset=utf-8", html)
        }
        ("GET", "/styles.css") => (
            "200 OK",
            "text/css; charset=utf-8",
            load_ui_asset("ui/styles.css", STYLES_CSS),
        ),
        ("GET", "/app.js") => (
            "200 OK",
            "application/javascript; charset=utf-8",
            load_ui_asset("ui/app.js", APP_JS),
        ),
        ("GET", "/api/state") => {
            let since: u64 = query
                .split('&')
                .find_map(|kv| kv.strip_prefix("since="))
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            let version = ctx.version.load(Ordering::Relaxed);
            if since == version {
                return ("204 No Content", "application/json", String::new());
            }
            let state = ctx.state.lock().expect("state lock poisoned").clone();
            let payload = StateResponse {
                version,
                theme: &ctx.theme,
                state,
            };
            json_ok(serde_json::to_string(&payload).unwrap_or_else(|_| "{}".into()))
        }
        ("GET", "/api/stats") => {
            let downloads = DOWNLOADS.lock().map(|d| d.clone()).unwrap_or_default();
            let (live_url, live_title) =
                LIVE_PAGE_INFO.lock().map(|p| p.clone()).unwrap_or_default();
            let payload = StatsResponse {
                blocked_count: BLOCKED_COUNT.load(Ordering::Relaxed),
                adblock_enabled: ADBLOCK_ENABLED.load(Ordering::Relaxed),
                https_only: HTTPS_ONLY_ENABLED.load(Ordering::Relaxed),
                strip_params: STRIP_PARAMS_ENABLED.load(Ordering::Relaxed),
                downloads,
                live_url,
                live_title,
                filter_status: FILTER_STATUS.lock().map(|s| s.clone()).unwrap_or_default(),
                rule_count: ctx.privacy.lock().map(|e| e.rule_count).unwrap_or(0),
                adblock_allowlist: ADBLOCK_ALLOWLIST
                    .lock()
                    .map(|l| l.clone())
                    .unwrap_or_default(),
                loading_tabs: LOADING_TABS.lock().map(|l| l.clone()).unwrap_or_default(),
                find_count: FIND_RESULT.lock().map(|f| f.0).unwrap_or(0),
                find_ordinal: FIND_RESULT.lock().map(|f| f.1).unwrap_or(0),
                zoom_percent: ZOOM_PERCENT.load(Ordering::Relaxed),
                pending_permission: PENDING_PERMISSION.lock().ok().and_then(|p| p.clone()),
                pending_extension_install: PENDING_EXTENSION_INSTALL
                    .lock()
                    .ok()
                    .and_then(|p| p.clone()),
                // The shell is the source of truth for the drawer: the
                // chrome's flag goes stale when the overlay is closed
                // by an outside click, so the poll corrects it.
                #[cfg(feature = "cef")]
                drawer_open: crate::cef_runtime::shell::with_shell(|s| s.drawer_open)
                    .unwrap_or(false),
                #[cfg(not(feature = "cef"))]
                drawer_open: false,
                suggest_query: SUGGEST_QUERY
                    .lock()
                    .map(|q| q.0.clone())
                    .unwrap_or_default(),
                suggest_active: SUGGEST_QUERY.lock().map(|q| q.1).unwrap_or(0),
            };
            json_ok(serde_json::to_string(&payload).unwrap_or_else(|_| "{}".into()))
        }
        ("POST", "/api/sanitize") => {
            let Ok(req) = serde_json::from_str::<SanitizeRequest>(body) else {
                return bad_request();
            };
            let sanitized_url = sanitize_if_enabled(ctx, &req.url);
            let source = if req.source_url.is_empty() {
                "https://vesper.local"
            } else {
                req.source_url.as_str()
            };
            let blocked = is_blocked(ctx, &sanitized_url, source);
            json_ok(
                serde_json::to_string(&SanitizeResponse {
                    sanitized_url,
                    blocked,
                })
                .unwrap_or_else(|_| "{}".into()),
            )
        }
        ("POST", "/api/navigate") => {
            let Ok(req) = serde_json::from_str::<SanitizeRequest>(body) else {
                return bad_request();
            };
            let sanitized_url = sanitize_if_enabled(ctx, &req.url);
            let source = if req.source_url.is_empty() {
                "https://vesper.local"
            } else {
                req.source_url.as_str()
            };
            let blocked = is_blocked(ctx, &sanitized_url, source);
            if blocked {
                BLOCKED_COUNT.fetch_add(1, Ordering::Relaxed);
            } else {
                let target = {
                    let mut state = ctx.state.lock().expect("state lock poisoned");
                    state.update_active_tab_url(sanitized_url.clone());
                    state.record_history(&sanitized_url, "");
                    persist_session(ctx, &state);
                    state
                        .active_tab()
                        .map(|t| (t.id.clone(), state.active_workspace_id.clone()))
                };
                ctx.bump();
                if let Some((tab_id, workspace_id)) = target {
                    send_cmd(
                        ctx,
                        UiCommand::Navigate {
                            tab_id,
                            workspace_id,
                            url: sanitized_url.clone(),
                        },
                    );
                }
            }
            json_ok(
                serde_json::to_string(&SanitizeResponse {
                    sanitized_url,
                    blocked,
                })
                .unwrap_or_else(|_| "{}".into()),
            )
        }
        ("POST", "/api/layout") => {
            let Ok(req) = serde_json::from_str::<LayoutRequest>(body) else {
                return bad_request();
            };
            if !LAYOUT_MODES.contains(&req.mode.as_str()) {
                return bad_request();
            }
            {
                let mut state = ctx.state.lock().expect("state lock poisoned");
                // Remember the last non-collapsed layout so Ctrl+B / the
                // collapse button can restore it (see "toggle-collapsed").
                if req.mode != "collapsed" {
                    state.layout_before_collapsed = req.mode.clone();
                }
                state.layout = req.mode.clone();
                persist_session(ctx, &state);
            }
            ctx.bump();
            send_cmd(ctx, UiCommand::SetLayout(req.mode.clone()));
            json_ok(format!(r#"{{"mode":"{}"}}"#, req.mode))
        }
        ("POST", "/api/theme") => {
            let Ok(req) = serde_json::from_str::<ThemeRequest>(body) else {
                return bad_request();
            };
            let (mode, accent) = {
                let mut state = ctx.state.lock().expect("state lock poisoned");
                if crate::theme::THEME_MODES.contains(&req.mode.as_str()) {
                    state.theme_mode = req.mode.clone();
                }
                if req.accent.starts_with('#') && req.accent.len() == 7 {
                    state.accent = req.accent.clone();
                }
                persist_session(ctx, &state);
                (state.theme_mode.clone(), state.accent.clone())
            };
            ctx.bump();
            let palette = crate::theme::Theme::palette(&mode, &accent);
            send_cmd(ctx, UiCommand::SetFrameBg(palette.background_argb()));
            json_ok(
                serde_json::json!({ "mode": mode, "accent": accent, "theme": palette }).to_string(),
            )
        }
        ("POST", "/api/autohide") => {
            let Ok(req) = serde_json::from_str::<LayoutRequest>(body) else {
                return bad_request();
            };
            if !AUTO_HIDE_MODES.contains(&req.mode.as_str()) {
                return bad_request();
            }
            {
                let mut state = ctx.state.lock().expect("state lock poisoned");
                state.auto_hide = req.mode.clone();
                persist_session(ctx, &state);
            }
            ctx.bump();
            send_cmd(ctx, UiCommand::SetAutoHide(req.mode.clone()));
            json_ok(format!(r#"{{"mode":"{}"}}"#, req.mode))
        }
        ("POST", "/api/hover-reveal") => {
            let Ok(req) = serde_json::from_str::<HoverRevealRequest>(body) else {
                return bad_request();
            };
            send_cmd(
                ctx,
                UiCommand::HoverReveal {
                    panel: req.panel,
                    open: req.open,
                },
            );
            json_ok(r#"{"ok":true}"#.into())
        }
        ("POST", "/api/drawer") => {
            let Ok(req) = serde_json::from_str::<DrawerRequest>(body) else {
                return bad_request();
            };
            send_cmd(
                ctx,
                UiCommand::DrawerExpand {
                    open: req.open,
                    panel: req.panel.clone(),
                },
            );
            json_ok(r#"{"ok":true}"#.into())
        }
        ("POST", "/api/tabs") => {
            let Ok(req) = serde_json::from_str::<TabActionRequest>(body) else {
                return bad_request();
            };
            let mut commands: Vec<UiCommand> = Vec::new();
            let mut focus = false;
            {
                let mut state = ctx.state.lock().expect("state lock poisoned");
                match req.action.as_str() {
                    "create" => {
                        let raw = if req.url.is_empty() {
                            "http://127.0.0.1:7879/?role=newtab".to_string()
                        } else {
                            req.url.clone()
                        };
                        let url = sanitize_if_enabled(ctx, &raw);
                        let tab = state.create_tab(url.clone(), req.title.clone());
                        commands.push(UiCommand::OpenTab {
                            tab_id: tab.id,
                            workspace_id: state.active_workspace_id.clone(),
                            url,
                        });
                        focus = req.url.is_empty();
                    }
                    "close" => {
                        let closing = if req.tab_id.is_empty() {
                            state.active_tab().map(|t| t.id.clone())
                        } else {
                            Some(req.tab_id.clone())
                        };
                        if let Some(tab_id) = closing {
                            state.close_tab(&tab_id);
                            let activate = state.active_tab().map(|t| {
                                (
                                    t.id.clone(),
                                    state.active_workspace_id.clone(),
                                    t.url.clone(),
                                )
                            });
                            commands.push(UiCommand::CloseTab { tab_id, activate });
                        }
                    }
                    "activate" => {
                        let already_active = state
                            .active_tab()
                            .map(|t| t.id == req.tab_id)
                            .unwrap_or(false);
                        if !already_active
                            && state.activate_tab(&req.tab_id).is_some()
                            && let Some(tab) = state.active_tab().cloned()
                        {
                            commands.push(UiCommand::ActivateTab {
                                tab_id: tab.id,
                                workspace_id: state.active_workspace_id.clone(),
                                url: tab.url,
                            });
                        }
                    }
                    "cycle-next" | "cycle-prev" => {
                        if let Some(tab) = state.cycle_tab(req.action == "cycle-next") {
                            commands.push(UiCommand::ActivateTab {
                                tab_id: tab.id,
                                workspace_id: state.active_workspace_id.clone(),
                                url: tab.url,
                            });
                        }
                    }
                    "reopen" => {
                        if let Some(tab) = state.reopen_closed_tab() {
                            commands.push(UiCommand::OpenTab {
                                tab_id: tab.id,
                                workspace_id: state.active_workspace_id.clone(),
                                url: tab.url,
                            });
                        }
                    }
                    "pin" => state.toggle_pin_tab(&req.tab_id),
                    _ => return bad_request(),
                }
                persist_session(ctx, &state);
            }
            ctx.bump();
            for cmd in commands {
                send_cmd(ctx, cmd);
            }
            if focus {
                send_cmd(ctx, UiCommand::FocusSearchBar);
            }
            json_ok(r#"{"ok":true}"#.into())
        }
        ("POST", "/api/suggest-expand") => {
            #[derive(Deserialize)]
            struct SuggestRequest {
                height: i32,
            }
            let req = serde_json::from_str::<SuggestRequest>(body)
                .unwrap_or(SuggestRequest { height: 0 });
            send_cmd(
                ctx,
                UiCommand::SuggestExpand {
                    height: req.height.clamp(0, 420),
                },
            );
            json_ok("{}".into())
        }
        ("POST", "/api/popup") => {
            #[derive(Deserialize)]
            struct PopupRequest {
                kind: String,
                open: bool,
                #[serde(default)]
                height: i32,
            }
            let Ok(req) = serde_json::from_str::<PopupRequest>(body) else {
                return bad_request();
            };
            send_cmd(
                ctx,
                UiCommand::Popup {
                    kind: req.kind,
                    open: req.open,
                    height: req.height.clamp(0, 640),
                },
            );
            json_ok("{}".into())
        }
        ("POST", "/api/suggest-query") => {
            #[derive(Deserialize)]
            struct QueryRequest {
                query: String,
                #[serde(default)]
                active: i32,
            }
            let Ok(req) = serde_json::from_str::<QueryRequest>(body) else {
                return bad_request();
            };
            if let Ok(mut slot) = SUGGEST_QUERY.lock() {
                *slot = (req.query, req.active);
            }
            json_ok("{}".into())
        }
        ("POST", "/api/shortcut") => {
            #[derive(Deserialize)]
            struct ShortcutRequest {
                action: String,
            }
            if let Ok(req) = serde_json::from_str::<ShortcutRequest>(body) {
                apply_live_event(ctx, LiveEvent::Shortcut(req.action));
            }
            json_ok("{}".into())
        }
        ("POST", "/api/permission") => {
            #[derive(Deserialize)]
            struct PermRequest {
                allow: bool,
            }
            // A malformed body is a 400: never default to DENY and
            // persist it, and never resolve a prompt nobody answered.
            let Ok(req) = serde_json::from_str::<PermRequest>(body) else {
                return bad_request();
            };
            let pending = PENDING_PERMISSION
                .lock()
                .ok()
                .and_then(|mut slot| slot.take());
            // Only resolve when a prompt was actually taken: a second
            // decision post must not resolve the *next* queued prompt
            // with the first prompt's answer.
            if let Some((origin, label)) = pending {
                remember_permission(&origin, &label, req.allow);
                send_cmd(ctx, UiCommand::PermissionDecision { allow: req.allow });
            }
            json_ok("{}".into())
        }
        ("POST", "/api/extension-install") => {
            #[derive(Deserialize)]
            struct ExtensionInstallRequest {
                allow: bool,
            }
            let Ok(req) = serde_json::from_str::<ExtensionInstallRequest>(body) else {
                return bad_request();
            };
            let pending = PENDING_EXTENSION_INSTALL
                .lock()
                .ok()
                .and_then(|mut slot| slot.take());
            if req.allow
                && let Some(id) = pending
            {
                let data_dir = ctx.data_dir.clone();
                std::thread::spawn(move || {
                    let _ = extensions::install_extension(&data_dir, &id);
                });
            }
            json_ok("{}".into())
        }
        ("POST", "/api/open-path") => {
            #[derive(Deserialize)]
            struct OpenRequest {
                path: String,
                #[serde(default)]
                folder: bool,
            }
            let Ok(req) = serde_json::from_str::<OpenRequest>(body) else {
                return bad_request();
            };
            // Only paths Vesper itself downloaded may be opened.
            let known = DOWNLOADS
                .lock()
                .map(|list| list.iter().any(|d| d.path == req.path))
                .unwrap_or(false);
            if !known {
                return bad_request();
            }
            let target = if req.folder {
                std::path::Path::new(&req.path)
                    .parent()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or(req.path.clone())
            } else {
                req.path.clone()
            };
            let _ = std::process::Command::new("xdg-open").arg(&target).spawn();
            json_ok("{}".into())
        }
        ("POST", "/api/nav-action") => {
            let Ok(req) = serde_json::from_str::<ActionRequest>(body) else {
                return bad_request();
            };
            if !matches!(req.action.as_str(), "back" | "forward" | "reload" | "stop") {
                return bad_request();
            }
            send_cmd(ctx, UiCommand::NavAction(req.action.clone()));
            json_ok(format!(r#"{{"action":"{}"}}"#, req.action))
        }
        ("POST", "/api/window-action") => {
            let Ok(req) = serde_json::from_str::<ActionRequest>(body) else {
                return bad_request();
            };
            match req.action.as_str() {
                "pip" => send_cmd(ctx, UiCommand::TogglePip),
                "fullscreen" => send_cmd(ctx, UiCommand::ToggleFullscreen),
                _ => return bad_request(),
            }
            json_ok(format!(r#"{{"action":"{}"}}"#, req.action))
        }
        ("POST", "/api/privacy") => {
            let Ok(req) = serde_json::from_str::<PrivacySettingsRequest>(body) else {
                return bad_request();
            };
            ADBLOCK_ENABLED.store(req.adblock_enabled, Ordering::Relaxed);
            HTTPS_ONLY_ENABLED.store(req.https_only, Ordering::Relaxed);
            STRIP_PARAMS_ENABLED.store(req.strip_params, Ordering::Relaxed);
            if let Ok(mut engine) = ctx.privacy.lock() {
                engine.https_only = req.https_only;
                engine.strip_tracking_params = req.strip_params;
            }
            {
                let mut state = ctx.state.lock().expect("state lock poisoned");
                state.adblock_enabled = req.adblock_enabled;
                state.https_only = req.https_only;
                state.strip_params = req.strip_params;
                persist_session(ctx, &state);
            }
            json_ok(r#"{"ok":true}"#.into())
        }
        ("POST", "/api/clear-data") => {
            let req = serde_json::from_str::<ClearDataRequest>(body).unwrap_or(ClearDataRequest {
                cache: true,
                cookies: true,
            });
            let workspaces = {
                let mut state = ctx.state.lock().expect("state lock poisoned");
                state.history.clear();
                persist_session(ctx, &state);
                state.workspaces.iter().map(|w| w.id.clone()).collect()
            };
            ctx.bump();
            send_cmd(
                ctx,
                UiCommand::ClearData {
                    cache: req.cache,
                    cookies: req.cookies,
                    workspaces,
                },
            );
            json_ok(r#"{"cleared":true}"#.into())
        }
        ("POST", "/api/clear-history") => {
            {
                let mut state = ctx.state.lock().expect("state lock poisoned");
                state.history.clear();
                persist_session(ctx, &state);
            }
            ctx.bump();
            json_ok(r#"{"cleared":true}"#.into())
        }
        ("POST", "/api/adblock") => {
            #[derive(Deserialize)]
            struct AdblockRequest {
                #[serde(default)]
                action: String,
                #[serde(default)]
                host: String,
            }
            let Ok(req) = serde_json::from_str::<AdblockRequest>(body) else {
                return bad_request();
            };
            let host = host_of(&req.host);
            if host.is_empty() {
                return bad_request();
            }
            let allowlist = {
                let mut state = ctx.state.lock().expect("state lock poisoned");
                match req.action.as_str() {
                    "allow" => {
                        if !state.adblock_allowlist.contains(&host) {
                            state.adblock_allowlist.push(host.clone());
                        }
                    }
                    "block" => state.adblock_allowlist.retain(|h| h != &host),
                    _ => {
                        if state.adblock_allowlist.contains(&host) {
                            state.adblock_allowlist.retain(|h| h != &host);
                        } else {
                            state.adblock_allowlist.push(host.clone());
                        }
                    }
                }
                persist_session(ctx, &state);
                state.adblock_allowlist.clone()
            };
            if let Ok(mut list) = ADBLOCK_ALLOWLIST.lock() {
                *list = allowlist.clone();
            }
            ctx.bump();
            json_ok(serde_json::json!({ "adblock_allowlist": allowlist }).to_string())
        }
        ("POST", "/api/update-filters") => {
            spawn_filter_update(ctx);
            json_ok(r#"{"started":true}"#.into())
        }
        ("POST", "/api/bookmark") => {
            let Ok(req) = serde_json::from_str::<BookmarkRequest>(body) else {
                return bad_request();
            };
            let title = if req.title.is_empty() {
                req.url.clone()
            } else {
                req.title
            };
            let added = {
                let mut state = ctx.state.lock().expect("state lock poisoned");
                let res = state.toggle_bookmark(req.url, title);
                persist_session(ctx, &state);
                res
            };
            ctx.bump();
            json_ok(format!(r#"{{"bookmarked":{added}}}"#))
        }
        ("POST", "/api/zoom") => {
            let Ok(req) = serde_json::from_str::<ZoomRequest>(body) else {
                return bad_request();
            };
            send_cmd(ctx, UiCommand::Zoom(req.level.clamp(-1.0, 1.0)));
            json_ok(r#"{"ok":true}"#.into())
        }
        ("POST", "/api/find") => {
            let Ok(req) = serde_json::from_str::<FindRequest>(body) else {
                return bad_request();
            };
            send_cmd(
                ctx,
                UiCommand::Find {
                    query: req.query.chars().take(500).collect(),
                    forward: req.forward,
                    stop: req.stop,
                },
            );
            json_ok(r#"{"ok":true}"#.into())
        }
        ("POST", "/api/spaces") => {
            let Ok(req) = serde_json::from_str::<SpaceActionRequest>(body) else {
                return bad_request();
            };
            let mut commands: Vec<UiCommand> = Vec::new();
            {
                let mut state = ctx.state.lock().expect("state lock poisoned");
                match req.action.as_str() {
                    "create" => {
                        let name = if req.name.trim().is_empty() {
                            format!("Space {}", state.workspaces.len() + 1)
                        } else {
                            req.name.trim().chars().take(40).collect()
                        };
                        state.create_space(name);
                        if let Some(tab) = state.active_tab().cloned() {
                            commands.push(UiCommand::OpenTab {
                                tab_id: tab.id,
                                workspace_id: state.active_workspace_id.clone(),
                                url: tab.url,
                            });
                        }
                    }
                    "delete" => {
                        state.delete_space(&req.id);
                        if let Some(tab) = state.active_tab().cloned() {
                            commands.push(UiCommand::ActivateTab {
                                tab_id: tab.id,
                                workspace_id: state.active_workspace_id.clone(),
                                url: tab.url,
                            });
                        }
                    }
                    "rename" => state.rename_space(&req.id, &req.name),
                    _ => return bad_request(),
                }
                persist_session(ctx, &state);
            }
            ctx.bump();
            for cmd in commands {
                send_cmd(ctx, cmd);
            }
            json_ok(r#"{"ok":true}"#.into())
        }
        ("POST", "/api/pinned") => {
            let Ok(req) = serde_json::from_str::<PinnedActionRequest>(body) else {
                return bad_request();
            };
            {
                let mut state = ctx.state.lock().expect("state lock poisoned");
                match req.action.as_str() {
                    "add" => {
                        let title = if req.title.is_empty() {
                            req.url.clone()
                        } else {
                            req.title
                        };
                        state.pin_site(req.url, title);
                    }
                    "remove" => state.unpin_site(&req.url),
                    _ => return bad_request(),
                }
                persist_session(ctx, &state);
            }
            ctx.bump();
            json_ok(r#"{"ok":true}"#.into())
        }
        ("POST", "/api/workspace") => {
            let Ok(req) = serde_json::from_str::<WorkspaceRequest>(body) else {
                return bad_request();
            };
            let (active_id, active_name, command) = {
                let mut state = ctx.state.lock().expect("state lock poisoned");
                if state.workspaces.iter().any(|w| w.id == req.id) {
                    state.active_workspace_id = req.id;
                    state.split_tab_ids = None;
                }
                let active_name = state
                    .active_workspace()
                    .map(|w| w.name.clone())
                    .unwrap_or_else(|| "Unknown".to_string());
                let command = state
                    .active_tab()
                    .cloned()
                    .map(|tab| UiCommand::ActivateTab {
                        tab_id: tab.id,
                        workspace_id: state.active_workspace_id.clone(),
                        url: tab.url,
                    });
                persist_session(ctx, &state);
                (state.active_workspace_id.clone(), active_name, command)
            };
            ctx.bump();
            if let Some(cmd) = command {
                send_cmd(ctx, cmd);
            }
            json_ok(
                serde_json::json!({
                    "active_workspace_id": active_id,
                    "active_workspace_name": active_name,
                })
                .to_string(),
            )
        }
        ("POST", "/api/split") => {
            let req = serde_json::from_str::<SplitRequest>(body).unwrap_or(SplitRequest {
                tab_id: String::new(),
            });
            let (pair, command) = {
                let mut state = ctx.state.lock().expect("state lock poisoned");
                let pair = state.toggle_split_view(&req.tab_id);
                persist_session(ctx, &state);
                let command = split_command(&state);
                (pair, command)
            };
            ctx.bump();
            send_cmd(ctx, command);
            json_ok(serde_json::json!({ "split": pair }).to_string())
        }
        ("GET", "/api/extensions") => json_ok(
            serde_json::json!({ "extensions": extensions::list_extensions(&ctx.data_dir) })
                .to_string(),
        ),
        ("POST", "/api/extensions") => {
            #[derive(Deserialize)]
            struct ExtRequest {
                action: String,
                #[serde(default)]
                input: String,
                #[serde(default)]
                id: String,
                #[serde(default)]
                enabled: bool,
            }
            let Ok(req) = serde_json::from_str::<ExtRequest>(body) else {
                return bad_request();
            };
            let result = match req.action.as_str() {
                "install" => extensions::install_extension(&ctx.data_dir, &req.input).map(|_| ()),
                "toggle" => extensions::set_enabled(&ctx.data_dir, &req.id, req.enabled),
                "remove" => extensions::remove_extension(&ctx.data_dir, &req.id),
                _ => Err("unknown action".to_string()),
            };
            match result {
                Ok(()) => json_ok(
                    serde_json::json!({
                        "extensions": extensions::list_extensions(&ctx.data_dir),
                        "restart_required": true,
                    })
                    .to_string(),
                ),
                Err(msg) => (
                    "400 Bad Request",
                    "application/json",
                    serde_json::json!({ "error": msg }).to_string(),
                ),
            }
        }
        _ => (
            "404 Not Found",
            "application/json",
            r#"{"error":"not found"}"#.into(),
        ),
    }
}

/// Download fresh filter lists, rebuild the engine, and swap it in live.
fn spawn_filter_update(ctx: &AppContext) {
    let data_dir = ctx.data_dir.clone();
    let privacy = Arc::clone(&ctx.privacy);
    std::thread::spawn(move || {
        let set_status = |msg: &str| {
            if let Ok(mut s) = FILTER_STATUS.lock() {
                *s = msg.to_string();
            }
        };
        set_status("Updating filter lists…");
        let mgr = FilterManager::new(&data_dir);
        match mgr.update_defaults() {
            Ok(n) if n > 0 => {
                let rules = mgr.load_cached_rules();
                let refs: Vec<&str> = rules.iter().map(String::as_str).collect();
                let cache = data_dir.join("filters").join("engine.bin");
                let engine = PrivacyEngine::new_cached(&refs, &cache);
                let count = engine.rule_count;
                if let Ok(mut slot) = privacy.lock() {
                    *slot = engine;
                }
                set_status(&format!("Updated {n} list(s) · {count} rules active"));
            }
            Ok(_) => set_status("Filter update failed: no lists downloaded"),
            Err(err) => set_status(&format!("Filter update failed: {err}")),
        }
    });
}

/// Apply a live event from CEF to core state and forward any UI commands.
fn other_panel(action: &str) -> &'static str {
    match action {
        "open-history" => "history",
        "open-downloads" => "downloads",
        "open-extensions" => "extensions",
        "open-bookmarks" => "bookmarks",
        _ => "adblock",
    }
}

fn apply_live_event(ctx: &AppContext, event: LiveEvent) {
    match event {
        LiveEvent::LoadingChanged { tab_id, loading } => {
            if let Ok(mut tabs) = LOADING_TABS.lock() {
                if loading {
                    if !tabs.contains(&tab_id) {
                        tabs.push(tab_id);
                    }
                } else {
                    tabs.retain(|t| t != &tab_id);
                }
            }
        }
        LiveEvent::UrlChanged { tab_id, url } => {
            let is_active = {
                let mut state = ctx.state.lock().expect("state lock poisoned");
                let title = state
                    .workspace_of_tab(&tab_id)
                    .and_then(|ws| ws.tabs.iter().find(|t| t.id == tab_id))
                    .map(|t| t.title.clone())
                    .unwrap_or_default();
                state.update_tab_live(&tab_id, Some(&url), None);
                if !tab_id.starts_with("privtab") {
                    state.record_history(&url, &title);
                }
                persist_session(ctx, &state);
                state.active_tab().map(|t| t.id == tab_id).unwrap_or(false)
            };
            if is_active && let Ok(mut info) = LIVE_PAGE_INFO.lock() {
                info.0 = url;
            }
            ctx.bump();
        }
        LiveEvent::TitleChanged { tab_id, title } => {
            let (url, is_active) = {
                let mut state = ctx.state.lock().expect("state lock poisoned");
                state.update_tab_live(&tab_id, None, Some(&title));
                let url = state
                    .workspace_of_tab(&tab_id)
                    .and_then(|ws| ws.tabs.iter().find(|t| t.id == tab_id))
                    .map(|t| t.url.clone())
                    .unwrap_or_default();
                if !tab_id.starts_with("privtab") {
                    state.record_history(&url, &title);
                }
                persist_session(ctx, &state);
                (
                    url,
                    state.active_tab().map(|t| t.id == tab_id).unwrap_or(false),
                )
            };
            if is_active && let Ok(mut info) = LIVE_PAGE_INFO.lock() {
                info.0 = url;
                info.1 = title;
            }
            ctx.bump();
        }
        LiveEvent::OpenTab { workspace_id, url } => {
            let url = sanitize_if_enabled(ctx, &url);
            let command = {
                let mut state = ctx.state.lock().expect("state lock poisoned");
                let ws_id = if state.workspaces.iter().any(|w| w.id == workspace_id) {
                    workspace_id
                } else {
                    state.active_workspace_id.clone()
                };
                state.active_workspace_id = ws_id.clone();
                let tab = state.create_tab_in(&ws_id, url.clone(), String::new());
                persist_session(ctx, &state);
                UiCommand::OpenTab {
                    tab_id: tab.id,
                    workspace_id: ws_id,
                    url,
                }
            };
            ctx.bump();
            send_cmd(ctx, command);
        }
        LiveEvent::Shortcut(action) => {
            let mut commands: Vec<UiCommand> = Vec::new();
            let mut focus = false;
            {
                let mut state = ctx.state.lock().expect("state lock poisoned");
                match action.as_str() {
                    "close-tab" => {
                        if let Some(tab_id) = state.active_tab().map(|t| t.id.clone()) {
                            state.close_tab(&tab_id);
                            let activate = state.active_tab().map(|t| {
                                (
                                    t.id.clone(),
                                    state.active_workspace_id.clone(),
                                    t.url.clone(),
                                )
                            });
                            commands.push(UiCommand::CloseTab { tab_id, activate });
                        }
                    }
                    "cycle-next" | "cycle-prev" => {
                        if let Some(tab) = state.cycle_tab(action == "cycle-next") {
                            commands.push(UiCommand::ActivateTab {
                                tab_id: tab.id,
                                workspace_id: state.active_workspace_id.clone(),
                                url: tab.url,
                            });
                        }
                    }
                    "reopen-tab" => {
                        if let Some(tab) = state.reopen_closed_tab() {
                            commands.push(UiCommand::OpenTab {
                                tab_id: tab.id,
                                workspace_id: state.active_workspace_id.clone(),
                                url: tab.url,
                            });
                        }
                    }
                    "new-tab" => {
                        let tab = state.create_tab(
                            "http://127.0.0.1:7879/?role=newtab".into(),
                            "New Tab".into(),
                        );
                        commands.push(UiCommand::OpenTab {
                            tab_id: tab.id,
                            workspace_id: state.active_workspace_id.clone(),
                            url: tab.url,
                        });
                        focus = true;
                    }
                    "private-tab" => {
                        let tab =
                            state.create_private_tab("http://127.0.0.1:7879/?role=newtab".into());
                        commands.push(UiCommand::OpenTab {
                            tab_id: tab.id,
                            workspace_id: state.active_workspace_id.clone(),
                            url: tab.url,
                        });
                        focus = true;
                    }
                    "pip" => {
                        commands.push(UiCommand::NavAction("pip".into()));
                    }
                    "tab-search" => {
                        commands.push(UiCommand::Popup {
                            kind: "tabsearch".into(),
                            open: true,
                            height: 440,
                        });
                    }
                    "bookmark" => {
                        if let Some(tab) = state.active_tab().cloned() {
                            state.toggle_bookmark(tab.url, tab.title);
                        }
                    }
                    "open-history" | "open-downloads" | "open-extensions" | "open-bookmarks"
                    | "open-adblock" => {
                        let panel = other_panel(&action);
                        commands.push(UiCommand::DrawerExpand {
                            open: true,
                            panel: panel.into(),
                        });
                    }
                    "open-settings" => {
                        commands.push(UiCommand::DrawerExpand {
                            open: true,
                            panel: "settings".into(),
                        });
                    }
                    "toggle-split" => {
                        state.toggle_split_view("");
                        commands.push(split_command(&state));
                    }
                    "toggle-collapsed" => {
                        // Collapse records the layout being left; expanding
                        // restores it — the same rule the chrome's
                        // toggleCollapsed follows, so Ctrl+B and the
                        // collapse button agree instead of restoring
                        // different layouts.
                        if state.layout == "collapsed" {
                            let prev = state.layout_before_collapsed.clone();
                            state.layout =
                                if LAYOUT_MODES.contains(&prev.as_str()) && prev != "collapsed" {
                                    prev
                                } else {
                                    "vertical".into()
                                };
                        } else {
                            state.layout_before_collapsed = state.layout.clone();
                            state.layout = "collapsed".into();
                        }
                        commands.push(UiCommand::SetLayout(state.layout.clone()));
                    }
                    other => {
                        if let Some(idx) = other
                            .strip_prefix("index-")
                            .and_then(|s| s.parse::<usize>().ok())
                            && let Some(tab) = state.activate_tab_index(idx)
                        {
                            commands.push(UiCommand::ActivateTab {
                                tab_id: tab.id,
                                workspace_id: state.active_workspace_id.clone(),
                                url: tab.url,
                            });
                        }
                    }
                }
                persist_session(ctx, &state);
            }
            ctx.bump();
            for cmd in commands {
                send_cmd(ctx, cmd);
            }
            if focus {
                send_cmd(ctx, UiCommand::FocusSearchBar);
            }
        }
    }
}

fn handle_client(mut stream: TcpStream, ctx: Arc<AppContext>) {
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(10)));
    let Ok(clone) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(clone);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
        return;
    }

    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_string();
    let raw_path = parts.next().unwrap_or("/").to_string();
    let (path, query) = match raw_path.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (raw_path, String::new()),
    };

    let mut headers: Vec<(String, String)> = Vec::new();
    let mut content_length: usize = 0;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).unwrap_or(0) == 0 || header == "\r\n" || header == "\n" {
            break;
        }
        if let Some((k, v)) = header.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            if key == "content-length" {
                content_length = v.trim().parse().unwrap_or(0);
            }
            headers.push((key, v.trim().to_string()));
        }
        if headers.len() > 64 {
            break;
        }
    }

    if content_length > 64 * 1024 {
        let response =
            "HTTP/1.1 413 Payload Too Large\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(response.as_bytes());
        return;
    }
    let mut body_buf = vec![0u8; content_length];
    if !body_buf.is_empty() {
        let _ = reader.read_exact(&mut body_buf);
    }
    let body = String::from_utf8_lossy(&body_buf);

    let (status, content_type, payload) =
        dispatch_request(&ctx, &method, &path, &query, &headers, &body);
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    let _ = stream.write_all(response.as_bytes());
}

/// Serve the chrome UI + IPC API on loopback. Each connection runs on its
/// own thread so a slow request can never stall the chrome.
pub fn serve(ctx: Arc<AppContext>, port: u16) -> std::io::Result<()> {
    // Live events from CEF are applied here, keeping state single-threaded
    // through the same mutex the HTTP handlers use.
    let (live_tx, live_rx) = mpsc::channel::<LiveEvent>();
    if let Ok(mut slot) = LIVE_TX.lock() {
        *slot = Some(live_tx);
    }
    {
        let ctx = Arc::clone(&ctx);
        std::thread::spawn(move || {
            while let Ok(event) = live_rx.recv() {
                apply_live_event(&ctx, event);
            }
        });
    }

    let listener = TcpListener::bind(("127.0.0.1", port))?;
    let addr = listener.local_addr()?;
    println!("Vesper UI/IPC server listening at http://{addr}");
    for stream in listener.incoming().flatten() {
        let ctx = Arc::clone(&ctx);
        std::thread::spawn(move || handle_client(stream, ctx));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_ctx() -> AppContext {
        AppContext::new(
            PrivacyEngine::new(&[]),
            Theme::default(),
            BrowserState::default(),
            None,
            None,
            std::env::temp_dir(),
        )
    }

    fn auth_headers(ctx: &AppContext) -> Vec<(String, String)> {
        vec![
            ("host".into(), "127.0.0.1:7879".into()),
            ("x-vesper-token".into(), ctx.token.clone()),
        ]
    }

    #[test]
    fn api_requires_token_and_loopback_host() {
        let ctx = test_ctx();
        // No token: a random website POSTing to localhost gets nothing.
        let (status, _, _) = dispatch_request(
            &ctx,
            "POST",
            "/api/navigate",
            "",
            &[("host".into(), "127.0.0.1:7879".into())],
            r#"{"url":"https://evil.example"}"#,
        );
        assert_eq!(status, "401 Unauthorized");

        // DNS-rebinding style Host is rejected even with a token.
        let (status, _, _) = dispatch_request(
            &ctx,
            "GET",
            "/api/state",
            "",
            &[
                ("host".into(), "evil.example".into()),
                ("x-vesper-token".into(), ctx.token.clone()),
            ],
            "",
        );
        assert_eq!(status, "403 Forbidden");

        // Cross-site Origin is rejected.
        let mut headers = auth_headers(&ctx);
        headers.push(("origin".into(), "https://evil.example".into()));
        let (status, _, _) = dispatch_request(&ctx, "GET", "/api/state", "", &headers, "");
        assert_eq!(status, "403 Forbidden");
    }

    #[test]
    fn sanitize_endpoint_strips_trackers_and_flags_ads() {
        let ctx = test_ctx();
        let headers = auth_headers(&ctx);
        let (status, _, body) = dispatch_request(
            &ctx,
            "POST",
            "/api/sanitize",
            "",
            &headers,
            r#"{"url":"http://example.com/?utm_source=x&q=rust"}"#,
        );
        assert_eq!(status, "200 OK");
        assert!(body.contains("https://example.com/?q=rust"));
        assert!(body.contains(r#""blocked":false"#));

        let (status2, _, body2) = dispatch_request(
            &ctx,
            "POST",
            "/api/sanitize",
            "",
            &headers,
            r#"{"url":"https://doubleclick.net/ad.js","source_url":"https://example.com"}"#,
        );
        assert_eq!(status2, "200 OK");
        assert!(body2.contains(r#""blocked":true"#));
    }

    #[test]
    fn workspace_split_and_versioned_state() {
        let ctx = test_ctx();
        let headers = auth_headers(&ctx);
        let (create_status, _, _) = dispatch_request(
            &ctx,
            "POST",
            "/api/spaces",
            "",
            &headers,
            r#"{"action":"create","name":"Work"}"#,
        );
        assert_eq!(create_status, "200 OK");
        let (status, _, body) = dispatch_request(
            &ctx,
            "POST",
            "/api/workspace",
            "",
            &headers,
            r#"{"id":"ws-personal"}"#,
        );
        assert_eq!(status, "200 OK");
        assert!(body.contains("ws-personal"));

        // Split needs a second tab.
        dispatch_request(
            &ctx,
            "POST",
            "/api/tabs",
            "",
            &headers,
            r#"{"action":"create","url":"https://example.com"}"#,
        );
        let (split_status, _, split_body) =
            dispatch_request(&ctx, "POST", "/api/split", "", &headers, "{}");
        assert_eq!(split_status, "200 OK");
        assert!(split_body.contains("tab-"));

        // Unchanged version polls return 204 instead of the full state.
        let version = ctx.version.load(Ordering::Relaxed);
        let (status, _, body) = dispatch_request(
            &ctx,
            "GET",
            "/api/state",
            &format!("since={version}"),
            &headers,
            "",
        );
        assert_eq!(status, "204 No Content");
        assert!(body.is_empty());
    }

    #[test]
    fn invalid_layout_and_actions_are_rejected() {
        let ctx = test_ctx();
        let headers = auth_headers(&ctx);
        let (status, _, _) = dispatch_request(
            &ctx,
            "POST",
            "/api/layout",
            "",
            &headers,
            r#"{"mode":"diagonal"}"#,
        );
        assert_eq!(status, "400 Bad Request");
    }

    #[test]
    fn origin_host_is_checked_exactly_not_by_prefix() {
        let ctx = test_ctx();
        // http://127.0.0.1.evil.com must not pass as loopback.
        let mut headers = auth_headers(&ctx);
        headers.push(("origin".into(), "http://127.0.0.1.evil.com".into()));
        let (status, _, _) = dispatch_request(&ctx, "GET", "/api/state", "", &headers, "");
        assert_eq!(status, "403 Forbidden");

        // A real loopback origin with a port passes.
        let mut headers = auth_headers(&ctx);
        headers.push(("origin".into(), "http://127.0.0.1:7879".into()));
        let (status, _, _) = dispatch_request(&ctx, "GET", "/api/state", "", &headers, "");
        assert_eq!(status, "200 OK");

        // IPv6 loopback origin passes.
        let mut headers = auth_headers(&ctx);
        headers.push(("origin".into(), "http://[::1]:7879".into()));
        let (status, _, _) = dispatch_request(&ctx, "GET", "/api/state", "", &headers, "");
        assert_eq!(status, "200 OK");
    }

    #[test]
    fn toggle_collapsed_restores_recorded_layout() {
        let ctx = test_ctx();
        let headers = auth_headers(&ctx);
        // Fresh default is collapsed; expanding restores vertical.
        assert_eq!(ctx.state.lock().unwrap().layout, "collapsed");
        let (status, _, _) = dispatch_request(
            &ctx,
            "POST",
            "/api/shortcut",
            "",
            &headers,
            r#"{"action":"toggle-collapsed"}"#,
        );
        assert_eq!(status, "200 OK");
        assert_eq!(ctx.state.lock().unwrap().layout, "vertical");
        // Pick hybrid via /api/layout, collapse, expand -> hybrid again.
        let (status, _, _) = dispatch_request(
            &ctx,
            "POST",
            "/api/layout",
            "",
            &headers,
            r#"{"mode":"hybrid"}"#,
        );
        assert_eq!(status, "200 OK");
        assert_eq!(ctx.state.lock().unwrap().layout_before_collapsed, "hybrid");
        dispatch_request(
            &ctx,
            "POST",
            "/api/shortcut",
            "",
            &headers,
            r#"{"action":"toggle-collapsed"}"#,
        );
        assert_eq!(ctx.state.lock().unwrap().layout, "collapsed");
        dispatch_request(
            &ctx,
            "POST",
            "/api/shortcut",
            "",
            &headers,
            r#"{"action":"toggle-collapsed"}"#,
        );
        assert_eq!(ctx.state.lock().unwrap().layout, "hybrid");
    }

    #[test]
    fn malformed_permission_body_is_rejected_without_persisting() {
        let ctx = test_ctx();
        // Seed a pending prompt; a malformed decision must not consume it.
        if let Ok(mut slot) = PENDING_PERMISSION.lock() {
            *slot = Some(("https://example.com".into(), "camera".into()));
        }
        let (status, _, _) = dispatch_request(
            &ctx,
            "POST",
            "/api/permission",
            "",
            &auth_headers(&ctx),
            "not json",
        );
        assert_eq!(status, "400 Bad Request");
        assert_eq!(
            PENDING_PERMISSION.lock().ok().and_then(|p| p.clone()),
            Some(("https://example.com".into(), "camera".into()))
        );
        if let Ok(mut slot) = PENDING_PERMISSION.lock() {
            *slot = None;
        }
    }

    #[test]
    fn extension_install_requires_confirmation_and_deny_clears_it() {
        let ctx = test_ctx();
        let id = "bkdgflcldnnnapblkhphbgpggdiikppg".to_string();
        request_extension_install(id.clone());
        assert_eq!(
            PENDING_EXTENSION_INSTALL
                .lock()
                .ok()
                .and_then(|p| p.clone()),
            Some(id)
        );
        let (status, _, _) = dispatch_request(
            &ctx,
            "POST",
            "/api/extension-install",
            "",
            &auth_headers(&ctx),
            r#"{"allow":false}"#,
        );
        assert_eq!(status, "200 OK");
        assert_eq!(
            PENDING_EXTENSION_INSTALL
                .lock()
                .ok()
                .and_then(|p| p.clone()),
            None
        );
        // Malformed body is a 400.
        let (status, _, _) = dispatch_request(
            &ctx,
            "POST",
            "/api/extension-install",
            "",
            &auth_headers(&ctx),
            "not json",
        );
        assert_eq!(status, "400 Bad Request");
    }

    #[test]
    fn privacy_toggles_persist_to_state() {
        let ctx = test_ctx();
        let (status, _, _) = dispatch_request(
            &ctx,
            "POST",
            "/api/privacy",
            "",
            &auth_headers(&ctx),
            r#"{"adblock_enabled":false,"https_only":false,"strip_params":true}"#,
        );
        assert_eq!(status, "200 OK");
        {
            let state = ctx.state.lock().expect("state lock poisoned");
            assert!(!state.adblock_enabled);
            assert!(!state.https_only);
            assert!(state.strip_params);
        }
        // Restore the defaults: the toggles are process-global atomics.
        if let Ok(mut engine) = ctx.privacy.lock() {
            engine.https_only = true;
            engine.strip_tracking_params = true;
        }
        ADBLOCK_ENABLED.store(true, Ordering::Relaxed);
        HTTPS_ONLY_ENABLED.store(true, Ordering::Relaxed);
        STRIP_PARAMS_ENABLED.store(true, Ordering::Relaxed);
    }
}
