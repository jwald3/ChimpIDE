//! Project tree model (T028): folders are read only when expanded, `.gitignore` rules apply,
//! folders sort before files (case-insensitive), and watcher events reload only loaded folders.
//! Pure file-system logic; `windows/project.rs` renders it.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};

use ignore::WalkBuilder;

/// One row's data, with children when loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    /// File or folder name.
    pub name: String,
    /// Path relative to the root with `/` separators (also the tree item id).
    pub rel_path: String,
    /// Folder.
    pub is_dir: bool,
    /// Folder is expanded.
    pub expanded: bool,
    /// `None` until the folder has been read.
    pub children: Option<Vec<Node>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    name: String,
    is_dir: bool,
}

/// Lazily loaded tree under a project root.
#[derive(Debug, Clone)]
pub struct TreeModel {
    root: PathBuf,
    /// Folder rel path (`""` = root) → its sorted entries.
    loaded: BTreeMap<String, Vec<Entry>>,
    expanded: BTreeSet<String>,
}

impl TreeModel {
    /// Reads the root folder only.
    ///
    /// # Errors
    /// The root cannot be read.
    pub fn open(root: &Path) -> io::Result<Self> {
        let mut model = Self {
            root: root.to_path_buf(),
            loaded: BTreeMap::new(),
            expanded: BTreeSet::new(),
        };
        model.load("")?;
        Ok(model)
    }

    /// A model with nothing loaded (used when the root cannot be read).
    #[must_use]
    pub fn empty(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            loaded: BTreeMap::new(),
            expanded: BTreeSet::new(),
        }
    }

    /// Project root.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Number of folders read so far.
    #[must_use]
    pub fn loaded_dirs(&self) -> usize {
        self.loaded.len()
    }

    /// Top-level rows with loaded descendants.
    #[must_use]
    pub fn nodes(&self) -> Vec<Node> {
        self.children_of("")
    }

    /// Expands a folder, reading it if needed.
    ///
    /// # Errors
    /// The folder cannot be read.
    pub fn expand(&mut self, rel: &str) -> io::Result<()> {
        if !self.loaded.contains_key(rel) {
            self.load(rel)?;
        }
        self.expanded.insert(rel.to_owned());
        Ok(())
    }

    /// Collapses a folder (its contents stay loaded).
    pub fn collapse(&mut self, rel: &str) {
        self.expanded.remove(rel);
    }

    /// Expands every ancestor folder of `rel` so it becomes visible.
    ///
    /// # Errors
    /// A folder on the way cannot be read.
    pub fn reveal(&mut self, rel: &str) -> io::Result<()> {
        let parts: Vec<_> = rel.split('/').collect();
        for i in 1..parts.len() {
            self.expand(&parts[..i].join("/"))?;
        }
        Ok(())
    }

    /// Reloads loaded folders that contain any of the changed paths. Folders that were never
    /// loaded and paths outside the root are ignored; a folder that vanished is dropped.
    /// Returns `true` only when the visible directory listing actually changed.
    pub fn refresh_paths(&mut self, changed: &[PathBuf]) -> bool {
        let dirs: BTreeSet<String> = changed
            .iter()
            .filter_map(|p| p.strip_prefix(&self.root).ok())
            .map(|rel| {
                let rel = rel.to_string_lossy().replace('\\', "/");
                rel.rsplit_once('/')
                    .map_or_else(String::new, |(dir, _)| dir.to_owned())
            })
            .filter(|dir| self.loaded.contains_key(dir))
            .collect();
        let mut modified = false;
        for dir in dirs {
            let prev = self.loaded.get(&dir).cloned();
            if self.load(&dir).is_err() {
                self.loaded.remove(&dir);
                self.expanded.remove(&dir);
                modified = true;
            } else if self.loaded.get(&dir) != prev.as_ref() {
                modified = true;
            }
        }
        modified
    }

    fn children_of(&self, dir: &str) -> Vec<Node> {
        let Some(entries) = self.loaded.get(dir) else {
            return Vec::new();
        };
        entries
            .iter()
            .map(|e| {
                let rel_path = if dir.is_empty() {
                    e.name.clone()
                } else {
                    format!("{dir}/{}", e.name)
                };
                let children = (e.is_dir && self.loaded.contains_key(&rel_path))
                    .then(|| self.children_of(&rel_path));
                Node {
                    name: e.name.clone(),
                    expanded: self.expanded.contains(&rel_path),
                    is_dir: e.is_dir,
                    children,
                    rel_path,
                }
            })
            .collect()
    }

    fn load(&mut self, rel: &str) -> io::Result<()> {
        let dir = if rel.is_empty() {
            self.root.clone()
        } else {
            self.root.join(rel)
        };
        if !dir.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                dir.display().to_string(),
            ));
        }
        let mut entries: Vec<Entry> = WalkBuilder::new(&dir)
            .max_depth(Some(1))
            .hidden(false)
            .require_git(false)
            .filter_entry(|e| e.file_name() != ".git")
            .build()
            .flatten()
            .filter(|e| e.depth() == 1)
            .map(|e| Entry {
                name: e.file_name().to_string_lossy().into_owned(),
                is_dir: e.file_type().is_some_and(|t| t.is_dir()),
            })
            .collect();
        entries.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        self.loaded.insert(rel.to_owned(), entries);
        Ok(())
    }
}
