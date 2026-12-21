use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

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
pub struct BrowserState {
    pub workspaces: Vec<Workspace>,
    pub active_workspace_id: String,
    pub split_tab_ids: Option<(String, String)>,
    pub layout: String,
    #[serde(default = "default_auto_hide")]
    pub auto_hide: String,
    #[serde(default)]
    pub bookmarks: Vec<Bookmark>,
    #[serde(default)]
    pub pinned: Vec<PinnedSite>,
    pub next_tab_seq: usize,
}

fn default_auto_hide() -> String {
    "none".into()
}

impl Default for BrowserState {
    fn default() -> Self {
        let personal = Workspace {
            id: "ws-personal".into(),
            name: "Personal".into(),
            accent: "#7aa2f7".into(),
            compact_sidebar: false,
            tabs: vec![Tab {
                id: "tab-1".into(),
                title: "DuckDuckGo".into(),
                url: "https://duckduckgo.com".into(),
                pinned: false,
                sleeping: false,
            }],
            active_tab_id: Some("tab-1".into()),
        };
        Self {
            active_workspace_id: personal.id.clone(),
            workspaces: vec![personal],
            split_tab_ids: None,
            layout: "vertical".into(),
            auto_hide: "none".into(),
            bookmarks: vec![],
            pinned: vec![],
            next_tab_seq: 2,
        }
    }
}

impl BrowserState {
    pub fn load(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = fs::write(path, json);
        }
    }

    pub fn active_workspace(&self) -> Option<&Workspace> {
        self.workspaces
            .iter()
            .find(|w| w.id == self.active_workspace_id)
    }

    pub fn active_workspace_mut(&mut self) -> Option<&mut Workspace> {
        let id = self.active_workspace_id.clone();
        self.workspaces.iter_mut().find(|w| w.id == id)
    }

    pub fn active_tab_url(&self) -> Option<String> {
        let ws = self.active_workspace()?;
        let active_id = ws.active_tab_id.as_deref()?;
        ws.tabs.iter().find(|t| t.id == active_id).map(|t| t.url.clone())
    }

    pub fn create_tab(&mut self, url: String, title: String) -> Tab {
        let id = format!("tab-{}", self.next_tab_seq);
        self.next_tab_seq += 1;
        let tab = Tab {
            id: id.clone(),
            title,
            url,
            pinned: false,
            sleeping: false,
        };
        if let Some(ws) = self.active_workspace_mut() {
            ws.tabs.push(tab.clone());
            ws.active_tab_id = Some(id);
        }
        tab
    }

    pub fn close_tab(&mut self, tab_id: &str) -> Option<String> {
        let fallback_seq = self.next_tab_seq;
        let ws = self.active_workspace_mut()?;
        ws.tabs.retain(|t| t.id != tab_id);
        let added_fallback = ws.tabs.is_empty();
        if added_fallback {
            ws.tabs.push(Tab {
                id: format!("tab-{fallback_seq}"),
                title: "DuckDuckGo".into(),
                url: "https://duckduckgo.com".into(),
                pinned: false,
                sleeping: false,
            });
        }
        if ws.active_tab_id.as_deref() == Some(tab_id) || ws.active_tab_id.is_none() {
            ws.active_tab_id = ws.tabs.first().map(|t| t.id.clone());
        }
        let next_url = ws
            .active_tab_id
            .as_deref()
            .and_then(|aid| ws.tabs.iter().find(|t| t.id == aid).map(|t| t.url.clone()));
        if added_fallback {
            self.next_tab_seq += 1;
        }
        next_url
    }

    pub fn activate_tab(&mut self, tab_id: &str) -> Option<String> {
        let ws = self.active_workspace_mut()?;
        let url = ws.tabs.iter().find(|t| t.id == tab_id)?.url.clone();
        ws.active_tab_id = Some(tab_id.to_string());
        Some(url)
    }

    pub fn toggle_pin_tab(&mut self, tab_id: &str) {
        if let Some(ws) = self.active_workspace_mut() {
            if let Some(tab) = ws.tabs.iter_mut().find(|t| t.id == tab_id) {
                tab.pinned = !tab.pinned;
            }
        }
    }

    pub fn update_active_tab_url(&mut self, url: String) {
        let title = url
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .split('/')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("Page")
            .to_string();
        let fallback_seq = self.next_tab_seq;
        let mut created = false;
        if let Some(ws) = self.active_workspace_mut() {
            if let Some(active_id) = ws.active_tab_id.clone() {
                if let Some(tab) = ws.tabs.iter_mut().find(|t| t.id == active_id) {
                    tab.url = url;
                    tab.title = title;
                    return;
                }
            }
            let id = format!("tab-{fallback_seq}");
            ws.tabs.push(Tab {
                id: id.clone(),
                title,
                url,
                pinned: false,
                sleeping: false,
            });
            ws.active_tab_id = Some(id);
            created = true;
        }
        if created {
            self.next_tab_seq += 1;
        }
    }

    pub fn create_space(&mut self, name: String) -> String {
        let palette = ["#7aa2f7", "#9ece6a", "#bb9af7", "#f7768e", "#e0af68", "#7dcfff"];
        let accent = palette[self.workspaces.len() % palette.len()].to_string();
        let seq = self.next_tab_seq;
        self.next_tab_seq += 1;
        let ws_id = format!("ws-{seq}");
        let tab_id = format!("tab-{seq}");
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
            }],
            active_tab_id: Some(tab_id),
        };
        self.workspaces.push(ws);
        self.active_workspace_id = ws_id.clone();
        ws_id
    }

    pub fn delete_space(&mut self, ws_id: &str) {
        if self.workspaces.len() <= 1 {
            return;
        }
        self.workspaces.retain(|w| w.id != ws_id);
        if self.active_workspace_id == ws_id {
            if let Some(first) = self.workspaces.first() {
                self.active_workspace_id = first.id.clone();
            }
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

    pub fn toggle_split_view(&mut self, left_id: String, right_id: String) {
        if self.split_tab_ids.is_some() {
            self.split_tab_ids = None;
        } else {
            self.split_tab_ids = Some((left_id, right_id));
        }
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
        assert_eq!(state.active_tab_url().as_deref(), Some("https://example.com"));
        let next_url = state.close_tab(&t.id);
        assert!(next_url.is_some());
    }

    #[test]
    fn session_persists_to_disk_and_reloads() {
        let path = std::env::temp_dir().join(format!("vesper-session-{}.json", std::process::id()));
        let mut state = BrowserState::default();
        state.layout = "hybrid".into();
        state.create_tab("https://cafronic.com".into(), "cafronic.com".into());
        state.save(&path);

        let loaded = BrowserState::load(&path);
        assert_eq!(loaded.layout, "hybrid");
        assert_eq!(loaded.active_tab_url().as_deref(), Some("https://cafronic.com"));
        let _ = fs::remove_file(&path);
    }
}
