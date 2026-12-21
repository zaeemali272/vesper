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

pub const THEME_MODES: &[&str] = &["auto", "dark", "amoled", "light"];
#[allow(dead_code)] // mirrored by the chrome UI swatch row
pub const ACCENT_COLORS: &[&str] = &[
    "#8fd0a8", "#8fc3e8", "#b4a7e8", "#e29bb0", "#e0b184", "#e8e3a1", "#7fd4c1", "#f0f0f0",
];

impl Theme {
    /// Palette for a theme mode + accent. `auto` resolves to dark here;
    /// the chrome UI resolves auto against the OS colour scheme live and
    /// reports the effective surface back through /api/theme.
    pub fn palette(mode: &str, accent: &str) -> Self {
        let accent = if is_hex_color(accent) {
            accent.to_string()
        } else {
            "#8fd0a8".into()
        };
        match mode {
            "amoled" => Self {
                background: "#000000".into(),
                surface: "#050607".into(),
                surface_hover: "#12161a".into(),
                accent,
                text: "#f2f5f3".into(),
                muted: "#8b968f".into(),
            },
            "light" => Self {
                background: "#eef1ef".into(),
                surface: "#f7f9f7".into(),
                surface_hover: "#e3e9e4".into(),
                accent,
                text: "#18201b".into(),
                muted: "#5d6a61".into(),
            },
            _ => Self {
                accent,
                ..Self::default()
            },
        }
    }

    /// Background colour as ARGB for CEF frame backgrounds, so frame
    /// strips match the sidebar/topbar exactly (one themed colour).
    pub fn background_argb(&self) -> u32 {
        let hex = self.background.trim().trim_start_matches('#');
        u32::from_str_radix(hex, 16)
            .map(|v| 0xff00_0000 | v)
            .unwrap_or(0xff0c_0f10)
    }
}
