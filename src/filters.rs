use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const DEFAULT_FILTER_SOURCES: &[(&str, &str)] = &[
    ("easylist.txt", "https://easylist.to/easylist/easylist.txt"),
    (
        "easyprivacy.txt",
        "https://easylist.to/easylist/easyprivacy.txt",
    ),
    (
        "ubo-filters.txt",
        "https://ublockorigin.github.io/uAssets/filters/filters.txt",
    ),
];

/// Manages local EasyList / EasyPrivacy filter files inside `data_dir/filters`.
pub struct FilterManager {
    dir: PathBuf,
}

impl FilterManager {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            dir: data_dir.join("filters"),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Load all `.txt` filter rules present in `data_dir/filters`.
    pub fn load_cached_rules(&self) -> Vec<String> {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut rules = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("txt")
                && let Ok(text) = fs::read_to_string(&path)
            {
                rules.extend(
                    text.lines()
                        .map(str::trim)
                        .filter(|l| !l.is_empty() && !l.starts_with('!'))
                        .map(ToOwned::to_owned),
                );
            }
        }
        rules
    }

    /// Download/refresh default filter lists into `data_dir/filters` atomically using system `curl`.
    pub fn update_defaults(&self) -> std::io::Result<usize> {
        fs::create_dir_all(&self.dir)?;
        let mut updated = 0;
        for (name, url) in DEFAULT_FILTER_SOURCES {
            let dest = self.dir.join(name);
            let tmp = self.dir.join(format!("{name}.tmp"));
            let status = Command::new("curl")
                .args([
                    "-fsSL",
                    "--max-time",
                    "30",
                    "--max-filesize",
                    "20971520",
                    "-o",
                ])
                .arg(&tmp)
                .arg(url)
                .status()?;
            // Never replace a good list with an error page or empty file.
            let looks_like_list = fs::read_to_string(&tmp)
                .map(|text| {
                    text.len() > 1024
                        && text
                            .lines()
                            .take(20)
                            .any(|l| l.starts_with('!') || l.starts_with("[Adblock"))
                })
                .unwrap_or(false);
            if status.success() && looks_like_list {
                fs::rename(&tmp, &dest)?;
                updated += 1;
            } else {
                let _ = fs::remove_file(&tmp);
            }
        }
        Ok(updated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_rules_from_filter_dir_and_skips_comments() {
        let tmp = std::env::temp_dir().join(format!("vesper-filters-{}", std::process::id()));
        let mgr = FilterManager::new(&tmp);
        fs::create_dir_all(mgr.dir()).unwrap();
        fs::write(
            mgr.dir().join("custom.txt"),
            "! comment\n\n||tracker.example^\n||ads.example^\n",
        )
        .unwrap();

        let rules = mgr.load_cached_rules();
        assert_eq!(rules, vec!["||tracker.example^", "||ads.example^"]);
        let _ = fs::remove_dir_all(&tmp);
    }
}
