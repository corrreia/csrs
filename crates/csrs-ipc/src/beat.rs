//! The heartbeat page: a 4 KiB file both processes map.
//!
//! The supervisor creates it before each launch ([`BeatPage::create`]); the core
//! maps it at load ([`BeatPage::open`]) and the game thread calls
//! [`Beat::tick`] every frame (one relaxed atomic add and one store).

use std::ffi::CString;
use std::path::Path;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

const MAGIC: u32 = 0x6373_6273; // "csbs"
const VERSION: u32 = 1;
const SIZE: usize = 4096;
const MAP_LEN: usize = 64;

/// What the game is doing (stored in [`Beat::phase`]).
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The process started; csrs hasn't mapped the page yet (or is loading).
    Loading = 0,
    Running = 1,
    /// Between level shutdown and the next level's first frame (map loads, workshop downloads).
    ChangingMap = 2,
    /// The engine stopped running frames because the server is empty.
    Hibernating = 3,
    /// A graceful stop is in progress.
    Stopping = 4,
}

impl Phase {
    pub fn from_u32(v: u32) -> Phase {
        match v {
            1 => Phase::Running,
            2 => Phase::ChangingMap,
            3 => Phase::Hibernating,
            4 => Phase::Stopping,
            _ => Phase::Loading,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Phase::Loading => "loading",
            Phase::Running => "running",
            Phase::ChangingMap => "changing_map",
            Phase::Hibernating => "hibernating",
            Phase::Stopping => "stopping",
        }
    }
}

#[repr(C)]
pub struct Beat {
    magic: AtomicU32,
    version: AtomicU32,
    pid: AtomicU32,
    game_tid: AtomicU32,
    /// +1 every game frame.
    frame: AtomicU64,
    /// Wall-clock time of the last frame, in milliseconds.
    unix_ms: AtomicU64,
    phase: AtomicU32,
    humans: AtomicU32,
    bots: AtomicU32,
    /// Seqlock for `map`: odd while it is being written.
    seq: AtomicU32,
    map: [AtomicU32; MAP_LEN / 4],
}

/// A consistent copy of the page.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Snapshot {
    pub valid: bool,
    pub pid: u32,
    pub game_tid: u32,
    pub frame: u64,
    pub unix_ms: u64,
    pub phase: u32,
    pub humans: u32,
    pub bots: u32,
    pub map: String,
}

impl Snapshot {
    pub fn phase(&self) -> Phase {
        Phase::from_u32(self.phase)
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

impl Beat {
    /// Every game frame (game thread).
    #[inline]
    pub fn tick(&self) {
        self.frame.fetch_add(1, Ordering::Relaxed);
        self.unix_ms.store(now_ms(), Ordering::Relaxed);
    }
    pub fn set_phase(&self, p: Phase) {
        self.phase.store(p as u32, Ordering::Release);
    }
    pub fn phase(&self) -> Phase {
        Phase::from_u32(self.phase.load(Ordering::Acquire))
    }
    pub fn set_ids(&self, pid: u32, game_tid: u32) {
        self.pid.store(pid, Ordering::Relaxed);
        self.game_tid.store(game_tid, Ordering::Release);
    }
    pub fn set_players(&self, humans: u32, bots: u32) {
        self.humans.store(humans, Ordering::Relaxed);
        self.bots.store(bots, Ordering::Relaxed);
    }
    pub fn set_map(&self, map: &str) {
        let mut bytes = [0u8; MAP_LEN];
        let n = map.len().min(MAP_LEN - 1);
        bytes[..n].copy_from_slice(&map.as_bytes()[..n]);
        self.seq.fetch_add(1, Ordering::AcqRel);
        for (i, w) in self.map.iter().enumerate() {
            w.store(u32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap()), Ordering::Relaxed);
        }
        self.seq.fetch_add(1, Ordering::AcqRel);
    }
    pub fn snapshot(&self) -> Snapshot {
        let map = loop {
            let s1 = self.seq.load(Ordering::Acquire);
            if s1 % 2 == 1 {
                std::hint::spin_loop();
                continue;
            }
            let mut bytes = [0u8; MAP_LEN];
            for (i, w) in self.map.iter().enumerate() {
                bytes[i * 4..i * 4 + 4].copy_from_slice(&w.load(Ordering::Relaxed).to_le_bytes());
            }
            if self.seq.load(Ordering::Acquire) == s1 {
                let end = bytes.iter().position(|b| *b == 0).unwrap_or(MAP_LEN);
                break String::from_utf8_lossy(&bytes[..end]).into_owned();
            }
        };
        Snapshot {
            valid: self.magic.load(Ordering::Acquire) == MAGIC && self.version.load(Ordering::Relaxed) == VERSION,
            pid: self.pid.load(Ordering::Relaxed),
            game_tid: self.game_tid.load(Ordering::Acquire),
            frame: self.frame.load(Ordering::Relaxed),
            unix_ms: self.unix_ms.load(Ordering::Relaxed),
            phase: self.phase.load(Ordering::Acquire),
            humans: self.humans.load(Ordering::Relaxed),
            bots: self.bots.load(Ordering::Relaxed),
            map,
        }
    }
}

/// The mapped page.
pub struct BeatPage {
    ptr: *mut Beat,
}

// The page only holds atomics.
unsafe impl Send for BeatPage {}
unsafe impl Sync for BeatPage {}

impl BeatPage {
    fn map(path: &Path, create: bool) -> std::io::Result<BeatPage> {
        const _: () = assert!(std::mem::size_of::<Beat>() <= SIZE);
        let c = CString::new(path.as_os_str().as_encoded_bytes()).map_err(std::io::Error::other)?;
        let flags = libc::O_RDWR | libc::O_CLOEXEC | if create { libc::O_CREAT | libc::O_TRUNC } else { 0 };
        let fd = unsafe { libc::open(c.as_ptr(), flags, 0o600) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        if create && unsafe { libc::ftruncate(fd, SIZE as libc::off_t) } != 0 {
            let e = std::io::Error::last_os_error();
            unsafe { libc::close(fd) };
            return Err(e);
        }
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe { libc::fstat(fd, &mut st) } != 0 || (st.st_size as usize) < SIZE {
            unsafe { libc::close(fd) };
            return Err(std::io::Error::other("heartbeat page too small"));
        }
        let p = unsafe { libc::mmap(std::ptr::null_mut(), SIZE, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, fd, 0) };
        unsafe { libc::close(fd) };
        if p == libc::MAP_FAILED {
            return Err(std::io::Error::last_os_error());
        }
        let page = BeatPage { ptr: p as *mut Beat };
        if create {
            let b = page.beat();
            b.version.store(VERSION, Ordering::Relaxed);
            b.magic.store(MAGIC, Ordering::Release);
        } else if !page.beat().snapshot().valid {
            return Err(std::io::Error::other("not a csrs heartbeat page (or another version)"));
        }
        Ok(page)
    }

    /// A fresh page (supervisor, before each launch).
    pub fn create(path: &Path) -> std::io::Result<BeatPage> {
        Self::map(path, true)
    }

    /// The page the supervisor made (core).
    pub fn open(path: &Path) -> std::io::Result<BeatPage> {
        Self::map(path, false)
    }

    pub fn beat(&self) -> &Beat {
        unsafe { &*self.ptr }
    }
}

impl Drop for BeatPage {
    fn drop(&mut self) {
        unsafe { libc::munmap(self.ptr as *mut libc::c_void, SIZE) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_page() {
        let dir = std::env::temp_dir().join(format!("csrs-beat-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("main.beat");
        let sup = BeatPage::create(&path).unwrap();
        let core = BeatPage::open(&path).unwrap();
        core.beat().set_ids(10, 11);
        core.beat().set_map("de_dust2");
        core.beat().set_phase(Phase::Running);
        core.beat().tick();
        core.beat().tick();
        core.beat().set_players(3, 2);
        let s = sup.beat().snapshot();
        assert!(s.valid);
        assert_eq!((s.pid, s.game_tid, s.frame, s.humans, s.bots), (10, 11, 2, 3, 2));
        assert_eq!(s.map, "de_dust2");
        assert_eq!(s.phase(), Phase::Running);
        core.beat().set_map(&"x".repeat(200));
        assert_eq!(sup.beat().snapshot().map.len(), 63);
        // A fresh page for the next launch resets it.
        drop(sup);
        let sup = BeatPage::create(&path).unwrap();
        assert_eq!(sup.beat().snapshot().frame, 0);
        assert!(BeatPage::open(&dir.join("missing")).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }
}
