//! Loading a grammar library built by `boo-grammar-dylib`.

use std::borrow::Cow;
use std::path::Path;

use crate::abi::{Entry, RawGrammar, SYMBOL};
use crate::{Grammar, LanguageFn};

/// Loads the grammars of the library at `path`. The library stays loaded
/// for the rest of the process: its grammars point into it.
pub fn load(path: &Path) -> Result<Vec<Grammar>, String> {
    // SAFETY: the library runs no initialisers of its own beyond Rust's
    // runtime setup; it only exposes static grammar tables.
    let library =
        unsafe { libloading::Library::new(path) }.map_err(|e| format!("cannot load {}: {e}", path.display()))?;
    // SAFETY: SYMBOL has the Entry signature in every library that exports it.
    let entry = unsafe { library.get::<Entry>(SYMBOL) }
        .map_err(|e| format!("{} is not a Boo grammar library: {e}", path.display()))?;
    let mut count = 0usize;
    // SAFETY: the entry point writes one usize and returns a table of that length.
    let table = unsafe { entry(&mut count) };
    if table.is_null() {
        return Err(format!("{} holds no grammars", path.display()));
    }
    // SAFETY: as above; the table lives as long as the library, which leaks.
    let raw: &[RawGrammar] = unsafe { std::slice::from_raw_parts(table, count) };
    let mut grammars = Vec::with_capacity(raw.len());
    for entry in raw {
        // SAFETY: the text lives in the library, which is never unloaded.
        let (name, highlights, injections) =
            unsafe { (entry.name.as_str(), entry.highlights.as_str(), entry.injections.as_str()) };
        let (Some(name), Some(highlights), Some(injections)) = (name, highlights, injections) else {
            return Err(format!("{} holds a grammar with invalid text", path.display()));
        };
        grammars.push(Grammar {
            name,
            // SAFETY: the library's grammar function, kept alive by the leak.
            language: unsafe { LanguageFn::from_raw(entry.language) },
            highlights: Cow::Borrowed(highlights),
            injections,
        });
    }
    std::mem::forget(library);
    Ok(grammars)
}
