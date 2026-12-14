//! OSC 7577 in Boo's terminals: each new shell gets a token, signed reports
//! from its programs become the tab's resume record, the record is dropped
//! once its owner exits, and a terminal started fresh after a restart runs
//! the saved command again through `boo __resume-exec`.

use crate::pty::{set_program_resume, with_resume};
use boo_core::closed::now as unix_now;
use boo_core::program_resume::{verify, ProgramResume, ResumeJob, ResumeRecord, Verdict, RESUME_EXEC};
use boo_core::settings::ProgramResumeMode;
use boo_core::Id;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};

/// How long an owner may be gone before its record goes: a program that ends
/// with the terminal must not lose its record on the way out.
const GRACE_SECS: u64 = 2;

/// How often owners are checked.
const CHECK_EVERY: Duration = Duration::from_secs(1);

/// How long a resumed command has to show up as the terminal's foreground
/// program before its record is dropped.
const ADOPT_WITHIN: Duration = Duration::from_secs(10);

/// The `programResume` setting, as its index in [`ProgramResumeMode::ALL`];
/// starts at `Ask`, the setting's default.
static MODE: AtomicU8 = AtomicU8::new(1);

/// Follows the `programResume` setting.
pub fn set_mode(mode: ProgramResumeMode) {
    let index = ProgramResumeMode::ALL.iter().position(|known| *known == mode).unwrap_or(1);
    MODE.store(index as u8, Ordering::Relaxed);
}

pub fn mode() -> ProgramResumeMode {
    ProgramResumeMode::ALL.get(usize::from(MODE.load(Ordering::Relaxed))).copied().unwrap_or(ProgramResumeMode::Ask)
}

fn enabled() -> bool {
    mode() != ProgramResumeMode::Off && current_uid().is_some_and(|uid| uid != 0)
}

#[cfg(unix)]
fn current_uid() -> Option<u32> {
    // SAFETY: geteuid has no preconditions.
    Some(unsafe { libc::geteuid() })
}

/// On Windows the login session stands in for the uid (see
/// [`boo_server::fgproc::identity`]).
#[cfg(not(unix))]
fn current_uid() -> Option<u32> {
    boo_server::fgproc::identity(std::process::id() as i32).map(|owner| owner.uid)
}

/// The token for a new shell's `OSC7577_TOKEN`; `None` while resume is off
/// or Boo runs as root.
pub fn token() -> Option<String> {
    enabled().then(boo_core::program_resume::new_token)
}

/// A running local terminal, as [`Resumes::tick`] sees it.
pub(crate) struct Running {
    pub tab: Id,
    /// The foreground process when it is not the shell; only looked up for
    /// tabs [`Resumes::adopting`].
    pub program: Option<i32>,
}

/// What one tab's terminal needs beyond its saved record.
#[derive(Default)]
struct TabResume {
    /// The time of the last report accepted from each pid.
    last_times: HashMap<u32, u64>,
    /// When the typed saved command must have taken over by.
    adopt_by: Option<Instant>,
    /// The saved command waits for the tab to be shown: see
    /// [`Resumes::launch_shown`].
    deferred: bool,
}

/// What a check found of a record's owner.
#[derive(PartialEq, Eq)]
enum Owner {
    Kept,
    Adopted,
    Gone,
}

/// Per-terminal bookkeeping the session does not keep.
#[derive(Default)]
pub struct Resumes {
    tabs: HashMap<Id, TabResume>,
    checked: Option<Instant>,
}

impl Resumes {
    /// Applies one report body from `tab`. True when the record changed.
    pub fn report(&mut self, tab: Id, body: &str) -> bool {
        if !enabled() {
            return false;
        }
        let Some(token) = with_resume(tab, |resume| resume.map(|resume| resume.token.clone())) else { return false };
        let state = self.tabs.entry(tab).or_default();
        match verify(body, &token, unix_now(), |pid| state.last_times.get(&pid).copied()) {
            Verdict::Ignored => false,
            Verdict::Rejected { pid } => clear_owner(state, tab, pid),
            Verdict::Clear { pid, time } => {
                state.last_times.insert(pid, time);
                clear_owner(state, tab, pid)
            }
            Verdict::Accept { pid, time, argv, cwd } => {
                state.last_times.insert(pid, time);
                let Some(owner) = boo_server::fgproc::identity(pid as i32) else { return false };
                if Some(owner.uid) != current_uid() {
                    return false;
                }
                let cwd_reported = cwd.is_some();
                let unchanged = with_resume(tab, |resume| {
                    resume.and_then(|resume| resume.record.as_ref()).is_some_and(|old| {
                        (old.pid, old.started, &old.argv, old.cwd_reported) == (pid, owner.started, &argv, cwd_reported)
                            && (!cwd_reported || old.cwd == cwd)
                    })
                });
                if unchanged {
                    return false;
                }
                let record = ResumeRecord {
                    pid,
                    argv,
                    cwd: cwd.or_else(|| process_cwd(pid as i32)),
                    cwd_reported,
                    started: owner.started,
                    uid: owner.uid,
                    exited: None,
                };
                state.adopt_by = None;
                state.deferred = false;
                with_resume(tab, |resume| resume.map(|resume| resume.record = Some(record)));
                true
            }
        }
    }

    /// Sets up the resume state of a terminal that just started. A reattached
    /// shell keeps its token and record; a fresh one gets `token` and keeps
    /// the saved command, when `resumable`, until [`Resumes::launch_shown`].
    pub fn started(&mut self, tab: Id, token: Option<String>, reattached: bool, resumable: bool) {
        if reattached {
            return;
        }
        self.tabs.remove(&tab);
        let Some(token) = token else {
            set_program_resume(tab, None);
            return;
        };
        let saved = with_resume(tab, |resume| resume.and_then(|resume| resume.record.take()));
        // The record stays (and is saved) until the tab is shown and runs it.
        let record = saved.filter(|record| resumable && !record.argv.is_empty() && Some(record.uid) == current_uid());
        if record.is_some() {
            self.tabs.entry(tab).or_default().deferred = true;
        }
        set_program_resume(tab, Some(ProgramResume { token, record }));
    }

    /// Tabs whose saved command waits to be shown.
    pub(crate) fn deferred(&self) -> Vec<Id> {
        self.tabs.iter().filter(|(_, state)| state.deferred).map(|(tab, _)| *tab).collect()
    }

    /// Runs the deferred saved command of `tab`, now shown, through `write`.
    /// A tab whose shell no longer holds the foreground drops it instead.
    /// True when the record changed.
    pub(crate) fn launch_shown(&mut self, tab: Id, at_shell: bool, write: &dyn Fn(&str)) -> bool {
        let Some(state) = self.tabs.get_mut(&tab).filter(|state| state.deferred) else { return false };
        state.deferred = false;
        // None without a record; else whether it launched (and stays until
        // the program adopts it) or was dropped.
        let launched = with_resume(tab, |resume| {
            let resume = resume?;
            let record = resume.record.take()?;
            let launched = at_shell && launch(&record, write);
            if launched {
                resume.record = Some(record);
            }
            Some(launched)
        });
        if launched == Some(true) {
            state.adopt_by = Some(Instant::now() + ADOPT_WITHIN);
        }
        launched == Some(false)
    }

    /// Whether the owners are due a check: at most once a second.
    pub(crate) fn due(&mut self) -> bool {
        let now = Instant::now();
        if self.checked.is_some_and(|last| now < last + CHECK_EVERY) {
            return false;
        }
        self.checked = Some(now);
        true
    }

    /// Whether `tab` waits for its typed saved command to take over.
    pub(crate) fn adopting(&self, tab: Id) -> bool {
        self.tabs.get(&tab).is_some_and(|state| state.adopt_by.is_some())
    }

    /// Checks the owners of the running terminals' records. Returns the tabs
    /// whose record changed in a way the session keeps.
    pub(crate) fn tick(&mut self, running: &[Running]) -> Vec<Id> {
        let now = Instant::now();
        self.tabs.retain(|tab, _| running.iter().any(|terminal| terminal.tab == *tab));
        let mut changed = Vec::new();
        for terminal in running {
            // Its record belongs to a program not started yet.
            if self.tabs.get(&terminal.tab).is_some_and(|state| state.deferred) {
                continue;
            }
            let adopt_by = self.tabs.get(&terminal.tab).and_then(|state| state.adopt_by);
            let owner = with_resume(terminal.tab, |resume| {
                let resume = resume?;
                let record = resume.record.as_mut()?;
                let owner = match adopt_by {
                    Some(deadline) => adopt(terminal.program, record, deadline, now),
                    None => still_owned(record),
                };
                if owner == Owner::Gone {
                    resume.record = None;
                }
                Some(owner)
            });
            match owner {
                Some(Owner::Gone) => changed.push(terminal.tab),
                Some(Owner::Adopted) => {
                    if let Some(state) = self.tabs.get_mut(&terminal.tab) {
                        state.adopt_by = None;
                    }
                    changed.push(terminal.tab);
                }
                Some(Owner::Kept) | None => {}
            }
        }
        changed
    }
}

/// Drops `tab`'s record when `pid` owns it. True when it did.
fn clear_owner(state: &mut TabResume, tab: Id, pid: u32) -> bool {
    let cleared = with_resume(tab, |resume| match resume {
        Some(resume) if resume.record.as_ref().is_some_and(|record| record.pid == pid) => {
            resume.record = None;
            true
        }
        _ => false,
    });
    if cleared {
        state.adopt_by = None;
    }
    cleared
}

/// Hands a resumed record to `program`, the terminal's foreground program.
/// Gone once the deadline passed without one.
fn adopt(program: Option<i32>, record: &mut ResumeRecord, deadline: Instant, now: Instant) -> Owner {
    let Some((pid, owner)) = program.and_then(|pid| Some((pid, boo_server::fgproc::identity(pid)?))) else {
        return if now < deadline { Owner::Kept } else { Owner::Gone };
    };
    record.pid = pid as u32;
    record.started = owner.started;
    record.uid = owner.uid;
    record.exited = None;
    Owner::Adopted
}

/// Whether the record's owner still runs, or left within the grace window.
fn still_owned(record: &mut ResumeRecord) -> Owner {
    let alive = boo_server::fgproc::identity(record.pid as i32).is_some_and(|owner| owner.started == record.started);
    if alive {
        record.exited = None;
        return Owner::Kept;
    }
    let now = unix_now();
    let since = *record.exited.get_or_insert(now);
    if now.saturating_sub(since) < GRACE_SECS {
        Owner::Kept
    } else {
        Owner::Gone
    }
}

/// Types `boo __resume-exec <job>` through `write` for a saved record.
/// False when the record must not or cannot run here.
fn launch(record: &ResumeRecord, write: &dyn Fn(&str)) -> bool {
    if record.argv.is_empty() || Some(record.uid) != current_uid() {
        return false;
    }
    let Some(boo) = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.join("boo"))) else { return false };
    let Some(run_dir) = crate::paths::BooPaths::from_env().map(|paths| paths.run_dir()) else { return false };
    if !boo.is_file() || std::fs::create_dir_all(&run_dir).is_err() {
        return false;
    }
    let job = ResumeJob {
        argv: record.argv.clone(),
        cwd: record.cwd.clone(),
        cwd_required: record.cwd_reported,
        ask: mode() == ProgramResumeMode::Ask,
    };
    let file = run_dir.join(format!("resume-{}.json", Id::new()));
    let Ok(data) = serde_json::to_vec(&job) else { return false };
    if boo_core::session::write_private(&file, &data).is_err() {
        return false;
    }
    let quote = |path: &std::path::Path| boo_core::agents::kind::ShellSyntax::Posix.quote(&path.to_string_lossy());
    write(&format!(" {} {RESUME_EXEC} {}\n", quote(&boo), quote(&file)));
    true
}

fn process_cwd(pid: i32) -> Option<String> {
    boo_server::fgproc::process_cwd(pid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_core::program_resume::mac;

    const TOKEN: &str = "abcdefghijklmnopqrstuvwxyz012345";

    fn resume_of(tab: Id) -> Option<ProgramResume> {
        with_resume(tab, |resume| resume.cloned())
    }

    fn signed(body: &str) -> String {
        format!("{body}:mac={}", mac(body, TOKEN))
    }

    #[test]
    fn reports_set_and_clear_the_record() {
        if !enabled() {
            return;
        }
        let tab = Id::new();
        set_program_resume(tab, Some(ProgramResume { token: TOKEN.to_string(), record: None }));
        let (pid, now) = (std::process::id(), unix_now());
        let mut resumes = Resumes::default();
        assert!(!resumes.report(tab, &format!("pid={pid}:time={now}:argv=L2Jpbi9zaA==:mac=00")));
        assert!(resumes.report(tab, &signed(&format!("pid={pid}:time={now}:argv=L2Jpbi9zaA=="))));
        let record = resume_of(tab).and_then(|resume| resume.record).unwrap();
        assert_eq!(
            (record.pid, record.argv.as_slice(), record.cwd_reported),
            (pid, ["/bin/sh".to_string()].as_slice(), false)
        );
        assert!(record.cwd.is_some(), "the owner's directory stands in for a missing cwd");
        assert!(crate::pty::has_resume_record(tab));
        assert!(
            !resumes.report(tab, &signed(&format!("pid={pid}:time={}:clear=1", now - 1))),
            "older than the last report"
        );
        assert!(resumes.report(tab, &signed(&format!("pid={pid}:time={now}:clear=1"))));
        assert!(!crate::pty::has_resume_record(tab));
        crate::pty::forget_terminal(tab);
    }

    #[test]
    fn a_saved_command_waits_until_its_tab_is_shown() {
        let Some(uid) = current_uid() else { return };
        let tab = Id::new();
        let record = ResumeRecord {
            pid: 1,
            argv: vec!["/bin/sh".to_string()],
            cwd: None,
            cwd_reported: false,
            started: 0,
            uid,
            exited: None,
        };
        set_program_resume(tab, Some(ProgramResume { token: "old".to_string(), record: Some(record) }));
        let mut resumes = Resumes::default();
        resumes.started(tab, Some(TOKEN.to_string()), false, true);
        assert_eq!(resumes.deferred(), [tab]);
        assert!(crate::pty::has_resume_record(tab), "kept for the saved session");
        assert!(resumes.tick(&[Running { tab, program: None }]).is_empty(), "no owner check before it runs");
        let typed = std::cell::RefCell::new(Vec::new());
        let write = |text: &str| typed.borrow_mut().push(text.to_string());
        assert!(resumes.launch_shown(tab, false, &write), "a busy shell drops it");
        assert!(typed.borrow().is_empty());
        assert!(!crate::pty::has_resume_record(tab));
        assert!(resumes.deferred().is_empty());
        crate::pty::forget_terminal(tab);
    }

    #[test]
    fn a_gone_owner_keeps_its_record_through_the_grace_window() {
        let mut record = ResumeRecord {
            pid: std::process::id(),
            argv: vec!["x".to_string()],
            cwd: None,
            cwd_reported: false,
            started: boo_server::fgproc::identity(std::process::id() as i32).unwrap().started,
            uid: 0,
            exited: Some(1),
        };
        assert!(still_owned(&mut record) == Owner::Kept);
        assert_eq!(record.exited, None);
        record.started += 1;
        assert!(still_owned(&mut record) == Owner::Kept, "a reused pid starts the grace window");
        assert!(record.exited.is_some());
        record.exited = Some(unix_now() - GRACE_SECS);
        assert!(still_owned(&mut record) == Owner::Gone);
    }

    #[test]
    fn a_fresh_terminal_types_the_saved_command_only_when_allowed() {
        let tab = Id::new();
        let record = ResumeRecord {
            pid: 1,
            argv: vec!["/bin/sh".to_string()],
            cwd: None,
            cwd_reported: false,
            started: 0,
            uid: u32::MAX,
            exited: None,
        };
        set_program_resume(tab, Some(ProgramResume { token: "old".to_string(), record: Some(record) }));
        let mut resumes = Resumes::default();
        resumes.started(tab, Some(TOKEN.to_string()), false, true);
        assert!(resumes.deferred().is_empty(), "another user's command never runs");
        let resume = resume_of(tab).unwrap();
        assert_eq!((resume.token.as_str(), resume.record), (TOKEN, None));
        resumes.started(tab, None, false, false);
        assert_eq!(resume_of(tab), None, "no token while resume is off");
        crate::pty::forget_terminal(tab);
    }
}
