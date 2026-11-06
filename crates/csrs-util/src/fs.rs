//! Files that hold state: written atomically, and never overwritten after a
//! failed read.

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

/// Prefix of the temporary files [`write_atomic`] leaves behind if the process
/// dies mid-write (folder listings skip them).
pub const TMP_PREFIX: &str = ".csrs-tmp-";

/// Writes `data` to a temporary file next to `path`, syncs it to disk and
/// renames it over `path`: a reader sees the old file or the new one, never
/// half of one. Creates the parent folder.
pub fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = dir.join(format!("{TMP_PREFIX}{}-{}-{name}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
    let written = std::fs::File::create(&tmp).and_then(|mut f| {
        f.write_all(data)?;
        f.sync_all()
    });
    match written.and_then(|()| std::fs::rename(&tmp, path)) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// The file's contents; `Ok(None)` if it doesn't exist. Any other error is
/// returned: the file may hold data, so the caller must not write over it.
pub fn read_existing(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Moves a file that couldn't be understood out of the way, to
/// `<name>.<why>-<unix time>` next to it, so the next write can't destroy it.
/// Returns where it went.
pub fn set_aside(path: &Path, why: &str) -> io::Result<PathBuf> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let aside = path.with_file_name(format!("{name}.{why}-{}", crate::time::unix_secs()));
    std::fs::rename(path, &aside)?;
    Ok(aside)
}

/// What identifies one version of a file cheaply: modification time and size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Stamp {
    pub modified_ns: u128,
    pub len: u64,
}

/// The file's [`Stamp`], `None` if it isn't there.
pub fn stamp(path: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(path).ok()?;
    let modified_ns = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
    Some(Stamp { modified_ns, len: m.len() })
}

/// Where `program` is on `$PATH`, if it is.
pub fn which(program: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| std::env::split_paths(&paths).map(|d| d.join(program)).find(|p| p.is_file()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("csrs-util-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn writes_replace_and_leave_no_temporary_files() {
        let d = dir("atomic");
        let p = d.join("sub").join("a.json");
        write_atomic(&p, b"one").unwrap();
        write_atomic(&p, b"two").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"two");
        let names: Vec<_> = std::fs::read_dir(p.parent().unwrap()).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(names, ["a.json"]);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn missing_is_none_unreadable_is_an_error() {
        let d = dir("read");
        assert_eq!(read_existing(&d.join("nope")).unwrap(), None);
        std::fs::create_dir_all(d.join("a_folder")).unwrap();
        assert!(read_existing(&d.join("a_folder")).is_err());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn set_aside_keeps_the_data() {
        let d = dir("aside");
        let p = d.join("store.json");
        write_atomic(&p, b"{bad").unwrap();
        let aside = set_aside(&p, "corrupt").unwrap();
        assert!(!p.exists());
        assert_eq!(std::fs::read(&aside).unwrap(), b"{bad");
        assert!(aside.file_name().unwrap().to_string_lossy().starts_with("store.json.corrupt-"));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn programs_on_the_path() {
        assert!(which("sh").is_some_and(|p| p.is_absolute()));
        assert_eq!(which("csrs-no-such-program"), None);
    }

    #[test]
    fn stamps_change_with_the_content() {
        let d = dir("stamp");
        let p = d.join("f");
        assert_eq!(stamp(&p), None);
        write_atomic(&p, b"a").unwrap();
        let a = stamp(&p).unwrap();
        write_atomic(&p, b"ab").unwrap();
        assert_ne!(stamp(&p).unwrap(), a);
        let _ = std::fs::remove_dir_all(d);
    }
}
