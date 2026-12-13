//! What the browser asks of its pages beyond loading them: find in page
//! and the page's favicon. Both run as
//! script in the page and report back over the web view's IPC channel; this
//! module holds the scripts and reads their messages, so it needs no web view.
// Only the macOS and Windows web views run these scripts.
#![cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]

use boo_plugin::serde_json;

/// Installed in every page: `window.__booFind` searches the page text and
/// steps through the matches with `window.find`, reporting
/// `boo:find:<selected>:<total>` (selected 0-based or -1; total -1 for an
/// empty query). WebKit's find reports only found or not, so the total
/// comes from counting matches in the page text, after a pause in typing.
pub const FIND_SCRIPT: &str = r#"(() => {
  const post = (m) => window.ipc.postMessage(m);
  let needle = "", index = -1, total = 0, timer = 0;
  const count = (n) => {
    const text = document.body ? document.body.innerText.toLowerCase() : "";
    const lower = n.toLowerCase();
    let c = 0, i = text.indexOf(lower);
    while (i !== -1) { c++; i = text.indexOf(lower, i + lower.length); }
    return c;
  };
  const clear = () => { const s = window.getSelection(); if (s) s.removeAllRanges(); };
  const report = () => post("boo:find:" + index + ":" + total);
  const step = (forward) => {
    if (total <= 0) return;
    if (window.find(needle, false, !forward, true)) {
      index = forward ? (index + 1) % total : (index - 1 + total) % total;
    }
    report();
  };
  window.__booFind = {
    search(n) {
      needle = n; index = -1; total = 0; clearTimeout(timer);
      if (!n) { clear(); post("boo:find:-1:-1"); return; }
      timer = setTimeout(() => {
        total = count(n);
        clear();
        if (total === 0) { post("boo:find:-1:0"); return; }
        step(true);
      }, 120);
    },
    next(forward) { step(forward); },
    end() { needle = ""; index = -1; total = 0; clearTimeout(timer); clear(); },
  };
})();"#;

/// Installed in every page: once it loads, fetch its icon (the first
/// `<link rel=icon>`, else `/favicon.ico`) and post
/// `boo:icon:<href>\n<data URL>`, the data URL empty when it failed.
/// An SVG icon is drawn into a canvas first and sent as a PNG, since
/// [`decode_icon`] reads raster images only. Pages that are not http(s) have none.
pub const ICON_SCRIPT: &str = r#"window.addEventListener("load", () => {
  if (location.protocol !== "http:" && location.protocol !== "https:") return;
  const link = document.querySelector('link[rel~="icon" i]');
  const href = link && link.href ? link.href : location.origin + "/favicon.ico";
  const post = (data) => window.ipc.postMessage("boo:icon:" + href + "\n" + data);
  fetch(href)
    .then((r) => (r.ok ? r.blob() : Promise.reject()))
    .then((blob) => {
      if (blob.size > 262144) return post("");
      if (/svg/i.test(blob.type) || /\.svg([?#]|$)/i.test(href)) {
        // A blob URL is same-origin, so the canvas stays readable.
        const url = URL.createObjectURL(blob);
        const image = new Image();
        image.onload = () => {
          const canvas = document.createElement("canvas");
          canvas.width = canvas.height = 64;
          canvas.getContext("2d").drawImage(image, 0, 0, 64, 64);
          URL.revokeObjectURL(url);
          try { post(canvas.toDataURL("image/png")); } catch (e) { post(""); }
        };
        image.onerror = () => { URL.revokeObjectURL(url); post(""); };
        image.src = url;
        return;
      }
      const reader = new FileReader();
      reader.onload = () => post(String(reader.result));
      reader.onerror = () => post("");
      reader.readAsDataURL(blob);
    })
    .catch(() => post(""));
});"#;

/// The script that searches for `needle` from the top.
pub fn search_script(needle: &str) -> String {
    format!("window.__booFind && window.__booFind.search({})", serde_json::Value::from(needle))
}

/// The script that selects the next (or previous) match.
pub fn step_script(forward: bool) -> String {
    format!("window.__booFind && window.__booFind.next({forward})")
}

pub const END_SCRIPT: &str = "window.__booFind && window.__booFind.end()";

/// `(selected, total)` from a `boo:find:` message body.
pub fn parse_find(body: &str) -> Option<(i32, i32)> {
    let (selected, total) = body.strip_prefix("boo:find:")?.split_once(':')?;
    Some((selected.parse().ok()?, total.parse().ok()?))
}

/// `(href, icon bytes)` from a `boo:icon:` message body; the bytes are
/// `None` when the page could not fetch it.
pub fn parse_icon(body: &str) -> Option<(String, Option<Vec<u8>>)> {
    let (href, data) = body.strip_prefix("boo:icon:")?.split_once('\n')?;
    Some((href.to_string(), data_url_bytes(data)))
}

/// The bytes of a base64 `data:` URL.
pub fn data_url_bytes(url: &str) -> Option<Vec<u8>> {
    let (meta, payload) = url.strip_prefix("data:")?.split_once(',')?;
    meta.ends_with(";base64").then(|| base64(payload))?
}

fn base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let mut acc = 0u32;
    let mut bits = 0;
    for byte in text.bytes().filter(|b| !b.is_ascii_whitespace() && *b != b'=') {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// The largest side of a decoded favicon; tab icons are drawn far smaller.
const ICON_MAX: u32 = 64;

/// Decodes favicon bytes (PNG, ICO, GIF, JPEG, WebP, BMP) to an egui image,
/// at most [`ICON_MAX`] square. SVG and broken files give `None`: the tab
/// keeps the globe.
pub fn decode_icon(bytes: &[u8]) -> Option<boo_plugin::egui::ColorImage> {
    let image = image::load_from_memory(bytes).ok()?;
    let image =
        if image.width() > ICON_MAX || image.height() > ICON_MAX { image.thumbnail(ICON_MAX, ICON_MAX) } else { image };
    let rgba = image.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Some(boo_plugin::egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw()))
}

/// The find bar's count: "3 of 12", "No matches", or nothing before a search.
pub fn find_label(selected: i32, total: i32) -> String {
    match (selected, total) {
        (_, t) if t < 0 => String::new(),
        (_, 0) => "No matches".into(),
        (s, t) if s >= 0 => format!("{} of {t}", s + 1),
        (_, t) => format!("{t} found"),
    }
}

/// The host part of `url` (`example.com:8080`), to tell when a page left
/// the site its icon came from.
pub fn site(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.split(['/', '?', '#']).next().unwrap_or(rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_messages_and_labels() {
        assert_eq!(parse_find("boo:find:2:12"), Some((2, 12)));
        assert_eq!(parse_find("boo:find:-1:0"), Some((-1, 0)));
        assert_eq!(parse_find("boo:find:x"), None);
        assert_eq!(find_label(2, 12), "3 of 12");
        assert_eq!(find_label(-1, 0), "No matches");
        assert_eq!(find_label(-1, -1), "");
        assert_eq!(find_label(-1, 4), "4 found");
    }

    #[test]
    fn scripts_quote_the_needle() {
        assert_eq!(search_script("a\"b\n"), r#"window.__booFind && window.__booFind.search("a\"b\n")"#);
        assert_eq!(step_script(false), "window.__booFind && window.__booFind.next(false)");
    }

    #[test]
    fn icon_messages_decode_data_urls() {
        assert_eq!(data_url_bytes("data:image/png;base64,aGk="), Some(b"hi".to_vec()));
        assert_eq!(data_url_bytes("data:image/png;base64,AAEC/w=="), Some(vec![0, 1, 2, 255]));
        assert_eq!(data_url_bytes("data:text/plain,hi"), None);
        assert_eq!(data_url_bytes("data:image/png;base64,a*b"), None);
        let (href, bytes) = parse_icon("boo:icon:https://x.dev/favicon.ico\ndata:image/x-icon;base64,aGk=").unwrap();
        assert_eq!((href.as_str(), bytes), ("https://x.dev/favicon.ico", Some(b"hi".to_vec())));
        assert_eq!(parse_icon("boo:icon:https://x.dev/i.png\n"), Some(("https://x.dev/i.png".into(), None)));
    }

    #[test]
    fn decodes_and_shrinks_icons() {
        let mut png = Vec::new();
        let big = image::RgbaImage::from_pixel(128, 128, image::Rgba([255, 0, 0, 255]));
        big.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let icon = decode_icon(&png).unwrap();
        assert_eq!(icon.resolution(), [64, 64]);
        assert!(decode_icon(b"<svg/>").is_none());
    }

    #[test]
    fn svg_icons_arrive_as_png() {
        // The page rasterises SVG (which `decode_icon` cannot read) to a PNG
        // data URL, which then decodes like any other icon.
        assert!(ICON_SCRIPT.contains("svg") && ICON_SCRIPT.contains("toDataURL(\"image/png\")"));
        let mut png = Vec::new();
        let canvas = image::RgbaImage::from_pixel(64, 64, image::Rgba([0, 0, 255, 255]));
        canvas.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let body = format!("boo:icon:https://x.dev/icon.svg\ndata:image/png;base64,{}", encode(&png));
        let (_, bytes) = parse_icon(&body).unwrap();
        assert_eq!(decode_icon(&bytes.unwrap()).unwrap().resolution(), [64, 64]);
    }

    fn encode(bytes: &[u8]) -> String {
        const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for chunk in bytes.chunks(3) {
            let n = chunk.iter().enumerate().fold(0u32, |n, (i, b)| n | (u32::from(*b) << (16 - 8 * i)));
            for i in 0..=chunk.len() {
                out.push(ABC[((n >> (18 - 6 * i)) & 63) as usize] as char);
            }
        }
        while !out.len().is_multiple_of(4) {
            out.push('=');
        }
        out
    }

    #[test]
    fn sites_ignore_the_path() {
        assert_eq!(site("https://example.com:8080/a?b"), "example.com:8080");
        assert_eq!(site("about:blank"), "about:blank");
    }
}
