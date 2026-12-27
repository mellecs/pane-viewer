//! Pixel memory, in RAM or in an unnamed temporary file: huge images only
//! take up RAM for the part being viewed.

use memmap2::Mmap;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::ops::{Deref, Range};
use std::sync::Arc;

pub enum Pixmap {
    Ram(Vec<u8>),
    Disk(Arc<Mapped>, Range<usize>),
}

/// The map is dropped before the file: Windows won't delete a mapped one.
pub struct Mapped {
    map: Mmap,
    _file: File,
}

impl From<Vec<u8>> for Pixmap {
    fn from(v: Vec<u8>) -> Self {
        Self::Ram(v)
    }
}

impl Deref for Pixmap {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match self {
            Self::Ram(v) => v,
            Self::Disk(m, r) => &m.map[r.clone()],
        }
    }
}

impl Pixmap {
    /// Moves the pixels to disk. If that fails they stay in RAM.
    pub fn spill(&mut self) {
        if let Self::Ram(v) = self {
            let mut s = Spill::default();
            let r = s.push(std::mem::take(v));
            if let Some(p) = s.finish(std::iter::once(r)).pop() {
                *self = p;
            }
        }
    }

    /// Releases the resident pages; the content remains in the file.
    pub fn forget(&self) {
        if let Self::Disk(m, _) = self {
            // SAFETY: read-only file map with no pending changes; discarding its
            // pages only means they have to be read again.
            #[cfg(unix)]
            unsafe {
                _ = m.map.unchecked_advise(memmap2::UncheckedAdvice::DontNeed);
            }
            // SAFETY: on Windows, unlocking pages that were not locked removes them
            // from the working set; the error it returns is expected.
            #[cfg(windows)]
            unsafe {
                _ = windows::Win32::System::Memory::VirtualUnlock(m.map.as_ptr().cast(), m.map.len());
            }
        }
    }
}

/// File in the user's cache that vanishes when closed. On Linux `/tmp` is
/// no good: it is usually RAM.
fn temp_file() -> Option<File> {
    let dir = crate::desktop::cache_dir()?;
    std::fs::create_dir_all(&dir).ok()?;
    let mut o = OpenOptions::new();
    o.read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600).custom_flags(libc::O_TMPFILE).open(dir).ok()
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use std::sync::atomic::{AtomicU32, Ordering};
        const TEMPORARY: u32 = 0x100;
        const DELETE_ON_CLOSE: u32 = 0x0400_0000;
        static N: AtomicU32 = AtomicU32::new(0);
        let name = format!("{}-{}.tmp", std::process::id(), N.fetch_add(1, Ordering::Relaxed));
        o.create_new(true).share_mode(0).custom_flags(TEMPORARY | DELETE_ON_CLOSE).open(dir.join(name)).ok()
    }
}

/// Accumulates pixel blocks in a file, or in RAM if the disk fails.
#[derive(Default)]
pub struct Spill {
    file: Option<File>,
    tried: bool,
    ram: Vec<Vec<u8>>,
    len: usize,
}

impl Spill {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn push(&mut self, px: Vec<u8>) -> Range<usize> {
        if !self.tried {
            self.tried = true;
            self.file = temp_file();
        }
        let r = self.len..self.len + px.len();
        self.len = r.end;
        if let Some(f) = &mut self.file
            && self.ram.is_empty()
            && f.write_all(&px).is_ok()
        {
            return r;
        }
        self.ram.push(px);
        r
    }

    /// Returns one map per range, in the order they were added.
    pub fn finish(self, ranges: impl Iterator<Item = Range<usize>>) -> Vec<Pixmap> {
        let on_ram: usize = self.ram.iter().map(Vec::len).sum();
        let on_disk = self.len - on_ram;
        let map = self.file.filter(|_| on_disk > 0).and_then(|f| {
            // SAFETY: the file has no name; nobody else can modify it.
            let map = unsafe { Mmap::map(&f) }.ok()?;
            Some(Arc::new(Mapped { map, _file: f }))
        });
        let mut ram = self.ram.into_iter();
        ranges
            .map_while(|r| match &map {
                Some(m) if r.end <= on_disk => Some(Pixmap::Disk(m.clone(), r)),
                _ if r.start >= on_disk => ram.next().map(Pixmap::Ram),
                _ => None,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spilled_pixels_survive_forgetting() {
        let mut s = Spill::default();
        let a = s.push(vec![1; 10_000]);
        let b = s.push(vec![2; 5_000]);
        let out = s.finish([a, b].into_iter());
        out.iter().for_each(Pixmap::forget);
        assert!(out[0].len() == 10_000 && out[0].iter().all(|&v| v == 1));
        assert!(out[1].len() == 5_000 && out[1].iter().all(|&v| v == 2));
    }
}
