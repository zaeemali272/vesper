//! Dev-mode live reload for the chrome UI (`ui/`).
//!
//! The chrome UI is plain HTML/CSS/JS served from disk by the IPC server
//! (with `Cache-Control: no-store`), so a chrome view reload picks up
//! edits without a restart. In dev mode a watcher thread polls the `ui/`
//! directory for mtime changes and posts a reload task to the CEF UI
//! thread, which reloads the four chrome views (topbar, sidebar, drawer,
//! popup). Content tabs are NOT reloaded — their pages, history and form
//! state are untouched.
//!
//! Enable with `VESPER_DEV=1` or `--dev`. This only covers the chrome
//! UI: Rust source changes still need `cargo build` and a restart —
//! there is no way around that; the binary is the thing running.
//!
//! Polling (std only, ~500ms) instead of the `notify` crate: no new
//! dependency, no Cargo.lock churn, and the inotify backends differ
//! across Linux/macOS anyway. 500ms is fast enough to feel live and
//! slow enough to never matter for CPU.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Dev mode is on when `VESPER_DEV=1`/`true` or `--dev` was passed.
pub(crate) fn dev_mode_enabled() -> bool {
    if let Ok(v) = std::env::var("VESPER_DEV") {
        let v = v.trim().to_ascii_lowercase();
        if v == "1" || v == "true" || v == "yes" {
            return true;
        }
    }
    std::env::args().any(|a| a == "--dev")
}

/// Resolve the `ui/` directory the chrome is served from, mirroring
/// `ipc::load_ui_asset`: explicit `VESPER_UI_DIR` first, then `ui/`
/// next to the executable. `None` = embedded assets only; there is
/// nothing on disk to watch.
pub(crate) fn ui_dir() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("VESPER_UI_DIR")
        && !dir.is_empty()
    {
        let dir = PathBuf::from(dir);
        if dir.is_dir() {
            return Some(dir);
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let dir = dir.join("ui");
        if dir.is_dir() {
            return Some(dir);
        }
    }
    None
}

/// mtime snapshot of the watchable chrome files under `dir`
/// (`.html`/`.css`/`.js`, recursive). Missing/unreadable files are
/// simply absent from the map.
pub(crate) fn snapshot_ui(dir: &Path) -> HashMap<PathBuf, SystemTime> {
    let mut out = HashMap::new();
    snapshot_dir(dir, &mut out);
    out
}

fn snapshot_dir(dir: &Path, out: &mut HashMap<PathBuf, SystemTime>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            snapshot_dir(&path, out);
        } else if kind.is_file() {
            let watched = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| matches!(e, "html" | "css" | "js"));
            if watched
                && let Ok(meta) = entry.metadata()
                && let Ok(mtime) = meta.modified()
            {
                out.insert(path, mtime);
            }
        }
    }
}

/// Pure comparison: true when a file was added, removed or modified
/// between two snapshots.
pub(crate) fn snapshot_changed(
    before: &HashMap<PathBuf, SystemTime>,
    after: &HashMap<PathBuf, SystemTime>,
) -> bool {
    if before.len() != after.len() {
        return true;
    }
    before
        .iter()
        .any(|(path, mtime)| after.get(path) != Some(mtime))
}

/// Spawn the watcher thread (dev mode only). On any change, posts a
/// chrome-reload task to the CEF UI thread; the task itself is a
/// no-op until the shell exists, so starting this before CEF
/// initializes is safe.
pub(crate) fn spawn_dev_reload_watcher() {
    let Some(dir) = ui_dir() else {
        eprintln!(
            "Vesper dev mode: no ui/ directory found on disk; live reload disabled (chrome is served from embedded assets)."
        );
        return;
    };
    eprintln!(
        "Vesper dev mode: watching {} — edit ui/*.css/*.js/*.html and the chrome reloads live (Rust changes still need a rebuild + restart).",
        dir.display()
    );
    std::thread::spawn(move || {
        let mut before = snapshot_ui(&dir);
        loop {
            std::thread::sleep(std::time::Duration::from_millis(500));
            let after = snapshot_ui(&dir);
            if snapshot_changed(&before, &after) {
                before = after;
                super::commands::post_reload_chrome();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, name: &str, content: &str) {
        std::fs::write(dir.join(name), content).unwrap();
    }

    #[test]
    fn snapshot_changed_detects_edits_adds_and_removals() {
        let dir =
            std::env::temp_dir().join(format!("vesper-dev-reload-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        write(&dir, "styles.css", "a { color: red; }");
        write(&dir, "app.js", "console.log(1);");
        write(&dir, "notes.txt", "ignored");

        let before = snapshot_ui(&dir);
        // .txt is not watched.
        assert_eq!(before.len(), 2);
        assert!(!snapshot_changed(&before, &snapshot_ui(&dir)));

        // Edit: mtime moves (sleep so the filesystem clock advances).
        std::thread::sleep(std::time::Duration::from_millis(10));
        write(&dir, "styles.css", "a { color: blue; }");
        let after_edit = snapshot_ui(&dir);
        assert!(snapshot_changed(&before, &after_edit));

        // Add a watched file.
        write(&dir, "index.html", "<html></html>");
        assert!(snapshot_changed(&after_edit, &snapshot_ui(&dir)));

        // Remove a watched file.
        std::fs::remove_file(dir.join("app.js")).unwrap();
        let after_remove = snapshot_ui(&dir);
        assert!(snapshot_changed(&after_edit, &after_remove));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
