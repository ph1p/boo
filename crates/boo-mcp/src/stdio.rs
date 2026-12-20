//! The stdio loop of `boo-mcp`, also run as `boo mcp` (Windows ships no
//! boo-mcp.exe, only boo-gui.exe and boo.exe).

use crate::{client_timeout, process, Dispatcher, Server};
use boo_ipc::{msg, socket_path_from_env, Message, MessageExt};
use std::io::{BufRead, Write};
use std::sync::Arc;
use std::time::Duration;

/// Serves MCP on stdin and stdout until stdin closes.
pub fn serve() {
    let env = |key: &str| std::env::var(key).ok().filter(|value| !value.is_empty());
    let socket = socket_path_from_env(&|key| std::env::var(key).ok());
    let own_pane = env("BOO_PANE_ID");
    let inside_boo = own_pane.is_some() || process::has_boo_ancestor();
    let timeout = |message: &Message| Duration::from_secs(client_timeout(message));

    // Read once: the setting takes effect when the agent restarts (Boo
    // refuses browser calls from a server started before it went off).
    let browser = inside_boo && {
        let ask = msg! {"cmd" => "get_settings"};
        boo_ipc::request(&ask, &socket, timeout(&ask))
            .ok()
            .and_then(|reply| reply.object("settings").and_then(|settings| settings.bool("agent_browser_mcp")))
            == Some(true)
    };
    let server = Server {
        own_pane,
        cwd: std::env::current_dir().map(|dir| dir.to_string_lossy().into_owned()).unwrap_or_default(),
        token: env("BOO_TOKEN"),
        inside_boo,
        browser,
        version: option_env!("BOO_VERSION").unwrap_or(env!("CARGO_PKG_VERSION")).to_string(),
    };

    let dispatcher = Dispatcher::new(
        Arc::new(move |message, cancel| {
            let mut send =
                |request: &Message| boo_ipc::request_cancellable(request, &socket, timeout(request), Some(cancel));
            server.handle(message, &mut send)
        }),
        Arc::new(|data| {
            let mut stdout = std::io::stdout().lock();
            let _ = stdout.write_all(data);
            let _ = stdout.flush();
        }),
    );
    let mut stdin = std::io::stdin().lock();
    let mut line = Vec::new();
    loop {
        line.clear();
        match stdin.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let text = String::from_utf8_lossy(&line);
                dispatcher.receive(text.trim_end_matches(['\n', '\r']));
            }
        }
    }
    // Stdin closed: let running calls answer (a piped script may still read).
    dispatcher.wait_for_calls();
}
