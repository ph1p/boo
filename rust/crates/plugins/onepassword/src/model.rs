//! What the `op` CLI prints, parsed (Swift's `OnePasswordModels`). Item
//! lists carry no secrets; field values only come from `op item get`.

use boo_plugin::serde_json::{self, Value};
use boo_plugin::style::Icon;

/// A 1Password account set up on this Mac (`op account list`).
#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    /// The account UUID, what `--account` takes.
    pub id: String,
    pub email: String,
    pub url: String,
}

impl Account {
    pub fn title(&self) -> String {
        if self.email.is_empty() {
            self.url.clone()
        } else {
            format!("{} · {}", self.email, self.url)
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Vault {
    pub id: String,
    pub name: String,
}

/// An item without secrets (`op item list`).
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: String,
    pub title: String,
    pub category: String,
    pub vault_id: String,
    pub vault_name: String,
    /// The username for logins, a hint for other categories.
    pub detail: String,
    /// The primary website.
    pub url: Option<String>,
    pub favorite: bool,
}

impl Item {
    /// The icon of the category (Swift shows an SF Symbol).
    pub fn icon(&self) -> Icon {
        match self.category.as_str() {
            "LOGIN" => Icon::User,
            "PASSWORD" => Icon::Key,
            "API_CREDENTIAL" => Icon::CodeXml,
            "SSH_KEY" => Icon::SquareTerminal,
            "SECURE_NOTE" => Icon::StickyNote,
            "CREDIT_CARD" => Icon::CreditCard,
            "DATABASE" => Icon::Database,
            "SERVER" => Icon::Server,
            "IDENTITY" => Icon::IdCard,
            "DOCUMENT" => Icon::FileText,
            _ => Icon::Lock,
        }
    }

    /// `url` when it opens in a browser: `https://` is added without a
    /// scheme; other schemes are refused.
    pub fn web_url(&self) -> Option<String> {
        let url = self.url.as_deref()?.trim();
        if url.is_empty() || url.contains(char::is_whitespace) {
            return None;
        }
        match url.split_once("://") {
            Some((scheme, rest)) => {
                let scheme = scheme.to_lowercase();
                (matches!(scheme.as_str(), "http" | "https") && !rest.is_empty()).then(|| url.to_string())
            }
            // `host:port` or a bare host; anything with another scheme (`mailto:`) is not a web page.
            None if url.split_once(':').is_some_and(|(_, after)| !after.starts_with(|c: char| c.is_ascii_digit())) => {
                None
            }
            None => Some(format!("https://{url}")),
        }
    }

    /// Case-insensitive; `query` is lowercased by the caller.
    pub fn matches(&self, query: &str) -> bool {
        query.is_empty()
            || self.title.to_lowercase().contains(query)
            || self.detail.to_lowercase().contains(query)
            || self.vault_name.to_lowercase().contains(query)
            || self.url.as_ref().is_some_and(|u| u.to_lowercase().contains(query))
    }
}

/// A field of an item (`op item get`).
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub id: String,
    pub kind: String,
    pub purpose: String,
    pub label: String,
    pub value: Option<String>,
    /// `op://vault/item/field`.
    pub reference: Option<String>,
    /// The current one-time code of an OTP field.
    pub totp: Option<String>,
    /// The label of the section the field is in.
    pub section: Option<String>,
}

impl Field {
    pub fn is_otp(&self) -> bool {
        self.kind == "OTP"
    }

    /// Shown masked; its value needs `--reveal`.
    pub fn is_concealed(&self) -> bool {
        self.kind == "CONCEALED" || self.is_otp()
    }

    /// The text copy and type use: the current code for OTP fields.
    pub fn secret(&self) -> Option<&str> {
        let text = if self.is_otp() { self.totp.as_deref() } else { self.value.as_deref() };
        text.filter(|t| !t.is_empty())
    }

    /// Worth a row: concealed fields always, others when set.
    pub fn is_shown(&self) -> bool {
        self.is_concealed() || self.secret().is_some()
    }

    pub fn display_label(&self) -> &str {
        if !self.label.is_empty() {
            return &self.label;
        }
        match self.purpose.as_str() {
            "USERNAME" => "username",
            "PASSWORD" => "password",
            "NOTES" => "notes",
            _ => &self.id,
        }
    }

    /// The Fields submenu title: `Section › label`, plain values inline
    /// (cut at 40 chars).
    pub fn menu_title(&self) -> String {
        let mut title = self.display_label().to_string();
        if let Some(section) = &self.section {
            title = format!("{section} › {title}");
        }
        if !self.is_concealed() {
            if let Some(value) = self.secret() {
                let cut: String = value.chars().take(40).collect();
                let more = if value.chars().count() > 40 { "…" } else { "" };
                title = format!("{title}: {cut}{more}");
            }
        }
        title
    }
}

/// The fields Boo copies, types or references without opening an item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Secret {
    Username,
    Password,
    Otp,
}

impl Secret {
    pub fn title(self) -> &'static str {
        match self {
            Secret::Username => "Username",
            Secret::Password => "Password",
            Secret::Otp => "One-Time Code",
        }
    }

    /// The field this secret reads: by purpose, then by type or label.
    pub fn field(self, fields: &[Field]) -> Option<&Field> {
        let concealed = |label: Option<&str>| {
            fields.iter().find(|f| f.kind == "CONCEALED" && label.is_none_or(|l| f.label.to_lowercase() == l))
        };
        match self {
            Secret::Username => fields
                .iter()
                .find(|f| f.purpose == "USERNAME")
                .or_else(|| fields.iter().find(|f| f.label.to_lowercase() == "username")),
            Secret::Password => fields
                .iter()
                .find(|f| f.purpose == "PASSWORD")
                .or_else(|| concealed(Some("password")))
                .or_else(|| concealed(Some("credential")))
                .or_else(|| concealed(None)),
            Secret::Otp => fields.iter().find(|f| f.is_otp()),
        }
    }

    pub fn value(self, fields: &[Field]) -> Option<&str> {
        self.field(fields)?.secret()
    }
}

fn array(json: &str) -> Vec<serde_json::Map<String, Value>> {
    match serde_json::from_str::<Value>(json) {
        Ok(Value::Array(items)) => items
            .into_iter()
            .filter_map(|v| match v {
                Value::Object(o) => Some(o),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn string(object: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    object.get(key).and_then(Value::as_str).map(str::to_string)
}

pub fn accounts(json: &str) -> Vec<Account> {
    array(json)
        .iter()
        .filter_map(|o| {
            Some(Account {
                id: string(o, "account_uuid")?,
                email: string(o, "email").unwrap_or_default(),
                url: string(o, "url").unwrap_or_default(),
            })
        })
        .collect()
}

pub fn vaults(json: &str) -> Vec<Vault> {
    array(json).iter().filter_map(|o| Some(Vault { id: string(o, "id")?, name: string(o, "name")? })).collect()
}

/// Items sorted by title, case-insensitive.
pub fn items(json: &str) -> Vec<Item> {
    let mut items: Vec<Item> = array(json)
        .iter()
        .filter_map(|o| {
            let vault = o.get("vault").and_then(Value::as_object);
            let vault_field =
                |key| vault.and_then(|v| v.get(key)).and_then(Value::as_str).unwrap_or_default().to_string();
            Some(Item {
                id: string(o, "id")?,
                title: string(o, "title")?,
                category: string(o, "category").unwrap_or_default(),
                vault_id: vault_field("id"),
                vault_name: vault_field("name"),
                detail: string(o, "additional_information").unwrap_or_default(),
                url: primary_url(o.get("urls")),
                favorite: o.get("favorite").and_then(Value::as_bool).unwrap_or(false),
            })
        })
        .collect();
    items.sort_by_cached_key(|i| i.title.to_lowercase());
    items
}

fn primary_url(value: Option<&Value>) -> Option<String> {
    let urls = value?.as_array()?;
    let url = urls.iter().find(|u| u.get("primary").and_then(Value::as_bool) == Some(true)).or(urls.first())?;
    url.get("href").and_then(Value::as_str).filter(|h| !h.is_empty()).map(str::to_string)
}

pub fn fields(json: &str) -> Vec<Field> {
    let Ok(Value::Object(object)) = serde_json::from_str::<Value>(json) else { return Vec::new() };
    let Some(fields) = object.get("fields").and_then(Value::as_array) else { return Vec::new() };
    fields
        .iter()
        .filter_map(Value::as_object)
        .filter_map(|f| {
            let section = f.get("section").and_then(|s| s.get("label")).and_then(Value::as_str);
            Some(Field {
                id: string(f, "id")?,
                kind: string(f, "type").unwrap_or_default(),
                purpose: string(f, "purpose").unwrap_or_default(),
                label: string(f, "label").unwrap_or_default(),
                value: string(f, "value"),
                reference: string(f, "reference"),
                totp: string(f, "totp"),
                section: section.filter(|s| !s.is_empty()).map(str::to_string),
            })
        })
        .collect()
}

/// The last non-empty stderr line, without the `[ERROR] <date> <time>` prefix.
pub fn error_message(stderr: &str) -> String {
    let line = stderr.split('\n').rev().find(|l| !l.trim().is_empty()).unwrap_or_default();
    if !line.starts_with("[ERROR]") {
        return line.trim().to_string();
    }
    let parts: Vec<&str> = line.splitn(4, ' ').collect();
    if parts.len() == 4 {
        parts[3].to_string()
    } else {
        line.to_string()
    }
}

/// Whether `message` means `op` is not signed in or not linked to the app.
pub fn needs_sign_in(message: &str) -> bool {
    let text = message.to_lowercase();
    ["not currently signed in", "no accounts configured", "sign in", "desktop app", "authorization"]
        .iter()
        .any(|s| text.contains(s))
}

/// Single-quotes `text` when it holds a shell-special char (Swift's `shellEscape`).
pub fn shell_escape(text: &str) -> String {
    const SPECIAL: &str = " '\"\\$`!#&|;(){}[]<>*?~\t\n";
    if text.chars().any(|c| SPECIAL.contains(c)) {
        format!("'{}'", text.replace('\'', "'\\''"))
    } else {
        text.to_string()
    }
}

/// `recent` with `id` moved to the front, at most `limit` long.
pub fn note_use(recent: &[String], id: &str, limit: usize) -> Vec<String> {
    std::iter::once(id.to_string()).chain(recent.iter().filter(|r| *r != id).cloned()).take(limit).collect()
}

/// The panel's groups: Favorites, Recent and All Items, or one Results
/// group while searching. Empty groups are left out. `query` is lowercased
/// and trimmed by the caller.
pub fn groups<'a>(
    items: &'a [Item],
    vault: Option<&str>,
    recent: &[String],
    query: &str,
) -> Vec<(&'static str, Vec<&'a Item>)> {
    let visible: Vec<&Item> = items.iter().filter(|i| vault.is_none_or(|v| i.vault_id == v)).collect();
    let mut groups = Vec::new();
    if query.is_empty() {
        groups.push(("Favorites", visible.iter().copied().filter(|i| i.favorite).collect()));
        groups.push(("Recent", recent.iter().filter_map(|id| visible.iter().copied().find(|i| i.id == *id)).collect()));
        groups.push(("All Items", visible));
    } else {
        groups.push(("Results", visible.into_iter().filter(|i| i.matches(query)).collect()));
    }
    groups.retain(|(_, items): &(&str, Vec<&Item>)| !items.is_empty());
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    const ITEMS: &str = r#"[
      {"id":"b1","title":"beta","category":"LOGIN","vault":{"id":"v1","name":"Private"},
       "additional_information":"me@x.io","urls":[{"href":"x.io"},{"href":"https://main.x.io","primary":true}]},
      {"id":"a1","title":"Alpha","category":"API_CREDENTIAL","vault":{"id":"v2","name":"Work"},"favorite":true},
      {"title":"no id"}
    ]"#;

    fn field(id: &str, kind: &str, purpose: &str, label: &str, value: Option<&str>) -> Field {
        Field {
            id: id.into(),
            kind: kind.into(),
            purpose: purpose.into(),
            label: label.into(),
            value: value.map(Into::into),
            reference: None,
            totp: None,
            section: None,
        }
    }

    #[test]
    fn parses_items_sorted() {
        let items = items(ITEMS);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title, "Alpha");
        assert!(items[0].favorite);
        assert_eq!(items[1].vault_name, "Private");
        assert_eq!(items[1].detail, "me@x.io");
        assert_eq!(items[1].url.as_deref(), Some("https://main.x.io"));
        assert!(super::items("not json").is_empty());
    }

    #[test]
    fn parses_accounts_and_vaults() {
        let a = accounts(r#"[{"account_uuid":"U1","email":"me@x.io","url":"my.1password.com"},{"email":"x"}]"#);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].title(), "me@x.io · my.1password.com");
        assert_eq!(Account { id: "U".into(), email: String::new(), url: "u".into() }.title(), "u");
        let v = vaults(r#"[{"id":"v1","name":"Private"},{"id":"v2"}]"#);
        assert_eq!(v, vec![Vault { id: "v1".into(), name: "Private".into() }]);
    }

    #[test]
    fn parses_fields() {
        let json = r#"{"id":"i","fields":[
          {"id":"username","type":"STRING","purpose":"USERNAME","label":"username","value":"me","reference":"op://P/i/username"},
          {"id":"password","type":"CONCEALED","purpose":"PASSWORD","label":"password"},
          {"id":"otp1","type":"OTP","label":"one-time password","totp":"123456","section":{"id":"s","label":"2FA"}},
          {"id":"empty","type":"STRING","label":"empty","value":"","section":{"id":"s2","label":""}},
          {"type":"STRING"}
        ]}"#;
        let fields = fields(json);
        assert_eq!(fields.len(), 4);
        assert_eq!(fields[0].reference.as_deref(), Some("op://P/i/username"));
        assert_eq!(fields[2].section.as_deref(), Some("2FA"));
        assert_eq!(fields[3].section, None);
        let shown: Vec<&str> = fields.iter().filter(|f| f.is_shown()).map(|f| f.id.as_str()).collect();
        assert_eq!(shown, vec!["username", "password", "otp1"]);
        assert_eq!(Secret::Otp.value(&fields), Some("123456"));
        assert_eq!(Secret::Password.value(&fields), None, "not revealed");
        assert_eq!(fields[2].menu_title(), "2FA › one-time password");
        assert_eq!(fields[0].menu_title(), "username: me");
    }

    #[test]
    fn secret_lookup_falls_back() {
        let fields = vec![
            field("u", "STRING", "", "Username", Some("me")),
            field("k", "CONCEALED", "", "api key", Some("k1")),
            field("c", "CONCEALED", "", "credential", Some("c1")),
        ];
        assert_eq!(Secret::Username.value(&fields), Some("me"));
        assert_eq!(Secret::Password.value(&fields), Some("c1"));
        assert_eq!(Secret::Password.value(&fields[..2]), Some("k1"));
        assert_eq!(Secret::Otp.value(&fields), None);
    }

    #[test]
    fn display_labels() {
        assert_eq!(field("x", "STRING", "NOTES", "", None).display_label(), "notes");
        assert_eq!(field("x", "STRING", "", "", None).display_label(), "x");
        let long = field("n", "STRING", "", "note", Some(&"a".repeat(45)));
        assert_eq!(long.menu_title(), format!("note: {}…", "a".repeat(40)));
    }

    #[test]
    fn error_messages() {
        assert_eq!(
            error_message("noise\n[ERROR] 2026/11/09 10:00:00 You are not currently signed in.\n\n"),
            "You are not currently signed in."
        );
        assert_eq!(error_message("  plain failure \n"), "plain failure");
        assert_eq!(error_message("[ERROR] short"), "[ERROR] short");
        assert!(needs_sign_in("account is not linked to the 1Password Desktop app"));
        assert!(needs_sign_in("No accounts configured for use with 1Password CLI."));
        assert!(!needs_sign_in("item not found"));
    }

    #[test]
    fn web_urls() {
        let item = |url: &str| Item {
            id: "i".into(),
            title: "t".into(),
            category: String::new(),
            vault_id: String::new(),
            vault_name: String::new(),
            detail: String::new(),
            url: Some(url.into()),
            favorite: false,
        };
        assert_eq!(item("github.com").web_url().as_deref(), Some("https://github.com"));
        assert_eq!(item("localhost:8080/x").web_url().as_deref(), Some("https://localhost:8080/x"));
        assert_eq!(item("HTTP://a.b").web_url().as_deref(), Some("HTTP://a.b"));
        assert_eq!(item("ftp://a.b").web_url(), None);
        assert_eq!(item("mailto:a@b.c").web_url(), None);
        assert_eq!(item("").web_url(), None);
    }

    #[test]
    fn groups_and_search() {
        let items = items(ITEMS);
        let recent = vec!["b1".to_string(), "gone".to_string()];
        let titles = |g: Vec<(&str, Vec<&Item>)>| -> Vec<(String, usize)> {
            g.into_iter().map(|(t, i)| (t.to_string(), i.len())).collect()
        };
        assert_eq!(
            titles(groups(&items, None, &recent, "")),
            vec![("Favorites".into(), 1), ("Recent".into(), 1), ("All Items".into(), 2)]
        );
        assert_eq!(titles(groups(&items, Some("v1"), &[], "")), vec![("All Items".into(), 1)]);
        assert_eq!(titles(groups(&items, None, &recent, "work")), vec![("Results".into(), 1)]);
        assert_eq!(titles(groups(&items, None, &recent, "main.x")), vec![("Results".into(), 1)]);
        assert!(groups(&items, None, &recent, "zzz").is_empty());
    }

    #[test]
    fn recent_and_escape() {
        let recent: Vec<String> = ["a", "b", "c", "d", "e"].iter().map(|s| s.to_string()).collect();
        assert_eq!(note_use(&recent, "d", 5), vec!["d", "a", "b", "c", "e"]);
        assert_eq!(note_use(&recent, "x", 5), vec!["x", "a", "b", "c", "d"]);
        assert_eq!(shell_escape("op://Private/My Item/password"), "'op://Private/My Item/password'");
        assert_eq!(shell_escape("op://P/i/p"), "op://P/i/p");
    }
}
