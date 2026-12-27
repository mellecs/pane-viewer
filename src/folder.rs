//! List of images to browse, and watching for changes on disk.

use crate::decode::is_supported;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher, event};
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct Folder {
    pub files: Vec<PathBuf>,
    pub index: usize,
    /// Watched directory; empty if a specific selection was opened.
    pub dir: Option<PathBuf>,
}

pub fn scan(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            is_supported(p) && !p.file_name().is_some_and(|n| n.as_encoded_bytes().starts_with(b".")) && p.is_file()
        })
        .collect();
    sort(&mut v);
    v
}

pub fn sort(v: &mut [PathBuf]) {
    v.sort_by(|a, b| natord::compare_ignore_case(&a.to_string_lossy(), &b.to_string_lossy()));
}

impl Folder {
    pub fn current(&self) -> Option<&Path> {
        self.files.get(self.index).map(PathBuf::as_path)
    }

    pub fn at(&self, delta: isize) -> Option<&Path> {
        let i = self.index.checked_add_signed(delta)?;
        self.files.get(i).map(PathBuf::as_path)
    }

    /// Replaces the list, keeping the current image if it still exists.
    pub fn replace(&mut self, files: Vec<PathBuf>) {
        let current = self.current().map(Path::to_owned);
        let pos = current.and_then(|c| files.iter().position(|f| *f == c));
        self.index = pos.unwrap_or(self.index.min(files.len().saturating_sub(1)));
        self.files = files;
    }

    pub fn remove(&mut self, path: &Path) {
        if let Some(i) = self.files.iter().position(|f| f == path) {
            self.files.remove(i);
            if i < self.index || self.index >= self.files.len() {
                self.index = self.index.saturating_sub(1);
            }
        }
    }
}

pub enum Change {
    /// Something was created, deleted or renamed.
    Listing,
    /// A file finished being written.
    Written(PathBuf),
}

pub fn watch(dir: &Path, on_change: impl Fn(Change) + Send + 'static) -> Option<RecommendedWatcher> {
    let mut w = notify::recommended_watcher(move |ev: notify::Result<notify::Event>| {
        let Ok(ev) = ev else { return };
        match ev.kind {
            EventKind::Access(event::AccessKind::Close(event::AccessMode::Write)) => {
                ev.paths.into_iter().filter(|p| is_supported(p)).for_each(|p| on_change(Change::Written(p)));
            }
            EventKind::Modify(event::ModifyKind::Name(event::RenameMode::To)) => {
                on_change(Change::Listing);
                ev.paths.into_iter().filter(|p| is_supported(p)).for_each(|p| on_change(Change::Written(p)));
            }
            EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(event::ModifyKind::Name(_)) => {
                on_change(Change::Listing);
            }
            // Windows does not report closing: every write counts as a change.
            EventKind::Modify(_) if cfg!(windows) => {
                ev.paths.into_iter().filter(|p| is_supported(p)).for_each(|p| on_change(Change::Written(p)));
            }
            _ => {}
        }
    })
    .ok()?;
    w.watch(dir, RecursiveMode::NonRecursive).ok()?;
    Some(w)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(n: &[&str], index: usize) -> Folder {
        Folder { files: n.iter().map(PathBuf::from).collect(), index, dir: None }
    }

    #[test]
    fn natural_order() {
        let mut v: Vec<PathBuf> = ["a10.png", "A2.png", "a1.png"].map(PathBuf::from).to_vec();
        sort(&mut v);
        assert_eq!(v, ["a1.png", "A2.png", "a10.png"].map(PathBuf::from));
    }

    #[test]
    fn removing_moves_to_next_then_previous() {
        let mut f = folder(&["a", "b", "c"], 1);
        f.remove(Path::new("b"));
        assert_eq!(f.current(), Some(Path::new("c")));
        f.remove(Path::new("c"));
        assert_eq!(f.current(), Some(Path::new("a")));
        f.remove(Path::new("a"));
        assert_eq!(f.current(), None);
    }

    #[test]
    fn replace_follows_current() {
        let mut f = folder(&["a", "b", "c"], 2);
        f.replace(["0", "a", "b", "c"].map(PathBuf::from).to_vec());
        assert_eq!(f.current(), Some(Path::new("c")));
    }
}
