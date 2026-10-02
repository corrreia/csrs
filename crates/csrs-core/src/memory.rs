//! Module maps, IDA-style signature scanning and Itanium RTTI vtable lookup.

use std::ffi::{CStr, c_int, c_void};

#[derive(Debug, Clone)]
pub struct Segment {
    pub start: usize,
    pub len: usize,
    pub exec: bool,
}

#[derive(Debug, Clone)]
pub struct Module {
    pub path: String,
    pub segments: Vec<Segment>,
}

impl Module {
    /// Finds a loaded module whose path ends with `suffix`
    /// (e.g. `csgo/bin/linuxsteamrt64/libserver.so`).
    /// Names of all loaded modules (diagnostics).
    pub fn loaded_names() -> Vec<String> {
        unsafe extern "C" fn cb(info: *mut libc::dl_phdr_info, _size: usize, data: *mut c_void) -> c_int {
            let out = unsafe { &mut *(data as *mut Vec<String>) };
            let info = unsafe { &*info };
            let name = if info.dlpi_name.is_null() { "<null>".into() } else { unsafe { CStr::from_ptr(info.dlpi_name) }.to_string_lossy().into_owned() };
            out.push(format!("{name}@{:x}", info.dlpi_addr));
            0
        }
        let mut out: Vec<String> = Vec::new();
        unsafe { libc::dl_iterate_phdr(Some(cb), &mut out as *mut _ as *mut c_void) };
        out
    }

    pub fn find(suffix: &str) -> Option<Module> {
        struct Search<'a> {
            suffix: &'a str,
            found: Option<Module>,
        }
        unsafe extern "C" fn cb(info: *mut libc::dl_phdr_info, _size: usize, data: *mut c_void) -> c_int {
            let search = unsafe { &mut *(data as *mut Search) };
            let info = unsafe { &*info };
            if info.dlpi_name.is_null() {
                return 0;
            }
            let name = normalize(&unsafe { CStr::from_ptr(info.dlpi_name) }.to_string_lossy());
            if !name.ends_with(search.suffix) {
                return 0;
            }
            let mut segments = Vec::new();
            for i in 0..info.dlpi_phnum as usize {
                let ph = unsafe { &*info.dlpi_phdr.add(i) };
                if ph.p_type == libc::PT_LOAD {
                    segments.push(Segment {
                        start: info.dlpi_addr as usize + ph.p_vaddr as usize,
                        len: ph.p_memsz as usize,
                        exec: ph.p_flags & libc::PF_X != 0,
                    });
                }
            }
            search.found = Some(Module { path: name, segments });
            1
        }
        let mut search = Search { suffix, found: None };
        unsafe { libc::dl_iterate_phdr(Some(cb), &mut search as *mut _ as *mut c_void) };
        search.found
    }

    fn bytes(seg: &Segment) -> &'static [u8] {
        unsafe { std::slice::from_raw_parts(seg.start as *const u8, seg.len) }
    }

    /// Scans executable segments for an IDA-style pattern (`48 8B ? 05`).
    pub fn find_signature(&self, pattern: &str) -> Option<usize> {
        let pat = parse_pattern(pattern)?;
        for seg in self.segments.iter().filter(|s| s.exec) {
            if let Some(off) = scan(Self::bytes(seg), &pat) {
                return Some(seg.start + off);
            }
        }
        None
    }

    /// How many places in executable segments match a pattern (counting stops at `limit`).
    pub fn count_signature(&self, pattern: &str, limit: usize) -> usize {
        let Some(pat) = parse_pattern(pattern) else { return 0 };
        let mut n = 0;
        for seg in self.segments.iter().filter(|s| s.exec) {
            let hay = Self::bytes(seg);
            let mut from = 0;
            while n < limit
                && let Some(off) = scan(&hay[from..], &pat)
            {
                n += 1;
                from += off + 1;
            }
        }
        n
    }

    fn find_bytes(&self, needle: &[u8], exec: Option<bool>) -> Vec<usize> {
        let mut out = Vec::new();
        for seg in self.segments.iter().filter(|s| exec.is_none_or(|e| s.exec == e)) {
            let hay = Self::bytes(seg);
            let mut from = 0;
            while let Some(pos) = find(&hay[from..], needle) {
                out.push(seg.start + from + pos);
                from += pos + 1;
            }
        }
        out
    }

    fn find_qword(&self, value: usize) -> Vec<usize> {
        let mut out = Vec::new();
        for seg in self.segments.iter().filter(|s| !s.exec) {
            let hay = Self::bytes(seg);
            let aligned_start = (seg.start + 7) & !7;
            let mut addr = aligned_start;
            while addr + 8 <= seg.start + seg.len {
                let off = addr - seg.start;
                let v = usize::from_ne_bytes(hay[off..off + 8].try_into().unwrap());
                if v == value {
                    out.push(addr);
                }
                addr += 8;
            }
        }
        out
    }

    /// Primary vtable of `class` via Itanium RTTI: typeinfo name "<len><name>",
    /// typeinfo object (name pointer at +8), vtable (offset-to-top 0, typeinfo, vfuncs...).
    pub fn find_vtable(&self, class: &str) -> Option<*mut *mut c_void> {
        let r = self.find_vtable_inner(class);
        if r.is_none() {
            let mangled = format!("{}{}\0", class.len(), class);
            let names = self.find_bytes(mangled.as_bytes(), None);
            let refs: Vec<usize> = names.iter().flat_map(|n| self.find_qword(*n)).collect();
            let ti_refs: Vec<usize> = refs.iter().flat_map(|r| self.find_qword(r - 8)).collect();
            crate::log::warn(&format!(
                "vtable lookup for {class} failed in {}: segments={:?} names={names:x?} name_refs={refs:x?} typeinfo_refs={ti_refs:x?}",
                self.path,
                self.segments.iter().map(|s| (s.start, s.len, s.exec)).collect::<Vec<_>>()
            ));
        }
        r
    }

    fn find_vtable_inner(&self, class: &str) -> Option<*mut *mut c_void> {
        let mangled = format!("{}{}\0", class.len(), class);
        for name_addr in self.find_bytes(mangled.as_bytes(), None) {
            // Ensure it's the start of the string (preceded by NUL).
            if unsafe { *((name_addr - 1) as *const u8) } != 0 {
                continue;
            }
            for name_ref in self.find_qword(name_addr) {
                let typeinfo = name_ref - 8;
                for ti_ref in self.find_qword(typeinfo) {
                    let offset_to_top = unsafe { *((ti_ref - 8) as *const isize) };
                    if offset_to_top == 0 {
                        return Some((ti_ref + 8) as *mut *mut c_void);
                    }
                }
            }
        }
        None
    }
}

/// Collapses `//`, `.` and `..` (the engine loads libraries via paths like
/// `game/bin/linuxsteamrt64/../../csgo/bin/linuxsteamrt64//libserver.so`).
pub fn normalize(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for c in path.split('/') {
        match c {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            c => parts.push(c),
        }
    }
    let joined = parts.join("/");
    if path.starts_with('/') { format!("/{joined}") } else { joined }
}

fn parse_pattern(pattern: &str) -> Option<Vec<Option<u8>>> {
    pattern
        .split_whitespace()
        .map(|t| if t.starts_with('?') { Some(None) } else { u8::from_str_radix(t, 16).ok().map(Some) })
        .collect()
}

fn scan(hay: &[u8], pat: &[Option<u8>]) -> Option<usize> {
    if pat.is_empty() || hay.len() < pat.len() {
        return None;
    }
    let first = pat.iter().position(|b| b.is_some())?;
    let fb = pat[first].unwrap();
    let mut i = 0;
    while i + pat.len() <= hay.len() {
        let p = memchr(fb, &hay[i + first..hay.len() - (pat.len() - first - 1)])?;
        let start = i + p;
        if pat.iter().enumerate().all(|(j, b)| b.is_none_or(|b| hay[start + j] == b)) {
            return Some(start);
        }
        i = start + 1;
    }
    None
}

fn memchr(b: u8, hay: &[u8]) -> Option<usize> {
    hay.iter().position(|&x| x == b)
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    let mut i = 0;
    while i + needle.len() <= hay.len() {
        let p = memchr(needle[0], &hay[i..=hay.len() - needle.len()])?;
        let start = i + p;
        if &hay[start..start + needle.len()] == needle {
            return Some(start);
        }
        i = start + 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pattern_scan() {
        let hay = [0x00, 0x48, 0x8B, 0x05, 0x10, 0x48, 0x89, 0xE5];
        let pat = parse_pattern("48 89 ? ").unwrap();
        assert_eq!(scan(&hay, &pat), Some(5));
        let pat = parse_pattern("8B ? 10").unwrap();
        assert_eq!(scan(&hay, &pat), Some(2));
        assert_eq!(scan(&hay, &parse_pattern("FF").unwrap()), None);
        assert_eq!(find(b"abc17Foo\0", b"17Foo\0"), Some(3));
        assert_eq!(normalize("/g/bin/linuxsteamrt64/../../csgo/bin/linuxsteamrt64//libserver.so"), "/g/csgo/bin/linuxsteamrt64/libserver.so");
    }
}
