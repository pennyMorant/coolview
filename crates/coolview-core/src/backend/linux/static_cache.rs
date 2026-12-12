use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::model::{ProcessIdentity, ProcessOrigin};

/// Immutable per-process metadata parsed once per `(pid, start_time_ticks)` lifetime.
///
/// Caching this eliminates repeated `/proc/<pid>/{cmdline,exe,cgroup,status}` syscalls
/// on every 1 Hz tick, keeping full-system Linux scans in the 1–3 ms budget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessStaticMeta {
    pub uid: u32,
    pub user: String,
    pub display_name: String,
    pub exe: Option<String>,
    pub cmdline: String,
    pub cgroup_path: Option<String>,
    pub origin: ProcessOrigin,
    /// Cached `EACCES` flag for `/proc/<pid>/io` so root daemons are not retried every tick.
    pub io_denied: bool,
}

/// Cache of [`ProcessStaticMeta`] keyed by [`ProcessIdentity`] `(pid, start_time_ticks)`.
#[derive(Debug, Default)]
pub struct ProcessStaticCache {
    entries: HashMap<ProcessIdentity, Arc<ProcessStaticMeta>>,
}

impl ProcessStaticCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn get(&self, id: &ProcessIdentity) -> Option<&Arc<ProcessStaticMeta>> {
        self.entries.get(id)
    }

    pub fn insert(&mut self, id: ProcessIdentity, meta: Arc<ProcessStaticMeta>) {
        self.entries.insert(id, meta);
    }

    pub fn retain_alive(&mut self, alive: &HashSet<ProcessIdentity>) {
        self.entries.retain(|id, _| alive.contains(id));
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_cache_distinguishes_pid_reuse_by_start_time() {
        let mut cache = ProcessStaticCache::new();
        let old_id = ProcessIdentity {
            pid: 1234,
            start_time_ticks: 100,
        };
        let reused_id = ProcessIdentity {
            pid: 1234,
            start_time_ticks: 200,
        };

        cache.insert(
            old_id,
            Arc::new(ProcessStaticMeta {
                uid: 1000,
                user: "alex".into(),
                display_name: "old-proc".into(),
                exe: None,
                cmdline: "old-proc".into(),
                cgroup_path: None,
                origin: ProcessOrigin::CliProcess,
                io_denied: false,
            }),
        );

        assert!(cache.get(&old_id).is_some());
        assert!(cache.get(&reused_id).is_none());

        let mut alive = HashSet::new();
        alive.insert(reused_id);
        cache.retain_alive(&alive);
        assert!(cache.is_empty());
    }
}
