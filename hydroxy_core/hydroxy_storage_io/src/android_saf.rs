// A platform-agnostic abstraction layer that lets hydroxy_core (hydroxy_config,
// hydroxy_state, hydroxy_storage_io, hydroxy_engine) read and write files inside
// an Android Storage Access Framework (SAF) folder without knowing anything
// about Android, Kotlin, or Flutter.

use std::{
    fs::File,
    io::{self, Read, Write},
    path::Path,
    sync::{Arc, OnceLock},
};

pub const SAF_SCHEME_PREFIX: &str = "saf://";

#[derive(Debug, Clone)]
pub struct SAFDirEntry {
    pub name: String,
    pub is_dir: bool,
}

/// Returns true if the given path is backed by Android's Storage Access Framework (`saf://...`).
pub fn is_saf_path(path: &str) -> bool {
    path.starts_with(SAF_SCHEME_PREFIX)
}

/// Returns true if the given path is backed by Android SAF ('saf://...').
pub fn is_saf_path_ref(path: &Path) -> bool {
    path.to_str().map(is_saf_path).unwrap_or(false)
}

/// Strips the `saf://` prefix and any leading/trailing slashes,
/// returning the relative path inside the user-selected Android SAF document tree.
pub fn strip_saf_prefix(path: &str) -> &str {
    path.strip_prefix(SAF_SCHEME_PREFIX)
        .unwrap_or(path)
        .trim_matches('/')
}

/// Joins a `saf://...` base path with a relative child segment cleanly.
pub fn join_saf_path(base: &str, child: &str) -> String {
    let base_rel = strip_saf_prefix(base);
    let child_rel = child.trim_matches('/');
    if base_rel.is_empty() {
        format!("{}{}", SAF_SCHEME_PREFIX, child_rel)
    } else if child_rel.is_empty() {
        format!("{}{}", SAF_SCHEME_PREFIX, base_rel)
    } else {
        format!("{}{}/{}", SAF_SCHEME_PREFIX, base_rel, child_rel)
    }
}

/// Pluggable backend for filesystem operations on Android SAF (`saf://...`) paths.
/// `open_file` returns an owned `std::fs::File` (constructed via
/// `File::from_raw_fd(pfd.detachFd())` on Android).
pub trait SAFFileOpener: Send + Sync {
    fn open_file(
        &self,
        relative_path: &str,
        write: bool,
        create: bool,
        truncate: bool,
    ) -> io::Result<File>;

    fn exists(&self, relative_path: &str) -> io::Result<bool>;

    fn mkdirs(&self, relative_path: &str) -> io::Result<()>;

    fn list_dir(&self, relative_path: &str) -> io::Result<Vec<SAFDirEntry>>;

    fn delete(&self, relative_path: &str) -> io::Result<bool>;
}

static SAF_OPENER: OnceLock<Arc<dyn SAFFileOpener>> = OnceLock::new();

pub fn register_saf_file_opener(opener: Arc<dyn SAFFileOpener>) {
    let _ = SAF_OPENER.set(opener);
}

fn get_opener() -> io::Result<&'static Arc<dyn SAFFileOpener>> {
    SAF_OPENER.get().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "Android SAF file opener is not registered",
        )
    })
}

pub fn open_saf_file(path: &str, write: bool, create: bool) -> io::Result<File> {
    let truncate = false;
    open_saf_file_with_options(path, write, create, truncate)
}

pub fn open_saf_file_with_options(
    path: &str,
    write: bool,
    create: bool,
    truncate: bool,
) -> io::Result<File> {
    let opener = get_opener()?;
    let rel_path = strip_saf_prefix(path);
    opener.open_file(rel_path, write, create, truncate)
}

pub fn saf_exists(path: &str) -> bool {
    let Ok(opener) = get_opener() else {
        return false;
    };
    let rel_path = strip_saf_prefix(path);
    opener.exists(rel_path).unwrap_or(false)
}

pub fn saf_mkdirs(path: &str) -> io::Result<()> {
    let opener = get_opener()?;
    let rel = strip_saf_prefix(path);
    opener.mkdirs(rel)
}

pub fn saf_list_dir(path: &str) -> io::Result<Vec<SAFDirEntry>> {
    let opener = get_opener()?;
    let rel = strip_saf_prefix(path);
    opener.list_dir(rel)
}

pub fn saf_delete(path: &str) -> io::Result<bool> {
    let opener = get_opener()?;
    let rel = strip_saf_prefix(path);
    opener.delete(rel)
}

pub fn saf_read_bytes(path: &str) -> io::Result<Vec<u8>> {
    let mut file = open_saf_file_with_options(path, false, false, false)?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf)?;
    Ok(buf)
}

pub fn saf_read_to_string(path: &str) -> io::Result<String> {
    let bytes = saf_read_bytes(path)?;
    String::from_utf8(bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

pub fn saf_write_bytes(path: &str, data: &[u8]) -> io::Result<()> {
    let mut file = open_saf_file_with_options(path, true, true, true)?;
    file.write_all(data)?;
    file.flush()?;
    Ok(())
}
