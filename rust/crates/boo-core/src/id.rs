//! UUIDs as Foundation writes them: uppercase, hyphenated.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::str::FromStr;

/// A UUID that prints and serializes uppercase like Swift's `UUID`, and
/// parses either case.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Id(pub uuid::Uuid);

impl Id {
    /// A new random (version 4) id.
    pub fn new() -> Self {
        Id(uuid::Uuid::new_v4())
    }
}

impl Default for Id {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut buffer = uuid::Uuid::encode_buffer();
        f.write_str(self.0.hyphenated().encode_upper(&mut buffer))
    }
}

impl fmt::Debug for Id {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl FromStr for Id {
    type Err = uuid::Error;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        uuid::Uuid::parse_str(text).map(Id)
    }
}

impl Serialize for Id {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Id {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prints_uppercase_and_parses_either_case() {
        let id: Id = "a4a69b36-ec35-4e8e-a805-3206e30a01a2".parse().unwrap();
        assert_eq!(id.to_string(), "A4A69B36-EC35-4E8E-A805-3206E30A01A2");
        assert_eq!(serde_json::to_string(&id).unwrap(), "\"A4A69B36-EC35-4E8E-A805-3206E30A01A2\"");
        assert_eq!(serde_json::from_str::<Id>("\"A4A69B36-EC35-4E8E-A805-3206E30A01A2\"").unwrap(), id);
        assert_ne!(Id::new(), Id::new());
    }
}
