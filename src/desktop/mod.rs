//! Desktop integration: dialogs, trash, wallpaper, printing and theme.

#[cfg_attr(windows, path = "windows.rs")]
#[cfg_attr(not(windows), path = "linux.rs")]
mod system;

pub use system::*;

use crate::i18n::t;
use std::path::{Path, PathBuf};

type Res<T> = Result<T, String>;

fn text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

pub enum Appearance {
    Dark(bool),
    ReducedMotion(bool),
}

pub fn rgba(d: &crate::decode::Decoded) -> image::RgbaImage {
    let ci = d.to_color_image();
    let raw = ci.pixels().iter().flat_map(|c| c.to_srgba_unmultiplied()).collect();
    image::RgbaImage::from_raw(ci.width() as u32, ci.height() as u32, raw).expect("consistent size")
}

/// `file:///path%20with%20spaces` → path. Absolute paths are accepted too.
pub fn path_from_uri(s: &str) -> Option<PathBuf> {
    let s = s.trim();
    if Path::new(s).is_absolute() {
        return Some(PathBuf::from(s));
    }
    let rest = s.strip_prefix("file://")?;
    let raw = &rest.as_bytes()[rest.find('/')?..];
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        let hex = (raw[i] == b'%')
            .then(|| raw.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(hex.unwrap_or(raw[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    #[cfg(unix)]
    let path = {
        use std::os::unix::ffi::OsStringExt;
        std::ffi::OsString::from_vec(out)
    };
    // "/C:/folder" → "C:/folder".
    #[cfg(windows)]
    let path = {
        let s = String::from_utf8(out).ok()?;
        s.strip_prefix('/').unwrap_or(&s).replace('/', "\\")
    };
    Some(PathBuf::from(path))
}

pub fn trash(path: &Path) -> Res<()> {
    trash::delete(path).map_err(|e| {
        let why = match e {
            trash::Error::Os { description, .. } => description,
            e => e.to_string(),
        };
        format!("{}: {why}", t("No se pudo mover a la papelera", "Couldn’t move to trash"))
    })
}

/// Windows paths are case-insensitive and may use short names (`RUNNER~1`).
fn same_file(a: &Path, b: &Path) -> bool {
    let full = |p: &Path| Some(p.parent()?.canonicalize().ok()?.join(p.file_name()?).to_string_lossy().to_lowercase());
    a == b || (cfg!(windows) && full(a).is_some_and(|a| Some(a) == full(b)))
}

pub fn untrash(path: &Path) -> Res<()> {
    let item = trash::os_limited::list()
        .map_err(text)?
        .into_iter()
        .filter(|i| same_file(&i.original_path(), path))
        .max_by_key(|i| i.time_deleted)
        .ok_or_else(|| t("Ya no está en la papelera", "No longer in the trash").to_owned())?;
    trash::os_limited::restore_all([item]).map_err(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn uris() {
        assert_eq!(path_from_uri("file:///a%20b/%C3%B1.png"), Some("/a b/ñ.png".into()));
        assert_eq!(path_from_uri("file://host/x.png"), Some("/x.png".into()));
        assert_eq!(path_from_uri("/x y.png"), Some("/x y.png".into()));
        assert_eq!(path_from_uri("https://x/y.png"), None);
    }

    #[cfg(windows)]
    #[test]
    fn uris() {
        assert_eq!(path_from_uri("file:///C:/a%20b/%C3%B1.png"), Some("C:\\a b\\ñ.png".into()));
        assert_eq!(path_from_uri("D:\\x y.png"), Some("D:\\x y.png".into()));
        assert_eq!(path_from_uri("https://x/y.png"), None);
    }

    /// Wine lacks the shell interface behind this: it only passes on real Windows.
    #[cfg(windows)]
    #[test]
    fn trash_and_back() {
        let file = std::env::temp_dir().join(format!("pane-viewer-trash-{}.png", std::process::id()));
        std::fs::write(&file, b"x").unwrap();
        trash(&file).unwrap();
        assert!(!file.exists());
        untrash(&file).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"x");
        std::fs::remove_file(&file).unwrap();
    }
}
