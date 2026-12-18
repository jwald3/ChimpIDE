//! Window layout and open files, saved per project (T027): dock sizes and open state, open
//! editor tabs (relative to the project root) and the active tab. Restored when the project is
//! opened again; anything missing or unreadable is simply not restored.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Format version; a file with any other version is ignored.
const VERSION: u32 = 1;

/// A dock region.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    /// Left tool windows (Project).
    Left,
    /// Bottom tool windows (Run, Terminal, ...).
    Bottom,
    /// Right tool windows (AI Assistant).
    Right,
}

/// One dock region's size and visibility.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DockLayout {
    /// Which region.
    pub side: Side,
    /// Shown.
    pub open: bool,
    /// Width (left/right) or height (bottom) in logical pixels.
    pub size: f32,
}

/// What is restored when a project is reopened.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WindowState {
    /// Dock regions.
    pub docks: Vec<DockLayout>,
    /// Open tabs, relative to the root with `/` separators, in tab order.
    pub open_files: Vec<String>,
    /// The tab shown last.
    #[serde(default)]
    pub active_file: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct OnDisk {
    version: u32,
    #[serde(flatten)]
    state: WindowState,
}

impl WindowState {
    /// Reads a saved state; `None` if missing, unreadable or from another format version.
    #[must_use]
    pub fn load(path: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        let disk: OnDisk = serde_json::from_str(&text).ok()?;
        (disk.version == VERSION).then_some(disk.state)
    }

    /// Writes the state (temp file, then rename, so a crash never leaves half a file).
    ///
    /// # Errors
    /// I/O failures.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let disk = OnDisk {
            version: VERSION,
            state: self.clone(),
        };
        let text = serde_json::to_string_pretty(&disk).map_err(io::Error::other)?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, path)
    }

    /// `path` relative to `root` with `/` separators; `None` outside the root.
    #[must_use]
    pub fn relative(root: &Path, path: &Path) -> Option<String> {
        path.strip_prefix(root)
            .ok()
            .map(|r| r.to_string_lossy().replace('\\', "/"))
    }

    /// Open files that still exist, as absolute paths, in tab order.
    #[must_use]
    pub fn restorable_files(&self, root: &Path) -> Vec<PathBuf> {
        self.open_files
            .iter()
            .map(|rel| root.join(rel))
            .filter(|p| p.is_file())
            .collect()
    }
}
