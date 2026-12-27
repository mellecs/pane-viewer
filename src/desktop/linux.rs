//! Desktop integration through the XDG portals.

use super::{Appearance, Res, rgba, path_from_uri, text};
use crate::decode::EXTENSIONS;
use crate::i18n::t;
use ashpd::desktop::file_chooser::{FileFilter, SelectedFiles};
use ashpd::desktop::open_uri::{OpenDirectoryRequest, OpenFileRequest};
use ashpd::desktop::print::{Orientation, PageSetup, PreparePrintOptions, PrintOptions, PrintProxy, Settings as PrintSettings};
use ashpd::desktop::settings::{ColorScheme, ReducedMotion, Settings};
use ashpd::desktop::wallpaper::{SetOn, WallpaperRequest};
use futures_util::StreamExt;
use std::fs::File;
use std::future::Future;
use std::io::{Seek, Write};
use std::path::PathBuf;

/// Runs a request on its own thread. Cancelling a dialog is not an error.
fn run<F: Future<Output = Res<()>> + 'static>(
    make: impl FnOnce() -> F + Send + 'static,
    on_error: impl FnOnce(String) + Send + 'static,
) {
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build();
        let res = rt.map_err(text).and_then(|rt| rt.block_on(make()));
        if let Err(e) = res
            && !e.to_lowercase().contains("cancel")
        {
            eprintln!("pane-viewer: {e}");
            on_error(e);
        }
    });
}

pub fn open_files(done: impl FnOnce(Vec<PathBuf>) + Send + 'static, err: impl FnOnce(String) + Send + 'static) {
    run(
        || async move {
            let mut filter = FileFilter::new(t("Imágenes", "Images"));
            for e in EXTENSIONS {
                filter = filter.glob(&format!("*.{e}")).glob(&format!("*.{}", e.to_uppercase()));
            }
            let files = SelectedFiles::open_file()
                .title(t("Abrir imagen", "Open Image"))
                .multiple(true)
                .filter(filter)
                .send()
                .await
                .map_err(text)?
                .response()
                .map_err(text)?;
            done(files.uris().iter().filter_map(|u| path_from_uri(u.as_str())).collect());
            Ok(())
        },
        err,
    );
}

pub fn save_file(
    name: String,
    folder: Option<PathBuf>,
    done: impl FnOnce(PathBuf) + Send + 'static,
    err: impl FnOnce(String) + Send + 'static,
) {
    run(
        || async move {
            let mut req = SelectedFiles::save_file()
                .title(t("Guardar copia", "Save a Copy"))
                .current_name(name.as_str());
            if let Some(f) = folder {
                req = req.current_folder(f).map_err(text)?;
            }
            let files = req.send().await.map_err(text)?.response().map_err(text)?;
            if let Some(p) = files.uris().first().and_then(|u| path_from_uri(u.as_str())) {
                done(p);
            }
            Ok(())
        },
        err,
    );
}

pub fn open_with(path: PathBuf, err: impl FnOnce(String) + Send + 'static) {
    run(
        || async move {
            let f = File::open(path).map_err(text)?;
            OpenFileRequest::default().ask(true).send_file(&f).await.map_err(text)?;
            Ok(())
        },
        err,
    );
}

pub fn show_in_files(path: PathBuf, err: impl FnOnce(String) + Send + 'static) {
    run(
        || async move {
            // The portal opens the folder with the file selected.
            let f = File::open(path).map_err(text)?;
            OpenDirectoryRequest::default().send(&f).await.map_err(text)?;
            Ok(())
        },
        err,
    );
}

pub fn open_url(url: String, err: impl FnOnce(String) + Send + 'static) {
    run(
        || async move {
            let uri = ashpd::Uri::parse(&url).map_err(text)?;
            OpenFileRequest::default().send_uri(&uri).await.map_err(text)?;
            Ok(())
        },
        err,
    );
}

pub fn set_wallpaper(path: PathBuf, done: impl FnOnce() + Send + 'static, err: impl FnOnce(String) + Send + 'static) {
    run(
        || async move {
            let f = File::open(path).map_err(text)?;
            WallpaperRequest::default()
                .show_preview(true)
                .set_on(SetOn::Both)
                .build_file(&f)
                .await
                .map_err(text)?
                .response()
                .map_err(text)?;
            done();
            Ok(())
        },
        err,
    );
}

pub fn print(path: PathBuf, err: impl FnOnce(String) + Send + 'static) {
    run(
        || async move {
            let img = crate::decode::pixels(&path)
                .map(|p| p.rgba)
                .or_else(|_| crate::decode::load(&path, Some(3000)).map(|d| rgba(&d)))?;
            let title = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            let landscape = img.width() > img.height();
            let orientation = if landscape { Orientation::Landscape } else { Orientation::Portrait };
            let proxy = PrintProxy::new().await.map_err(text)?;
            let ready = proxy
                .prepare_print(
                    None,
                    &title,
                    PrintSettings::default().set_orientation(orientation),
                    PageSetup::default().set_orientation(orientation),
                    PreparePrintOptions::default(),
                )
                .await
                .map_err(text)?
                .response()
                .map_err(text)?;
            let ps = &ready.page_setup;
            let (w, h) = (ps.width.unwrap_or(210.0), ps.height.unwrap_or(297.0));
            let (w, h) = if landscape { (w.max(h), w.min(h)) } else { (w.min(h), w.max(h)) };
            let mut f = tempfile()?;
            f.write_all(&pdf(&img, w, h)?).and_then(|_| f.rewind()).map_err(text)?;
            proxy
                .print(None, &title, &f, PrintOptions::default().set_token(ready.token))
                .await
                .map_err(text)?
                .response()
                .map_err(text)
        },
        err,
    );
}

/// Anonymous file: vanishes by itself when closed.
fn tempfile() -> Res<File> {
    use std::os::unix::fs::OpenOptionsExt;
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_TMPFILE)
        .mode(0o600)
        .open(dir)
        .map_err(text)
}

/// One-page PDF with the image centered (measurements in millimeters).
fn pdf(img: &image::RgbaImage, w_mm: f64, h_mm: f64) -> Res<Vec<u8>> {
    let mut rgb = image::RgbImage::new(img.width(), img.height());
    for (d, s) in rgb.pixels_mut().zip(img.pixels()) {
        let a = s.0[3] as u32;
        d.0 = [0, 1, 2].map(|i| ((s.0[i] as u32 * a + 255 * (255 - a)) / 255) as u8);
    }
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 93).encode_image(&rgb).map_err(text)?;

    let pt = 72.0 / 25.4;
    let (pw, ph, m) = (w_mm * pt, h_mm * pt, 10.0 * pt);
    let (iw, ih) = (img.width() as f64, img.height() as f64);
    let k = ((pw - 2.0 * m) / iw).min((ph - 2.0 * m) / ih);
    let (dw, dh) = (iw * k, ih * k);
    let draw = format!("q {dw:.3} 0 0 {dh:.3} {:.3} {:.3} cm /I Do Q", (pw - dw) / 2.0, (ph - dh) / 2.0);

    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    let mut obj = |out: &mut Vec<u8>, head: String, stream: Option<&[u8]>| {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{head}\n", offsets.len()).bytes());
        if let Some(s) = stream {
            out.extend(b"stream\n");
            out.extend(s);
            out.extend(b"\nendstream\n");
        }
        out.extend(b"endobj\n");
    };
    obj(&mut out, "<</Type/Catalog/Pages 2 0 R>>".into(), None);
    obj(&mut out, "<</Type/Pages/Kids[3 0 R]/Count 1>>".into(), None);
    obj(
        &mut out,
        format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 {pw:.3} {ph:.3}]/Contents 4 0 R/Resources<</XObject<</I 5 0 R>>>>>>"),
        None,
    );
    obj(&mut out, format!("<</Length {}>>", draw.len()), Some(draw.as_bytes()));
    obj(
        &mut out,
        format!(
            "<</Type/XObject/Subtype/Image/Width {iw}/Height {ih}/ColorSpace/DeviceRGB/BitsPerComponent 8/Filter/DCTDecode/Length {}>>",
            jpeg.len()
        ),
        Some(&jpeg),
    );
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).bytes());
    for o in &offsets {
        out.extend(format!("{o:010} 00000 n \n").bytes());
    }
    out.extend(format!("trailer\n<</Size {}/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n", offsets.len() + 1).bytes());
    Ok(out)
}

/// Reports the system preferences, now and whenever they change.
pub fn follow_appearance(notify: impl Fn(Appearance) + Send + Sync + 'static) {
    run(
        || async move {
            let s = Settings::new().await.map_err(text)?;
            let dark = |c| Appearance::Dark(c == ColorScheme::PreferDark);
            let calm = |r| Appearance::ReducedMotion(r == ReducedMotion::ReducedMotion);
            if let Ok(c) = s.color_scheme().await {
                notify(dark(c));
            }
            if let Ok(r) = s.reduced_motion().await {
                notify(calm(r));
            }
            let mut a = Box::pin(s.receive_color_scheme_changed().await.map_err(text)?);
            let mut b = Box::pin(s.receive_reduced_motion_changed().await.map_err(text)?);
            loop {
                tokio::select! {
                    Some(c) = a.next() => notify(dark(c)),
                    Some(r) = b.next() => notify(calm(r)),
                    else => return Ok(()),
                }
            }
        },
        |_| {},
    );
}

/// Preferences and temporary file folders.
pub fn config_dir() -> Option<PathBuf> {
    base("XDG_CONFIG_HOME", ".config").map(|d| d.join("pane-viewer"))
}

pub fn cache_dir() -> Option<PathBuf> {
    base("XDG_CACHE_HOME", ".cache").map(|d| d.join("pane-viewer"))
}

fn base(var: &str, fallback: &str) -> Option<PathBuf> {
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(fallback)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdf_offsets_point_to_objects() {
        let p = pdf(&image::RgbaImage::new(8, 4), 210.0, 297.0).unwrap();
        let s = String::from_utf8_lossy(&p);
        let xref: usize = s.rsplit("startxref\n").next().unwrap().lines().next().unwrap().parse().unwrap();
        assert!(p[xref..].starts_with(b"xref"));
        let tail = String::from_utf8_lossy(&p[xref..]).into_owned();
        for (i, l) in tail.lines().skip(3).take(5).enumerate() {
            let o: usize = l[..10].parse().unwrap();
            assert!(p[o..].starts_with(format!("{} 0 obj", i + 1).as_bytes()));
        }
    }
}
