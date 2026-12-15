//! The git branch a workspace folder is on, read from `.git/HEAD` without
//! spawning git. Snapshots run every refresh, so lookups are cached briefly.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How long a looked-up branch stays fresh.
const TTL: Duration = Duration::from_secs(3);

/// Each folder's branch, and when it was read.
type Cache = HashMap<String, (Instant, Option<String>)>;

static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

/// Drops every looked-up branch, so the next lookup reads HEAD again: a
/// branch switch Boo ran shows at once.
pub fn forget() {
    if let Ok(mut cache) = CACHE.lock() {
        *cache = None;
    }
}

/// The cache, held for a run of lookups: one snapshot takes the lock once.
pub struct Lookup {
    cache: MutexGuard<'static, Option<Cache>>,
    now: Instant,
}

/// Opens the cache and drops the stale folders: terminals visit many.
pub fn lookup() -> Option<Lookup> {
    let mut cache = CACHE.lock().ok()?;
    let now = Instant::now();
    cache.get_or_insert_with(HashMap::new).retain(|_, (at, _)| now.duration_since(*at) < TTL);
    Some(Lookup { cache, now })
}

impl Lookup {
    /// The branch checked out in the repository holding `folder`, or a short
    /// commit hash when HEAD is detached. None outside a repository.
    pub fn git_branch(&mut self, folder: &str) -> Option<String> {
        if folder.is_empty() {
            return None;
        }
        let cache = self.cache.get_or_insert_with(HashMap::new);
        if let Some((_, branch)) = cache.get(folder) {
            return branch.clone();
        }
        let branch = boo_core::git_head::branch_at(Path::new(folder));
        cache.insert(folder.to_string(), (self.now, branch.clone()));
        branch
    }
}
