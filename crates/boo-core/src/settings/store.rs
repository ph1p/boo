//! The key-value stores behind the settings and `UserDefaults`-style value
//! coercion.

use super::json;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{fs, io};

/// The key-value store behind the settings (UserDefaults in Swift). Values
/// are JSON; `null` is never stored.
pub trait SettingsStore {
    fn get(&self, key: &str) -> Option<Value>;
    fn set(&mut self, key: &str, value: Value);
    fn remove(&mut self, key: &str);
    fn keys(&self) -> Vec<String>;
}

/// A store in memory, for tests and hosts that persist elsewhere.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MemoryStore {
    values: BTreeMap<String, Value>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SettingsStore for MemoryStore {
    fn get(&self, key: &str) -> Option<Value> {
        self.values.get(key).cloned()
    }

    fn set(&mut self, key: &str, value: Value) {
        self.values.insert(key.to_string(), value);
    }

    fn remove(&mut self, key: &str) {
        self.values.remove(key);
    }

    fn keys(&self) -> Vec<String> {
        self.values.keys().cloned().collect()
    }
}

/// A store kept in one JSON object file, rewritten atomically after every
/// change. Write errors are kept in `last_error`, not raised.
#[derive(Debug)]
pub struct JsonFileStore {
    path: PathBuf,
    values: BTreeMap<String, Value>,
    last_error: Option<String>,
}

impl JsonFileStore {
    /// Reads `path`; a missing file is an empty store, one that is not a JSON
    /// object an `InvalidData` error.
    pub fn open(path: impl Into<PathBuf>) -> io::Result<Self> {
        let path = path.into();
        let values = match fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
                Ok(Value::Object(map)) => map.into_iter().filter(|(_, v)| !v.is_null()).collect(),
                _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "settings store is not a JSON object")),
            },
            Err(err) if err.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
            Err(err) => return Err(err),
        };
        Ok(Self { path, values, last_error: None })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Writes the store now.
    pub fn flush(&self) -> io::Result<()> {
        let object: Map<String, Value> = self.values.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        write_atomically(&self.path, json::pretty_sorted(&Value::Object(object)).as_bytes())
    }

    fn persist(&mut self) {
        self.last_error = self.flush().err().map(|err| err.to_string());
    }
}

impl SettingsStore for JsonFileStore {
    fn get(&self, key: &str) -> Option<Value> {
        self.values.get(key).cloned()
    }

    fn set(&mut self, key: &str, value: Value) {
        self.values.insert(key.to_string(), value);
        self.persist();
    }

    fn remove(&mut self, key: &str) {
        if self.values.remove(key).is_some() {
            self.persist();
        }
    }

    fn keys(&self) -> Vec<String> {
        self.values.keys().cloned().collect()
    }
}

/// Writes through a temporary file in the same folder and renames it into
/// place, creating the folder first.
pub fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        fs::create_dir_all(dir)?;
    }
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(format!(".tmp-{}", std::process::id()));
    let tmp = path.with_file_name(name);
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

/// `UserDefaults.bool(forKey:)` on a stored value.
pub fn coerce_bool(value: &Value) -> bool {
    match value {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|v| v != 0.0),
        Value::String(s) => {
            let lower = s.trim().to_lowercase();
            lower == "true" || lower == "yes" || lower.parse::<f64>().is_ok_and(|v| v != 0.0)
        }
        _ => false,
    }
}

/// `UserDefaults.integer(forKey:)`: numbers truncated, bools 0/1, numeric strings parsed, else 0.
pub fn coerce_integer(value: &Value) -> i64 {
    match value {
        Value::Bool(b) => i64::from(*b),
        Value::Number(n) => n.as_i64().unwrap_or_else(|| n.as_f64().map_or(0, |v| v as i64)),
        Value::String(s) => s.trim().parse::<f64>().map_or(0, |v| v as i64),
        _ => 0,
    }
}

/// `UserDefaults.double(forKey:)`.
pub fn coerce_double(value: &Value) -> f64 {
    match value {
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        Value::String(s) => s.trim().parse::<f64>().unwrap_or(0.0),
        _ => 0.0,
    }
}

/// Swift's `as? Int` on a stored value: an integral number only.
pub fn exact_integer(value: &Value) -> Option<i64> {
    let n = value.as_number()?;
    n.as_i64().or_else(|| n.as_f64().filter(|v| v.fract() == 0.0 && v.abs() < 9.2e18).map(|v| v as i64))
}
