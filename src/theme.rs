use directories::BaseDirs;
use serde::{Deserialize, Serialize};
use std::fs;

/// Browser chrome palette. These defaults must match the CSS variables in
/// `ui/styles.css` exactly, so first paint and post-sync paint are identical
/// (no colour flash when the state arrives).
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
            background: "#0c0f10".into(),
            surface: "#14181a".into(),
            surface_hover: "#1f2629".into(),
            accent: "#8fd0a8".into(),
            text: "#e7ebe9".into(),
            muted: "#9aa5a0".into(),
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
            let pick = |key: &str, slot: &mut String| {
                if let Some(v) = val.get(key).and_then(|v| v.as_str())
                    && is_hex_color(v)
                {
                    *slot = v.to_string();
                }
            };
            pick("background", &mut theme.background);
            pick("surface_container", &mut theme.surface);
            pick("primary", &mut theme.accent);
            pick("on_surface", &mut theme.text);
        }
        theme
    }
}

fn is_hex_color(v: &str) -> bool {
    let hex = v.trim().strip_prefix('#').unwrap_or("");
    matches!(hex.len(), 3 | 6 | 8) && hex.chars().all(|c| c.is_ascii_hexdigit())
}
