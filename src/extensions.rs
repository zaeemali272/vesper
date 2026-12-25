//! Vesper's own extension manager.
//!
//! CEF has no Chrome Web Store install flow, so Vesper installs extensions
//! itself: download the CRX package from Google's update endpoint, strip
//! the CRX header, unpack into `<data_dir>/extensions/<id>/`, and load it
//! at startup via `--load-extension`. Nothing touches any other browser's
//! profile. Enable/disable is a `.vesper-disabled` marker file; changes
//! apply on restart (CEF loads extensions at process start).

use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use serde::Serialize;

pub const DISABLED_MARKER: &str = ".vesper-disabled";

#[derive(Debug, Clone, Serialize)]
pub struct ExtensionInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub enabled: bool,
    /// Chrome API permissions (e.g. "tabs", "storage") — what the
    /// extension can do inside the browser.
    #[serde(default)]
    pub permissions: Vec<String>,
    /// Host patterns the extension can read/change (e.g.
    /// "*://*.example.com/*", "<all_urls>").
    #[serde(default)]
    pub host_permissions: Vec<String>,
    /// Permissions the extension may request later, not yet granted.
    #[serde(default)]
    pub optional_permissions: Vec<String>,
    /// Update URL from the manifest, if the extension declares one.
    #[serde(default)]
    pub update_url: String,
}

/// Outcome of an update check for one extension.
#[derive(Debug, Clone, Serialize)]
pub struct ExtensionUpdate {
    pub id: String,
    pub updated: bool,
    pub version: String,
    pub previous_version: Option<String>,
    pub message: String,
}

pub fn extensions_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("extensions")
}

/// A bare Chrome Web Store extension id: exactly 32 lowercase letters a-p.
pub fn is_valid_extension_id(id: &str) -> bool {
    id.len() == 32 && id.chars().all(|c| ('a'..='p').contains(&c))
}

/// Extract a 32-char [a-p] extension id from a raw id or a Web Store URL.
pub fn parse_extension_id(input: &str) -> Option<String> {
    let input = input.trim();
    if is_valid_extension_id(input) {
        return Some(input.to_string());
    }
    input
        .split(|c: char| !c.is_ascii_alphanumeric())
        .find(|part| is_valid_extension_id(part))
        .map(str::to_string)
}

fn manifest_field(manifest: &serde_json::Value, key: &str) -> String {
    manifest
        .get(key)
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string()
}

/// Split a manifest permission list into (API permissions, host
/// patterns). MV2 mixes both in one `permissions` array; MV3 keeps
/// hosts in `host_permissions`. A host pattern contains `://`, starts
/// with `*`, or is `<all_urls>`.
fn split_permissions(manifest: &serde_json::Value, key: &str) -> (Vec<String>, Vec<String>) {
    let mut api = Vec::new();
    let mut hosts = Vec::new();
    if let Some(list) = manifest.get(key).and_then(|v| v.as_array()) {
        for entry in list.iter().filter_map(|v| v.as_str()) {
            if entry.contains("://") || entry.starts_with('*') || entry == "<all_urls>" {
                hosts.push(entry.to_string());
            } else {
                api.push(entry.to_string());
            }
        }
    }
    (api, hosts)
}

/// Compare dotted version strings numerically (`1.10` > `1.9`,
/// missing parts count as 0). Non-numeric segments compare as 0.
pub fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let parse = |v: &str| {
        v.split('.')
            .map(|part| {
                part.chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect::<String>()
                    .parse::<u64>()
                    .unwrap_or(0)
            })
            .collect::<Vec<u64>>()
    };
    let (a, b) = (parse(a), parse(b));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (
            a.get(i).copied().unwrap_or(0),
            b.get(i).copied().unwrap_or(0),
        );
        match x.cmp(&y) {
            Ordering::Equal => continue,
            other => return other,
        }
    }
    Ordering::Equal
}

/// Resolve `__MSG_x__` placeholders from `_locales/<lang>/messages.json`.
fn resolve_msg(dir: &Path, manifest: &serde_json::Value, value: &str) -> String {
    let Some(key) = value
        .strip_prefix("__MSG_")
        .and_then(|v| v.strip_suffix("__"))
    else {
        return value.to_string();
    };
    let lang = manifest_field(manifest, "default_locale");
    for candidate in [lang.as_str(), "en", "en_US"] {
        if candidate.is_empty() {
            continue;
        }
        // A crafted manifest must not escape `_locales` via its locale.
        if candidate.contains(['/', '\\']) || candidate == ".." || candidate.contains("..") {
            continue;
        }
        let path = dir.join("_locales").join(candidate).join("messages.json");
        if let Ok(text) = std::fs::read_to_string(&path)
            && let Ok(json) = serde_json::from_str::<serde_json::Value>(&text)
            && let Some(msg) = json
                .get(key)
                .and_then(|m| m.get("message"))
                .and_then(|m| m.as_str())
        {
            return msg.to_string();
        }
    }
    value.to_string()
}

pub fn list_extensions(data_dir: &Path) -> Vec<ExtensionInfo> {
    let dir = extensions_dir(data_dir);
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return out;
    };
    for entry in entries.flatten() {
        // Skip dot-directories: orphaned `.staging-*` leftovers from
        // an interrupted install are not extensions.
        let file_name = entry.file_name();
        if file_name.to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        let Ok(text) = std::fs::read_to_string(path.join("manifest.json")) else {
            continue;
        };
        let Ok(manifest) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        let id = file_name.to_string_lossy().into_owned();
        let name = resolve_msg(&path, &manifest, &manifest_field(&manifest, "name"));
        // Required permissions: MV2 mixes API + hosts in `permissions`;
        // MV3 keeps hosts in `host_permissions`.
        let (permissions, mut host_permissions) = split_permissions(&manifest, "permissions");
        if let Some(list) = manifest.get("host_permissions").and_then(|v| v.as_array()) {
            for entry in list.iter().filter_map(|v| v.as_str()) {
                host_permissions.push(entry.to_string());
            }
        }
        // Optional permissions are not granted yet — the extension may
        // ask for them later. Keep API + host entries together here so
        // the UI can show them under one "may ask later" heading.
        let (optional_api, optional_hosts) = split_permissions(&manifest, "optional_permissions");
        let mut optional_permissions = optional_api;
        optional_permissions.extend(optional_hosts);
        out.push(ExtensionInfo {
            name: if name.is_empty() { id.clone() } else { name },
            version: manifest_field(&manifest, "version"),
            description: resolve_msg(&path, &manifest, &manifest_field(&manifest, "description")),
            enabled: !path.join(DISABLED_MARKER).exists(),
            id,
            permissions,
            host_permissions,
            optional_permissions,
            update_url: manifest_field(&manifest, "update_url"),
        });
    }
    out.sort_by_key(|e| e.name.to_lowercase());
    out
}

/// Strip a CRX v2/v3 header, returning the embedded ZIP bytes.
fn crx_to_zip(bytes: &[u8]) -> Result<&[u8], String> {
    if bytes.len() < 16 || &bytes[0..4] != b"Cr24" {
        // Maybe it is already a plain zip.
        if bytes.starts_with(b"PK\x03\x04") {
            return Ok(bytes);
        }
        return Err("downloaded package is not a CRX file".into());
    }
    let version = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    let header_len = match version {
        2 => {
            let pubkey = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
            let sig = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
            16 + pubkey + sig
        }
        3 => 12 + u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize,
        _ => return Err(format!("unsupported CRX version {version}")),
    };
    bytes
        .get(header_len..)
        .ok_or_else(|| "truncated CRX package".to_string())
}

fn unpack_zip(zip_bytes: &[u8], dest: &Path) -> Result<(), String> {
    let mut archive =
        zip::ZipArchive::new(Cursor::new(zip_bytes)).map_err(|e| format!("bad package: {e}"))?;
    if archive.len() > 10_000 {
        return Err("package has too many files".into());
    }
    let mut total: u64 = 0;
    for i in 0..archive.len() {
        let mut file = archive
            .by_index(i)
            .map_err(|e| format!("bad package entry: {e}"))?;
        let Some(rel) = file.enclosed_name() else {
            continue; // path traversal attempt: skip
        };
        total += file.size();
        if total > 200 * 1024 * 1024 {
            return Err("package too large".into());
        }
        let out = dest.join(rel);
        if file.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
        } else {
            if let Some(parent) = out.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let mut buf = Vec::new();
            file.read_to_end(&mut buf).map_err(|e| e.to_string())?;
            std::fs::write(&out, buf).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Download + unpack an extension from the Chrome Web Store by id.
/// Refuses to overwrite a newer (or equal) installed version unless
/// `force` is set — a plain install never silently downgrades.
pub fn install_extension(data_dir: &Path, input: &str) -> Result<ExtensionInfo, String> {
    install_extension_force(data_dir, input, false)
}

/// Install, allowing a reinstall/downgrade when `force` is set.
pub fn install_extension_force(
    data_dir: &Path,
    input: &str,
    force: bool,
) -> Result<ExtensionInfo, String> {
    let id = parse_extension_id(input)
        .ok_or("paste a Chrome Web Store link or a 32-character extension id")?;
    let bytes = download_extension(&id)?;
    let zip_bytes = crx_to_zip(&bytes)?;
    match install_package(data_dir, &id, zip_bytes, force)? {
        PackageOutcome::Installed(info) => Ok(info),
        PackageOutcome::AlreadyCurrent(info) => {
            Err(format!("already installed (v{})", info.version))
        }
        PackageOutcome::OlderThanInstalled { installed, package } => Err(format!(
            "downgrade refused: installed v{installed}, package v{package}"
        )),
    }
}

/// What installing a downloaded package decided to do.
enum PackageOutcome {
    Installed(ExtensionInfo),
    AlreadyCurrent(ExtensionInfo),
    OlderThanInstalled { installed: String, package: String },
}

/// Install an already-downloaded package. Pure filesystem work (no
/// network), so it is unit-testable. The swap is atomic-ish: the old
/// install is moved aside first and restored if the swap fails, so a
/// crash can never leave the extension half-installed; a disabled
/// extension stays disabled across the update.
fn install_package(
    data_dir: &Path,
    id: &str,
    zip_bytes: &[u8],
    force: bool,
) -> Result<PackageOutcome, String> {
    let dest = extensions_dir(data_dir).join(id);
    let staging = extensions_dir(data_dir).join(format!(".staging-{id}"));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    let unpacked = unpack_zip(zip_bytes, &staging).and_then(|_| {
        if !staging.join("manifest.json").exists() {
            return Err("package has no manifest.json".to_string());
        }
        Ok(())
    });
    if let Err(err) = unpacked {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(err);
    }
    // Version gate before touching the installed copy.
    let new_version = manifest_version(&staging);
    if !force && let Some(installed) = list_extensions(data_dir).into_iter().find(|e| e.id == id) {
        match compare_versions(&new_version, &installed.version) {
            std::cmp::Ordering::Less => {
                let _ = std::fs::remove_dir_all(&staging);
                return Ok(PackageOutcome::OlderThanInstalled {
                    installed: installed.version,
                    package: new_version,
                });
            }
            std::cmp::Ordering::Equal => {
                let _ = std::fs::remove_dir_all(&staging);
                return Ok(PackageOutcome::AlreadyCurrent(installed));
            }
            std::cmp::Ordering::Greater => {}
        }
    }
    let was_disabled = dest.join(DISABLED_MARKER).exists();
    let backup = extensions_dir(data_dir).join(format!(".old-{id}"));
    let _ = std::fs::remove_dir_all(&backup);
    let had_old = dest.exists();
    if had_old {
        std::fs::rename(&dest, &backup).map_err(|e| e.to_string())?;
    }
    if let Err(e) = std::fs::rename(&staging, &dest) {
        if had_old {
            let _ = std::fs::rename(&backup, &dest);
        }
        return Err(e.to_string());
    }
    let _ = std::fs::remove_dir_all(&backup);
    if was_disabled {
        let _ = std::fs::write(dest.join(DISABLED_MARKER), "disabled in Vesper settings\n");
    }
    list_extensions(data_dir)
        .into_iter()
        .find(|e| e.id == id)
        .map(PackageOutcome::Installed)
        .ok_or_else(|| "installed but could not be read back".to_string())
}

fn manifest_version(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("manifest.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .map(|manifest| manifest_field(&manifest, "version"))
        .unwrap_or_default()
}

/// Re-download an installed extension and install it only when the
/// store version is newer. "Already latest" is a normal outcome, not
/// an error. Note: the Web Store update endpoint only serves the full
/// CRX, so checking means downloading; a lightweight update-check
/// (update2 XML) is future work.
pub fn update_extension(data_dir: &Path, id: &str) -> Result<ExtensionUpdate, String> {
    let before = list_extensions(data_dir)
        .into_iter()
        .find(|e| e.id == id)
        .ok_or("extension not found")?;
    let bytes = download_extension(id)?;
    let zip_bytes = crx_to_zip(&bytes)?;
    match install_package(data_dir, id, zip_bytes, false)? {
        PackageOutcome::Installed(info) => Ok(ExtensionUpdate {
            id: id.to_string(),
            updated: true,
            version: info.version.clone(),
            previous_version: Some(before.version.clone()),
            message: format!("updated v{} → v{}", before.version, info.version),
        }),
        PackageOutcome::AlreadyCurrent(info) => Ok(ExtensionUpdate {
            id: id.to_string(),
            updated: false,
            version: info.version.clone(),
            previous_version: None,
            message: format!("already on latest version (v{})", info.version),
        }),
        PackageOutcome::OlderThanInstalled { installed, package } => Ok(ExtensionUpdate {
            id: id.to_string(),
            updated: false,
            version: installed.clone(),
            previous_version: None,
            message: format!(
                "installed v{installed} is newer than the store version (v{package}); keeping installed"
            ),
        }),
    }
}

/// Update every installed extension, one at a time. A failure for one
/// extension is reported in its row instead of aborting the rest.
pub fn update_all_extensions(data_dir: &Path) -> Vec<ExtensionUpdate> {
    list_extensions(data_dir)
        .into_iter()
        .map(|ext| {
            update_extension(data_dir, &ext.id).unwrap_or_else(|err| ExtensionUpdate {
                id: ext.id.clone(),
                updated: false,
                version: ext.version.clone(),
                previous_version: None,
                message: format!("update check failed: {err}"),
            })
        })
        .collect()
}

/// (os, arch, os_arch, nacl_arch, user agent) for the Web Store
/// download endpoint, derived from the build target instead of the
/// old hard-coded Linux/Chrome-131 values (which broke Windows).
fn download_platform() -> (&'static str, &'static str, &'static str, &'static str) {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", _) => ("win", "x64", "x86_64", "x86-64"),
        ("macos", "aarch64") => ("mac", "arm64", "aarch64", "arm64"),
        ("macos", _) => ("mac", "x64", "x86_64", "x86-64"),
        (_, "aarch64") => ("linux", "arm64", "aarch64", "arm64"),
        _ => ("linux", "x64", "x86_64", "x86-64"),
    }
}

fn download_extension(id: &str) -> Result<Vec<u8>, String> {
    let (os, arch, os_arch, nacl_arch) = download_platform();
    let url = format!(
        "https://clients2.google.com/service/update2/crx?response=redirect\
         &os={os}&arch={arch}&os_arch={os_arch}&nacl_arch={nacl_arch}&prod=chromiumcrx\
         &prodchannel=unknown&prodversion=158.0.6778.85&lang=en-US\
         &acceptformat=crx2,crx3&x=id%3D{id}%26installsource%3Dondemand%26uc"
    );
    let tmp = std::env::temp_dir().join(format!("vesper-ext-{id}.crx"));
    let status = std::process::Command::new("curl")
        .args([
            "-fsSL",
            "--max-time",
            "60",
            "--max-filesize",
            "104857600",
            "-A",
            "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 Chrome/158.0.0.0 Safari/537.36",
            "-o",
        ])
        .arg(&tmp)
        .arg(&url)
        .status()
        .map_err(|e| format!("download failed: {e}"))?;
    if !status.success() {
        let _ = std::fs::remove_file(&tmp);
        return Err("download failed — check the link/id and your connection".into());
    }
    let bytes = std::fs::read(&tmp).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&tmp);
    Ok(bytes)
}

fn safe_ext_path(data_dir: &Path, id: &str) -> Option<PathBuf> {
    if id.is_empty() || id.contains(['/', '\\']) || id.contains("..") || id.starts_with('.') {
        return None;
    }
    Some(extensions_dir(data_dir).join(id))
}

pub fn set_enabled(data_dir: &Path, id: &str, enabled: bool) -> Result<(), String> {
    let path = safe_ext_path(data_dir, id).ok_or("invalid extension id")?;
    if !path.join("manifest.json").exists() {
        return Err("extension not found".into());
    }
    let marker = path.join(DISABLED_MARKER);
    if enabled {
        let _ = std::fs::remove_file(marker);
        Ok(())
    } else {
        std::fs::write(marker, "disabled in Vesper settings\n").map_err(|e| e.to_string())
    }
}

pub fn remove_extension(data_dir: &Path, id: &str) -> Result<(), String> {
    let path = safe_ext_path(data_dir, id).ok_or("invalid extension id")?;
    if !path.exists() {
        return Err("extension not found".into());
    }
    std::fs::remove_dir_all(path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ids_from_urls() {
        let id = "bkdgflcldnnnapblkhphbgpggdiikppg";
        assert_eq!(parse_extension_id(id).as_deref(), Some(id));
        assert_eq!(
            parse_extension_id(
                "https://chromewebstore.google.com/detail/duckduckgo/bkdgflcldnnnapblkhphbgpggdiikppg"
            )
            .as_deref(),
            Some(id)
        );
        assert_eq!(parse_extension_id("not an id"), None);
    }

    #[test]
    fn valid_extension_ids_are_strict() {
        // The scheme handler gates installs on this: anything lax here
        // reopens the silent-install hole.
        assert!(is_valid_extension_id("bkdgflcldnnnapblkhphbgpggdiikppg"));
        assert!(!is_valid_extension_id("bkdgflcldnnnapblkhphbgpggdiikpp")); // 31
        assert!(!is_valid_extension_id("bkdgflcldnnnapblkhphbgpggdiikppgX")); // 33
        assert!(!is_valid_extension_id("BKDCFLCLDNNNAPBLKHPHBGPGDIIKPPG")); // upper
        assert!(!is_valid_extension_id("bkdgflcldnnnapblkhphbgpggdiikppq")); // 'q'
        assert!(!is_valid_extension_id("bkdgflcldnnnapblkhphbgpggdiikpp1")); // digit
        assert!(!is_valid_extension_id(""));
    }

    #[test]
    fn version_compare_is_numeric_not_lexical() {
        use std::cmp::Ordering::*;
        assert_eq!(compare_versions("1.10", "1.9"), Greater);
        assert_eq!(compare_versions("1.2", "1.2.0"), Equal);
        assert_eq!(compare_versions("2.0", "1.9.9"), Greater);
        assert_eq!(compare_versions("1.0", "1.0.1"), Less);
        assert_eq!(compare_versions("", "0"), Equal);
        assert_eq!(compare_versions("1.2.3", "1.2.3"), Equal);
    }

    #[test]
    fn permissions_split_api_from_hosts() {
        let manifest: serde_json::Value = serde_json::from_str(
            r#"{"permissions":["tabs","storage","*://*.example.com/*","https://api.example.com/*","<all_urls>"],
                "host_permissions":["*://other.example/*"],
                "optional_permissions":["bookmarks","*://optional.example/*"]}"#,
        )
        .unwrap();
        let (api, hosts) = split_permissions(&manifest, "permissions");
        assert_eq!(api, vec!["tabs", "storage"]);
        assert_eq!(
            hosts,
            vec![
                "*://*.example.com/*",
                "https://api.example.com/*",
                "<all_urls>"
            ]
        );
        let (opt_api, opt_hosts) = split_permissions(&manifest, "optional_permissions");
        assert_eq!(opt_api, vec!["bookmarks"]);
        assert_eq!(opt_hosts, vec!["*://optional.example/*"]);
        let (mv3_api, mv3_hosts) = split_permissions(&manifest, "host_permissions");
        assert!(mv3_api.is_empty());
        assert_eq!(mv3_hosts, vec!["*://other.example/*"]);
    }

    /// Build a minimal extension package (plain zip) in memory.
    fn package_bytes(version: &str, name: &str) -> Vec<u8> {
        use std::io::{Cursor, Write};
        let mut buf = Cursor::new(Vec::new());
        let mut zip = zip::ZipWriter::new(&mut buf);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zip.start_file("manifest.json", options).unwrap();
        zip.write_all(
            format!(r#"{{"name":"{name}","version":"{version}","description":"test"}}"#).as_bytes(),
        )
        .unwrap();
        zip.finish().unwrap();
        buf.into_inner()
    }

    #[test]
    fn install_package_gates_versions_and_keeps_disabled() {
        let base = std::env::temp_dir().join(format!("vesper-ext-pkg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let id = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        // Fresh install.
        let installed = install_package(&base, id, &package_bytes("1.0", "Pkg"), false).unwrap();
        assert!(matches!(installed, PackageOutcome::Installed(_)));
        // Same version again: already current, nothing replaced.
        let again = install_package(&base, id, &package_bytes("1.0", "Pkg"), false).unwrap();
        assert!(matches!(again, PackageOutcome::AlreadyCurrent(_)));
        // Older package: refused, installed copy untouched.
        let older = install_package(&base, id, &package_bytes("0.9", "Pkg"), false).unwrap();
        assert!(matches!(older, PackageOutcome::OlderThanInstalled { .. }));
        assert_eq!(list_extensions(&base)[0].version, "1.0");
        // Disable, then update: the new version installs and stays disabled.
        set_enabled(&base, id, false).unwrap();
        let updated = install_package(&base, id, &package_bytes("1.1", "Pkg"), false).unwrap();
        assert!(matches!(updated, PackageOutcome::Installed(_)));
        let listed = list_extensions(&base);
        assert_eq!(listed[0].version, "1.1");
        assert!(!listed[0].enabled);
        // Force reinstalls the same version.
        let forced = install_package(&base, id, &package_bytes("1.1", "Pkg"), true).unwrap();
        assert!(matches!(forced, PackageOutcome::Installed(_)));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn list_skips_staging_dirs_and_discloses_permissions() {
        let base = std::env::temp_dir().join(format!("vesper-ext-list-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        // An orphaned staging dir must not show up as an extension.
        let staging = extensions_dir(&base).join(".staging-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::write(
            staging.join("manifest.json"),
            r#"{"name":"Orphan","version":"0.1"}"#,
        )
        .unwrap();
        assert!(list_extensions(&base).is_empty());
        let dest = extensions_dir(&base).join("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::write(
            dest.join("manifest.json"),
            r#"{"name":"Real","version":"2.0","description":"d",
                "permissions":["tabs","*://*.example.com/*"],
                "host_permissions":["https://api.example.com/*"],
                "optional_permissions":["bookmarks"],
                "update_url":"https://example.com/update"}"#,
        )
        .unwrap();
        let listed = list_extensions(&base);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].permissions, vec!["tabs"]);
        assert_eq!(
            listed[0].host_permissions,
            vec!["*://*.example.com/*", "https://api.example.com/*"]
        );
        assert_eq!(listed[0].optional_permissions, vec!["bookmarks"]);
        assert_eq!(listed[0].update_url, "https://example.com/update");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn unpack_list_toggle_remove() {
        let base = std::env::temp_dir().join(format!("vesper-ext-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dest = extensions_dir(&base).join("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::write(
            dest.join("manifest.json"),
            r#"{"name":"Test Ext","version":"1.2","description":"hi"}"#,
        )
        .unwrap();
        let list = list_extensions(&base);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "Test Ext");
        assert!(list[0].enabled);
        set_enabled(&base, &list[0].id, false).unwrap();
        assert!(!list_extensions(&base)[0].enabled);
        remove_extension(&base, &list[0].id).unwrap();
        assert!(list_extensions(&base).is_empty());
        assert!(remove_extension(&base, "../evil").is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn strips_crx3_header() {
        let mut bytes = b"Cr24".to_vec();
        bytes.extend(3u32.to_le_bytes());
        bytes.extend(5u32.to_le_bytes());
        bytes.extend(b"hello");
        bytes.extend(b"PK\x03\x04rest");
        assert_eq!(crx_to_zip(&bytes).unwrap(), b"PK\x03\x04rest");
    }
}
