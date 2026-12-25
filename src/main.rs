#[cfg(feature = "cef")]
mod cef_runtime;
mod cef_shell;
mod extensions;
mod filters;
mod ipc;
mod privacy;
mod theme;
mod workspace;

use std::sync::Arc;

use cef_shell::CefBridge;
use directories::ProjectDirs;
use filters::FilterManager;
use ipc::AppContext;
use privacy::PrivacyEngine;
use theme::Theme;
use workspace::BrowserState;

fn main() {
    let args: Vec<String> = std::env::args().collect();

    #[cfg(feature = "cef")]
    if args.iter().any(|a| a.starts_with("--type="))
        && let Some(code) = cef_runtime::run_cef_subprocess()
    {
        std::process::exit(code);
    }
    let dirs = ProjectDirs::from("org", "vesper", "Vesper")
        .expect("unable to resolve platform config/data directories");
    let data_dir = dirs.data_dir().to_path_buf();
    let _ = std::fs::create_dir_all(&data_dir);

    let filter_mgr = FilterManager::new(&data_dir);
    if args.iter().any(|a| a == "--update-filters") {
        match filter_mgr.update_defaults() {
            Ok(n) => println!(
                "Updated {n} filter list(s) in {}",
                filter_mgr.dir().display()
            ),
            Err(err) => {
                eprintln!("Filter update failed: {err}");
                std::process::exit(1);
            }
        }
        return;
    }

    // One shared, disk-cached privacy engine for the whole process.
    let cached_rules = filter_mgr.load_cached_rules();
    let rule_refs: Vec<&str> = cached_rules.iter().map(String::as_str).collect();
    let engine_cache = filter_mgr.dir().join("engine.bin");
    let privacy = PrivacyEngine::new_cached(&rule_refs, &engine_cache);
    let theme = Theme::load();
    let session_path = data_dir.join("session.json");
    let state = BrowserState::load(&session_path);

    if args.iter().any(|a| a == "--cef") {
        #[cfg(feature = "cef")]
        {
            let start_url = args
                .windows(2)
                .find(|w| w[0] == "--url")
                .map(|w| w[1].as_str())
                .unwrap_or("");
            let code = cef_runtime::run_cef_browser(start_url, privacy, theme, state);
            std::process::exit(code);
        }
        #[cfg(not(feature = "cef"))]
        {
            eprintln!("Rebuild with `--features cef` to launch the native Chromium/CEF window.");
            std::process::exit(1);
        }
    }

    if args.iter().any(|a| a == "--serve") {
        let port = args
            .windows(2)
            .find(|w| w[0] == "--port")
            .and_then(|w| w[1].parse::<u16>().ok())
            .unwrap_or(7878);
        let ctx = Arc::new(AppContext::new(
            privacy,
            theme,
            state,
            Some(session_path),
            None,
            data_dir,
        ));
        if let Err(err) = ipc::serve(ctx, port) {
            eprintln!("Failed to start Vesper IPC server: {err}");
            std::process::exit(1);
        }
        return;
    }

    let cef_bridge = CefBridge::new(&privacy, &state, &data_dir);
    let active_profile = cef_bridge.workspace_profile_dir(&state.active_workspace_id);

    println!("Vesper Browser Core v{}", env!("CARGO_PKG_VERSION"));
    println!("Config dir : {}", dirs.config_dir().display());
    println!("Data dir   : {}", data_dir.display());
    println!("Profile dir: {}", active_profile.display());
    println!(
        "Privacy    : https_only={}, strip_tracking_params={}, adblock=enabled (rules={})",
        privacy.https_only, privacy.strip_tracking_params, privacy.rule_count
    );
    println!(
        "Theme      : accent={} bg={}",
        theme.accent, theme.background
    );
    println!("UI source   : {}", ipc::ui_source_report());
    println!(
        "Workspaces : {} (active: {})",
        state.workspaces.len(),
        state.active_workspace_id
    );
}
