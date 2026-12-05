//! What the URL bar does with typed text, ported from the Swift browser.

/// Turns URL bar input into a URL: a port (":3000") opens localhost, a path
/// a file URL, a host name a web address, and anything else a search.
/// `known_ports` are servers running in panes, which a bare number may name.
pub fn resolve_input(raw: &str, known_ports: &[u16]) -> Option<String> {
    let input = raw.trim();
    if input.is_empty() {
        return None;
    }
    let digits = input.strip_prefix(':').unwrap_or(input);
    if let Ok(port) = digits.parse::<u16>() {
        if port > 0 && (input.starts_with(':') || known_ports.contains(&port)) {
            return Some(format!("http://localhost:{port}"));
        }
    }
    if input.starts_with('/') || input == "~" || input.starts_with("~/") {
        return Some(file_url(&expand_tilde(input)));
    }
    if !input.contains(char::is_whitespace) {
        let lower = input.to_lowercase();
        let schemed =
            lower.contains("://") || ["about:", "data:", "mailto:", "file:"].iter().any(|p| lower.starts_with(p));
        if schemed && has_scheme(input) {
            return Some(input.to_string());
        }
        let host_and_port: String = lower.chars().take_while(|c| !matches!(c, '/' | '?' | '#')).collect();
        let host = host_and_port.split(':').next().unwrap_or("");
        if host == "localhost" || host.ends_with(".localhost") || host.ends_with(".local") || is_ipv4(host) {
            return Some(format!("http://{input}"));
        }
        if let Some(tld) = host.rsplit('.').next() {
            if host.contains('.') && tld.chars().count() >= 2 && tld.chars().all(char::is_alphabetic) {
                return Some(format!("https://{input}"));
            }
        }
    }
    Some(search_url(input))
}

fn has_scheme(input: &str) -> bool {
    let Some(colon) = input.find(':') else { return false };
    let scheme = &input[..colon];
    scheme.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
}

fn is_ipv4(host: &str) -> bool {
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() == 4 && parts.iter().all(|p| p.parse::<u8>().is_ok())
}

/// A Google search for `query`.
pub fn search_url(query: &str) -> String {
    format!(
        "https://www.google.com/search?q={}",
        encode(query, |c| c.is_ascii_alphanumeric() || "-._~!$'()*,;:@/".contains(c))
    )
}

/// `file://` URL for an absolute `path`.
pub fn file_url(path: &str) -> String {
    let path = path.replace('\\', "/");
    let path = if path.starts_with('/') { path } else { format!("/{path}") };
    format!("file://{}", encode(&path, |c| c.is_ascii_alphanumeric() || "-._~!$&'()*+,;=:@/".contains(c)))
}

/// The local path of a `file:` URL.
pub fn file_path(url: &str) -> Option<String> {
    let rest = url.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    let path = decode(rest);
    // "/C:/x" on Windows is "C:/x".
    let bytes = path.as_bytes();
    if bytes.len() > 2 && bytes[0] == b'/' && bytes[2] == b':' {
        return Some(path[1..].to_string());
    }
    Some(path)
}

fn expand_tilde(input: &str) -> String {
    let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")).unwrap_or_default();
    match input.strip_prefix('~') {
        Some(rest) => format!("{home}{rest}"),
        None => input.to_string(),
    }
}

fn encode(text: &str, keep: impl Fn(char) -> bool) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if keep(c) {
            out.push(c);
        } else {
            let mut buf = [0; 4];
            for byte in c.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    out
}

fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(byte) = u8::from_str_radix(&text[i + 1..i + 3], 16) {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The `<title>` of an HTML document, whitespace collapsed.
pub fn html_title(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let open = lower.find("<title")?;
    let start = open + lower[open..].find('>')? + 1;
    let end = start + lower[start..].find("</title")?;
    let title = html[start..end].split_whitespace().collect::<Vec<_>>().join(" ");
    (!title.is_empty()).then_some(title)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve(input: &str) -> String {
        resolve_input(input, &[]).unwrap()
    }

    #[test]
    fn ports_hosts_and_schemes() {
        assert_eq!(resolve(":3000"), "http://localhost:3000");
        assert_eq!(resolve_input("8080", &[8080]).unwrap(), "http://localhost:8080");
        assert!(resolve("8080").starts_with("https://www.google.com/search?q=8080"));
        assert_eq!(resolve("localhost:5173/app"), "http://localhost:5173/app");
        assert_eq!(resolve("api.localhost"), "http://api.localhost");
        assert_eq!(resolve("printer.local"), "http://printer.local");
        assert_eq!(resolve("192.168.1.2:80"), "http://192.168.1.2:80");
        assert_eq!(resolve("example.com/a?b"), "https://example.com/a?b");
        assert_eq!(resolve("https://x.y/z"), "https://x.y/z");
        assert_eq!(resolve("about:blank"), "about:blank");
        assert_eq!(resolve("mailto:a@b.c"), "mailto:a@b.c");
        assert_eq!(resolve_input("  ", &[]), None);
    }

    #[test]
    fn searches_and_files() {
        assert_eq!(resolve("rust egui & more"), "https://www.google.com/search?q=rust%20egui%20%26%20more");
        assert_eq!(resolve("v1.2"), "https://www.google.com/search?q=v1.2");
        assert_eq!(resolve("/tmp/a b.html"), "file:///tmp/a%20b.html");
        assert_eq!(file_path("file:///tmp/a%20b.html#x").unwrap(), "/tmp/a b.html");
        assert_eq!(file_path("file:///C:/x/y.html").unwrap(), "C:/x/y.html");
        assert_eq!(file_path("https://x"), None);
        assert!(resolve("~/x").starts_with("file:///"));
    }

    #[test]
    fn titles() {
        assert_eq!(html_title("<html><TITLE lang=en>\n  Hi\n there </title>").as_deref(), Some("Hi there"));
        assert_eq!(html_title("<title></title>"), None);
        assert_eq!(html_title("no title"), None);
    }
}
