use super::*;

impl RemoteExplorer {
    pub(super) fn spawn(&mut self, job: impl FnOnce() -> Outcome + Send + 'static) {
        self.jobs.push(Task::spawn(self.waker.clone(), job));
    }

    /// Lists the root and every expanded folder again. Until the first
    /// listing arrives, a failed attempt retries on [`RetryPolicy`]'s budget
    /// (the connection may still be coming up).
    pub(super) fn refresh(&mut self, key: &str, root: &str) {
        let Some(tree) = self.trees.get_mut(key) else { return };
        tree.stale = false;
        tree.loading = true;
        let mut dirs = vec![root.to_string()];
        dirs.extend(tree.expanded.iter().filter(|d| d.as_str() != root).cloned());
        let retry = !tree.listings.contains_key(root);
        let session = tree.session.clone();
        let key = key.to_string();
        self.spawn(move || {
            let script = model::list_script(&dirs);
            let mut policy = RetryPolicy::default();
            let output = loop {
                let output = transport::run_script(&session, &script);
                if output.is_some() || !retry {
                    break output;
                }
                match policy.next(session.is_ssh_based()) {
                    Some(seconds) => std::thread::sleep(Duration::from_secs(seconds)),
                    None => break None,
                }
            };
            Outcome::Listed { key, dirs, output, full: true }
        });
    }

    pub(super) fn list_folder(&mut self, key: &str, dir: &str) {
        let Some(tree) = self.trees.get_mut(key) else { return };
        if !tree.pending.insert(dir.to_string()) {
            return;
        }
        let session = tree.session.clone();
        let (key, dirs) = (key.to_string(), vec![dir.to_string()]);
        self.spawn(move || {
            let output = transport::run_script(&session, &model::list_script(&dirs));
            Outcome::Listed { key, dirs, output, full: false }
        });
    }

    pub(super) fn operation(&mut self, here: &Here, label: &'static str, script: String, duplicate_of: Option<String>) {
        let (session, key) = (here.session.clone(), here.key.clone());
        self.spawn(move || {
            let output = transport::run_script(&session, &script);
            let duplicated =
                duplicate_of.filter(|_| output.as_deref().is_some_and(|o| model::failure_message(o).is_none()));
            Outcome::Op { key, label, output, duplicated }
        });
    }

    /// Copies a remote file into the temp mirror and opens it there.
    pub(super) fn fetch(&mut self, here: &Here, path: &str, external: bool) {
        let (session, target, remote) = (here.session.clone(), here.target.clone(), path.to_string());
        self.spawn(move || {
            let local = model::cache_path(&temp_dir(), &target, &remote);
            let result = (|| {
                let meta = std::fs::symlink_metadata(&local);
                if meta.as_ref().is_ok_and(|m| m.is_dir()) {
                    std::fs::remove_dir_all(&local).map_err(|e| e.to_string())?;
                } else if meta.is_ok() {
                    std::fs::remove_file(&local).map_err(|e| e.to_string())?;
                }
                transfer::download(&session, std::slice::from_ref(&remote), &model::parent(&local))?;
                read_only(&local);
                Ok(local)
            })();
            Outcome::Fetched { result, external }
        });
    }

    pub(super) fn download(&mut self, here: &Here, paths: Vec<String>) {
        self.show_toast(plural(paths.len(), "Downloading…", "Downloading {n} items…"), false);
        let session = here.session.clone();
        self.spawn(move || {
            let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
            let stage = format!("{}/Boo-download-{}-{nanos}", temp_dir(), std::process::id());
            let result = (|| {
                transfer::download(&session, &paths, &stage)?;
                let downloads = downloads_dir();
                std::fs::create_dir_all(&downloads).map_err(|e| e.to_string())?;
                let mut saved = Vec::new();
                for path in &paths {
                    let name = model::last_component(path);
                    let dest = model::unique_path(&downloads, &name, |p| Path::new(p).exists());
                    std::fs::rename(model::child_path(&stage, &name), &dest).map_err(|e| e.to_string())?;
                    saved.push(dest);
                }
                Ok(saved)
            })();
            let _ = std::fs::remove_dir_all(&stage);
            Outcome::Downloaded(result)
        });
    }

    /// Asks which of `sources` exist in `dest` first; replacing them needs a
    /// confirmation.
    pub(super) fn start_upload(&mut self, here: &Here, sources: Vec<String>, dest: String) {
        if sources.is_empty() {
            return;
        }
        if !transport::transfer_supported(&here.session) {
            self.show_toast("Upload isn't supported for this session", true);
            return;
        }
        let (session, key) = (here.session.clone(), here.key.clone());
        let names: Vec<String> = sources.iter().map(|s| model::last_component(s)).collect();
        self.spawn(move || {
            let output = transport::run_script(&session, &model::existing_names_script(&names, &dest));
            Outcome::Existing { key, sources, dest, output }
        });
    }

    pub(super) fn upload(&mut self, key: String, session: RemoteSessionType, sources: Vec<String>, dest: String) {
        self.show_toast("Uploading…", false);
        let label = plural(sources.len(), &model::last_component(&sources[0]), "{n} items");
        self.spawn(move || {
            let result = transfer::upload(&session, &sources, &dest);
            Outcome::Uploaded { key, label, result }
        });
    }

    pub(super) fn poll(&mut self, cx: &mut PluginContext) {
        let mut done = Vec::new();
        self.jobs.retain_mut(|job| match job.take() {
            Some(outcome) => {
                done.push(outcome);
                false
            }
            None => job.running(),
        });
        for outcome in done {
            self.settle(outcome, cx);
        }
        if self.toast.as_ref().is_some_and(|t| Instant::now() >= t.until) {
            self.toast = None;
        }
    }

    pub(super) fn settle(&mut self, outcome: Outcome, cx: &mut PluginContext) {
        match outcome {
            Outcome::Home { target, home } => {
                self.home_pending.remove(&target);
                if let Some(home) = home {
                    // Trees keyed on an unresolved `~` path give way to the
                    // absolute ones.
                    let prefix = model::cache_key(&target, "~");
                    self.trees.retain(|key, _| !key.starts_with(&prefix));
                    self.shown.retain(|_, key| !key.starts_with(&prefix));
                    self.homes.insert(target, home);
                }
            }
            Outcome::Listed { key, dirs, output, full } => {
                let Some(tree) = self.trees.get_mut(&key) else { return };
                for dir in &dirs {
                    tree.pending.remove(dir);
                }
                if full {
                    tree.loading = false;
                }
                match output {
                    Some(output) => {
                        for (dir, listing) in dirs.iter().zip(model::parse_listing(&output, &dirs)) {
                            tree.listings.insert(dir.clone(), listing);
                        }
                        tree.status = Status::Ready;
                    }
                    None if full && tree.status != Status::Ready => tree.status = Status::Failed,
                    None => {}
                }
            }
            Outcome::Op { key, label, output, duplicated } => {
                match output.as_deref() {
                    None => self.show_toast("Remote host unreachable", true),
                    Some(out) => match model::failure_message(out) {
                        Some(message) => self.show_toast(format!("{label} failed: {message}"), true),
                        None => {
                            if let (Some(source), Some(name)) = (duplicated, model::reported_name(out)) {
                                self.selected = Some(model::child_path(&model::parent(&source), &name));
                            }
                        }
                    },
                }
                self.mark_stale(&key);
            }
            Outcome::Fetched { result, external } => match result {
                Ok(local) if external => cx.host.open_external(&local),
                Ok(local) => cx.host.open_file(&local),
                Err(e) => self.show_toast(format!("Download failed: {e}"), true),
            },
            Outcome::Downloaded(result) => match result {
                Ok(saved) => {
                    let first = saved.first().map(|p| model::last_component(p)).unwrap_or_default();
                    self.show_toast(plural(saved.len(), &format!("Downloaded {first}"), "Downloaded {n} items"), false);
                    if let Some(toast) = &mut self.toast {
                        toast.reveal = saved;
                    }
                }
                Err(e) => self.show_toast(format!("Download failed: {e}"), true),
            },
            Outcome::Existing { key, sources, dest, output } => {
                let Some(output) = output else {
                    self.show_toast("Remote host unreachable", true);
                    return;
                };
                let existing = model::parse_names(&output);
                if existing.is_empty() {
                    if let Some(session) = self.trees.get(&key).map(|t| t.session.clone()) {
                        self.upload(key, session, sources, dest);
                    }
                } else {
                    self.prompt = Some(Prompt::new(PromptKind::Replace { sources, dest, existing }, ""));
                }
            }
            Outcome::Uploaded { key, label, result } => {
                match result {
                    Ok(()) => self.show_toast(format!("Uploaded {label}"), false),
                    Err(e) => self.show_toast(format!("Upload failed: {e}"), true),
                }
                self.mark_stale(&key);
            }
        }
    }

    pub(super) fn mark_stale(&mut self, key: &str) {
        if let Some(tree) = self.trees.get_mut(key) {
            tree.stale = true;
        }
    }

    pub(super) fn show_toast(&mut self, text: impl Into<String>, error: bool) {
        let seconds = if error { TOAST_SECONDS * 2 } else { TOAST_SECONDS };
        self.toast = Some(Toast {
            text: text.into(),
            error,
            reveal: Vec::new(),
            until: Instant::now() + Duration::from_secs(seconds),
        });
    }
}
