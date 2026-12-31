//! Placeholder so the crate compiles elsewhere. Not a supported platform yet.

use crate::queue::Local;
use std::{fs::File, io, path::Path};
use url::Url;

/// Refuses rather than storing secrets in the clear.
pub fn protect(_: &[u8]) -> io::Result<Vec<u8>> {
    Err(io::ErrorKind::Unsupported.into())
}
pub fn unprotect(_: &[u8]) -> io::Result<Vec<u8>> {
    Err(io::ErrorKind::Unsupported.into())
}
pub fn local_time() -> Local {
    Local { day: 0, minute: 0 }
}
pub fn free_space(_: &Path) -> io::Result<u64> {
    Ok(u64::MAX)
}
pub fn is_fat32(_: &Path) -> bool {
    false
}
pub fn make_sparse(_: &File) {}
pub fn mark_from_web(_: &Path, _: &Url) {}
pub fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::hard_link(from, to)?;
    std::fs::remove_file(from)
}
pub fn write_at(file: &File, offset: u64, data: &[u8]) -> io::Result<()> {
    std::os::unix::fs::FileExt::write_all_at(file, data, offset)
}
pub fn read_at(file: &File, offset: u64, buf: &mut [u8]) -> io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, buf, offset)
}
