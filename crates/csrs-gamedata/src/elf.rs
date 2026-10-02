//! The executable code of a game library on disk (64-bit ELF).

use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::pattern::Pattern;

const PT_LOAD: u32 = 1;
const PF_X: u32 = 1;

/// A library file read from disk, with its executable segments.
pub struct Library {
    pub path: PathBuf,
    data: Vec<u8>,
    code: Vec<Range<usize>>,
}

/// File ranges of the executable `PT_LOAD` segments of a 64-bit ELF file.
pub fn code_segments(data: &[u8]) -> Result<Vec<Range<usize>>, String> {
    let u16_at = |o: usize| data.get(o..o + 2).map(|b| u16::from_le_bytes(b.try_into().unwrap()));
    let u32_at = |o: usize| data.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
    let u64_at = |o: usize| data.get(o..o + 8).map(|b| u64::from_le_bytes(b.try_into().unwrap()) as usize);
    if data.get(..4) != Some(b"\x7fELF") || data.get(4) != Some(&2) {
        return Err("not a 64-bit ELF file".into());
    }
    let bad = || "truncated ELF header".to_string();
    let phoff = u64_at(32).ok_or_else(bad)?;
    let (phentsize, phnum) = (u16_at(54).ok_or_else(bad)? as usize, u16_at(56).ok_or_else(bad)? as usize);
    let mut out = Vec::new();
    for i in 0..phnum {
        let ph = phoff + i * phentsize;
        let (Some(p_type), Some(p_flags), Some(offset), Some(filesz)) = (u32_at(ph), u32_at(ph + 4), u64_at(ph + 8), u64_at(ph + 32)) else {
            return Err("truncated program headers".into());
        };
        if p_type == PT_LOAD && p_flags & PF_X != 0 {
            let end = offset.saturating_add(filesz).min(data.len());
            out.push(offset.min(end)..end);
        }
    }
    Ok(out)
}

impl Library {
    pub fn open(path: &Path) -> Result<Library, String> {
        let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let code = code_segments(&data).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Library { path: path.to_path_buf(), data, code })
    }

    /// How many places in the executable code match (each segment on its own; stops at `limit`).
    pub fn count(&self, pattern: &Pattern, limit: usize) -> usize {
        let mut n = 0;
        for r in &self.code {
            if n >= limit {
                break;
            }
            n += pattern.count(&self.data[r.clone()], limit - n);
        }
        n
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// ELF64 header + 2 program headers: an executable segment and a data segment.
    pub fn elf(code: &[u8], data: &[u8]) -> Vec<u8> {
        let (ehsize, phentsize) = (64u16, 56u16);
        let code_off = ehsize as u64 + 2 * phentsize as u64;
        let data_off = code_off + code.len() as u64;
        let mut out = b"\x7fELF".to_vec();
        out.extend([2, 1, 1]);
        out.extend([0u8; 9]);
        out.extend(3u16.to_le_bytes()); // e_type
        out.extend(62u16.to_le_bytes()); // e_machine
        out.extend(1u32.to_le_bytes()); // e_version
        out.extend(0u64.to_le_bytes()); // e_entry
        out.extend((ehsize as u64).to_le_bytes()); // e_phoff
        out.extend(0u64.to_le_bytes()); // e_shoff
        out.extend(0u32.to_le_bytes()); // e_flags
        out.extend(ehsize.to_le_bytes());
        out.extend(phentsize.to_le_bytes());
        out.extend(2u16.to_le_bytes()); // e_phnum
        out.extend([0u8; 6]);
        for (flags, off, len) in [(5u32, code_off, code.len() as u64), (6u32, data_off, data.len() as u64)] {
            out.extend(1u32.to_le_bytes());
            out.extend(flags.to_le_bytes());
            out.extend(off.to_le_bytes());
            out.extend(0u64.to_le_bytes());
            out.extend(0u64.to_le_bytes());
            out.extend(len.to_le_bytes());
            out.extend(len.to_le_bytes());
            out.extend(0x1000u64.to_le_bytes());
        }
        out.extend(code);
        out.extend(data);
        out
    }

    #[test]
    fn only_code_is_scanned() {
        let bytes = elf(&[0x90, 0x55, 0x48, 0x90], &[0x55, 0x48]);
        let segs = code_segments(&bytes).unwrap();
        assert_eq!(segs.len(), 1);
        assert_eq!(&bytes[segs[0].clone()], &[0x90, 0x55, 0x48, 0x90]);
        assert!(code_segments(b"\x7fELF\x01").is_err());
        assert!(code_segments(b"nope").is_err());
    }
}
