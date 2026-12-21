use super::*;

impl Frontend for GuiFrontend {
    fn open_terminal(&mut self, tab: Id, cwd: &str, command: Option<&str>) -> bool {
        self.prepare() && self.inner.open_terminal(tab, cwd, command)
    }

    fn open_terminal_in(&mut self, tab: Id, pane: Id, cwd: &str, command: Option<&str>) -> bool {
        self.prepare() && self.inner.open_terminal_in(tab, pane, cwd, command)
    }

    fn set_poll_waker(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.inner.set_poll_waker(wake);
    }

    fn close_terminal(&mut self, tab: Id) {
        self.inner.close_terminal(tab);
    }

    fn has_terminal(&self, tab: Id) -> bool {
        self.inner.has_terminal(tab)
    }

    fn is_opening(&self, tab: Id) -> bool {
        self.inner.is_opening(tab)
    }

    fn has_draft(&self, tab: Id) -> bool {
        self.inner.has_draft(tab)
    }

    fn set_close_retention(&mut self, retention: std::time::Duration) {
        self.inner.set_close_retention(retention);
    }

    fn revive_terminal(&mut self, tab: Id) -> bool {
        self.inner.revive_terminal(tab)
    }

    fn discard_retired(&mut self) {
        self.inner.discard_retired();
    }

    fn keep_for_undo(&mut self, tabs: &[Id]) {
        self.inner.keep_for_undo(tabs);
    }

    fn send_text(&mut self, tab: Id, text: &str, submit: bool) -> bool {
        self.inner.send_text(tab, text, submit)
    }

    fn paste(&mut self, tab: Id, text: &str) -> bool {
        self.inner.paste(tab, text)
    }

    fn answer_clipboard_read(&mut self, tab: Id, text: Option<&str>) {
        self.inner.answer_clipboard_read(tab, text);
    }

    fn read_screen(&self, tab: Id, lines: Option<usize>) -> Option<String> {
        self.inner.read_screen(tab, lines)
    }

    fn terminals(&self) -> Vec<Id> {
        self.inner.terminals()
    }

    fn grid_size(&self, tab: Id) -> Option<(u16, u16)> {
        self.inner.grid_size(tab)
    }

    fn read_styled(&self, tab: Id) -> Option<String> {
        self.inner.read_styled(tab)
    }

    fn foreground_pid(&self, tab: Id) -> Option<i32> {
        self.inner.foreground_pid(tab)
    }

    fn shell_pid(&self, tab: Id) -> Option<i32> {
        self.inner.shell_pid(tab)
    }

    fn foreground_process(&self, tab: Id) -> Option<boo_app::frontend::ForegroundProcess> {
        self.inner.foreground_process(tab)
    }

    fn at_shell(&self, tab: Id) -> Option<bool> {
        self.inner.at_shell(tab)
    }

    fn resume_shown(&mut self, shown: &dyn Fn(Id) -> bool) -> bool {
        self.inner.resume_shown(shown)
    }

    fn is_remote(&self, tab: Id) -> bool {
        self.inner.is_remote(tab)
    }

    fn tab_for_token(&self, token: &str) -> Option<Id> {
        self.inner.tab_for_token(token)
    }

    fn spawn_pane(&self, tab: Id) -> Option<Id> {
        self.inner.spawn_pane(tab)
    }

    fn session(&self, tab: Id) -> Option<Arc<Session>> {
        self.inner.session(tab)
    }

    fn last_tab_exited(&mut self, _tab: Id) -> bool {
        self.shared.quit.store(true, Ordering::SeqCst);
        self.shared.wake();
        true
    }

    fn poll(&mut self) -> Vec<TerminalEvent> {
        let mut events = self.inner.poll();
        let mut wake = false;
        events.retain(|event| match event {
            TerminalEvent::Clipboard { text, .. } => {
                lock(&self.shared.clipboard).push(text.clone());
                wake = true;
                false
            }
            // The window asks the user, then answers through the core.
            TerminalEvent::ClipboardRead { tab } => {
                lock(&self.shared.clipboard_reads).push(*tab);
                wake = true;
                false
            }
            _ => true,
        });
        if wake {
            self.shared.wake();
        }
        events
    }

    fn handle_command(&mut self, cmd: &str, message: &Message) -> Option<Message> {
        if cmd == "list_shortcuts" {
            return Some(list_shortcuts());
        }
        self.inner.handle_command(cmd, message)
    }

    fn container_size(&self) -> Size {
        *lock(&self.shared.container)
    }

    fn open_review(&mut self, workspace: &Workspace) -> bool {
        self.inner.open_review(workspace)
    }

    fn shell_syntax(&self) -> boo_core::agents::kind::ShellSyntax {
        self.inner.shell_syntax()
    }

    fn prepare_launch(&mut self, tab: Id, spec: boo_core::profile::LaunchSpec) {
        self.inner.prepare_launch(tab, spec);
    }

    fn watch_output(&mut self, on: bool) {
        self.inner.watch_output(on);
    }

    fn take_output(&mut self) -> Vec<(Id, Vec<u8>, bool)> {
        self.inner.take_output()
    }

    fn echoes(&self, tab: Id) -> Option<bool> {
        self.inner.echoes(tab)
    }

    fn adopt_session(&mut self, tab: Id, pane: Id, session: Arc<Session>) {
        self.inner.adopt_session(tab, pane, session);
    }

    fn copy_to_clipboard(&mut self, text: String) {
        lock(&self.shared.clipboard).push(text);
        self.shared.wake();
    }
}
