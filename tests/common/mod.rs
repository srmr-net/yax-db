use std::{io, path::Path};
use yax_db::Document;

/// Open a private test snapshot via memory mapping.
/// Callers must ensure the fixture file is never mutated in place while mapped
/// (atomic replacement via `Document::save` / `commit` is permitted).
pub fn open_mapped(path: impl AsRef<Path>) -> io::Result<Document> {
    // SAFETY: test fixtures are owned exclusively by the calling test and are
    // never modified or truncated in place while the mapping is live.
    unsafe { Document::open_mapped(path) }
}
