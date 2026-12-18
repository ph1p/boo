//! One Boo grammar package as a loadable library. The release pipeline
//! builds it once per downloadable package (`scripts/package-grammars.sh`);
//! Boo loads it with `boo_grammars::load`.

/// The table of this library's grammars; see `boo_grammars::abi`.
///
/// # Safety
/// `count` must be null or point to writable memory for one `usize`.
#[no_mangle]
pub unsafe extern "C" fn boo_grammars_v1(count: *mut usize) -> *const boo_grammars::abi::RawGrammar {
    unsafe { boo_grammars::abi::export(count) }
}
