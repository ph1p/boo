//! The C interface of a grammar library (`boo-grammar-dylib`): one entry
//! point that returns a table of [`RawGrammar`]. Rust types never cross it,
//! so a library built by another compiler release still loads.

use std::sync::OnceLock;

use crate::Grammar;

/// The entry point's symbol. A new layout gets a new name, so an old library
/// is refused instead of misread.
pub const SYMBOL: &[u8] = b"boo_grammars_v1\0";

/// The entry point: fills `count` and returns the table.
pub type Entry = unsafe extern "C" fn(count: *mut usize) -> *const RawGrammar;

/// UTF-8 text owned by the library.
#[repr(C)]
pub struct RawStr {
    pub ptr: *const u8,
    pub len: usize,
}

impl RawStr {
    fn new(text: &str) -> Self {
        Self { ptr: text.as_ptr(), len: text.len() }
    }

    /// The text, if it is valid UTF-8.
    ///
    /// # Safety
    /// `ptr` must point to `len` bytes that live for the rest of the process.
    pub unsafe fn as_str(&self) -> Option<&'static str> {
        if self.ptr.is_null() {
            return (self.len == 0).then_some("");
        }
        let bytes = unsafe { std::slice::from_raw_parts(self.ptr, self.len) };
        std::str::from_utf8(bytes).ok()
    }
}

/// One grammar in the table.
#[repr(C)]
pub struct RawGrammar {
    pub name: RawStr,
    /// The grammar's `tree_sitter_<name>` function.
    pub language: unsafe extern "C" fn() -> *const (),
    pub highlights: RawStr,
    pub injections: RawStr,
}

struct Table {
    // Owns the text the raw entries point into.
    _grammars: Vec<Grammar>,
    raw: Vec<RawGrammar>,
}

// The raw pointers point into `_grammars` and static data, never mutated.
unsafe impl Send for Table {}
unsafe impl Sync for Table {}

/// The library side: the table of this build's grammars, built once and kept
/// for the life of the process.
///
/// # Safety
/// `count` must be null or point to writable memory for one `usize`.
pub unsafe fn export(count: *mut usize) -> *const RawGrammar {
    static TABLE: OnceLock<Table> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let grammars = crate::built_in();
        let raw = grammars
            .iter()
            .map(|g| RawGrammar {
                name: RawStr::new(g.name),
                language: g.language.into_raw(),
                highlights: RawStr::new(&g.highlights),
                injections: RawStr::new(g.injections),
            })
            .collect();
        Table { _grammars: grammars, raw }
    });
    if !count.is_null() {
        unsafe { *count = table.raw.len() };
    }
    table.raw.as_ptr()
}
