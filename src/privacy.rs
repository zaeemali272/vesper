use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::net::IpAddr;
use std::path::Path;

use adblock::Engine;
use adblock::request::Request;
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
    "gbraid",
    "wbraid",
    "dclid",
    "msclkid",
    "mc_cid",
    "mc_eid",
    "igshid",
    "ref_src",
    "spm",
    "_hsenc",
    "_hsmi",
    "_ga",
    "_gac",
    "yclid",
    "twclid",
    "fb_action_ids",
    "vero_id",
    "pk_campaign",
    "srsltid",
];

const DEFAULT_RULES: &[&str] = &[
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

/// Core network privacy engine: Brave's `adblock-rust` + HTTPS upgrade + tracking param stripping.
///
/// One instance is shared (behind an `Arc<RwLock<..>>`) by the IPC server and the
/// CEF IO thread. Compiling EasyList from text is expensive, so the compiled
/// engine is cached on disk in adblock-rust's serialized format and only
/// recompiled when the rule set changes.
pub struct PrivacyEngine {
    blocker: Engine,
    pub https_only: bool,
    pub strip_tracking_params: bool,
    pub rule_count: usize,
}

// SAFETY: adblock-rust's Engine is !Send/!Sync (Rc + RefCell internals).
// PrivacyEngine is only ever shared behind a Mutex (see ipc::AppContext),
// so all access is serialized and the engine is never touched concurrently.
unsafe impl Send for PrivacyEngine {}

fn rules_fingerprint(rules: &[String]) -> u64 {
    let mut hasher = DefaultHasher::new();
    env!("CARGO_PKG_VERSION").hash(&mut hasher);
    rules.len().hash(&mut hasher);
    for rule in rules {
        rule.hash(&mut hasher);
    }
    hasher.finish()
}

impl PrivacyEngine {
    /// Initialize with the built-in rules plus any extra (downloaded) filter rules.
    #[allow(dead_code)] // used by tests and embedders; main uses new_cached
    pub fn new(extra_rules: &[&str]) -> Self {
        let rules = Self::combined_rules(extra_rules);
        Self::from_rules(&rules, None)
    }

    /// Like `new`, but loads/saves the compiled engine from `cache_path`
    /// (a file path) so repeat launches skip parsing the full filter lists.
    pub fn new_cached(extra_rules: &[&str], cache_path: &Path) -> Self {
        let rules = Self::combined_rules(extra_rules);
        Self::from_rules(&rules, Some(cache_path))
    }

    fn combined_rules(extra_rules: &[&str]) -> Vec<String> {
        let mut rules = Vec::with_capacity(DEFAULT_RULES.len() + extra_rules.len());
        rules.extend(DEFAULT_RULES.iter().map(|r| (*r).to_string()));
        rules.extend(extra_rules.iter().map(|r| (*r).to_string()));
        rules
    }

    fn from_rules(rules: &[String], cache_path: Option<&Path>) -> Self {
        let fingerprint = rules_fingerprint(rules);
        if let Some(path) = cache_path
            && let Some(engine) = Self::load_serialized(path, fingerprint)
        {
            return Self {
                blocker: engine,
                https_only: true,
                strip_tracking_params: true,
                rule_count: rules.len(),
            };
        }

        let blocker = Engine::new_with_list_text(rules.join("\n"));

        if let Some(path) = cache_path {
            Self::save_serialized(path, fingerprint, &blocker);
        }

        Self {
            blocker,
            https_only: true,
            strip_tracking_params: true,
            rule_count: rules.len(),
        }
    }

    fn load_serialized(path: &Path, fingerprint: u64) -> Option<Engine> {
        let raw = std::fs::read(path).ok()?;
        // Layout: 8-byte little-endian fingerprint, then adblock-rust payload.
        let (head, payload) = raw.split_at_checked(8)?;
        if u64::from_le_bytes(head.try_into().ok()?) != fingerprint {
            return None;
        }
        let mut engine = Engine::new_with_list_text("");
        engine.deserialize(payload).ok()?;
        Some(engine)
    }

    fn save_serialized(path: &Path, fingerprint: u64, engine: &Engine) {
        let mut out = Vec::with_capacity(8 + 1024 * 1024);
        out.extend_from_slice(&fingerprint.to_le_bytes());
        out.extend_from_slice(&engine.serialize());
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        // Write-then-rename so a crash mid-write never leaves a torn cache.
        let tmp = path.with_extension("bin.tmp");
        if std::fs::write(&tmp, &out).is_ok() {
            let _ = std::fs::rename(&tmp, path);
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

    /// Cosmetic-filter CSS for a page: `display:none` rules from the loaded
    /// filter lists (EasyList element-hiding rules), via adblock-rust.
    /// Returns an empty string when nothing applies.
    #[cfg_attr(not(feature = "cef"), allow(dead_code))]
    pub fn cosmetic_css(&self, url: &str) -> String {
        let resources = self.blocker.url_cosmetic_resources(url);
        let mut selectors: Vec<&str> = resources
            .hide_selectors
            .iter()
            .map(String::as_str)
            // A selector must never be able to break out of the style rule.
            .filter(|s| !s.contains(['{', '}', ';', '<', '>']) && !s.trim().is_empty())
            .collect();
        if selectors.is_empty() {
            return String::new();
        }
        selectors.sort_unstable();
        format!("{} {{ display: none !important; }}", selectors.join(",\n"))
    }

    /// True for hosts that must never be HTTPS-upgraded: loopback, private LAN
    /// addresses, `.local` mDNS names and bare intranet hostnames.
    pub fn is_local_host(host: &str) -> bool {
        // A trailing dot is legal in DNS ("example.com." == "example.com")
        // but breaks IP parsing, so strip it before classifying.
        let host = host
            .trim_matches(['[', ']'])
            .trim_end_matches('.')
            .to_ascii_lowercase();
        // Parse IP literals first: an IPv6 address has no '.', so the bare
        // intranet-hostname check below would otherwise mark public IPv6 as local.
        if let Ok(ip) = host.parse::<IpAddr>() {
            let ip = match ip {
                IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
                    Some(v4) => IpAddr::V4(v4),
                    None => IpAddr::V6(v6),
                },
                other => other,
            };
            return ip.is_loopback()
                || ip.is_unspecified()
                || match ip {
                    // CGNAT 100.64.0.0/10, same as the JS side treats as
                    // local (no stable is_shared() yet: check it by hand).
                    IpAddr::V4(v4) => {
                        let o = v4.octets();
                        v4.is_private()
                            || v4.is_link_local()
                            || (o[0] == 100 && (64..=127).contains(&o[1]))
                    }
                    IpAddr::V6(v6) => v6.is_unique_local() || v6.is_unicast_link_local(),
                };
        }
        host == "localhost" || host.ends_with(".local") || !host.contains('.')
    }

    /// Upgrade HTTP -> HTTPS (except local hosts) and strip known tracking
    /// query parameters. Apply this to main-frame navigations only: rewriting
    /// subresource URLs can break signed URLs and mixed-content handling.
    pub fn sanitize_url(&self, raw: &str) -> String {
        sanitize_with(raw, self.https_only, self.strip_tracking_params)
    }
}

/// Free-function form of `PrivacyEngine::sanitize_url` for callers that only
/// have the two toggles (avoids compiling a throwaway engine).
pub fn sanitize_with(raw: &str, https_only: bool, strip_tracking_params: bool) -> String {
    {
        let Ok(mut parsed) = Url::parse(raw) else {
            return raw.to_string();
        };

        if https_only && parsed.scheme() == "http" {
            let is_local = parsed
                .host_str()
                .map(PrivacyEngine::is_local_host)
                .unwrap_or(true);
            if !is_local {
                let _ = parsed.set_scheme("https");
            }
        }

        if strip_tracking_params && parsed.query().is_some() {
            let kept: Vec<(String, String)> = parsed
                .query_pairs()
                .filter(|(k, _)| {
                    // Query names are case-insensitive for matching:
                    // ?UTM_Source= is the same tracker as ?utm_source=.
                    let lower = k.to_ascii_lowercase();
                    !TRACKING_PARAMS.contains(&lower.as_str())
                })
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
        let cleaned = engine
            .sanitize_url("http://example.com/article?id=42&utm_source=twitter&fbclid=abc123");
        assert_eq!(cleaned, "https://example.com/article?id=42");

        let local = engine.sanitize_url("http://localhost:3000/?utm_medium=test");
        assert_eq!(local, "http://localhost:3000/");
    }

    #[test]
    fn never_upgrades_local_or_lan_hosts() {
        let engine = PrivacyEngine::new(&[]);
        for url in [
            "http://127.0.0.1:7878/",
            "http://192.168.1.10/admin",
            "http://10.0.0.5/",
            "http://nas.local/",
            "http://router/",
            "http://[::1]:8080/",
        ] {
            assert_eq!(engine.sanitize_url(url), url, "{url} must stay http");
        }
        assert_eq!(
            engine.sanitize_url("http://example.com/"),
            "https://example.com/"
        );
    }

    #[test]
    fn is_local_host_classifies_loopback_lan_mdns_and_intranet_names() {
        for host in [
            "localhost",
            "LOCALHOST",
            "127.0.0.1",
            "0.0.0.0",
            "192.168.1.10",
            "10.0.0.5",
            "172.16.0.1",
            "169.254.1.2",
            // CGNAT 100.64.0.0/10 is local, like the JS side treats it.
            "100.64.0.5",
            // A trailing dot is legal DNS and must not change the verdict.
            "192.168.1.1.",
            "localhost.",
            "::1",
            "[::1]",
            "fd00::1",
            "nas.local",
            "NAS.LOCAL",
            "router",
            "intranet",
        ] {
            assert!(PrivacyEngine::is_local_host(host), "{host} must be local");
        }
        for host in [
            "example.com",
            "example.local.evil.test",
            "8.8.8.8",
            "2001:4860:4860::8888",
        ] {
            assert!(
                !PrivacyEngine::is_local_host(host),
                "{host} must not be local"
            );
        }
    }

    #[test]
    fn sanitize_with_strips_tracking_params_case_insensitively() {
        // ?UTM_Source= is the same tracker as ?utm_source=.
        assert_eq!(
            sanitize_with("https://example.com/?UTM_Source=x&id=1", true, true),
            "https://example.com/?id=1"
        );
        assert_eq!(
            sanitize_with("https://example.com/?_GA=abc&Fbclid=def&id=1", true, true),
            "https://example.com/?id=1"
        );
    }

    #[test]
    fn sanitize_with_upgrades_public_http_and_respects_toggles() {
        assert_eq!(
            sanitize_with("http://example.com", true, true),
            "https://example.com/"
        );
        assert_eq!(
            sanitize_with("http://example.com/path?a=1", true, true),
            "https://example.com/path?a=1"
        );
        assert_eq!(
            sanitize_with("http://example.com/?utm_source=x", false, true),
            "http://example.com/"
        );
        assert_eq!(
            sanitize_with("http://example.com/?utm_source=x", true, false),
            "https://example.com/?utm_source=x"
        );
        assert_eq!(sanitize_with("not a url", true, true), "not a url");
    }

    #[test]
    fn sanitize_with_strips_only_known_tracking_params() {
        for param in TRACKING_PARAMS {
            let raw = format!("https://example.com/article?id=42&{param}=value&lang=en");
            assert_eq!(
                sanitize_with(&raw, true, true),
                "https://example.com/article?id=42&lang=en",
                "{param} must be stripped"
            );
        }
        // Removing the only query parameter leaves no trailing '?'.
        assert_eq!(
            sanitize_with("https://example.com/article?fbclid=abc", true, true),
            "https://example.com/article"
        );
        // Ordinary and signed-URL parameters on subresources are left alone.
        for raw in [
            "https://cdn.example.com/img.png?X-Amz-Signature=deadbeef&X-Amz-Expires=300",
            "https://cdn.example.com/app.js?sig=abc123&v=2",
            "https://example.com/search?q=rust&page=2",
        ] {
            assert_eq!(
                sanitize_with(raw, true, true),
                raw,
                "{raw} must stay intact"
            );
        }
    }

    #[test]
    fn cosmetic_css_uses_filter_list_selectors() {
        let engine = PrivacyEngine::new(&["example.com##.ad-banner", "##.generic-ad"]);
        let css = engine.cosmetic_css("https://example.com/page");
        assert!(css.contains(".ad-banner"), "css was: {css}");
        assert!(css.contains("display: none !important"));
    }

    #[test]
    fn serialized_cache_roundtrips_and_invalidates() {
        let dir = std::env::temp_dir().join(format!("vesper-engine-cache-{}", std::process::id()));
        let cache = dir.join("engine.bin");
        let _ = std::fs::remove_dir_all(&dir);

        let first = PrivacyEngine::new_cached(&["||tracker.example^"], &cache);
        assert!(cache.exists());
        assert!(first.should_block("https://tracker.example/x.js", "https://a.com", "script"));

        // Second load comes from the serialized cache and still blocks.
        let second = PrivacyEngine::new_cached(&["||tracker.example^"], &cache);
        assert!(second.should_block("https://tracker.example/x.js", "https://a.com", "script"));

        // A changed rule set must not reuse the stale cache.
        let third = PrivacyEngine::new_cached(&["||other.example^"], &cache);
        assert!(!third.should_block("https://tracker.example/x.js", "https://a.com", "script"));
        assert!(third.should_block("https://other.example/x.js", "https://a.com", "script"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
