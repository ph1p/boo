//! Small synchronisation helpers shared by the crates.

use std::sync::{Mutex, MutexGuard};

/// Locks `mutex`, recovering the guard when another thread panicked while
/// holding it: Boo's shared maps stay usable after a worker crash.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}
