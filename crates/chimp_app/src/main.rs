//! `chimpide [project folder]` — opens a project window.

#![windows_subsystem = "windows"]

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use chimp_app::keymap::Keymap;
use chimp_app::language_servers::ServerSource;
use chimp_app::workspace::{Workspace, WorkspaceOptions};
use chimp_core::project::{Project, canonical_root};
use chimp_core::settings::{AppDirs, UserSettings};
use gpui_kit::{AppContext, Bounds, TaskExt, WindowBounds, WindowOptions, px, size};

fn main() {
    let root = std::env::args_os().nth(1).map_or_else(
        || std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
        PathBuf::from,
    );
    let root = match canonical_root(&root) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("cannot open {}: {e}", root.display());
            std::process::exit(2);
        }
    };
    let Some(dirs) = AppDirs::from_env() else {
        eprintln!("APPDATA/LOCALAPPDATA are not set");
        std::process::exit(2);
    };
    let _ = dirs.ensure();
    let project = match Project::open(&root, &dirs) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("cannot open {}: {e}", root.display());
            std::process::exit(2);
        }
    };
    let (mut settings, _) = UserSettings::load(&dirs.settings_file());
    settings.add_recent_project(project.root_path.clone());
    let _ = settings.save(&dirs.settings_file());
    let cache = dirs.cache_dir();
    let workspace_options = WorkspaceOptions {
        state_file: Some(dirs.window_state_file(&project.root_path)),
        runs_dir: Some(dirs.runs_dir()),
        sessions_dir: Some(dirs.sessions_dir()),
        open_ai_on_start: true,
        // Servers are installed into the cache on first use (research R5).
        // `CHIMPIDE_LANGUAGE_SERVERS=off` opens every file as plain text (footprint tests).
        language_servers: (std::env::var_os("CHIMPIDE_LANGUAGE_SERVERS").as_deref()
            != Some(std::ffi::OsStr::new("off")))
        .then(|| ServerSource {
            specs: Arc::new(move |language| {
                chimp_lsp::servers::ensure(&cache, language, &chimp_lsp::servers::SystemInstaller)
            }),
            idle_timeout: Duration::from_secs(
                u64::from(settings.language_server_idle_minutes) * 60,
            ),
        }),
        ..WorkspaceOptions::default()
    };
    let keymap = Keymap::load(std::fs::read_to_string(dirs.keymap_file()).ok().as_deref());

    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            chimp_app::theme::apply_jetbrains_dark(cx);
            chimp_app::actions::bind(&keymap, cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1480.), px(920.)),
                    cx,
                ))),
                ..WindowOptions::default()
            };
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| Workspace::new(project, &keymap, workspace_options, window, cx))
            })
            .detach_and_log_err(cx);
        });
}
