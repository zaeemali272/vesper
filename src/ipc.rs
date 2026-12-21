use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Mutex};

use serde::{Deserialize, Serialize};

use crate::privacy::PrivacyEngine;
use crate::theme::Theme;
use crate::workspace::BrowserState;

const INDEX_HTML: &str = include_str!("../ui/index.html");
const STYLES_CSS: &str = include_str!("../ui/styles.css");
const APP_JS: &str = include_str!("../ui/app.js");

pub static BLOCKED_COUNT: AtomicUsize = AtomicUsize::new(0);
pub static ADBLOCK_ENABLED: AtomicBool = AtomicBool::new(true);
pub static HTTPS_ONLY_ENABLED: AtomicBool = AtomicBool::new(true);
pub static STRIP_PARAMS_ENABLED: AtomicBool = AtomicBool::new(true);
pub static LIVE_PAGE_INFO: Mutex<(String, String)> = Mutex::new((String::new(), String::new()));
pub static DOWNLOADS: Mutex<Vec<DownloadEntry>> = Mutex::new(Vec::new());

#[derive(Debug, Clone, Serialize)]
pub struct DownloadEntry {
    pub file_name: String,
    pub percent: i32,
    pub complete: bool,
}

#[derive(Debug, Clone)]
pub enum UiCommand {
    Navigate(String),
    SetLayout(String),
    SetAutoHide(String),
    HoverReveal { panel: String, open: bool },
    NavAction(String),
    Zoom(f64),
    Find { query: String, forward: bool, stop: bool },
    FocusSearchBar,
    TogglePip,
    ToggleFullscreen,
    ClearData { cache: bool, cookies: bool },
    UpdateFilters,
}

pub struct AppContext {
    pub privacy: PrivacyEngine,
    pub theme: Theme,
    pub state: Mutex<BrowserState>,
    pub history: Mutex<Vec<String>>,
    pub session_path: Option<PathBuf>,
    pub cmd_tx: Mutex<Option<mpsc::Sender<UiCommand>>>,
}

#[derive(Serialize)]
struct StateResponse<'a> {
    theme: &'a Theme,
    state: BrowserState,
    https_only: bool,
    strip_tracking_params: bool,
}

#[derive(Serialize)]
struct StatsResponse {
    blocked_count: usize,
    adblock_enabled: bool,
    https_only: bool,
    strip_params: bool,
    history: Vec<String>,
    downloads: Vec<DownloadEntry>,
    live_url: String,
    live_title: String,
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
struct HoverRevealRequest {
    panel: String,
    open: bool,
}

#[derive(Deserialize)]
struct NavActionRequest {
    action: String,
}

#[derive(Deserialize)]
struct WindowActionRequest {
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
    left_id: String,
    right_id: String,
}

fn send_cmd(ctx: &AppContext, cmd: UiCommand) {
    if let Some(tx) = ctx.cmd_tx.lock().expect("cmd_tx lock poisoned").as_ref() {
        let _ = tx.send(cmd);
    }
}

fn persist_session(ctx: &AppContext, state: &BrowserState) {
    if let Some(path) = &ctx.session_path {
        state.save(path);
    }
}

fn load_ui_asset(rel_path: &str, fallback: &str) -> String {
    std::fs::read_to_string(rel_path).unwrap_or_else(|_| fallback.to_string())
}

/// Handle a single HTTP request path/body against the Vesper core state.
pub fn dispatch_request(
    ctx: &AppContext,
    method: &str,
    path: &str,
    body: &str,
) -> (&'static str, &'static str, String) {
    match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => (
            "200 OK",
            "text/html; charset=utf-8",
            load_ui_asset("ui/index.html", INDEX_HTML),
        ),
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
            let state = ctx.state.lock().expect("state lock poisoned").clone();
            let payload = StateResponse {
                theme: &ctx.theme,
                state,
                https_only: HTTPS_ONLY_ENABLED.load(Ordering::Relaxed),
                strip_tracking_params: STRIP_PARAMS_ENABLED.load(Ordering::Relaxed),
            };
            (
                "200 OK",
                "application/json",
                serde_json::to_string(&payload).unwrap_or_else(|_| "{}".into()),
            )
        }
        ("GET", "/api/stats") => {
            let history = ctx.history.lock().expect("history lock poisoned").clone();
            let downloads = DOWNLOADS.lock().map(|d| d.clone()).unwrap_or_default();
            let (live_url, live_title) = LIVE_PAGE_INFO
                .lock()
                .map(|p| p.clone())
                .unwrap_or_default();
            let payload = StatsResponse {
                blocked_count: BLOCKED_COUNT.load(Ordering::Relaxed),
                adblock_enabled: ADBLOCK_ENABLED.load(Ordering::Relaxed),
                https_only: HTTPS_ONLY_ENABLED.load(Ordering::Relaxed),
                strip_params: STRIP_PARAMS_ENABLED.load(Ordering::Relaxed),
                history,
                downloads,
                live_url,
                live_title,
            };
            (
                "200 OK",
                "application/json",
                serde_json::to_string(&payload).unwrap_or_else(|_| "{}".into()),
            )
        }
        ("POST", "/api/sanitize") => {
            let Ok(req) = serde_json::from_str::<SanitizeRequest>(body) else {
                return ("400 Bad Request", "application/json", r#"{"error":"invalid json"}"#.into());
            };
            let sanitized_url = ctx.privacy.sanitize_url(&req.url);
            let source = if req.source_url.is_empty() {
                "https://vesper.local"
            } else {
                req.source_url.as_str()
            };
            let blocked = ctx.privacy.should_block(&sanitized_url, source, "document");
            let resp = SanitizeResponse {
                sanitized_url,
                blocked,
            };
            (
                "200 OK",
                "application/json",
                serde_json::to_string(&resp).unwrap_or_else(|_| "{}".into()),
            )
        }
        ("POST", "/api/navigate") => {
            let Ok(req) = serde_json::from_str::<SanitizeRequest>(body) else {
                return ("400 Bad Request", "application/json", r#"{"error":"invalid json"}"#.into());
            };
            let sanitized_url = if HTTPS_ONLY_ENABLED.load(Ordering::Relaxed)
                || STRIP_PARAMS_ENABLED.load(Ordering::Relaxed)
            {
                ctx.privacy.sanitize_url(&req.url)
            } else {
                req.url.clone()
            };
            let source = if req.source_url.is_empty() {
                "https://vesper.local"
            } else {
                req.source_url.as_str()
            };
            let blocked = ADBLOCK_ENABLED.load(Ordering::Relaxed)
                && ctx.privacy.should_block(&sanitized_url, source, "document");
            if blocked {
                BLOCKED_COUNT.fetch_add(1, Ordering::Relaxed);
            } else {
                if let Ok(mut state) = ctx.state.lock() {
                    state.update_active_tab_url(sanitized_url.clone());
                    persist_session(ctx, &state);
                }
                if let Ok(mut hist) = ctx.history.lock() {
                    if hist.first().map(String::as_str) != Some(sanitized_url.as_str()) {
                        hist.insert(0, sanitized_url.clone());
                        hist.truncate(50);
                    }
                }
                send_cmd(ctx, UiCommand::Navigate(sanitized_url.clone()));
            }
            let resp = SanitizeResponse {
                sanitized_url,
                blocked,
            };
            (
                "200 OK",
                "application/json",
                serde_json::to_string(&resp).unwrap_or_else(|_| "{}".into()),
            )
        }
        ("POST", "/api/layout") => {
            let Ok(req) = serde_json::from_str::<LayoutRequest>(body) else {
                return ("400 Bad Request", "application/json", r#"{"error":"invalid json"}"#.into());
            };
            if let Ok(mut state) = ctx.state.lock() {
                state.layout = req.mode.clone();
                persist_session(ctx, &state);
            }
            send_cmd(ctx, UiCommand::SetLayout(req.mode.clone()));
            ("200 OK", "application/json", format!(r#"{{"mode":"{}"}}"#, req.mode))
        }
        ("POST", "/api/autohide") => {
            let Ok(req) = serde_json::from_str::<LayoutRequest>(body) else {
                return ("400 Bad Request", "application/json", r#"{"error":"invalid json"}"#.into());
            };
            if let Ok(mut state) = ctx.state.lock() {
                state.auto_hide = req.mode.clone();
                persist_session(ctx, &state);
            }
            send_cmd(ctx, UiCommand::SetAutoHide(req.mode.clone()));
            ("200 OK", "application/json", format!(r#"{{"mode":"{}"}}"#, req.mode))
        }
        ("POST", "/api/hover-reveal") => {
            let Ok(req) = serde_json::from_str::<HoverRevealRequest>(body) else {
                return ("400 Bad Request", "application/json", r#"{"error":"invalid json"}"#.into());
            };
            send_cmd(
                ctx,
                UiCommand::HoverReveal {
                    panel: req.panel,
                    open: req.open,
                },
            );
            ("200 OK", "application/json", r#"{"ok":true}"#.into())
        }
        ("POST", "/api/tabs") => {
            let Ok(req) = serde_json::from_str::<TabActionRequest>(body) else {
                return ("400 Bad Request", "application/json", r#"{"error":"invalid json"}"#.into());
            };
            let mut nav_url: Option<String> = None;
            let mut should_focus = false;
            let state_json = {
                let mut state = ctx.state.lock().expect("state lock poisoned");
                match req.action.as_str() {
                    "create" => {
                        let raw = if req.url.is_empty() {
                            "https://duckduckgo.com".to_string()
                        } else {
                            req.url.clone()
                        };
                        let url = ctx.privacy.sanitize_url(&raw);
                        let title = if req.title.is_empty() {
                            url.trim_start_matches("https://")
                                .split('/')
                                .next()
                                .unwrap_or("New Tab")
                                .to_string()
                        } else {
                            req.title.clone()
                        };
                        state.create_tab(url.clone(), title);
                        nav_url = Some(url);
                        should_focus = true;
                    }
                    "close" => {
                        nav_url = state.close_tab(&req.tab_id);
                    }
                    "activate" => {
                        nav_url = state.activate_tab(&req.tab_id);
                    }
                    "pin" => {
                        state.toggle_pin_tab(&req.tab_id);
                    }
                    _ => {}
                }
                persist_session(ctx, &state);
                serde_json::to_string(&*state).unwrap_or_else(|_| "{}".into())
            };
            if let Some(url) = nav_url {
                send_cmd(ctx, UiCommand::Navigate(url));
            }
            if should_focus {
                send_cmd(ctx, UiCommand::FocusSearchBar);
            }
            ("200 OK", "application/json", state_json)
        }
        ("POST", "/api/nav-action") => {
            let Ok(req) = serde_json::from_str::<NavActionRequest>(body) else {
                return ("400 Bad Request", "application/json", r#"{"error":"invalid json"}"#.into());
            };
            send_cmd(ctx, UiCommand::NavAction(req.action.clone()));
            ("200 OK", "application/json", format!(r#"{{"action":"{}"}}"#, req.action))
        }
        ("POST", "/api/window-action") => {
            let Ok(req) = serde_json::from_str::<WindowActionRequest>(body) else {
                return ("400 Bad Request", "application/json", r#"{"error":"invalid json"}"#.into());
            };
            match req.action.as_str() {
                "pip" => send_cmd(ctx, UiCommand::TogglePip),
                "fullscreen" => send_cmd(ctx, UiCommand::ToggleFullscreen),
                _ => {}
            }
            ("200 OK", "application/json", format!(r#"{{"action":"{}"}}"#, req.action))
        }
        ("POST", "/api/privacy") => {
            let Ok(req) = serde_json::from_str::<PrivacySettingsRequest>(body) else {
                return ("400 Bad Request", "application/json", r#"{"error":"invalid json"}"#.into());
            };
            ADBLOCK_ENABLED.store(req.adblock_enabled, Ordering::Relaxed);
            HTTPS_ONLY_ENABLED.store(req.https_only, Ordering::Relaxed);
            STRIP_PARAMS_ENABLED.store(req.strip_params, Ordering::Relaxed);
            ("200 OK", "application/json", r#"{"ok":true}"#.into())
        }
        ("POST", "/api/clear-data") => {
            let req = serde_json::from_str::<ClearDataRequest>(body).unwrap_or(ClearDataRequest {
                cache: true,
                cookies: true,
            });
            if let Ok(mut hist) = ctx.history.lock() {
                hist.clear();
            }
            send_cmd(
                ctx,
                UiCommand::ClearData {
                    cache: req.cache,
                    cookies: req.cookies,
                },
            );
            ("200 OK", "application/json", r#"{"cleared":true}"#.into())
        }
        ("POST", "/api/update-filters") => {
            send_cmd(ctx, UiCommand::UpdateFilters);
            ("200 OK", "application/json", r#"{"started":true}"#.into())
        }
        ("POST", "/api/bookmark") => {
            let Ok(req) = serde_json::from_str::<BookmarkRequest>(body) else {
                return ("400 Bad Request", "application/json", r#"{"error":"invalid json"}"#.into());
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
            ("200 OK", "application/json", format!(r#"{{"bookmarked":{added}}}"#))
        }
        ("POST", "/api/zoom") => {
            let Ok(req) = serde_json::from_str::<ZoomRequest>(body) else {
                return ("400 Bad Request", "application/json", r#"{"error":"invalid json"}"#.into());
            };
            send_cmd(ctx, UiCommand::Zoom(req.level));
            ("200 OK", "application/json", r#"{"ok":true}"#.into())
        }
        ("POST", "/api/find") => {
            let Ok(req) = serde_json::from_str::<FindRequest>(body) else {
                return ("400 Bad Request", "application/json", r#"{"error":"invalid json"}"#.into());
            };
            send_cmd(
                ctx,
                UiCommand::Find {
                    query: req.query,
                    forward: req.forward,
                    stop: req.stop,
                },
            );
            ("200 OK", "application/json", r#"{"ok":true}"#.into())
        }
        ("POST", "/api/spaces") => {
            let Ok(req) = serde_json::from_str::<SpaceActionRequest>(body) else {
                return ("400 Bad Request", "application/json", r#"{"error":"invalid json"}"#.into());
            };
            let nav_url = {
                let mut state = ctx.state.lock().expect("state lock poisoned");
                match req.action.as_str() {
                    "create" => {
                        let name = if req.name.trim().is_empty() {
                            format!("Space {}", state.workspaces.len() + 1)
                        } else {
                            req.name.trim().to_string()
                        };
                        state.create_space(name);
                    }
                    "delete" => {
                        state.delete_space(&req.id);
                    }
                    _ => {}
                }
                persist_session(ctx, &state);
                state.active_tab_url()
            };
            if let Some(url) = nav_url {
                send_cmd(ctx, UiCommand::Navigate(url));
            }
            ("200 OK", "application/json", r#"{"ok":true}"#.into())
        }
        ("POST", "/api/pinned") => {
            let Ok(req) = serde_json::from_str::<PinnedActionRequest>(body) else {
                return ("400 Bad Request", "application/json", r#"{"error":"invalid json"}"#.into());
            };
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
                "remove" => {
                    state.unpin_site(&req.url);
                }
                _ => {}
            }
            persist_session(ctx, &state);
            ("200 OK", "application/json", r#"{"ok":true}"#.into())
        }
        ("POST", "/api/workspace") => {
            let Ok(req) = serde_json::from_str::<WorkspaceRequest>(body) else {
                return ("400 Bad Request", "application/json", r#"{"error":"invalid json"}"#.into());
            };
            let (active_id, active_name, active_url) = {
                let mut state = ctx.state.lock().expect("state lock poisoned");
                if state.workspaces.iter().any(|w| w.id == req.id) {
                    state.active_workspace_id = req.id;
                    state.split_tab_ids = None;
                }
                let active_name = state
                    .active_workspace()
                    .map(|w| w.name.as_str())
                    .unwrap_or("Unknown")
                    .to_string();
                let active_url = state.active_tab_url();
                persist_session(ctx, &state);
                (state.active_workspace_id.clone(), active_name, active_url)
            };
            if let Some(url) = active_url {
                send_cmd(ctx, UiCommand::Navigate(url));
            }
            let resp = serde_json::json!({
                "active_workspace_id": active_id,
                "active_workspace_name": active_name,
            });
            ("200 OK", "application/json", resp.to_string())
        }
        ("POST", "/api/split") => {
            let Ok(req) = serde_json::from_str::<SplitRequest>(body) else {
                return ("400 Bad Request", "application/json", r#"{"error":"invalid json"}"#.into());
            };
            let mut state = ctx.state.lock().expect("state lock poisoned");
            state.toggle_split_view(req.left_id, req.right_id);
            (
                "200 OK",
                "application/json",
                serde_json::to_string(&*state).unwrap_or_else(|_| "{}".into()),
            )
        }
        _ => ("404 Not Found", "application/json", r#"{"error":"not found"}"#.into()),
    }
}

fn handle_client(mut stream: TcpStream, ctx: &AppContext) {
    let mut reader = BufReader::new(stream.try_clone().expect("clone stream"));
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
        return;
    }

    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("GET");
    let raw_path = parts.next().unwrap_or("/");
    let path = raw_path.split('?').next().unwrap_or(raw_path);

    let mut content_length: usize = 0;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).unwrap_or(0) == 0 || header == "\r\n" || header == "\n" {
            break;
        }
        if let Some((k, v)) = header.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse().unwrap_or(0);
            }
        }
    }

    let mut body_buf = vec![0u8; content_length.min(64 * 1024)];
    if !body_buf.is_empty() {
        let _ = reader.read_exact(&mut body_buf);
    }
    let body = String::from_utf8_lossy(&body_buf);

    let (status, content_type, payload) = dispatch_request(ctx, method, path, &body);
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    let _ = stream.write_all(response.as_bytes());
}

pub fn serve(ctx: &AppContext, port: u16) -> std::io::Result<()> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    let addr = listener.local_addr()?;
    println!("Vesper UI/IPC server listening at http://{addr}");
    for stream in listener.incoming().flatten() {
        handle_client(stream, ctx);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_ctx() -> AppContext {
        AppContext {
            privacy: PrivacyEngine::new(&[]),
            theme: Theme::default(),
            state: Mutex::new(BrowserState::default()),
            history: Mutex::new(Vec::new()),
            session_path: None,
            cmd_tx: Mutex::new(None),
        }
    }

    #[test]
    fn sanitize_endpoint_strips_trackers_and_flags_ads() {
        let ctx = test_ctx();
        let (status, _, body) = dispatch_request(
            &ctx,
            "POST",
            "/api/sanitize",
            r#"{"url":"http://example.com/?utm_source=x&q=rust"}"#,
        );
        assert_eq!(status, "200 OK");
        assert!(body.contains("https://example.com/?q=rust"));
        assert!(body.contains(r#""blocked":false"#));

        let (status2, _, body2) = dispatch_request(
            &ctx,
            "POST",
            "/api/sanitize",
            r#"{"url":"https://doubleclick.net/ad.js","source_url":"https://example.com"}"#,
        );
        assert_eq!(status2, "200 OK");
        assert!(body2.contains(r#""blocked":true"#));
    }

    #[test]
    fn workspace_and_split_endpoints_update_state() {
        let ctx = test_ctx();
        let (create_status, _, _) = dispatch_request(
            &ctx,
            "POST",
            "/api/spaces",
            r#"{"action":"create","name":"Work"}"#,
        );
        assert_eq!(create_status, "200 OK");
        let (status, _, body) =
            dispatch_request(&ctx, "POST", "/api/workspace", r#"{"id":"ws-personal"}"#);
        assert_eq!(status, "200 OK");
        assert!(body.contains("ws-personal"));

        let (split_status, _, split_body) = dispatch_request(
            &ctx,
            "POST",
            "/api/split",
            r#"{"left_id":"tab-1","right_id":"tab-2"}"#,
        );
        assert_eq!(split_status, "200 OK");
        assert!(split_body.contains("tab-2"));
    }
}
