//! Lazy shared Tokio runtime for network I/O (Claude streaming, Azure DevOps REST, poller).
//!
//! Created on first use so the idle IDE shell stays within the R2 memory/thread budget when
//! neither AI nor Azure DevOps has been invoked yet.

use std::sync::OnceLock;

use tokio::runtime::{Builder, Runtime};

static RUNTIME: OnceLock<Runtime> = OnceLock::new();

/// Returns the shared Tokio runtime, initializing it on first call.
pub fn runtime() -> &'static Runtime {
    RUNTIME.get_or_init(|| {
        Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("chimp-io")
            .enable_all()
            .build()
            .unwrap_or_else(|e| panic!("failed to initialize async runtime: {e}"))
    })
}
