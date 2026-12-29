use super::*;

impl Host for GuiHost<'_> {
    fn control(&mut self, cmd: &str, args: Value) -> Message {
        // Answered here: they need the GUI (fonts) or must not store anything.
        match cmd {
            "list_fonts" => {
                let fonts = crate::fonts::system_families().into_iter().map(Value::String).collect();
                let mut reply = Message::new();
                reply.insert("ok".into(), Value::Bool(true));
                reply.insert("fonts".into(), Value::Array(fonts));
                return reply;
            }
            "search_themes" => {
                let query = args.get("query").and_then(Value::as_str).unwrap_or_default();
                let names = boo_app::themes::catalog::Catalog::shared().search(query, 40);
                let mut reply = Message::new();
                reply.insert("ok".into(), Value::Bool(true));
                reply.insert("themes".into(), Value::Array(names.into_iter().map(Value::String).collect()));
                return reply;
            }
            "import_theme" => {
                // A file path, or the name of a bundled Ghostty theme.
                let target = args.get("path").or_else(|| args.get("name")).and_then(Value::as_str).unwrap_or_default();
                let mut reply = Message::new();
                match boo_app::themes::import::import_path_or_name(target) {
                    Ok(theme) => {
                        reply.insert("ok".into(), Value::Bool(true));
                        reply.insert("theme".into(), theme.to_json());
                    }
                    Err(e) => {
                        reply.insert("ok".into(), Value::Bool(false));
                        reply.insert("error".into(), Value::String(e.to_string()));
                    }
                }
                return reply;
            }
            _ => {}
        }
        self.requests.refresh = true;
        self.core.control(cmd, args)
    }

    fn copy(&mut self, text: &str) {
        self.ctx.copy_text(text.to_string());
    }

    fn clipboard_files(&self) -> Vec<String> {
        let files = arboard::Clipboard::new().and_then(|mut clipboard| clipboard.get().file_list());
        files.unwrap_or_default().into_iter().map(|path| path.to_string_lossy().into_owned()).collect()
    }

    fn open_tab(&mut self, kind: ContentType, target: &str) {
        self.requests.refresh = true;
        self.core.open_tab(kind, target);
    }

    fn open_external(&mut self, target: &str) {
        let _ = crate::content_view::open_externally(target);
    }

    fn reveal(&mut self, path: &str) {
        let _ = reveal(path);
    }

    fn open_in_editor(&mut self, path: &str) {
        let editor = std::env::var("VISUAL").or_else(|_| std::env::var("EDITOR")).ok();
        match editor {
            Some(editor) if !editor.trim().is_empty() => {
                let command = format!("{editor} {}", boo_plugin::host::shell_quote(path));
                let folder = std::path::Path::new(path).parent().map(|p| p.to_string_lossy().into_owned());
                self.new_tab(folder.as_deref(), Some(&command));
            }
            _ => self.open_tab(ContentType::Editor, path),
        }
    }

    fn notify(&mut self, title: &str, body: &str) {
        let _ = crate::native::notify::send(title, body);
    }

    fn plugin_setting(&self, plugin: &str, key: &str) -> Option<Value> {
        self.core.read_settings(|s| s.plugin_value(plugin, key))
    }

    fn status_items(&self) -> Vec<boo_plugin::StatusEntry> {
        self.status.to_vec()
    }

    fn set_plugin_setting(&mut self, plugin: &str, key: &str, value: Value) {
        self.core.write_settings(|s| s.set_plugin_setting(plugin, key, value));
    }

    fn app_setting(&self, key: &str) -> Option<Value> {
        self.core.read_settings(|s| s.effective_object(key))
    }

    fn set_app_setting(&mut self, key: &str, value: Value) {
        self.requests.refresh = true;
        self.core.write_settings(|s| s.put(key, value));
    }

    fn plugins(&self) -> Vec<Manifest> {
        self.manifests.to_vec()
    }

    fn is_plugin_enabled(&self, id: &str) -> bool {
        self.core.read_settings(|s| s.is_plugin_enabled(id))
    }

    fn set_plugin_enabled(&mut self, id: &str, enabled: bool) {
        self.core.write_settings(|s| s.set_plugin_enabled(id, enabled));
    }

    fn open_window(&mut self, id: &str) {
        self.requests.windows.push(id.to_string());
    }

    fn show_sidebar_panel(&mut self, id: &str) {
        self.requests.panel = Some(id.to_string());
    }

    fn run_command(&mut self, id: &str) {
        self.requests.commands.push(id.to_string());
        self.ctx.request_repaint();
    }

    fn commands(&self) -> Vec<Command> {
        self.commands.to_vec()
    }

    fn request_repaint(&self) {
        self.ctx.request_repaint();
    }

    fn waker(&self) -> Option<boo_plugin::poll::Waker> {
        Some(boo_plugin::poll::waker(self.ctx))
    }

    fn theme_preview(&self, name: &str) -> Option<boo_plugin::ThemePreview> {
        let (customs, level) = self.core.read_settings(|s| (s.custom_themes(), s.chrome_contrast()));
        let catalog = Some(boo_app::themes::catalog::Catalog::shared());
        Some(crate::visuals::theme_preview(&boo_app::themes::resolve_named(name, &customs, catalog, level)))
    }

    fn toast(&mut self, text: &str) {
        self.toast_kind(text, boo_plugin::ToastKind::Info);
    }

    fn toast_kind(&mut self, text: &str, kind: boo_plugin::ToastKind) {
        self.requests.toasts.push(Toast::new(text, kind));
        self.ctx.request_repaint();
    }

    fn open_file_at(&mut self, path: &str, line: usize) {
        self.requests.refresh = true;
        self.core.open_file_at(path, line);
    }

    fn focus_tab(&mut self, tab: Id) -> bool {
        self.requests.refresh = true;
        self.core.focus_tab(tab)
    }

    fn capture(&self, tab: Id) -> Option<boo_plugin::Capture> {
        self.core.capture(tab)
    }

    fn confirm(&mut self, confirm: boo_plugin::Confirm) {
        self.requests.confirm = Some(confirm);
        self.ctx.request_repaint();
    }

    fn pick_path(&mut self, pick: boo_plugin::FilePick) -> Option<std::path::PathBuf> {
        crate::file_dialog::pick(&pick)
    }

    fn quit(&mut self) {
        // The same close request the window's close button sends: the app asks
        // about unsaved editors before it quits.
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn set_content(&mut self, tab: Id, state: ContentState) {
        self.requests.contents.retain(|(id, _)| *id != tab);
        self.requests.contents.push((tab, state));
    }
}
