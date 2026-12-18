//! User settings and app directories (research R8): roaming TOML in `%APPDATA%\ChimpIDE`,
//! sessions/runs/caches in `%LOCALAPPDATA%\ChimpIDE`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

const APP_DIR: &str = "ChimpIDE";
const MAX_RECENT: usize = 10;

/// Where `ChimpIDE` keeps its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppDirs {
    roaming: PathBuf,
    local: PathBuf,
}

impl AppDirs {
    /// Uses `%APPDATA%` and `%LOCALAPPDATA%`; `None` when either is unset.
    #[must_use]
    pub fn from_env() -> Option<Self> {
        let roaming = std::env::var_os("APPDATA")?;
        let local = std::env::var_os("LOCALAPPDATA")?;
        Some(Self::from_roots(roaming, local))
    }

    /// Uses explicit roaming and local roots (tests, portable mode).
    #[must_use]
    pub fn from_roots(roaming_root: impl AsRef<Path>, local_root: impl AsRef<Path>) -> Self {
        Self {
            roaming: roaming_root.as_ref().join(APP_DIR),
            local: local_root.as_ref().join(APP_DIR),
        }
    }

    /// `settings.toml` (roaming).
    #[must_use]
    pub fn settings_file(&self) -> PathBuf {
        self.roaming.join("settings.toml")
    }

    /// `keymap.toml` user overrides (roaming).
    #[must_use]
    pub fn keymap_file(&self) -> PathBuf {
        self.roaming.join("keymap.toml")
    }

    /// Per-user project config override for a project root
    /// (contracts/project-config.md): `projects\<hash-of-root>.toml`.
    #[must_use]
    pub fn project_override_file(&self, project_root: &Path) -> PathBuf {
        self.roaming
            .join("projects")
            .join(format!("{:016x}.toml", root_hash(project_root)))
    }

    /// Window layout and open files for a project root (local: screen sizes are per machine):
    /// `windows\<hash-of-root>.json`.
    #[must_use]
    pub fn window_state_file(&self, project_root: &Path) -> PathBuf {
        self.local
            .join("windows")
            .join(format!("{:016x}.json", root_hash(project_root)))
    }

    /// Task-session JSONL history.
    #[must_use]
    pub fn sessions_dir(&self) -> PathBuf {
        self.local.join("sessions")
    }

    /// AI run step logs.
    #[must_use]
    pub fn runs_dir(&self) -> PathBuf {
        self.local.join("runs")
    }

    /// Caches (language-server downloads, file index).
    #[must_use]
    pub fn cache_dir(&self) -> PathBuf {
        self.local.join("cache")
    }

    /// Creates every directory above.
    ///
    /// # Errors
    /// I/O failures.
    pub fn ensure(&self) -> crate::Result<()> {
        for dir in [
            self.roaming.join("projects"),
            self.local.join("windows"),
            self.sessions_dir(),
            self.runs_dir(),
            self.cache_dir(),
        ] {
            fs::create_dir_all(dir)?;
        }
        Ok(())
    }
}

/// FNV-1a over the case-folded, separator-normalized path: stable across builds and runs.
fn root_hash(root: &Path) -> u64 {
    let text = root.to_string_lossy().replace('/', "\\").to_lowercase();
    text.trim_end_matches('\\')
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        })
}

/// `settings.toml`. Missing keys take their defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UserSettings {
    /// `dark` or `light`.
    pub theme: String,
    /// Editor font size in points.
    pub editor_font_size: u16,
    /// Minutes a language server may sit idle before it is stopped (research R2).
    pub language_server_idle_minutes: u32,
    /// Most recent first, at most 10.
    pub recent_projects: Vec<PathBuf>,
}

impl Default for UserSettings {
    fn default() -> Self {
        Self {
            theme: "dark".into(),
            editor_font_size: 14,
            language_server_idle_minutes: 10,
            recent_projects: Vec::new(),
        }
    }
}

impl UserSettings {
    /// Loads settings; a missing file gives defaults, an unreadable or invalid one gives
    /// defaults plus a message for the error banner.
    #[must_use]
    pub fn load(path: &Path) -> (Self, Option<String>) {
        match fs::read_to_string(path) {
            Ok(text) => match toml::from_str(&text) {
                Ok(settings) => (settings, None),
                Err(e) => (
                    Self::default(),
                    Some(format!("{}: {}", path.display(), e.message())),
                ),
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => (Self::default(), None),
            Err(e) => (Self::default(), Some(format!("{}: {e}", path.display()))),
        }
    }

    /// Writes settings atomically (temp file, then rename).
    ///
    /// # Errors
    /// I/O failures and serialization failures.
    pub fn save(&self, path: &Path) -> crate::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("toml.tmp");
        fs::write(&tmp, toml::to_string(self)?)?;
        fs::rename(&tmp, path)?;
        Ok(())
    }

    /// Moves `root` to the front of the recent list.
    pub fn add_recent_project(&mut self, root: PathBuf) {
        self.recent_projects.retain(|p| p != &root);
        self.recent_projects.insert(0, root);
        self.recent_projects.truncate(MAX_RECENT);
    }
}
