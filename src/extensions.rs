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
        let path = entry.path();
        let Ok(text) = std::fs::read_to_string(path.join("manifest.json")) else {
            continue;
        };
        let Ok(manifest) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        let id = entry.file_name().to_string_lossy().into_owned();
        let name = resolve_msg(&path, &manifest, &manifest_field(&manifest, "name"));
        out.push(ExtensionInfo {
            name: if name.is_empty() { id.clone() } else { name },
            version: manifest_field(&manifest, "version"),
            description: resolve_msg(&path, &manifest, &manifest_field(&manifest, "description")),
            enabled: !path.join(DISABLED_MARKER).exists(),
            id,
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
pub fn install_extension(data_dir: &Path, input: &str) -> Result<ExtensionInfo, String> {
    let id = parse_extension_id(input)
        .ok_or("paste a Chrome Web Store link or a 32-character extension id")?;
    let url = format!(
        "https://clients2.google.com/service/update2/crx?response=redirect\
         &os=linux&arch=x64&os_arch=x86_64&nacl_arch=x86-64&prod=chromiumcrx\
         &prodchannel=unknown&prodversion=131.0.6778.85&lang=en-US\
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
            "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 Chrome/131.0.0.0 Safari/537.36",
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
    let zip_bytes = crx_to_zip(&bytes)?;

    let dest = extensions_dir(data_dir).join(&id);
    let staging = extensions_dir(data_dir).join(format!(".staging-{id}"));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    let result = unpack_zip(zip_bytes, &staging).and_then(|_| {
        if !staging.join("manifest.json").exists() {
            return Err("package has no manifest.json".into());
        }
        let _ = std::fs::remove_dir_all(&dest);
        std::fs::rename(&staging, &dest).map_err(|e| e.to_string())
    });
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    result?;
    list_extensions(data_dir)
        .into_iter()
        .find(|e| e.id == id)
        .ok_or_else(|| "installed but could not be read back".to_string())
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
