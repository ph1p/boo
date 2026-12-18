//! The process-wide registry of what each tab's terminal is: its daemon
//! terminal id, remote host and OSC 7577 state.

use boo_core::program_resume::ProgramResume;
use boo_core::sync::lock;
use boo_core::Id;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// What the process-wide registry knows of one tab's terminal.
#[derive(Default)]
struct TabTerm {
    /// The `boo-server` terminal the tab runs in.
    terminal_id: Option<String>,
    /// Where the terminal runs when it is on another machine.
    remote: Option<RemoteSpec>,
    /// The OSC 7577 token its shell got and the command to resume.
    resume: Option<ProgramResume>,
}

/// Which `boo-server` terminal and which host each tab runs on. A process-wide
/// registry because the session file is written by the model, which holds no
/// frontend.
fn registry() -> &'static Mutex<HashMap<Id, TabTerm>> {
    static REGISTRY: OnceLock<Mutex<HashMap<Id, TabTerm>>> = OnceLock::new();
    REGISTRY.get_or_init(Mutex::default)
}

/// Runs `update` on the registry entry of `tab`, created when missing.
fn update_tab<R>(tab: Id, update: impl FnOnce(&mut TabTerm) -> R) -> R {
    update(lock(registry()).entry(tab).or_default())
}

/// The daemon terminal id of every tab that has one, for the session file.
pub fn terminal_ids() -> HashMap<Id, String> {
    lock(registry()).iter().filter_map(|(tab, entry)| Some((*tab, entry.terminal_id.clone()?))).collect()
}

#[cfg_attr(not(unix), allow(dead_code))]
pub(super) fn terminal_id_of(tab: Id) -> Option<String> {
    lock(registry()).get(&tab)?.terminal_id.clone()
}

#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn set_terminal_id(tab: Id, id: String) {
    update_tab(tab, |entry| entry.terminal_id = Some(id));
}

pub(crate) fn forget_terminal(tab: Id) {
    lock(registry()).remove(&tab);
}

/// The OSC 7577 state of every tab that has one, for the session file.
pub fn program_resumes() -> HashMap<Id, ProgramResume> {
    lock(registry()).iter().filter_map(|(tab, entry)| Some((*tab, entry.resume.clone()?))).collect()
}

/// Runs `use_resume` on the OSC 7577 state of `tab`, under one lock.
pub(crate) fn with_resume<R>(tab: Id, use_resume: impl FnOnce(Option<&mut ProgramResume>) -> R) -> R {
    use_resume(lock(registry()).get_mut(&tab).and_then(|entry| entry.resume.as_mut()))
}

pub(crate) fn set_program_resume(tab: Id, resume: Option<ProgramResume>) {
    update_tab(tab, |entry| entry.resume = resume);
}

/// Whether `tab` has a program to resume, so nothing else is resumed there.
pub fn has_resume_record(tab: Id) -> bool {
    with_resume(tab, |resume| resume.is_some_and(|resume| resume.record.is_some()))
}

/// Where a tab's terminal runs when it is on another machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RemoteSpec {
    /// The SSH destination, as `remote_attach` got it.
    pub host: String,
    /// The directory a new remote shell starts in; the host's default when none.
    pub cwd: Option<String>,
}

/// Marks `tab` as running on another machine (pair it with [`set_terminal_id`]
/// when its daemon terminal is known).
pub(crate) fn set_remote_spec(tab: Id, spec: RemoteSpec) {
    update_tab(tab, |entry| entry.remote = Some(spec));
}

/// The host of every tab that runs on another machine, for the session file.
pub fn remote_hosts() -> HashMap<Id, String> {
    lock(registry()).iter().filter_map(|(tab, entry)| Some((*tab, entry.remote.as_ref()?.host.clone()))).collect()
}

#[cfg_attr(not(unix), allow(dead_code))]
pub(super) fn remote_spec_of(tab: Id) -> Option<RemoteSpec> {
    lock(registry()).get(&tab)?.remote.clone()
}
