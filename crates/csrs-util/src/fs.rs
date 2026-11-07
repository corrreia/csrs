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
/// `<name>.<why>-<unix time>` next to it (`-<n>` added if that is taken), so
/// the next write can't destroy it. Returns where it went.
pub fn set_aside(path: &Path, why: &str) -> io::Result<PathBuf> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let base = format!("{name}.{why}-{}", crate::time::unix_secs());
    let taken = |p: &Path| !matches!(std::fs::symlink_metadata(p), Err(e) if e.kind() == io::ErrorKind::NotFound);
    let mut aside = path.with_file_name(&base);
    let mut n = 0;
    while taken(&aside) {
        n += 1;
        aside = path.with_file_name(format!("{base}-{n}"));
    }
    std::fs::rename(path, &aside)?;
    Ok(aside)
}

/// What [`load_or_set_aside`] found.
#[derive(Debug, PartialEq)]
pub enum Load<T> {
    /// There is no file.
    Missing,
    Loaded(T),
    /// The file couldn't be understood (`problem`) and now lies at `aside`:
    /// the next write starts a new one.
    SetAside { problem: String, aside: PathBuf },
    /// The file couldn't be read, or couldn't be understood and moved away
    /// (`problem`): it is still there and must not be written over.
    Blocked(String),
}

/// Reads and parses a file that holds state. One that can't be understood
/// is set aside ([`set_aside`], "corrupt"); one that can't be read is left
/// where it is (the error may pass) and reported [`Load::Blocked`].
pub fn load_or_set_aside<T>(path: &Path, parse: impl FnOnce(&[u8]) -> Result<T, String>) -> Load<T> {
    let bytes = match read_existing(path) {
        Ok(None) => return Load::Missing,
        Ok(Some(bytes)) => bytes,
        Err(e) => return Load::Blocked(format!("could not be read ({e})")),
    };
    let problem = match parse(&bytes) {
        Ok(v) => return Load::Loaded(v),
        Err(problem) => problem,
    };
    match set_aside(path, "corrupt") {
        Ok(aside) => Load::SetAside { problem, aside },
        Err(e) => Load::Blocked(format!("{problem}, and moving it aside failed ({e})")),
    }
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

/// A file looked at again now and then: has it been written since the last look?
#[derive(Debug, Clone)]
pub struct Watched {
    path: PathBuf,
    stamp: Option<Stamp>,
}

impl Watched {
    /// Watches `path` from the version there now.
    pub fn new(path: PathBuf) -> Watched {
        let stamp = stamp(&path);
        Watched { path, stamp }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Written (or created) since the last look; a file that went away is no change.
    pub fn changed(&mut self) -> bool {
        let now = stamp(&self.path);
        let changed = now.is_some() && now != self.stamp;
        if changed {
            self.stamp = now;
        }
        changed
    }

    /// The version there now is known (read or written just now): no change to report.
    pub fn seen(&mut self) {
        self.stamp = stamp(&self.path);
    }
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
        // Again within the same second: the first copy is kept.
        write_atomic(&p, b"{worse").unwrap();
        let again = set_aside(&p, "corrupt").unwrap();
        write_atomic(&p, b"{worst").unwrap();
        let third = set_aside(&p, "corrupt").unwrap();
        let kept: Vec<Vec<u8>> = [&aside, &again, &third].iter().map(|a| std::fs::read(a).unwrap()).collect();
        assert_eq!(kept, [b"{bad".to_vec(), b"{worse".to_vec(), b"{worst".to_vec()]);
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn loading_sets_aside_what_it_cant_understand() {
        let d = dir("load");
        let p = d.join("state.json");
        let parse = |b: &[u8]| std::str::from_utf8(b).ok().and_then(|t| t.parse::<u32>().ok()).ok_or("not a number".to_string());
        assert_eq!(load_or_set_aside(&p, parse), Load::Missing);
        write_atomic(&p, b"7").unwrap();
        assert_eq!(load_or_set_aside(&p, parse), Load::Loaded(7));
        write_atomic(&p, b"seven").unwrap();
        let Load::SetAside { problem, aside } = load_or_set_aside(&p, parse) else { panic!("set aside") };
        assert_eq!(problem, "not a number");
        assert!(!p.exists());
        assert_eq!(std::fs::read(aside).unwrap(), b"seven");
        // A folder in its place can't be read: left alone.
        std::fs::create_dir_all(&p).unwrap();
        assert!(matches!(load_or_set_aside(&p, parse), Load::Blocked(_)));
        assert!(p.is_dir());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn watched_files_report_writes_once() {
        let d = dir("watch");
        let p = d.join("w.toml");
        let mut w = Watched::new(p.clone());
        assert!(!w.changed(), "not there");
        write_atomic(&p, b"a").unwrap();
        assert!(w.changed(), "created");
        assert!(!w.changed(), "reported once");
        write_atomic(&p, b"ab").unwrap();
        w.seen();
        assert!(!w.changed(), "our own write");
        std::fs::remove_file(&p).unwrap();
        assert!(!w.changed(), "gone");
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
