//! A plugin's own files: `ctx.files()`, rooted at its data folder
//! (`plugins/<name>/data/`, or `data/<name>/` for a single-file plugin).
//!
//! ```ignore
//! let f = ctx.files();
//! f.write("demos/2026-10-01.json", &bytes)?;      // folders are created
//! let text = f.read_string("notes.txt")?;          // None if missing
//! for name in f.list("demos")? { ... }
//! ```
//!
//! Names are relative paths inside that folder: `..`, absolute paths and
//! empty parts are refused, so a name that came from a player can't reach
//! other files. Writes go to a temporary file first and replace the old one
//! at once, so a crash never leaves half a file. The folder survives reloads
//! and restarts and belongs to the plugin; `config.toml` and the stores live
//! elsewhere. Disk work is slow: for big files, use it from `ctx.spawn`.

use std::io::Write;
use std::path::{Component, Path, PathBuf};

use crate::{Error, Result};

/// The plugin's file area (`ctx.files()`).
#[derive(Debug, Clone)]
pub struct Files {
    root: PathBuf,
}

impl Files {
    pub(crate) fn new(root: PathBuf) -> Files {
        Files { root }
    }

    /// The folder itself.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Full path of `name`, or an error if it would leave the folder.
    pub fn path(&self, name: &str) -> Result<PathBuf> {
        let rel = Path::new(name);
        if name.is_empty() || name.contains('\0') || rel.is_absolute() {
            return Err(Error(format!("bad file name '{name}'")));
        }
        for c in rel.components() {
            if !matches!(c, Component::Normal(_)) {
                return Err(Error(format!("bad file name '{name}': only plain names and folders inside the plugin's data folder")));
            }
        }
        Ok(self.root.join(rel))
    }

    pub fn exists(&self, name: &str) -> bool {
        self.path(name).is_ok_and(|p| p.exists())
    }

    /// The file's bytes, `None` if it doesn't exist.
    pub fn read(&self, name: &str) -> Result<Option<Vec<u8>>> {
        let p = self.path(name)?;
        match std::fs::read(&p) {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(Error(format!("{name}: {e}"))),
        }
    }

    /// The file as text, `None` if it doesn't exist.
    pub fn read_string(&self, name: &str) -> Result<Option<String>> {
        self.read(name)?.map(|b| String::from_utf8(b).map_err(|_| Error(format!("{name}: not UTF-8 text")))).transpose()
    }

    /// Replaces the file (atomically), creating folders as needed.
    pub fn write(&self, name: &str, data: impl AsRef<[u8]>) -> Result<()> {
        let p = self.path(name)?;
        write_atomic(&p, data.as_ref()).map_err(|e| Error(format!("{name}: {e}")))
    }

    /// Adds to the end of the file (a log), creating it and its folders.
    pub fn append(&self, name: &str, data: impl AsRef<[u8]>) -> Result<()> {
        let p = self.path(name)?;
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir).map_err(|e| Error(format!("{name}: {e}")))?;
        }
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&p).map_err(|e| Error(format!("{name}: {e}")))?;
        f.write_all(data.as_ref()).map_err(|e| Error(format!("{name}: {e}")))
    }

    /// Deletes a file or a whole folder. Ok(false) if it wasn't there.
    pub fn remove(&self, name: &str) -> Result<bool> {
        let p = self.path(name)?;
        let r = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
        match r {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(Error(format!("{name}: {e}"))),
        }
    }

    /// Names in a folder ("" = the top), sorted; folders end with `/`.
    pub fn list(&self, folder: &str) -> Result<Vec<String>> {
        let dir = if folder.is_empty() { self.root.clone() } else { self.path(folder)? };
        let rd = match std::fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(Error(format!("{folder}: {e}"))),
        };
        let mut out: Vec<String> = rd
            .flatten()
            .filter(|e| !e.file_name().to_string_lossy().starts_with(".csrs-tmp"))
            .map(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                if e.path().is_dir() { format!("{n}/") } else { n }
            })
            .collect();
        out.sort();
        Ok(out)
    }

    /// Size of a file in bytes, `None` if it doesn't exist.
    pub fn size(&self, name: &str) -> Result<Option<u64>> {
        Ok(std::fs::metadata(self.path(name)?).ok().map(|m| m.len()))
    }
}

/// Writes `data` to a temporary file next to `path`, then renames it over `path`.
pub(crate) fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".csrs-tmp-{}-{}", std::process::id(), path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stays_inside() {
        let root = std::env::temp_dir().join(format!("csrs-files-{}", std::process::id()));
        let f = Files::new(root.clone());
        for bad in ["", "../x", "/etc/passwd", "a/../../b", "./a"] {
            assert!(f.path(bad).is_err(), "{bad} should be refused");
        }
        f.write("d/one.txt", "hi").unwrap();
        f.append("d/log.txt", "a").unwrap();
        f.append("d/log.txt", "b").unwrap();
        assert_eq!(f.read_string("d/one.txt").unwrap().as_deref(), Some("hi"));
        assert_eq!(f.read_string("d/log.txt").unwrap().as_deref(), Some("ab"));
        assert_eq!(f.read("nope").unwrap(), None);
        assert_eq!(f.list("").unwrap(), ["d/"]);
        assert_eq!(f.list("d").unwrap(), ["log.txt", "one.txt"]);
        assert_eq!(f.size("d/one.txt").unwrap(), Some(2));
        assert!(f.remove("d").unwrap());
        assert!(!f.exists("d/one.txt"));
        let _ = std::fs::remove_dir_all(root);
    }
}
