use std::path::{Path, PathBuf};

use crate::privacy::PrivacyEngine;
use crate::workspace::BrowserState;

/// Cross-platform CEF integration bridge (hooks into `CefResourceRequestHandler::OnBeforeResourceLoad`
/// when compiled with `--features cef` and bundled Chromium Embedded Framework binaries).
#[allow(dead_code)]
pub struct CefBridge<'a> {
    pub privacy: &'a PrivacyEngine,
    pub state: &'a BrowserState,
    pub profiles_dir: PathBuf,
}

#[allow(dead_code)]
#[derive(Debug, PartialEq, Eq)]
pub enum RequestDecision {
    Cancel,
    Continue(String),
}

#[allow(dead_code)]
impl<'a> CefBridge<'a> {
    pub fn new(privacy: &'a PrivacyEngine, state: &'a BrowserState, data_dir: &Path) -> Self {
        Self {
            privacy,
            state,
            profiles_dir: data_dir.join("profiles"),
        }
    }

    /// Storage partition path for a workspace's isolated `CefRequestContext`.
    pub fn workspace_profile_dir(&self, workspace_id: &str) -> PathBuf {
        self.profiles_dir.join(workspace_id)
    }

    /// Mirrors `CefResourceRequestHandler::OnBeforeResourceLoad`.
    pub fn on_before_resource_load(
        &self,
        url: &str,
        source_url: &str,
        resource_type: &str,
    ) -> RequestDecision {
        let sanitized = self.privacy.sanitize_url(url);
        if self.privacy.should_block(&sanitized, source_url, resource_type) {
            RequestDecision::Cancel
        } else {
            RequestDecision::Continue(sanitized)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cef_bridge_isolates_workspace_profiles_and_filters_requests() {
        let privacy = PrivacyEngine::new(&[]);
        let state = BrowserState::default();
        let bridge = CefBridge::new(&privacy, &state, Path::new("/tmp/vesper-test"));

        assert_ne!(
            bridge.workspace_profile_dir("ws-personal"),
            bridge.workspace_profile_dir("ws-work")
        );
        assert_eq!(
            bridge.on_before_resource_load(
                "https://doubleclick.net/pixel.js",
                "https://example.com",
                "script"
            ),
            RequestDecision::Cancel
        );
        assert_eq!(
            bridge.on_before_resource_load(
                "http://example.com/?fbclid=123&page=1",
                "https://example.com",
                "document"
            ),
            RequestDecision::Continue("https://example.com/?page=1".into())
        );
    }
}
