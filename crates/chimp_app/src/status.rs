//! Status bar contents (T027): project, default branch, IDE memory, language servers, problems.

/// Everything the status bar shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StatusInfo {
    /// Project folder name.
    pub project: String,
    /// The repository's default branch, if known.
    pub default_branch: Option<String>,
    /// IDE private bytes.
    pub memory_bytes: Option<u64>,
    /// Running language servers with their private bytes (if readable).
    pub language_servers: Vec<(String, Option<u64>)>,
    /// Config and keymap problems.
    pub problems: usize,
}

fn mb(bytes: u64) -> u64 {
    bytes / (1024 * 1024)
}

impl StatusInfo {
    /// The status bar line. Memory is shown in whole megabytes, so redraws only happen when it
    /// moves by at least one.
    #[must_use]
    pub fn text(&self) -> String {
        let mut parts = vec![self.project.clone()];
        if let Some(branch) = &self.default_branch {
            parts.push(format!("default: {branch}"));
        }
        if let Some(bytes) = self.memory_bytes {
            parts.push(format!("{} MB", mb(bytes)));
        }
        if !self.language_servers.is_empty() {
            let servers: Vec<String> = self
                .language_servers
                .iter()
                .map(|(name, bytes)| match bytes {
                    Some(b) => format!("{name} {} MB", mb(*b)),
                    None => name.clone(),
                })
                .collect();
            parts.push(servers.join(", "));
        }
        match self.problems {
            0 => {}
            1 => parts.push("1 problem".into()),
            n => parts.push(format!("{n} problems")),
        }
        parts.join("  ·  ")
    }
}
