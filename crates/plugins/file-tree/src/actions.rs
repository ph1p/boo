use boo_plugin::style::Icon;
use boo_plugin::Confirm;

use super::*;

impl FileTreePlugin {
    /// Carries out one panel action.
    pub fn apply(&mut self, action: Action, cx: &mut PluginContext) {
        let terminal = cx.terminal;
        let cwd = terminal.cwd.clone();
        let root = self.root(terminal);
        let terminal_navigation = cx.setting_string(NAVIGATION_MODE, "browse") == "terminal";
        match action {
            Action::Select(path) => self.selected = Some(path),
            Action::Deselect => self.selected = None,
            Action::Toggle(path) => self.tree(&root).toggle(&path),
            Action::Expand(path) => self.tree(&root).expand(&path),
            Action::Collapse(path) => self.tree(&root).collapse(&path),
            Action::QuickLook(path) => {
                if !fetch::quick_look(&path) {
                    self.open(&path, cx);
                }
            }
            Action::Open(path) => {
                self.selected = Some(path.clone());
                self.open(&path, cx);
            }
            Action::OpenExternal(path) => cx.host.open_external(&path),
            Action::OpenInBrowser(path) => cx.host.open_tab(ContentType::Browser, &open::file_url(&path)),
            Action::Activate(path) if terminal_navigation => cx.host.cd(&path),
            Action::Activate(path) | Action::Browse(path) => {
                self.browse_state(terminal).browse(&path, &cwd);
                self.edit = None;
            }
            Action::Cd(path) => cx.host.cd(&path),
            Action::NewTerminalTab(dir) => cx.host.new_tab(Some(&dir), None),
            Action::CollapseBelow(path) => self.tree(&root).collapse_below(&path),
            Action::PastePath(path) => cx.host.paste_path(&path),
            Action::Cat(path) => cx.host.exec(&format!("cat {}", shell_quote(&path))),
            Action::Reveal(path) => cx.host.reveal(&path),
            Action::CopyPath(path) => cx.host.copy(&path),
            Action::CopyRelativePath(path) => {
                let rel = model::relative_path(&path, &root).filter(|r| !r.is_empty()).unwrap_or(&path);
                cx.host.copy(rel);
            }
            Action::StartCreate { dir, folder } => {
                if dir != root {
                    self.tree(&root).expand(&dir);
                }
                let kind = if folder { EditKind::NewFolder } else { EditKind::NewFile };
                self.edit = Some(InlineEdit { kind, dir, path: None, text: String::new(), focused: false });
            }
            Action::StartRename(path) => {
                let text = model::file_name(&path).to_string();
                let dir = model::parent(&path);
                self.edit = Some(InlineEdit { kind: EditKind::Rename, dir, path: Some(path), text, focused: false });
            }
            Action::CommitEdit => self.commit_edit(&root),
            Action::CancelEdit => self.edit = None,
            Action::Duplicate(path) => match fetch::duplicate(&path) {
                Ok(copy) => {
                    self.selected = Some(copy);
                    self.refresh_all();
                }
                Err(e) => self.error(format!("Could not duplicate: {e}")),
            },
            Action::AskDelete(path) => self.ask_delete(path, cx),
            Action::Transfer(transfer) => self.transfer(transfer, cx),
            Action::PasteFiles(dest) => {
                let sources = cx.host.clipboard_files();
                if sources.is_empty() {
                    self.notice = Some(Notice { text: "No copied files to paste".into(), error: false });
                } else {
                    self.transfer(Transfer { sources, dest, moves: false }, cx);
                }
            }
            Action::Back => self.browse_state(terminal).go_back(&cwd),
            Action::Forward => self.browse_state(terminal).go_forward(&cwd),
            Action::Up => {
                let up = model::parent(&root);
                if up != root {
                    if terminal_navigation {
                        cx.host.cd(&up);
                    } else {
                        self.browse_state(terminal).browse(&up, &cwd);
                    }
                }
            }
            Action::Attach => self.browse_state(terminal).attach(&cwd),
            Action::CdRoot => {
                cx.host.cd(&root);
                self.browse_state(terminal).attach(&root);
            }
            Action::Refresh => self.refresh_all(),
            Action::CollapseAll => self.tree(&root).collapse_all(),
            Action::ToggleHidden => {
                let show = cx.setting_bool(SHOW_HIDDEN, false);
                cx.set_setting(SHOW_HIDDEN, !show);
            }
            Action::FilterPick { rel, is_dir } => {
                let path = model::join(&root, &rel);
                self.filter.clear();
                let tree = self.tree(&root);
                tree.reveal(&path);
                if is_dir {
                    tree.expand(&path);
                } else {
                    self.open(&path, cx);
                }
                self.selected = Some(path);
            }
            Action::ClearFilter => self.filter.clear(),
            Action::DismissNotice => self.notice = None,
        }
    }

    fn ask_delete(&mut self, path: String, cx: &mut PluginContext) {
        let name = model::file_name(&path);
        let folder = fetch::is_folder(&path);
        let confirm = if fetch::has_trash() {
            let what = if folder { "The folder and everything in it move" } else { "The file moves" };
            Confirm::new(format!("Move \u{201C}{name}\u{201D} to the Trash?"), "Move to Trash", CONFIRMED)
                .message(format!("{what} to the Trash. You can restore it from there."))
                .icon(Icon::Trash)
                .destructive()
        } else {
            Confirm::delete(name, folder, None, CONFIRMED)
        };
        self.pending = Some(Pending::Delete(path));
        cx.host.confirm(confirm);
    }

    fn transfer(&mut self, mut transfer: Transfer, cx: &mut PluginContext) {
        self.notice = None;
        let taken = match transfer.check() {
            Ok(taken) => taken,
            Err(e) => return self.error(e),
        };
        if taken.is_empty() {
            return self.start_transfer(transfer, Vec::new(), cx);
        }
        cx.host.confirm(Confirm::replace(&taken, model::file_name(&transfer.dest), CONFIRMED));
        self.pending = Some(Pending::Replace(transfer, taken));
    }

    fn start_transfer(&mut self, transfer: Transfer, replace: Vec<String>, cx: &PluginContext) {
        if transfer.sources.is_empty() {
            return;
        }
        let moves = transfer.moves;
        let task = Task::spawn(self.waker.clone(), move || transfer.run(&replace));
        self.transfers.push(Running { root: self.root(cx.terminal), moves, started: Instant::now(), task });
    }

    /// Shows what a finished copy or move did.
    pub(crate) fn transferred(&mut self, root: &str, moves: bool, outcome: Outcome) {
        if moves {
            for tree in self.trees.values_mut() {
                for (old, new) in &outcome.done {
                    tree.renamed(old, new);
                }
            }
        }
        if let Some((_, new)) = outcome.done.last() {
            self.tree(root).reveal(new);
            self.selected = Some(new.clone());
            self.scroll_to = Some(new.clone());
        }
        if let Some(e) = outcome.error {
            let verb = if moves { "move" } else { "copy" };
            self.error(format!("Could not {verb} {e}"));
        }
        self.refresh_all();
    }

    /// Yes in the dialog the plugin asked last.
    pub(crate) fn confirmed(&mut self, cx: &PluginContext) {
        match self.pending.take() {
            Some(Pending::Delete(path)) => {
                let job = path.clone();
                let task = Task::spawn(self.waker.clone(), move || fetch::trash(&job));
                self.trash = Some((path, task));
            }
            Some(Pending::Replace(transfer, names)) => self.start_transfer(transfer, names, cx),
            None => {}
        }
    }

    fn commit_edit(&mut self, root: &str) {
        let Some(edit) = self.edit.take() else { return };
        let result = match edit.kind {
            EditKind::Rename => {
                let Some(path) = edit.path.as_deref() else { return };
                if edit.text.trim() == model::file_name(path) {
                    return;
                }
                fetch::rename(path, &edit.text).inspect(|new| self.tree(root).renamed(path, new))
            }
            EditKind::NewFile | EditKind::NewFolder => match model::name_target(&edit.text, true) {
                None if edit.text.trim().is_empty() => return,
                None => Err("Invalid name".to_string()),
                Some(target) => fetch::create_item(&edit.dir, &target, edit.kind == EditKind::NewFolder),
            },
        };
        match result {
            Ok(path) => {
                self.tree(root).reveal(&path);
                self.selected = Some(path);
                self.notice = None;
                self.refresh_all();
            }
            Err(e) => {
                self.error(e);
                // Keep the field so the name can be fixed.
                self.edit = Some(InlineEdit { focused: false, ..edit });
            }
        }
    }
}
