use directories::BaseDirs;
use serde::{Deserialize, Serialize};
use std::fs;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Theme {
    pub background: String,
    pub surface: String,
    pub surface_hover: String,
    pub accent: String,
    pub text: String,
    pub muted: String,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            background: "#11111b".into(),
            surface: "#1e1e2e".into(),
            surface_hover: "#313244".into(),
            accent: "#89b4fa".into(),
            text: "#cdd6f4".into(),
            muted: "#a6adc8".into(),
        }
    }
}

impl Theme {
    /// Loads Vesper's built-in theme, optionally syncing colors from Zenith's palette if present.
    pub fn load() -> Self {
        let mut theme = Self::default();
        let Some(base) = BaseDirs::new() else {
            return theme;
        };
        let zenith_palette = base.cache_dir().join("zenith").join("colors.json");
        let Ok(raw) = fs::read_to_string(zenith_palette) else {
            return theme;
        };
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
            if let Some(bg) = val.get("background").and_then(|v| v.as_str()) {
                theme.background = bg.to_string();
            }
            if let Some(surf) = val.get("surface_container").and_then(|v| v.as_str()) {
                theme.surface = surf.to_string();
            }
            if let Some(acc) = val.get("primary").and_then(|v| v.as_str()) {
                theme.accent = acc.to_string();
            }
            if let Some(txt) = val.get("on_surface").and_then(|v| v.as_str()) {
                theme.text = txt.to_string();
            }
        }
        theme
    }
}
