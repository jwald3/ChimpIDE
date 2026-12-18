//! One server per language per project, started on first use and stopped after an idle period.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::{Error, Language, LspClient, Result, ServerSpec};

/// Time source, injectable for tests.
pub trait Clock: Send + Sync {
    /// Current instant.
    fn now(&self) -> Instant;
}

/// Real time.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

/// A clock that only moves when told to.
#[derive(Debug)]
pub struct ManualClock {
    now: Mutex<Instant>,
}

impl Default for ManualClock {
    fn default() -> Self {
        Self {
            now: Mutex::new(Instant::now()),
        }
    }
}

impl ManualClock {
    /// Moves time forward.
    pub fn advance(&self, by: Duration) {
        *self.now.lock().unwrap_or_else(PoisonError::into_inner) += by;
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Instant {
        *self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

struct Running {
    client: Arc<LspClient>,
    last_used: Instant,
}

/// Language servers for one project.
pub struct Registry {
    root: PathBuf,
    idle_timeout: Duration,
    clock: Arc<dyn Clock>,
    specs: HashMap<Language, ServerSpec>,
    running: HashMap<Language, Running>,
}

impl Registry {
    /// A registry for the project at `root`; servers idle for `idle_timeout` are stopped by
    /// [`Self::stop_idle`].
    #[must_use]
    pub fn new(root: &Path, idle_timeout: Duration, clock: Arc<dyn Clock>) -> Self {
        Self {
            root: root.to_path_buf(),
            idle_timeout,
            clock,
            specs: HashMap::new(),
            running: HashMap::new(),
        }
    }

    /// Sets how to start the server for `language`.
    pub fn register(&mut self, language: Language, spec: ServerSpec) {
        self.specs.insert(language, spec);
    }

    /// The running server for `language`, starting it if needed; marks it as used.
    ///
    /// # Errors
    /// No server registered, or the server fails to start.
    pub fn client(&mut self, language: Language) -> Result<Arc<LspClient>> {
        let now = self.clock.now();
        if let Some(entry) = self.running.get_mut(&language) {
            if entry.client.is_running() {
                entry.last_used = now;
                return Ok(Arc::clone(&entry.client));
            }
            self.running.remove(&language);
        }
        let spec = self.specs.get(&language).ok_or(Error::NoServer(language))?;
        let client = Arc::new(LspClient::start(spec, &self.root)?);
        self.running.insert(
            language,
            Running {
                client: Arc::clone(&client),
                last_used: now,
            },
        );
        Ok(client)
    }

    /// Stops servers unused for the idle timeout; returns the languages stopped.
    pub fn stop_idle(&mut self) -> Vec<Language> {
        let now = self.clock.now();
        let mut idle: Vec<Language> = self
            .running
            .iter()
            .filter(|(_, r)| now.duration_since(r.last_used) >= self.idle_timeout)
            .map(|(language, _)| *language)
            .collect();
        idle.sort_unstable();
        for language in &idle {
            if let Some(r) = self.running.remove(language) {
                // A server that fails to shut down cleanly is killed when dropped.
                let _ = r.client.shutdown();
            }
        }
        idle
    }

    /// Running servers as `(language, pid)`, sorted by language.
    #[must_use]
    pub fn running(&self) -> Vec<(Language, u32)> {
        let mut list: Vec<_> = self
            .running
            .iter()
            .map(|(l, r)| (*l, r.client.pid()))
            .collect();
        list.sort_unstable();
        list
    }

    /// Active running clients without starting any new server.
    #[must_use]
    pub fn running_clients(&self) -> Vec<Arc<LspClient>> {
        self.running
            .values()
            .filter(|r| r.client.is_running())
            .map(|r| Arc::clone(&r.client))
            .collect()
    }

    /// Stops every server (project close, app exit).
    pub fn shutdown_all(&mut self) {
        for (_, r) in self.running.drain() {
            let _ = r.client.shutdown();
        }
    }
}

impl Drop for Registry {
    fn drop(&mut self) {
        self.shutdown_all();
    }
}
