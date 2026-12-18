//! Orphaned daemon terminals, and the grace before reaping them.

#[cfg(unix)]
use std::collections::HashSet;
#[cfg(unix)]
use std::time::Duration;

/// The ids of terminals to kill: alive, attached by nobody (`clients` is
/// known and zero) and not in `referenced`.
#[cfg(unix)]
pub(super) fn orphans(entries: &[boo_server::proto::Entry], referenced: &HashSet<String>) -> Vec<String> {
    entries
        .iter()
        .filter(|entry| entry.alive && entry.clients == 0 && !referenced.contains(&entry.id))
        .map(|entry| entry.id.clone())
        .collect()
}

/// How long [`PtyFrontend::reap_orphans`] waits between its two looks, so a
/// terminal spawned and about to be attached is not taken for an orphan.
#[cfg(unix)]
pub(super) const REAP_GRACE: Duration = Duration::from_secs(2);
