//! A count of changes the embedding app may need to redraw for.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Shared by the workbench and its documents so a pose change counts too.
/// Only the UI thread bumps or reads it.
#[derive(Debug, Default, Clone)]
pub struct Changes(Arc<AtomicU64>);

impl Changes {
    pub fn bump(&self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }

    pub fn get(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }
}
