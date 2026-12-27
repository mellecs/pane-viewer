//! Editing: crop, rotate and flip, and writing the result to disk.

use crate::decode;
use egui::{Pos2, Rect, Vec2, pos2, vec2};
use image::codecs::{bmp, jpeg, png, qoi, tiff, webp};
use image::metadata::Orientation;
use image::{DynamicImage, ImageEncoder, ImageFormat, RgbaImage, imageops};
use std::io::Write;
use std::path::{Path, PathBuf};

const MIN_SIDE: f32 = 16.0;

#[derive(Clone, PartialEq)]
pub struct Edit {
    /// Crop in pixels of the already rotated and flipped image.
    pub crop: Rect,
    /// Original size (not rotated).
    pub source: Vec2,
    pub quarter: i32,
    /// Flip applied before the rotation.
    pub flip: [bool; 2],
    pub aspect: Option<f32>,
}

impl Edit {
    pub fn new(source: Vec2) -> Self {
        Self {
            crop: Rect::from_min_size(Pos2::ZERO, source),
            source,
            quarter: 0,
            flip: [false; 2],
            aspect: None,
        }
    }

    /// Size after rotation.
    pub fn size(&self) -> Vec2 {
        if self.quarter.rem_euclid(2) == 1 { self.source.yx() } else { self.source }
    }

    pub fn bounds(&self) -> Rect {
        Rect::from_min_size(Pos2::ZERO, self.size())
    }

    pub fn is_identity(&self) -> bool {
        self.quarter.rem_euclid(4) == 0 && self.flip == [false; 2] && self.crop == self.bounds()
    }

    pub fn rotate(&mut self, cw: bool) {
        let s = self.size();
        let c = self.crop;
        self.crop = if cw {
            Rect::from_min_max(pos2(s.y - c.max.y, c.min.x), pos2(s.y - c.min.y, c.max.x))
        } else {
            Rect::from_min_max(pos2(c.min.y, s.x - c.max.x), pos2(c.max.y, s.x - c.min.x))
        };
        self.quarter += if cw { 1 } else { -1 };
        self.aspect = self.aspect.map(|a| 1.0 / a);
    }

    /// Flips what is seen; with an odd rotation that is the other source axis.
    pub fn mirror(&mut self, horizontal: bool) {
        let axis = usize::from(horizontal == (self.quarter.rem_euclid(2) == 1));
        self.flip[axis] ^= true;
        let s = self.size();
        let c = self.crop;
        self.crop = if horizontal {
            Rect::from_min_max(pos2(s.x - c.max.x, c.min.y), pos2(s.x - c.min.x, c.max.y))
        } else {
            Rect::from_min_max(pos2(c.min.x, s.y - c.max.y), pos2(c.max.x, s.y - c.min.y))
        };
    }

    /// Sets the aspect ratio and fits the largest crop possible.
    pub fn set_aspect(&mut self, aspect: Option<f32>) {
        self.aspect = aspect;
        if let Some(a) = aspect {
            let s = self.size();
            let size = if s.x / s.y > a { vec2(s.y * a, s.y) } else { vec2(s.x, s.x / a) };
            self.crop = Rect::from_center_size(self.crop.center(), size);
            self.move_by(Vec2::ZERO);
        }
    }

    pub fn move_by(&mut self, d: Vec2) {
        let s = self.size();
        let size = self.crop.size();
        let max = (s - size).max(Vec2::ZERO);
        let min = (self.crop.min + d).to_vec2().clamp(Vec2::ZERO, max);
        self.crop = Rect::from_min_size(min.to_pos2(), size);
    }

    /// Drags a handle. `hx`/`hy` ∈ {-1, 0, 1} tell the side; `to` is the
    /// pointer position in image pixels.
    pub fn drag_handle(&mut self, hx: i32, hy: i32, to: Pos2) {
        let b = self.bounds();
        let c = &mut self.crop;
        let to = b.clamp(to);
        // Opposite (fixed) side and wanted size on each axis.
        let fixed = pos2(
            if hx < 0 { c.max.x } else { c.min.x },
            if hy < 0 { c.max.y } else { c.min.y },
        );
        let min = MIN_SIDE.min(b.width()).min(b.height());
        let mut w = if hx == 0 { c.width() } else { ((to.x - fixed.x) * hx as f32).max(min) };
        let mut h = if hy == 0 { c.height() } else { ((to.y - fixed.y) * hy as f32).max(min) };
        let Some(a) = self.aspect else {
            // The minimum must not push the crop outside the image.
            let x = if hx < 0 { fixed.x - w } else { fixed.x };
            let y = if hy < 0 { fixed.y - h } else { fixed.y };
            *c = Rect::from_min_size(pos2(x, y), vec2(w, h));
            self.move_by(Vec2::ZERO);
            return;
        };
        if hx == 0 {
            w = h * a;
        } else if hy == 0 {
            h = w / a;
        } else if w / h > a {
            w = h * a;
        } else {
            h = w / a;
        }
        // Space available from the fixed side (or both sides of the center).
        let room = |hs: i32, fixed: f32, centre: f32, total: f32| match hs {
            1 => total - fixed,
            -1 => fixed,
            _ => 2.0 * centre.min(total - centre),
        };
        let rw = room(hx, fixed.x, c.center().x, b.width());
        let rh = room(hy, fixed.y, c.center().y, b.height());
        let k = (rw / w).min(rh / h).min(1.0);
        (w, h) = (w * k, h * k);
        let x = match hx { 1 => fixed.x, -1 => fixed.x - w, _ => c.center().x - w / 2.0 };
        let y = match hy { 1 => fixed.y, -1 => fixed.y - h, _ => c.center().y - h / 2.0 };
        *c = Rect::from_min_size(pos2(x, y), vec2(w, h));
    }

    pub fn apply(&self, mut img: RgbaImage) -> RgbaImage {
        if self.flip[0] {
            imageops::flip_horizontal_in_place(&mut img);
        }
        if self.flip[1] {
            imageops::flip_vertical_in_place(&mut img);
        }
        img = match self.quarter.rem_euclid(4) {
            1 => imageops::rotate90(&img),
            2 => imageops::rotate180(&img),
            3 => imageops::rotate270(&img),
            _ => img,
        };
        let (iw, ih) = img.dimensions();
        let x = (self.crop.min.x.round().max(0.0) as u32).min(iw - 1);
        let y = (self.crop.min.y.round().max(0.0) as u32).min(ih - 1);
        let w = (self.crop.width().round() as u32).clamp(1, iw - x);
        let h = (self.crop.height().round() as u32).clamp(1, ih - y);
        if (x, y, w, h) == (0, 0, iw, ih) { img } else { imageops::crop_imm(&img, x, y, w, h).to_image() }
    }
}

fn writable(f: ImageFormat) -> bool {
    use ImageFormat::*;
    matches!(f, Jpeg | Png | WebP | Tiff | Bmp | Qoi)
}

fn format_for(path: &Path) -> Option<ImageFormat> {
    ImageFormat::from_path(path).ok().filter(|f| writable(*f))
}

/// Can it be saved in place, keeping the format?
pub fn can_overwrite(path: &Path) -> bool {
    std::fs::File::open(path)
        .ok()
        .and_then(|f| {
            use std::io::Read;
            let mut head = Vec::new();
            f.take(32).read_to_end(&mut head).ok()?;
            image::guess_format(&head).ok()
        })
        .is_some_and(writable)
}

/// Suggested name for a copy: “photo (edited).jpg”.
pub fn copy_name(path: &Path) -> String {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let ext = if format_for(path).is_some() { path.extension().unwrap_or_default().to_string_lossy() } else { "png".into() };
    format!("{stem} ({}).{ext}", crate::i18n::t("editada", "edited"))
}

fn encode(img: RgbaImage, format: ImageFormat, exif: Option<Vec<u8>>) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let opaque = img.pixels().all(|p| p.0[3] == 255);
    let dyn_img = DynamicImage::ImageRgba8(img);
    let dyn_img = if opaque || format == ImageFormat::Jpeg { DynamicImage::ImageRgb8(dyn_img.into_rgb8()) } else { dyn_img };
    // The pixels are already upright: orientation must not be applied again.
    let exif = exif.map(|mut e| {
        _ = Orientation::remove_from_exif_chunk(&mut e);
        e
    });
    let (w, h, color) = (dyn_img.width(), dyn_img.height(), dyn_img.color().into());
    let px = dyn_img.as_bytes();
    macro_rules! write {
        ($enc:expr) => {{
            let mut enc = $enc;
            if let Some(e) = exif {
                _ = enc.set_exif_metadata(e);
            }
            enc.write_image(px, w, h, color)
        }};
    }
    match format {
        ImageFormat::Jpeg => write!(jpeg::JpegEncoder::new_with_quality(&mut out, 95)),
        ImageFormat::Png => write!(png::PngEncoder::new(&mut out)),
        ImageFormat::WebP => write!(webp::WebPEncoder::new_lossless(&mut out)),
        ImageFormat::Tiff => write!(tiff::TiffEncoder::new(std::io::Cursor::new(&mut out))),
        ImageFormat::Bmp => write!(bmp::BmpEncoder::new(&mut out)),
        ImageFormat::Qoi => write!(qoi::QoiEncoder::new(&mut out)),
        _ => return Err(crate::i18n::t("Formato no admitido", "Unsupported format").into()),
    }
    .map_err(|e| e.to_string())?;
    Ok(out)
}

/// Atomic write: never leaves a half-written file.
pub fn write_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    // For a symbolic link, write to its target.
    let path = &path.canonicalize().unwrap_or_else(|_| path.to_owned());
    let dir = path.parent().unwrap_or(Path::new("."));
    let tmp = dir.join(format!(".pane-viewer-{}.tmp", std::process::id()));
    let res = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        if let Ok(m) = std::fs::metadata(path) {
            f.set_permissions(m.permissions())?;
        }
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    res.map_err(|e: std::io::Error| {
        _ = std::fs::remove_file(&tmp);
        e.to_string()
    })
}

/// Saves the result. When overwriting, returns the previous content so it
/// can be undone.
pub fn save(edit: &Edit, source: &Path, dest: Option<PathBuf>) -> Result<(PathBuf, Option<Vec<u8>>), String> {
    let (img, exif, original) = match decode::pixels(source) {
        Ok(p) => (p.rgba, p.exif, p.image_format),
        Err(_) => {
            let side = edit.source.max_elem() as u32;
            (crate::desktop::rgba(&decode::load(source, Some(side))?), None, None)
        }
    };
    let out = edit.apply(img);
    match dest {
        Some(mut dest) => {
            let format = match format_for(&dest) {
                Some(f) => f,
                None => {
                    dest.as_mut_os_string().push(".png");
                    ImageFormat::Png
                }
            };
            write_atomic(&dest, &encode(out, format, exif)?)?;
            Ok((dest, None))
        }
        None => {
            let format = original.filter(|f| writable(*f)).ok_or("formato de solo lectura")?;
            let backup = std::fs::read(source).map_err(|e| e.to_string())?;
            write_atomic(source, &encode(out, format, exif)?)?;
            Ok((source.to_owned(), Some(backup)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbered() -> RgbaImage {
        RgbaImage::from_fn(60, 40, |x, y| image::Rgba([x as u8, y as u8, 0, 255]))
    }

    fn inside(e: &Edit) {
        assert!(e.bounds().expand(0.01).contains_rect(e.crop), "{:?}", e.crop);
    }

    /// The crop must keep pointing at the same pixels after rotating and flipping.
    #[test]
    fn crop_follows_transform() {
        let mut e = Edit::new(vec2(60.0, 40.0));
        e.crop = Rect::from_min_size(pos2(5.0, 10.0), vec2(20.0, 20.0));
        let set = |i: &RgbaImage| {
            let mut v: Vec<_> = i.pixels().map(|p| p.0).collect();
            v.sort();
            v
        };
        let want = set(&e.apply(numbered()));
        for step in 0..8 {
            match step % 4 {
                0 | 2 => e.rotate(step < 4),
                1 => e.mirror(true),
                _ => e.mirror(false),
            }
            assert_eq!(set(&e.apply(numbered())), want, "paso {step}");
        }
    }

    #[test]
    fn mirror_is_what_you_see_after_rotation() {
        let mut e = Edit::new(vec2(60.0, 40.0));
        e.rotate(true);
        let before = e.apply(numbered());
        e.mirror(true);
        assert_eq!(e.apply(numbered()), imageops::flip_horizontal(&before));
    }

    #[test]
    fn handles_stay_inside_and_keep_ratio() {
        for aspect in [None, Some(1.0), Some(16.0 / 9.0), Some(0.5)] {
            for (hx, hy) in [(-1, -1), (0, -1), (1, -1), (1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0)] {
                for to in [pos2(-50.0, -50.0), pos2(500.0, 900.0), pos2(300.0, 200.0), pos2(1000.0, 0.0)] {
                    let mut e = Edit::new(vec2(800.0, 600.0));
                    e.crop = Rect::from_min_size(pos2(200.0, 150.0), vec2(300.0, 200.0));
                    e.set_aspect(aspect);
                    e.drag_handle(hx, hy, to);
                    inside(&e);
                    if let Some(a) = aspect {
                        assert!((e.crop.aspect_ratio() - a).abs() < 0.01);
                    }
                }
            }
        }
    }

    #[test]
    fn overwrite_keeps_format_and_can_be_undone() {
        let dir = std::env::temp_dir().join(format!("pane-viewer-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for ext in ["png", "jpg", "webp", "tiff", "bmp", "qoi"] {
            let p = dir.join(format!("a.{ext}"));
            DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(numbered()).into_rgb8()).save(&p).unwrap();
            let before = std::fs::read(&p).unwrap();
            let mut e = Edit::new(vec2(60.0, 40.0));
            e.rotate(true);
            let (_, backup) = save(&e, &p, None).unwrap();
            assert_eq!(decode::dimensions(&p), Some((40, 60)), "{ext}");
            assert_eq!(backup.unwrap(), before);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
