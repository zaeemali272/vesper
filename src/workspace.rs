use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub const LAYOUT_MODES: &[&str] = &["vertical", "horizontal", "hybrid", "collapsed"];
pub const AUTO_HIDE_MODES: &[&str] = &["none", "sidebar", "topbar", "all", "zen"];
pub const SPACE_ACCENTS: &[&str] = &[
    "#8fd0a8", "#e0b184", "#b4a7e8", "#e29bb0", "#8fc3e8", "#a8d8c8",
];

/// Isolated workspace container (maps 1:1 to a dedicated CEF `RequestContext` storage partition).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Workspace {
    pub id: String,
    pub name: String,
    pub accent: String,
    pub compact_sidebar: bool,
    pub tabs: Vec<Tab>,
    pub active_tab_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tab {
    pub id: String,
    pub title: String,
    pub url: String,
    pub pinned: bool,
    pub sleeping: bool,
    /// Unix seconds the tab was last the active tab (or navigated).
    /// Drives the idle-sleep sweep; 0 means "unknown" and is filled
    /// in by `normalize()` when an old session loads.
    #[serde(default)]
    pub last_active: u64,
    /// CEF zoom level for this tab (0.0 = 100%). Persisted per tab so
    /// a slept or restarted tab keeps its zoom instead of resetting.
    #[serde(default)]
    pub zoom_level: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bookmark {
    pub title: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PinnedSite {
    pub title: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub url: String,
    pub title: String,
    /// Unix seconds.
    pub visited_at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClosedTab {
    pub url: String,
    pub title: String,
    pub workspace_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserState {
    pub workspaces: Vec<Workspace>,
    pub active_workspace_id: String,
    pub split_tab_ids: Option<(String, String)>,
    pub layout: String,
    /// Last non-collapsed layout, so Ctrl+B / the collapse button can
    /// restore it. Defaults to "vertical" (the layout that was the
    /// default before collapsed became the default).
    #[serde(default = "default_layout_before_collapsed")]
    pub layout_before_collapsed: String,
    #[serde(default = "default_auto_hide")]
    pub auto_hide: String,
    #[serde(default)]
    pub bookmarks: Vec<Bookmark>,
    #[serde(default)]
    pub pinned: Vec<PinnedSite>,
    #[serde(default)]
    pub history: Vec<HistoryEntry>,
    #[serde(default)]
    pub closed_tabs: Vec<ClosedTab>,
    #[serde(default = "default_theme_mode")]
    pub theme_mode: String,
    #[serde(default = "default_accent")]
    pub accent: String,
    /// Hosts where adblocking is disabled (uBlock-style per-site toggle).
    #[serde(default)]
    pub adblock_allowlist: Vec<String>,
    /// Privacy toggles, persisted so a restart keeps them (previously
    /// they lived only in IPC atomics and reset to on every launch).
    #[serde(default = "default_true")]
    pub adblock_enabled: bool,
    #[serde(default = "default_true")]
    pub https_only: bool,
    #[serde(default = "default_true")]
    pub strip_params: bool,
    /// Idle minutes after which a background tab is put to sleep
    /// (its view is discarded; waking re-creates it from the URL).
    /// 0 disables sleeping entirely. Default 30.
    #[serde(default = "default_tab_sleep_timeout")]
    pub tab_sleep_timeout_mins: u32,
    pub next_tab_seq: usize,
}

fn default_tab_sleep_timeout() -> u32 {
    30
}

fn default_true() -> bool {
    true
}

fn default_auto_hide() -> String {
    "none".into()
}

fn default_layout_before_collapsed() -> String {
    "vertical".into()
}

fn default_theme_mode() -> String {
    "dark".into()
}

fn default_accent() -> String {
    "#8fd0a8".into()
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Short display title for a URL when the real page title is not known yet.
pub fn title_for_url(url: &str) -> String {
    let host = url
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .trim_start_matches("www.");
    if host.is_empty() {
        "New Tab".to_string()
    } else {
        host.to_string()
    }
}

impl Default for BrowserState {
    fn default() -> Self {
        let personal = Workspace {
            id: "ws-personal".into(),
            name: "Personal".into(),
            accent: SPACE_ACCENTS[0].into(),
            compact_sidebar: false,
            tabs: vec![Tab {
                id: "tab-1".into(),
                title: "DuckDuckGo".into(),
                url: "https://duckduckgo.com".into(),
                pinned: false,
                sleeping: false,
                last_active: now_secs(),
                zoom_level: 0.0,
            }],
            active_tab_id: Some("tab-1".into()),
        };
        Self {
            active_workspace_id: personal.id.clone(),
            workspaces: vec![personal],
            split_tab_ids: None,
            layout: "collapsed".into(),
            layout_before_collapsed: default_layout_before_collapsed(),
            auto_hide: "none".into(),
            bookmarks: vec![],
            pinned: vec![],
            history: vec![],
            closed_tabs: vec![],
            theme_mode: default_theme_mode(),
            accent: default_accent(),
            adblock_allowlist: vec![],
            adblock_enabled: true,
            https_only: true,
            strip_params: true,
            tab_sleep_timeout_mins: default_tab_sleep_timeout(),
            next_tab_seq: 2,
        }
    }
}

impl BrowserState {
    /// Load the session, falling back to the `.bak` copy if the main file is
    /// corrupt, and to a fresh default only when both are unusable.
    pub fn load(path: &Path) -> Self {
        let read = |p: &Path| {
            fs::read_to_string(p)
                .ok()
                .and_then(|raw| serde_json::from_str::<BrowserState>(&raw).ok())
        };
        let mut state = read(path)
            .or_else(|| read(&path.with_extension("json.bak")))
            .unwrap_or_default();
        state.normalize();
        state
    }

    /// Repair invariants a hand-edited or partially-written session may break.
    fn normalize(&mut self) {
        if self.workspaces.is_empty() {
            *self = Self::default();
            return;
        }
        if !LAYOUT_MODES.contains(&self.layout.as_str()) {
            self.layout = "collapsed".into();
        }
        if !LAYOUT_MODES.contains(&self.layout_before_collapsed.as_str())
            || self.layout_before_collapsed == "collapsed"
        {
            self.layout_before_collapsed = "vertical".into();
        }
        if !AUTO_HIDE_MODES.contains(&self.auto_hide.as_str()) {
            self.auto_hide = "none".into();
        }
        if !crate::theme::THEME_MODES.contains(&self.theme_mode.as_str()) {
            self.theme_mode = default_theme_mode();
        }
        if !self.accent.starts_with('#') || self.accent.len() != 7 {
            self.accent = default_accent();
        }
        if !self
            .workspaces
            .iter()
            .any(|w| w.id == self.active_workspace_id)
        {
            self.active_workspace_id = self.workspaces[0].id.clone();
        }
        // Sleep timeout: 0 disables sleeping; clamp absurd values.
        if self.tab_sleep_timeout_mins > 60 * 24 * 7 {
            self.tab_sleep_timeout_mins = 60 * 24 * 7;
        }
        let now = now_secs();
        let mut max_seq = self.next_tab_seq;
        for ws in &mut self.workspaces {
            if ws.tabs.is_empty() {
                max_seq += 1;
                ws.tabs.push(Tab {
                    id: format!("tab-{max_seq}"),
                    title: "DuckDuckGo".into(),
                    url: "https://duckduckgo.com".into(),
                    pinned: false,
                    sleeping: false,
                    last_active: now_secs(),
                    zoom_level: 0.0,
                });
            }
            let active_ok = ws
                .active_tab_id
                .as_deref()
                .map(|id| ws.tabs.iter().any(|t| t.id == id))
                .unwrap_or(false);
            if !active_ok {
                ws.active_tab_id = ws.tabs.first().map(|t| t.id.clone());
            }
            for tab in &mut ws.tabs {
                if let Some(n) = tab
                    .id
                    .strip_prefix("tab-")
                    .and_then(|s| s.parse::<usize>().ok())
                {
                    max_seq = max_seq.max(n + 1);
                }
                // Sessions written before last_active existed have 0;
                // treat them as just active so nothing is slept the
                // moment an old session loads.
                if tab.last_active == 0 {
                    tab.last_active = now;
                }
            }
        }
        self.next_tab_seq = max_seq.max(2);
        if let Some((a, b)) = &self.split_tab_ids {
            let exists = |id: &str| {
                self.workspaces
                    .iter()
                    .any(|w| w.tabs.iter().any(|t| t.id == id))
            };
            if a == b || !exists(a) || !exists(b) {
                self.split_tab_ids = None;
            }
        }
    }

    /// Atomic save: write a temp file, keep the previous session as `.bak`,
    /// then rename over the target. A crash can never leave a torn session.
    pub fn save(&self, path: &Path) {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        // Private tabs never touch disk.
        let mut snapshot = self.clone();
        for ws in &mut snapshot.workspaces {
            ws.tabs.retain(|t| !t.id.starts_with("privtab"));
            if ws
                .active_tab_id
                .as_ref()
                .is_some_and(|id| id.starts_with("privtab"))
            {
                ws.active_tab_id = ws.tabs.last().map(|t| t.id.clone());
            }
        }
        let Ok(json) = serde_json::to_string_pretty(&snapshot) else {
            return;
        };
        let tmp = path.with_extension("json.tmp");
        if fs::write(&tmp, json).is_err() {
            return;
        }
        if path.exists() {
            let _ = fs::copy(path, path.with_extension("json.bak"));
        }
        let _ = fs::rename(&tmp, path);
    }

    pub fn active_workspace(&self) -> Option<&Workspace> {
        self.workspaces
            .iter()
            .find(|w| w.id == self.active_workspace_id)
    }

    pub fn workspace_of_tab(&self, tab_id: &str) -> Option<&Workspace> {
        self.workspaces
            .iter()
            .find(|w| w.tabs.iter().any(|t| t.id == tab_id))
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        let ws = self.active_workspace()?;
        let active_id = ws.active_tab_id.as_deref()?;
        ws.tabs.iter().find(|t| t.id == active_id)
    }

    pub fn active_tab_url(&self) -> Option<String> {
        self.active_tab().map(|t| t.url.clone())
    }

    fn next_id(&mut self, prefix: &str) -> String {
        let id = format!("{prefix}-{}", self.next_tab_seq);
        self.next_tab_seq += 1;
        id
    }

    pub fn create_private_tab(&mut self, url: String) -> Tab {
        let ws_id = self.active_workspace_id.clone();
        let id = self.next_id("privtab");
        let tab = Tab {
            id: id.clone(),
            title: "Private Tab".into(),
            url,
            pinned: false,
            sleeping: false,
            last_active: now_secs(),
            zoom_level: 0.0,
        };
        if let Some(ws) = self.workspaces.iter_mut().find(|w| w.id == ws_id) {
            ws.tabs.push(tab.clone());
            ws.active_tab_id = Some(id);
        }
        tab
    }

    pub fn create_tab(&mut self, url: String, title: String) -> Tab {
        let ws_id = self.active_workspace_id.clone();
        self.create_tab_in(&ws_id, url, title)
    }

    pub fn create_tab_in(&mut self, workspace_id: &str, url: String, title: String) -> Tab {
        let id = self.next_id("tab");
        let tab = Tab {
            id: id.clone(),
            title: if title.is_empty() {
                title_for_url(&url)
            } else {
                title
            },
            url,
            pinned: false,
            sleeping: false,
            last_active: now_secs(),
            zoom_level: 0.0,
        };
        if let Some(ws) = self.workspaces.iter_mut().find(|w| w.id == workspace_id) {
            ws.tabs.push(tab.clone());
            ws.active_tab_id = Some(id);
        }
        tab
    }

    /// Close a tab, remembering it for Ctrl+Shift+T. Returns the URL that
    /// should become visible (the newly active tab), if any.
    pub fn close_tab(&mut self, tab_id: &str) -> Option<String> {
        let ws_id = self.workspace_of_tab(tab_id)?.id.clone();
        let ws = self.workspaces.iter_mut().find(|w| w.id == ws_id)?;
        let pos = ws.tabs.iter().position(|t| t.id == tab_id)?;
        let removed = ws.tabs.remove(pos);
        if !removed.url.starts_with("about:") && !removed.id.starts_with("privtab") {
            self.closed_tabs.insert(
                0,
                ClosedTab {
                    url: removed.url,
                    title: removed.title,
                    workspace_id: ws_id.clone(),
                },
            );
            self.closed_tabs.truncate(25);
        }
        if let Some((a, b)) = &self.split_tab_ids
            && (a == tab_id || b == tab_id)
        {
            self.split_tab_ids = None;
        }
        let ws = self.workspaces.iter_mut().find(|w| w.id == ws_id)?;
        if ws.tabs.is_empty() {
            let id = self.next_id("tab");
            let ws = self.workspaces.iter_mut().find(|w| w.id == ws_id)?;
            ws.tabs.push(Tab {
                id: id.clone(),
                title: "DuckDuckGo".into(),
                url: "https://duckduckgo.com".into(),
                pinned: false,
                sleeping: false,
                last_active: now_secs(),
                zoom_level: 0.0,
            });
            ws.active_tab_id = Some(id);
        } else if ws.active_tab_id.as_deref() == Some(tab_id) {
            // Activate the neighbour that slid into the closed tab's slot.
            let idx = pos.min(ws.tabs.len() - 1);
            ws.active_tab_id = Some(ws.tabs[idx].id.clone());
        }
        self.active_tab_url()
    }

    /// Reopen the most recently closed tab (Ctrl+Shift+T).
    pub fn reopen_closed_tab(&mut self) -> Option<Tab> {
        if self.closed_tabs.is_empty() {
            return None;
        }
        let closed = self.closed_tabs.remove(0);
        let ws_id = if self.workspaces.iter().any(|w| w.id == closed.workspace_id) {
            closed.workspace_id
        } else {
            self.active_workspace_id.clone()
        };
        self.active_workspace_id = ws_id.clone();
        Some(self.create_tab_in(&ws_id, closed.url, closed.title))
    }

    pub fn activate_tab(&mut self, tab_id: &str) -> Option<String> {
        let ws_id = self.workspace_of_tab(tab_id)?.id.clone();
        self.active_workspace_id = ws_id.clone();
        let ws = self.workspaces.iter_mut().find(|w| w.id == ws_id)?;
        let url = ws.tabs.iter_mut().find(|t| t.id == tab_id).map(|t| {
            // Waking a slept tab: it is live again, and its idle
            // clock restarts now.
            t.sleeping = false;
            t.last_active = now_secs();
            t.url.clone()
        })?;
        ws.active_tab_id = Some(tab_id.to_string());
        Some(url)
    }

    /// Tabs due to be put to sleep: idle longer than the timeout,
    /// never the active tab, never pinned, never private (a private
    /// tab's in-memory session would be lost), never in a split pair,
    /// never currently loading. Returns (tab_id, workspace_id, url).
    /// Sleeping is disabled entirely when the timeout is 0.
    pub fn due_sleep_tabs(&self, now: u64, loading: &[String]) -> Vec<(String, String, String)> {
        let timeout = (self.tab_sleep_timeout_mins as u64).saturating_mul(60);
        if timeout == 0 {
            return Vec::new();
        }
        let mut out = Vec::new();
        for ws in &self.workspaces {
            for tab in &ws.tabs {
                // Only the active tab of the *active* workspace is
                // exempt: the active tab of an inactive workspace is
                // idle too, and switching workspaces wakes it.
                let is_visible_active = self.active_workspace_id == ws.id
                    && ws.active_tab_id.as_deref() == Some(tab.id.as_str());
                if tab.sleeping
                    || tab.pinned
                    || tab.id.starts_with("privtab")
                    || is_visible_active
                    || self
                        .split_tab_ids
                        .as_ref()
                        .is_some_and(|(a, b)| a == &tab.id || b == &tab.id)
                    || loading.iter().any(|id| id == &tab.id)
                {
                    continue;
                }
                if now.saturating_sub(tab.last_active) >= timeout {
                    out.push((tab.id.clone(), ws.id.clone(), tab.url.clone()));
                }
            }
        }
        out
    }

    /// Mark a tab slept (its view is discarded by the CEF side).
    /// Returns false when the tab does not exist or must never sleep.
    pub fn sleep_tab(&mut self, tab_id: &str) -> bool {
        for ws in &mut self.workspaces {
            if let Some(tab) = ws.tabs.iter_mut().find(|t| t.id == tab_id) {
                let is_visible_active = self.active_workspace_id == ws.id
                    && ws.active_tab_id.as_deref() == Some(tab_id);
                if tab.pinned || tab.id.starts_with("privtab") || is_visible_active {
                    return false;
                }
                tab.sleeping = true;
                return true;
            }
        }
        false
    }

    /// Record a tab's zoom level (persisted so sleep/restart keeps it).
    pub fn set_tab_zoom(&mut self, tab_id: &str, level: f64) {
        for ws in &mut self.workspaces {
            if let Some(tab) = ws.tabs.iter_mut().find(|t| t.id == tab_id) {
                tab.zoom_level = level;
                return;
            }
        }
    }

    /// Ctrl+Tab / Ctrl+Shift+Tab within the active workspace.
    pub fn cycle_tab(&mut self, forward: bool) -> Option<Tab> {
        let ws = self.active_workspace()?;
        if ws.tabs.len() < 2 {
            return self.active_tab().cloned();
        }
        let cur = ws
            .tabs
            .iter()
            .position(|t| Some(t.id.as_str()) == ws.active_tab_id.as_deref())
            .unwrap_or(0);
        let len = ws.tabs.len();
        let next = if forward {
            (cur + 1) % len
        } else {
            (cur + len - 1) % len
        };
        let tab = ws.tabs[next].clone();
        self.activate_tab(&tab.id);
        Some(tab)
    }

    /// Ctrl+1..9 (9 = last tab, like Chrome/Zen).
    pub fn activate_tab_index(&mut self, index: usize) -> Option<Tab> {
        let ws = self.active_workspace()?;
        let idx = if index >= 8 {
            ws.tabs.len().saturating_sub(1)
        } else {
            index.min(ws.tabs.len().saturating_sub(1))
        };
        let tab = ws.tabs.get(idx)?.clone();
        self.activate_tab(&tab.id);
        Some(tab)
    }

    pub fn toggle_pin_tab(&mut self, tab_id: &str) {
        for ws in &mut self.workspaces {
            if let Some(tab) = ws.tabs.iter_mut().find(|t| t.id == tab_id) {
                tab.pinned = !tab.pinned;
                return;
            }
        }
    }

    /// Sync the real URL/title a tab navigated to (link clicks, redirects)
    /// back into state, so the tab list and session restore stay truthful.
    pub fn update_tab_live(&mut self, tab_id: &str, url: Option<&str>, title: Option<&str>) {
        for ws in &mut self.workspaces {
            if let Some(tab) = ws.tabs.iter_mut().find(|t| t.id == tab_id) {
                if let Some(url) = url.filter(|u| !u.is_empty()) {
                    tab.url = url.to_string();
                    // A navigation is activity: the idle clock restarts.
                    tab.last_active = now_secs();
                }
                if let Some(title) = title.filter(|t| !t.trim().is_empty()) {
                    tab.title = title.trim().to_string();
                }
                return;
            }
        }
    }

    pub fn update_active_tab_url(&mut self, url: String) {
        let title = title_for_url(&url);
        if let Some(tab_id) = self.active_tab().map(|t| t.id.clone()) {
            self.update_tab_live(&tab_id, Some(&url), Some(&title));
        } else {
            self.create_tab(url, title);
        }
    }

    pub fn record_history(&mut self, url: &str, title: &str) {
        if url.is_empty()
            || url.starts_with("about:")
            || url.starts_with("http://127.0.0.1:")
            || url.starts_with("http://localhost:")
        {
            return;
        }
        if let Some(first) = self.history.first_mut()
            && first.url == url
        {
            if !title.is_empty() {
                first.title = title.to_string();
            }
            first.visited_at = now_secs();
            return;
        }
        self.history.insert(
            0,
            HistoryEntry {
                url: url.to_string(),
                title: if title.is_empty() {
                    title_for_url(url)
                } else {
                    title.to_string()
                },
                visited_at: now_secs(),
            },
        );
        self.history.truncate(300);
    }

    pub fn create_space(&mut self, name: String) -> String {
        let accent = SPACE_ACCENTS[self.workspaces.len() % SPACE_ACCENTS.len()].to_string();
        let ws_id = self.next_id("ws");
        let tab_id = self.next_id("tab");
        let ws = Workspace {
            id: ws_id.clone(),
            name,
            accent,
            compact_sidebar: false,
            tabs: vec![Tab {
                id: tab_id.clone(),
                title: "DuckDuckGo".into(),
                url: "https://duckduckgo.com".into(),
                pinned: false,
                sleeping: false,
                last_active: now_secs(),
                zoom_level: 0.0,
            }],
            active_tab_id: Some(tab_id),
        };
        self.workspaces.push(ws);
        self.active_workspace_id = ws_id.clone();
        self.split_tab_ids = None;
        ws_id
    }

    pub fn delete_space(&mut self, ws_id: &str) {
        if self.workspaces.len() <= 1 {
            return;
        }
        self.workspaces.retain(|w| w.id != ws_id);
        if self.active_workspace_id == ws_id
            && let Some(first) = self.workspaces.first()
        {
            self.active_workspace_id = first.id.clone();
        }
        self.split_tab_ids = None;
    }

    pub fn rename_space(&mut self, ws_id: &str, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        if let Some(ws) = self.workspaces.iter_mut().find(|w| w.id == ws_id) {
            ws.name = name.chars().take(40).collect();
        }
    }

    pub fn pin_site(&mut self, url: String, title: String) {
        if !self.pinned.iter().any(|p| p.url == url) {
            self.pinned.push(PinnedSite { title, url });
        }
    }

    pub fn unpin_site(&mut self, url: &str) {
        self.pinned.retain(|p| p.url != url);
    }

    pub fn toggle_bookmark(&mut self, url: String, title: String) -> bool {
        if let Some(pos) = self.bookmarks.iter().position(|b| b.url == url) {
            self.bookmarks.remove(pos);
            false
        } else {
            self.bookmarks.insert(0, Bookmark { title, url });
            true
        }
    }

    /// Toggle split view between the active tab and `other_id`
    /// (or the next tab when `other_id` is empty).
    pub fn toggle_split_view(&mut self, other_id: &str) -> Option<(String, String)> {
        if self.split_tab_ids.is_some() {
            self.split_tab_ids = None;
            return None;
        }
        let ws = self.active_workspace()?;
        let active = ws.active_tab_id.clone()?;
        let other = if !other_id.is_empty() && other_id != active {
            other_id.to_string()
        } else {
            ws.tabs
                .iter()
                .find(|t| t.id != active)
                .map(|t| t.id.clone())?
        };
        if self.workspace_of_tab(&other).map(|w| w.id.as_str())
            != Some(self.active_workspace_id.as_str())
        {
            return None;
        }
        self.split_tab_ids = Some((active.clone(), other.clone()));
        Some((active, other))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_workspaces_are_isolated_by_id() {
        let mut state = BrowserState::default();
        assert_eq!(state.workspaces.len(), 1);
        assert_eq!(state.active_workspace().unwrap().id, "ws-personal");
        let work_id = state.create_space("Work".into());
        assert_eq!(state.workspaces.len(), 2);
        assert_ne!(state.workspaces[0].accent, state.workspaces[1].accent);
        state.delete_space(&work_id);
        assert_eq!(state.workspaces.len(), 1);
    }

    #[test]
    fn tab_lifecycle_creates_activates_and_closes_cleanly() {
        let mut state = BrowserState::default();
        let t = state.create_tab("https://example.com".into(), "example.com".into());
        assert_eq!(
            state.active_tab_url().as_deref(),
            Some("https://example.com")
        );
        let next_url = state.close_tab(&t.id);
        assert!(next_url.is_some());
    }

    #[test]
    fn closed_tab_reopens_and_cycle_wraps() {
        let mut state = BrowserState::default();
        let a = state.create_tab("https://a.example".into(), "A".into());
        let b = state.create_tab("https://b.example".into(), "B".into());
        // Cycle forward from B wraps to the first tab.
        let cycled = state.cycle_tab(true).unwrap();
        assert_eq!(cycled.id, "tab-1");
        state.activate_tab(&b.id);
        state.close_tab(&b.id);
        let reopened = state.reopen_closed_tab().unwrap();
        assert_eq!(reopened.url, "https://b.example");
        assert_eq!(state.active_tab_url().as_deref(), Some("https://b.example"));
        let _ = a;
    }

    #[test]
    fn live_sync_and_history_stay_truthful() {
        let mut state = BrowserState::default();
        let tab_id = state.active_tab().unwrap().id.clone();
        state.update_tab_live(
            &tab_id,
            Some("https://example.com/article"),
            Some("Real Title"),
        );
        assert_eq!(state.active_tab().unwrap().title, "Real Title");
        state.record_history("https://example.com/article", "Real Title");
        state.record_history("https://example.com/article", "Real Title");
        assert_eq!(state.history.len(), 1);
        state.record_history("http://127.0.0.1:7879/", "chrome");
        assert_eq!(state.history.len(), 1);
    }

    #[test]
    fn session_persists_to_disk_and_reloads() {
        let path = std::env::temp_dir().join(format!("vesper-session-{}.json", std::process::id()));
        let mut state = BrowserState {
            layout: "hybrid".into(),
            ..Default::default()
        };
        state.create_tab("https://cafronic.com".into(), "cafronic.com".into());
        state.record_history("https://cafronic.com", "Cafronic");
        state.save(&path);

        let loaded = BrowserState::load(&path);
        assert_eq!(loaded.layout, "hybrid");
        assert_eq!(
            loaded.active_tab_url().as_deref(),
            Some("https://cafronic.com")
        );
        assert_eq!(loaded.history.len(), 1);
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(path.with_extension("json.bak"));
    }

    #[test]
    fn corrupt_session_falls_back_to_backup() {
        let path =
            std::env::temp_dir().join(format!("vesper-session-bak-{}.json", std::process::id()));
        let mut state = BrowserState {
            layout: "collapsed".into(),
            ..Default::default()
        };
        state.save(&path);
        state.layout = "hybrid".into();
        state.save(&path); // .bak now holds the collapsed session
        fs::write(&path, "{ not json").unwrap();
        let loaded = BrowserState::load(&path);
        assert_eq!(loaded.layout, "collapsed");
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(path.with_extension("json.bak"));
    }

    #[test]
    fn privacy_toggles_default_to_on_for_old_sessions() {
        // Sessions written before the toggles existed have no fields;
        // they must load as on, matching the old behaviour.
        let json = r##"{"workspaces":[],"active_workspace_id":"","split_tab_ids":null,"layout":"vertical","auto_hide":"none","bookmarks":[],"pinned":[],"history":[],"closed_tabs":[],"theme_mode":"dark","accent":"#8fd0a8","adblock_allowlist":[],"next_tab_seq":2}"##;
        let state: BrowserState = serde_json::from_str(json).unwrap();
        assert!(state.adblock_enabled);
        assert!(state.https_only);
        assert!(state.strip_params);
    }

    #[test]
    fn default_state_starts_collapsed() {
        let state = BrowserState::default();
        assert_eq!(state.layout, "collapsed");
        // Expanding from a fresh collapsed session restores vertical.
        assert_eq!(state.layout_before_collapsed, "vertical");
    }

    #[test]
    fn normalize_repairs_layout_fields() {
        let mut state = BrowserState {
            layout: "diagonal".into(),
            layout_before_collapsed: "collapsed".into(),
            ..Default::default()
        };
        state.normalize();
        assert_eq!(state.layout, "collapsed");
        assert_eq!(state.layout_before_collapsed, "vertical");
    }

    #[test]
    fn sleep_sweep_finds_idle_tabs_only() {
        let mut state = BrowserState::default();
        let idle = state.create_tab("https://idle.example".into(), "idle".into());
        let pinned = state.create_tab("https://pinned.example".into(), "pinned".into());
        state.toggle_pin_tab(&pinned.id);
        let private = state.create_private_tab("https://private.example".into());
        let loading = state.create_tab("https://loading.example".into(), "loading".into());
        // tab-1 is the visible active tab again: never due, however idle.
        state.activate_tab("tab-1");
        // Backdate every tab well past the 30-minute default timeout.
        let old = now_secs().saturating_sub(3600);
        for ws in &mut state.workspaces {
            for tab in &mut ws.tabs {
                tab.last_active = old;
            }
        }
        let due = state.due_sleep_tabs(now_secs(), std::slice::from_ref(&loading.id));
        let ids: Vec<&str> = due.iter().map(|(id, _, _)| id.as_str()).collect();
        assert_eq!(ids, vec![idle.id.as_str()]);
        assert!(!ids.contains(&"tab-1"));
        assert!(!ids.contains(&pinned.id.as_str()));
        assert!(!ids.contains(&private.id.as_str()));
        assert!(!ids.contains(&loading.id.as_str()));
    }

    #[test]
    fn sleep_sweep_respects_split_and_timeout_zero() {
        let mut state = BrowserState::default();
        let a = state.create_tab("https://a.example".into(), "A".into());
        let b = state.create_tab("https://b.example".into(), "B".into());
        state.activate_tab("tab-1");
        state.split_tab_ids = Some((a.id.clone(), b.id.clone()));
        let old = now_secs().saturating_sub(3600);
        for ws in &mut state.workspaces {
            for tab in &mut ws.tabs {
                tab.last_active = old;
            }
        }
        // Both tabs are in the split pair: neither is due.
        assert!(state.due_sleep_tabs(now_secs(), &[]).is_empty());
        state.split_tab_ids = None;
        // Split cleared, but a zero timeout disables sleeping entirely.
        state.tab_sleep_timeout_mins = 0;
        assert!(state.due_sleep_tabs(now_secs(), &[]).is_empty());
        state.tab_sleep_timeout_mins = 30;
        // tab-1 is the visible active tab, so only a and b are due.
        let due = state.due_sleep_tabs(now_secs(), &[]);
        let ids: Vec<&str> = due.iter().map(|(id, _, _)| id.as_str()).collect();
        assert_eq!(ids, vec![a.id.as_str(), b.id.as_str()]);
    }

    #[test]
    fn sleep_and_wake_round_trip() {
        let mut state = BrowserState::default();
        let first = state.create_tab("https://sleepy.example".into(), "sleepy".into());
        let second = state.create_tab("https://awake.example".into(), "awake".into());
        // `first` is idle now that `second` is active: it may sleep.
        assert!(state.sleep_tab(&first.id));
        // The active tab refuses to sleep.
        assert!(!state.sleep_tab(&second.id));
        // Activating the slept tab wakes it and restarts its idle clock.
        state.activate_tab(&first.id);
        let woken = state.active_tab().unwrap();
        assert!(!woken.sleeping);
        assert!(woken.last_active >= now_secs().saturating_sub(2));
    }

    #[test]
    fn old_session_tabs_are_not_slept_on_load() {
        // Sessions written before last_active existed load with 0;
        // normalize() must stamp them so the sweep cannot fire at once.
        let json = r##"{"workspaces":[{"id":"ws-personal","name":"Personal","accent":"#8fd0a8","compact_sidebar":false,"tabs":[{"id":"tab-1","title":"DuckDuckGo","url":"https://duckduckgo.com","pinned":false,"sleeping":false}],"active_tab_id":"tab-1"}],"active_workspace_id":"ws-personal","split_tab_ids":null,"layout":"collapsed","auto_hide":"none","bookmarks":[],"pinned":[],"history":[],"closed_tabs":[],"theme_mode":"dark","accent":"#8fd0a8","adblock_allowlist":[],"next_tab_seq":2}"##;
        let mut state: BrowserState = serde_json::from_str(json).unwrap();
        // load() runs normalize(); mirror that here.
        state.normalize();
        let tab = state.active_tab().unwrap();
        assert!(tab.last_active > 0);
        assert!(state.due_sleep_tabs(now_secs(), &[]).is_empty());
    }

    #[test]
    fn tab_zoom_level_is_remembered() {
        let mut state = BrowserState::default();
        let tab = state.create_tab("https://zoom.example".into(), "zoom".into());
        state.set_tab_zoom(&tab.id, 0.5);
        assert_eq!(state.active_tab().unwrap().zoom_level, 0.5);
    }

    #[test]
    fn old_session_without_layout_before_collapsed_loads_vertical() {
        // Sessions written before the field existed have no
        // layout_before_collapsed; they must load as "vertical".
        let json = r##"{"workspaces":[{"id":"ws-personal","name":"Personal","accent":"#8fd0a8","compact_sidebar":false,"tabs":[],"active_tab_id":null}],"active_workspace_id":"ws-personal","split_tab_ids":null,"layout":"collapsed","auto_hide":"none","bookmarks":[],"pinned":[],"history":[],"closed_tabs":[],"theme_mode":"dark","accent":"#8fd0a8","adblock_allowlist":[],"next_tab_seq":2}"##;
        let state: BrowserState = serde_json::from_str(json).unwrap();
        assert_eq!(state.layout, "collapsed");
        assert_eq!(state.layout_before_collapsed, "vertical");
    }
}
