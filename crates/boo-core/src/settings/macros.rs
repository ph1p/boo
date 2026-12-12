//! Macros that generate typed `AppSettings` getter/setter pairs over one key.

macro_rules! bool_settings {
    ($($get:ident / $set:ident = $key:literal, $default:literal;)*) => {$(
        pub fn $get(&self) -> bool {
            self.bool_or($key, $default)
        }

        pub fn $set(&mut self, value: bool) {
            self.put($key, ::serde_json::Value::Bool(value));
        }
    )*};
}

macro_rules! string_settings {
    ($($get:ident / $set:ident = $key:literal, $default:literal;)*) => {$(
        pub fn $get(&self) -> String {
            self.string($key).unwrap_or_else(|| $default.to_string())
        }

        pub fn $set(&mut self, value: &str) {
            self.put($key, ::serde_json::Value::from(value));
        }
    )*};
}

/// A size read as `value > 0 ? value : default`.
macro_rules! size_settings {
    ($($get:ident / $set:ident = $key:literal, $default:literal;)*) => {$(
        pub fn $get(&self) -> f64 {
            let value = self.double($key);
            if value > 0.0 { value } else { $default }
        }

        pub fn $set(&mut self, value: f64) {
            self.put($key, $crate::settings::json::num(value));
        }
    )*};
}

/// An integral stored number, else the default (Swift's
/// `object(forKey:) as? Int ?? default`).
macro_rules! int_settings {
    ($($get:ident / $set:ident = $key:literal, $default:literal;)*) => {$(
        pub fn $get(&self) -> i64 {
            self.object($key).as_ref().and_then($crate::settings::exact_integer).unwrap_or($default)
        }

        pub fn $set(&mut self, value: i64) {
            self.put($key, ::serde_json::Value::from(value));
        }
    )*};
}

/// An `Int` enum: unset or unknown reads as the default.
macro_rules! int_choice_settings {
    ($($get:ident / $set:ident: $ty:ident = $key:literal, $default:ident;)*) => {$(
        pub fn $get(&self) -> $ty {
            if !self.has($key) {
                return $ty::$default;
            }
            $ty::from_raw(self.integer($key)).unwrap_or($ty::$default)
        }

        pub fn $set(&mut self, value: $ty) {
            self.put($key, ::serde_json::Value::from(value.raw()));
        }
    )*};
}

/// A `String` enum: unset or unknown reads as the default.
macro_rules! str_choice_settings {
    ($($get:ident / $set:ident: $ty:ident = $key:literal, $default:ident;)*) => {$(
        pub fn $get(&self) -> $ty {
            self.string($key).and_then(|raw| $ty::from_raw(&raw)).unwrap_or($ty::$default)
        }

        pub fn $set(&mut self, value: $ty) {
            self.put($key, ::serde_json::Value::from(value.raw()));
        }
    )*};
}
