//! `boo remote`: Boo Server on SSH hosts: its state, install and removal.

use super::Output;
use boo_ipc::{Failure, Message, MessageExt};
use serde_json::Value;

pub const USAGE: &str = "usage: boo remote status [host] | install <host> | uninstall <host>";

/// Seconds between two polls.
const INTERVAL: f64 = 0.5;
/// Longest wait for an install: the download and the copy over a slow link.
const INSTALL_LIMIT: f64 = 300.0;
/// Longest wait for an uninstall.
const UNINSTALL_LIMIT: f64 = 60.0;

/// Runs `boo remote <rest>`: `request` sends one control command and fails
/// on a refusal, `sleep` waits between polls.
pub fn run(
    rest: &[String],
    request: &mut dyn FnMut(Message) -> Result<Message, Failure>,
    sleep: &mut dyn FnMut(f64),
) -> Result<Output, Failure> {
    let words: Vec<&str> = rest.iter().map(String::as_str).collect();
    match words[..] {
        ["status"] => {
            let reply = request(boo_ipc::msg! {"cmd" => "remote_status"})?;
            let hosts = reply.objects("hosts").unwrap_or_default();
            if hosts.is_empty() {
                return Ok(Output::new("no host is attached", 0));
            }
            Ok(Output::new(hosts.iter().map(|host| line(host)).collect::<Vec<_>>().join("\n"), 0))
        }
        ["status", host] => Ok(Output::new(line(&request(status_message(host))?), 0)),
        ["install", host] if !host.starts_with('-') => install(host, request, sleep),
        ["uninstall", host] if !host.starts_with('-') => uninstall(host, request, sleep),
        _ => Ok(Output::new(USAGE, 2)),
    }
}

fn status_message(host: &str) -> Message {
    boo_ipc::msg! {"cmd" => "remote_status", "host" => host}
}

/// `host: state (reason)`.
fn line(reply: &Message) -> String {
    let host = reply.str("host").unwrap_or_default();
    let status = reply.str("status").unwrap_or("unknown");
    match reply.str("reason").filter(|reason| !reason.is_empty()) {
        Some(reason) => format!("{host}: {status} ({reason})"),
        None => format!("{host}: {status}"),
    }
}

/// Installs Boo Server on `host` and waits until the host is connected.
fn install(
    host: &str,
    request: &mut dyn FnMut(Message) -> Result<Message, Failure>,
    sleep: &mut dyn FnMut(f64),
) -> Result<Output, Failure> {
    request(boo_ipc::msg! {"cmd" => "remote_install", "host" => host})?;
    let mut waited = 0.0;
    // The state from before the request may still show for a moment.
    let mut moved = false;
    let mut last = String::new();
    loop {
        let reply = request(status_message(host))?;
        let status = reply.str("status").unwrap_or_default();
        let reason = reply.str("reason").unwrap_or_default();
        match status {
            "connected" => return Ok(Output::new(format!("installed boo-server on {host}; connected"), 0)),
            "missing" if moved || waited >= 10.0 => return Ok(Output::new(format!("boo: {host}: {reason}"), 1)),
            "missing" => {}
            _ => moved = true,
        }
        if !reason.is_empty() {
            last = format!(" ({reason})");
        }
        if waited >= INSTALL_LIMIT {
            return Ok(Output::new(format!("boo: {host} is not connected after {INSTALL_LIMIT:.0} s{last}"), 1));
        }
        sleep(INTERVAL);
        waited += INTERVAL;
    }
}

/// Removes Boo Server from `host` and waits for the outcome.
fn uninstall(
    host: &str,
    request: &mut dyn FnMut(Message) -> Result<Message, Failure>,
    sleep: &mut dyn FnMut(f64),
) -> Result<Output, Failure> {
    request(boo_ipc::msg! {"cmd" => "remote_uninstall", "host" => host})?;
    let mut waited = 0.0;
    loop {
        let reply = request(boo_ipc::msg! {"cmd" => "remote_uninstalled", "host" => host})?;
        let message = reply.str("message").unwrap_or_default().to_string();
        match reply.get("state").and_then(Value::as_str) {
            Some("done") => {
                let text = if message.is_empty() { format!("removed boo-server from {host}") } else { message };
                return Ok(Output::new(text, 0));
            }
            Some("failed") => return Ok(Output::new(format!("boo: {message}"), 1)),
            _ => {}
        }
        if waited >= UNINSTALL_LIMIT {
            return Ok(Output::new(format!("boo: {host} did not finish within {UNINSTALL_LIMIT:.0} s"), 1));
        }
        sleep(INTERVAL);
        waited += INTERVAL;
    }
}
