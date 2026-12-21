use adblock::request::Request;
use adblock::Engine;
use url::Url;

const TRACKING_PARAMS: &[&str] = &[
    "utm_source",
    "utm_medium",
    "utm_campaign",
    "utm_term",
    "utm_content",
    "utm_id",
    "fbclid",
    "gclid",
    "dclid",
    "mc_cid",
    "mc_eid",
    "igshid",
    "si",
    "ref_src",
    "spm",
];

/// Core network privacy engine: Brave's `adblock-rust` + HTTPS upgrade + tracking param stripping.
pub struct PrivacyEngine {
    blocker: Engine,
    pub https_only: bool,
    pub strip_tracking_params: bool,
}

impl PrivacyEngine {
    /// Initialize with default built-in filter rules (EasyList/EasyPrivacy rules can be appended at runtime).
    pub fn new(extra_rules: &[&str]) -> Self {
        let default_rules = [
            "||doubleclick.net^",
            "||googlesyndication.com^",
            "||googleadservices.com^",
            "||google-analytics.com^",
            "||googletagmanager.com^",
            "||adservice.google.com^",
            "||imasdk.googleapis.com^",
            "||youtube.com/pagead^",
            "||youtube.com/api/stats/ads^",
            "||youtube.com/ptracking^",
            "||youtube.com/get_midroll_info^",
            "||s.youtube.com/api/stats/ads^",
            "||facebook.net/tr^",
            "||connect.facebook.net^",
            "||scorecardresearch.com^",
            "||ads.yahoo.com^",
            "||taboola.com^",
            "||outbrain.com^",
            "||criteo.com^",
            "||pubmatic.com^",
            "||rubiconproject.com^",
            "||adnxs.com^",
        ];
        let mut all_rules = Vec::with_capacity(default_rules.len() + extra_rules.len());
        all_rules.extend(default_rules.iter().copied());
        all_rules.extend(extra_rules.iter().copied());

        let blocker = Engine::new_with_list_text(all_rules.join("\n"));
        Self {
            blocker,
            https_only: true,
            strip_tracking_params: true,
        }
    }

    /// Returns true if the request should be blocked before reaching Blink/network.
    pub fn should_block(&self, url: &str, source_url: &str, request_type: &str) -> bool {
        self.should_block_with_method(url, source_url, request_type, "GET")
    }

    /// Returns true if the request (with explicit HTTP method) should be blocked.
    pub fn should_block_with_method(
        &self,
        url: &str,
        source_url: &str,
        request_type: &str,
        method: &str,
    ) -> bool {
        match Request::new(url, source_url, request_type, method) {
            Ok(req) => self.blocker.check_network_request(&req).filter.is_some(),
            Err(_) => false,
        }
    }

    /// Upgrade HTTP -> HTTPS (except localhost/loopback) and strip known tracking query parameters.
    pub fn sanitize_url(&self, raw: &str) -> String {
        let Ok(mut parsed) = Url::parse(raw) else {
            return raw.to_string();
        };

        if self.https_only && parsed.scheme() == "http" {
            let is_local = matches!(
                parsed.host_str(),
                Some("localhost") | Some("127.0.0.1") | Some("::1")
            );
            if !is_local {
                let _ = parsed.set_scheme("https");
            }
        }

        if self.strip_tracking_params && parsed.query().is_some() {
            let kept: Vec<(String, String)> = parsed
                .query_pairs()
                .filter(|(k, _)| !TRACKING_PARAMS.contains(&k.as_ref()))
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect();

            if kept.is_empty() {
                parsed.set_query(None);
            } else {
                let mut serializer = parsed.query_pairs_mut();
                serializer.clear();
                for (k, v) in kept {
                    serializer.append_pair(&k, &v);
                }
            }
        }

        parsed.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_known_trackers_and_allows_normal_requests() {
        let engine = PrivacyEngine::new(&[]);
        assert!(engine.should_block(
            "https://www.google-analytics.com/analytics.js",
            "https://example.com",
            "script"
        ));
        assert!(!engine.should_block(
            "https://example.com/app.js",
            "https://example.com",
            "script"
        ));
    }

    #[test]
    fn upgrades_http_and_strips_tracking_params() {
        let engine = PrivacyEngine::new(&[]);
        let cleaned = engine.sanitize_url(
            "http://example.com/article?id=42&utm_source=twitter&fbclid=abc123",
        );
        assert_eq!(cleaned, "https://example.com/article?id=42");

        let local = engine.sanitize_url("http://localhost:3000/?utm_medium=test");
        assert_eq!(local, "http://localhost:3000/");
    }
}
