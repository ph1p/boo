//! Declared plugin settings. The settings window draws a page from them, so a
//! plugin never writes settings UI of its own for plain values.

use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub enum FieldKind {
    Bool {
        default: bool,
    },
    Text {
        default: &'static str,
        placeholder: &'static str,
    },
    Number {
        default: f64,
        min: f64,
        max: f64,
        step: f64,
    },
    /// One of `options`, stored as the option string.
    Choice {
        default: &'static str,
        options: &'static [&'static str],
    },
}

/// One setting under `pluginSettings.<plugin id>.<key>`.
#[derive(Clone, Debug, PartialEq)]
pub struct SettingField {
    pub key: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    pub kind: FieldKind,
}

impl SettingField {
    pub const fn bool(key: &'static str, label: &'static str, default: bool) -> Self {
        Self { key, label, help: "", kind: FieldKind::Bool { default } }
    }

    pub const fn text(key: &'static str, label: &'static str, default: &'static str) -> Self {
        Self { key, label, help: "", kind: FieldKind::Text { default, placeholder: "" } }
    }

    pub const fn number(key: &'static str, label: &'static str, default: f64, min: f64, max: f64) -> Self {
        Self { key, label, help: "", kind: FieldKind::Number { default, min, max, step: 1.0 } }
    }

    pub const fn choice(
        key: &'static str,
        label: &'static str,
        default: &'static str,
        options: &'static [&'static str],
    ) -> Self {
        Self { key, label, help: "", kind: FieldKind::Choice { default, options } }
    }

    pub const fn with_help(mut self, help: &'static str) -> Self {
        self.help = help;
        self
    }

    /// The value an unset field reads as.
    pub fn default_value(&self) -> Value {
        match &self.kind {
            FieldKind::Bool { default } => Value::Bool(*default),
            FieldKind::Text { default, .. } | FieldKind::Choice { default, .. } => Value::from(*default),
            FieldKind::Number { default, .. } => Value::from(*default),
        }
    }
}
