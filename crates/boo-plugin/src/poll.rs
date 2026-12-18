//! Background work for plugins, so the UI thread never waits on a process
//! or the file system.

use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Wakes the UI once a result is in. The host passes `egui::Context`.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// A waker for `ctx`.
pub fn waker(ctx: &egui::Context) -> Waker {
    let ctx = ctx.clone();
    Arc::new(move || ctx.request_repaint())
}

/// One background job and its result.
pub struct Task<T> {
    slot: Arc<Mutex<Option<T>>>,
    taken: bool,
}

impl<T: Send + 'static> Task<T> {
    pub fn spawn(waker: Option<Waker>, job: impl FnOnce() -> T + Send + 'static) -> Self {
        let slot = Arc::new(Mutex::new(None));
        let out = slot.clone();
        thread::spawn(move || {
            let value = job();
            *out.lock().unwrap_or_else(|e| e.into_inner()) = Some(value);
            if let Some(wake) = waker {
                wake();
            }
        });
        Self { slot, taken: false }
    }

    /// The result, once, when it is in.
    pub fn take(&mut self) -> Option<T> {
        let value = self.slot.lock().unwrap_or_else(|e| e.into_inner()).take();
        self.taken |= value.is_some();
        value
    }

    /// Whether the job still runs.
    pub fn running(&self) -> bool {
        !self.taken && self.slot.lock().unwrap_or_else(|e| e.into_inner()).is_none()
    }
}

/// A value refreshed in the background for a key (usually the cwd): it
/// reruns `fetch` every `interval`, at once when the key changes, and keeps
/// the last value while a refresh runs.
pub struct Poller<T> {
    interval: Duration,
    key: Option<String>,
    value: Option<T>,
    task: Option<Task<T>>,
    last_start: Option<Instant>,
    forced: bool,
}

impl<T: Send + 'static> Poller<T> {
    pub fn new(interval: Duration) -> Self {
        Self { interval, key: None, value: None, task: None, last_start: None, forced: false }
    }

    /// Call every frame with the current key. Starts `fetch(key)` on a thread
    /// when the key changed, the interval passed or [`Poller::refresh`] was
    /// called, and no fetch runs.
    pub fn poll<F>(&mut self, key: &str, waker: Option<Waker>, fetch: F)
    where
        F: FnOnce(String) -> T + Send + 'static,
    {
        if let Some(task) = &mut self.task {
            if let Some(value) = task.take() {
                // Drop a result fetched for a key that is no longer current.
                if self.key.as_deref() == Some(key) {
                    self.value = Some(value);
                }
                self.task = None;
            }
        }
        let changed = self.key.as_deref() != Some(key);
        if changed {
            self.key = Some(key.to_string());
            self.value = None;
        }
        let due = self.last_start.is_none_or(|t| t.elapsed() >= self.interval);
        if self.task.is_none() && (changed || due || self.forced) {
            self.forced = false;
            self.last_start = Some(Instant::now());
            let key = key.to_string();
            self.task = Some(Task::spawn(waker, move || fetch(key)));
        }
    }

    pub fn value(&self) -> Option<&T> {
        self.value.as_ref()
    }

    /// Whether a fetch runs and no value is in yet.
    pub fn loading(&self) -> bool {
        self.value.is_none() && self.task.is_some()
    }

    /// Fetch again on the next `poll`.
    pub fn refresh(&mut self) {
        self.forced = true;
    }

    /// Drops the value and the key; the next `poll` fetches.
    pub fn reset(&mut self) {
        self.key = None;
        self.value = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settle<T: Send + 'static>(
        poller: &mut Poller<T>,
        key: &str,
        fetch: impl Fn(String) -> T + Send + Clone + 'static,
    ) {
        for _ in 0..200 {
            poller.poll(key, None, fetch.clone());
            if poller.value().is_some() {
                return;
            }
            thread::sleep(Duration::from_millis(5));
        }
        panic!("no value");
    }

    #[test]
    fn task_delivers_once() {
        let mut task = Task::spawn(None, || 42);
        let mut got = None;
        for _ in 0..200 {
            if let Some(v) = task.take() {
                got = Some(v);
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(got, Some(42));
        assert_eq!(task.take(), None);
        assert!(!task.running());
    }

    #[test]
    fn poller_refetches_on_key_change() {
        let mut poller = Poller::new(Duration::from_secs(60));
        settle(&mut poller, "a", |k| format!("v-{k}"));
        assert_eq!(poller.value().map(String::as_str), Some("v-a"));
        poller.poll("b", None, |k| format!("v-{k}"));
        assert_eq!(poller.value(), None, "value of the old key is dropped");
        settle(&mut poller, "b", |k| format!("v-{k}"));
        assert_eq!(poller.value().map(String::as_str), Some("v-b"));
    }
}
