//! Runs the 1Password CLI (`op`) off the UI thread (Swift's
//! `OnePasswordStore` loading). Secrets read here are returned to the caller
//! once and never logged or kept.

use std::path::{Path, PathBuf};
use std::time::Duration;

use boo_plugin::process::{self, Output};

use crate::model::{self, Account, Field, Item, Vault};

/// `op` waits on the desktop app's unlock prompt, so give the user time.
pub const TIMEOUT: Duration = Duration::from_secs(120);

/// Where `op` is: `PATH`, then the usual install folders (a GUI app's
/// `PATH` is short).
pub fn find_op(home: Option<&Path>) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> =
        std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    if let Some(home) = home {
        dirs.push(home.join(".local/bin"));
    }
    dirs.push(PathBuf::from("/usr/bin"));
    dirs.into_iter().map(|d| d.join("op")).find(|p| p.is_file())
}

/// Runs one `op` command; the arguments come without `--account`.
pub type Runner<'a> = &'a dyn Fn(&[&str]) -> Result<Output, String>;

/// The runner for the real `op` binary.
pub fn runner(op: PathBuf) -> impl Fn(&[&str]) -> Result<Output, String> {
    move |args| process::run(&op.to_string_lossy(), args, None, TIMEOUT)
}

/// `op args [--account id]`; stdout on success, the CLI's own error otherwise.
pub fn run(op: Runner, args: &[&str], account: Option<&str>) -> Result<String, String> {
    let mut args = args.to_vec();
    if let Some(account) = account {
        args.extend(["--account", account]);
    }
    let output = op(&args).map_err(|e| if e.contains("timed out") { "op timed out".to_string() } else { e })?;
    if output.success() {
        return Ok(output.stdout);
    }
    let message = model::error_message(&output.stderr);
    Err(if message.is_empty() { format!("op exited with {}", output.status.unwrap_or(-1)) } else { message })
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Loaded {
    pub accounts: Vec<Account>,
    /// The account the lists are for (`None`: the CLI's default).
    pub account: Option<String>,
    pub vaults: Vec<Vault>,
    pub items: Vec<Item>,
}

/// Accounts, vaults and items for `account`; an account that is gone falls
/// back to the default one.
pub fn load(op: Runner, account: Option<&str>) -> Result<Loaded, String> {
    // A failing account list (old CLI, no accounts yet) leaves the picker empty.
    let accounts =
        run(op, &["account", "list", "--format", "json"], None).map(|json| model::accounts(&json)).unwrap_or_default();
    let account = account.filter(|id| accounts.iter().any(|a| a.id == *id)).map(str::to_string);
    let scope = account.as_deref();
    let vaults = model::vaults(&run(op, &["vault", "list", "--format", "json"], scope)?);
    let mut items = model::items(&run(op, &["item", "list", "--format", "json"], scope)?);
    // `item list` leaves `favorite` out; ask for the favorites on their own.
    if let Ok(json) = run(op, &["item", "list", "--favorite", "--format", "json"], scope) {
        let favorites: Vec<String> = model::items(&json).into_iter().map(|i| i.id).collect();
        for item in &mut items {
            item.favorite |= favorites.contains(&item.id);
        }
    }
    Ok(Loaded { accounts, account, vaults, items })
}

/// The fields of `item`; values of concealed fields only with `reveal`.
pub fn fields(op: Runner, item: &Item, account: Option<&str>, reveal: bool) -> Result<Vec<Field>, String> {
    let mut args = vec!["item", "get", item.id.as_str(), "--format", "json"];
    if !item.vault_id.is_empty() {
        args.extend(["--vault", item.vault_id.as_str()]);
    }
    if reveal {
        args.push("--reveal");
    }
    Ok(model::fields(&run(op, &args, account)?))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    fn ok(stdout: &str) -> Result<Output, String> {
        Ok(Output { status: Some(0), stdout: stdout.into(), stderr: String::new() })
    }

    fn fail(stderr: &str) -> Result<Output, String> {
        Ok(Output { status: Some(1), stdout: String::new(), stderr: stderr.into() })
    }

    #[test]
    fn run_reports_cli_errors() {
        let op = |_: &[&str]| fail("[ERROR] 2026/01/01 10:00:00 You are not currently signed in.");
        assert_eq!(run(&op, &["x"], None).unwrap_err(), "You are not currently signed in.");
        let op = |_: &[&str]| fail("");
        assert_eq!(run(&op, &["x"], None).unwrap_err(), "op exited with 1");
        let op = |_: &[&str]| Err("op timed out after 120s".to_string());
        assert_eq!(run(&op, &["x"], None).unwrap_err(), "op timed out");
    }

    #[test]
    fn load_scopes_to_known_account_and_marks_favorites() {
        let calls = RefCell::new(Vec::new());
        let op = |args: &[&str]| {
            calls.borrow_mut().push(args.join(" "));
            match args[..3] {
                ["account", "list", _] => ok(r#"[{"account_uuid":"A1","email":"me@x.io","url":"x.1password.com"}]"#),
                ["vault", "list", _] => ok(r#"[{"id":"v1","name":"Private"}]"#),
                ["item", "list", "--favorite"] => ok(r#"[{"id":"i2","title":"Two"}]"#),
                ["item", "list", _] => ok(r#"[{"id":"i1","title":"One"},{"id":"i2","title":"Two"}]"#),
                _ => fail("unexpected"),
            }
        };
        let loaded = load(&op, Some("A1")).unwrap();
        assert_eq!(loaded.account.as_deref(), Some("A1"));
        assert_eq!(loaded.vaults.len(), 1);
        assert_eq!(loaded.items.iter().map(|i| i.favorite).collect::<Vec<_>>(), vec![false, true]);
        assert!(calls.borrow()[1].ends_with("--account A1"));

        calls.borrow_mut().clear();
        let loaded = load(&op, Some("gone")).unwrap();
        assert_eq!(loaded.account, None, "an account that is gone falls back to the default");
        assert!(!calls.borrow()[1].contains("--account"));
    }

    #[test]
    fn load_fails_on_vault_error() {
        let op = |args: &[&str]| if args[0] == "vault" { fail("[ERROR] a b no accounts configured") } else { ok("[]") };
        assert_eq!(load(&op, None).unwrap_err(), "no accounts configured");
    }

    #[test]
    fn fields_args() {
        let calls = RefCell::new(Vec::new());
        let op = |args: &[&str]| {
            calls.borrow_mut().push(args.join(" "));
            ok(r#"{"fields":[{"id":"password","type":"CONCEALED","purpose":"PASSWORD","value":"s3cret"}]}"#)
        };
        let item = model::items(r#"[{"id":"i1","title":"One","vault":{"id":"v1","name":"P"}}]"#).remove(0);
        let fields = fields(&op, &item, Some("A"), true).unwrap();
        assert_eq!(model::Secret::Password.value(&fields), Some("s3cret"));
        assert_eq!(calls.borrow()[0], "item get i1 --format json --vault v1 --reveal --account A");
    }

    #[test]
    fn find_op_looks_in_home_bin() {
        let home = std::env::temp_dir().join(format!("boo-op-{}", boo_plugin::Id::new()));
        std::fs::create_dir_all(home.join(".local/bin")).unwrap();
        std::fs::write(home.join(".local/bin/op"), "").unwrap();
        let found = find_op(Some(&home)).unwrap();
        // A real op earlier on PATH wins; otherwise the home one is found.
        assert!(found.ends_with("op"));
        std::fs::remove_dir_all(&home).ok();
    }
}
