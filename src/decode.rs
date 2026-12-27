//! From file to paint-ready pixels: format, orientation, color profile,
//! animation and mip pyramid.

use crate::pixels::{Pixmap, Spill};
use egui::{Color32, ColorImage};
use image::metadata::Orientation;
use image::{AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat, ImageReader, GrayImage, RgbImage, RgbaImage};
use rayon::prelude::*;
use resvg::{tiny_skia, usvg};
use std::io::{BufReader, Cursor};
use std::path::Path;
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

pub const EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "jpe", "jfif", "png", "apng", "gif", "webp", "tif", "tiff", "tga", "dds", "bmp", "ico",
    "hdr", "exr", "pbm", "pgm", "ppm", "pnm", "pam", "qoi", "ff", "svg", "svgz", "avif", "heic", "heif",
    "hif", "jxl",
];

/// Space limit for the frames of an animation.
const MAX_ANIMATION_BYTES: usize = 768 << 20;

pub fn is_supported(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// Longest side kept while not zoomed in: enough for the window, and it
/// avoids holding every pixel of a huge photo in memory.
const PREVIEW_SIDE: usize = 2560;

/// One pyramid level: RGB when opaque, premultiplied RGBA otherwise.
pub struct Level {
    pub w: usize,
    pub h: usize,
    pub channels: usize,
    pub px: Pixmap,
}

impl Level {
    fn color_image(&self) -> ColorImage {
        let px = self.px.chunks_exact(self.channels).map(|p| {
            Color32::from_rgba_premultiplied(p[0], p[1], p[2], if self.channels == 4 { p[3] } else { 255 })
        });
        ColorImage::new([self.w, self.h], px.collect())
    }
}

pub enum Content {
    /// From most to least detail; each level is half the previous one. The first
    /// may be smaller than the image (see `Decoded::reduce`).
    Still(Vec<Level>),
    Animated(Vec<(Level, Duration)>),
}

pub struct Decoded {
    pub width: u32,
    pub height: u32,
    pub content: Content,
    pub format: String,
    /// SVGs are rasterized again when zooming in.
    pub vector: bool,
}

impl Decoded {
    /// Longest side of the pixels held in memory.
    pub fn detail(&self) -> u32 {
        match &self.content {
            Content::Still(l) => l[0].w.max(l[0].h) as u32,
            Content::Animated(_) => self.width.max(self.height),
        }
    }

    /// Drops the levels only needed when zoomed in.
    pub fn reduce(&mut self) -> bool {
        let Content::Still(l) = &mut self.content else { return false };
        let extra = l.iter().take_while(|l| l.w.max(l.h) > PREVIEW_SIDE).count().min(l.len() - 1);
        l.drain(..extra);
        l.shrink_to_fit();
        extra > 0
    }

    pub fn animated(&self) -> bool {
        matches!(self.content, Content::Animated(_))
    }

    /// Visible image (first frame) at full resolution.
    pub fn to_color_image(&self) -> ColorImage {
        match &self.content {
            Content::Still(l) => l[0].color_image(),
            Content::Animated(f) => f[0].0.color_image(),
        }
    }

    /// Releases from RAM the file pages used while painting. Touching them
    /// again brings them back from the system cache.
    pub fn forget_pages(&self) {
        match &self.content {
            Content::Still(l) => l.iter().for_each(|l| l.px.forget()),
            Content::Animated(f) => f[0].0.px.forget(),
        }
    }
}

fn premultiply(px: &mut [u8]) {
    px.par_chunks_exact_mut(4).with_min_len(1 << 16).for_each(|p| {
        let a = p[3] as u32;
        if a != 255 {
            p[..3].iter_mut().for_each(|c| *c = ((*c as u32 * a + 127) / 255) as u8);
        }
    });
}

fn half(src: &Level) -> Level {
    let (w, h, n) = ((src.w / 2).max(1), (src.h / 2).max(1), src.channels);
    let mut px = vec![0u8; w * h * n];
    let from: &[u8] = &src.px;
    px.par_chunks_exact_mut(w * n).enumerate().for_each(|(y, row)| {
        let y0 = (y * 2).min(src.h - 1) * src.w;
        let y1 = (y * 2 + 1).min(src.h - 1) * src.w;
        for (x, out) in row.chunks_exact_mut(n).enumerate() {
            let x0 = (x * 2).min(src.w - 1);
            let x1 = (x * 2 + 1).min(src.w - 1);
            let at = [y0 + x0, y0 + x1, y1 + x0, y1 + x1].map(|i| i * n);
            for (i, o) in out.iter_mut().enumerate() {
                *o = ((at.iter().map(|a| from[a + i] as u32).sum::<u32>() + 2) / 4) as u8;
            }
        }
    });
    Level { w, h, channels: n, px: px.into() }
}

/// Builds the levels without copying the original image.
fn pyramid(img: DynamicImage) -> Vec<Level> {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let (channels, px) = if img.color().has_alpha() {
        let mut px = img.into_rgba8().into_raw();
        if px.par_chunks_exact(4).with_min_len(1 << 16).all(|p| p[3] == 255) {
            // Useless alpha: compacted within the same buffer.
            for i in 0..w * h {
                px.copy_within(i * 4..i * 4 + 3, i * 3);
            }
            px.truncate(w * h * 3);
            px.shrink_to_fit();
            (3, px)
        } else {
            premultiply(&mut px);
            (4, px)
        }
    } else {
        (3, img.into_rgb8().into_raw())
    };
    let mut levels = vec![Level { w, h, channels, px: px.into() }];
    while let Some(last) = levels.last()
        && last.w.max(last.h) > 256
    {
        let next = half(last);
        levels.push(next);
    }
    levels
}

fn to_srgb(img: DynamicImage, icc: Option<&[u8]>) -> DynamicImage {
    let mut img = match img {
        // HDR formats arrive as linear floating point.
        DynamicImage::ImageRgb32F(_) | DynamicImage::ImageRgba32F(_) => DynamicImage::ImageRgba8(tone_map(img)),
        other if other.color().has_alpha() => DynamicImage::ImageRgba8(other.into_rgba8()),
        other => DynamicImage::ImageRgb8(other.into_rgb8()),
    };
    if let Some(icc) = icc {
        apply_icc(&mut img, icc);
    }
    img
}

fn tone_map(img: DynamicImage) -> RgbaImage {
    let f = img.into_rgba32f();
    let enc = |v: f32| {
        let v = v.clamp(0.0, 1.0);
        let s = if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
        (s * 255.0 + 0.5) as u8
    };
    RgbaImage::from_fn(f.width(), f.height(), |x, y| {
        let p = f.get_pixel(x, y).0;
        image::Rgba([enc(p[0]), enc(p[1]), enc(p[2]), (p[3].clamp(0.0, 1.0) * 255.0 + 0.5) as u8])
    })
}

/// Converts to sRGB using the embedded profile. If the profile is not RGB or
/// cannot be parsed, the original values are shown.
fn apply_icc(img: &mut DynamicImage, icc: &[u8]) {
    use moxcms::{ColorProfile, DataColorSpace, Layout, TransformOptions};
    let Ok(src) = ColorProfile::new_from_slice(icc) else { return };
    if src.color_space != DataColorSpace::Rgb {
        return;
    }
    let dst = ColorProfile::new_srgb();
    let (width, layout, n) = match img {
        DynamicImage::ImageRgb8(i) => (i.width(), Layout::Rgb, 3),
        DynamicImage::ImageRgba8(i) => (i.width(), Layout::Rgba, 4),
        _ => return,
    };
    let Ok(tr) = src.create_transform_8bit(layout, &dst, layout, TransformOptions::default())
    else {
        return;
    };
    let row = width as usize * n;
    let Some(samples) = (match img {
        DynamicImage::ImageRgb8(i) => Some(&mut **i),
        DynamicImage::ImageRgba8(i) => Some(&mut **i),
        _ => None,
    }) else {
        return;
    };
    samples.par_chunks_exact_mut(row).for_each(|line| {
        let src = line.to_vec();
        if tr.transform(&src, line).is_err() {
            line.copy_from_slice(&src);
        }
    });
}

fn fonts() -> &'static usvg::FontdbResolver {
    static DB: OnceLock<usvg::FontdbResolver> = OnceLock::new();
    DB.get_or_init(usvg::FontdbResolver::system)
}

/// Rasterizes an SVG so its longest side measures `target` pixels (or its
/// natural size, with a sensible minimum).
fn svg(path: &Path, target: Option<u32>) -> Result<(RgbaImage, u32, u32), String> {
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let opt = usvg::Options { resources_dir: path.parent().map(Into::into), ..Default::default() };
    let res = usvg::Resolvers { font: fonts(), ..Default::default() };
    let tree = usvg::Tree::from_data(&data, &opt, &res).map_err(|e| e.to_string())?;
    let size = tree.size();
    let side = size.width().max(size.height());
    let scale = target.unwrap_or((side as u32).clamp(1024, 8192)) as f32 / side;
    let (w, h) = (
        (size.width() * scale).round().max(1.0) as u32,
        (size.height() * scale).round().max(1.0) as u32,
    );
    let mut pm = tiny_skia::Pixmap::new(w, h).ok_or("SVG demasiado grande")?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pm.as_mut());
    let mut raw = pm.take();
    for p in raw.chunks_exact_mut(4) {
        let a = p[3] as u32;
        if a != 0 && a != 255 {
            for c in &mut p[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
    let img = RgbaImage::from_raw(w, h, raw).ok_or("invalid SVG")?;
    Ok((img, size.width().round().max(1.0) as u32, size.height().round().max(1.0) as u32))
}

fn extension(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

fn is_heif(head: &[u8]) -> bool {
    head.len() >= 12
        && &head[4..8] == b"ftyp"
        && matches!(
            &head[8..12],
            b"heic" | b"heix" | b"heim" | b"heis" | b"hevc" | b"hevx" | b"mif1" | b"msf1" | b"avif" | b"avis"
        )
}

fn is_jxl(head: &[u8]) -> bool {
    head.starts_with(&[0xff, 0x0a]) || head.starts_with(&[0, 0, 0, 12, b'J', b'X', b'L', b' '])
}

fn read_head(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut head = Vec::new();
    std::fs::File::open(path)?.take(32).read_to_end(&mut head)?;
    Ok(head)
}

fn is_svg(path: &Path) -> bool {
    matches!(extension(path).as_str(), "svg" | "svgz")
}

pub struct Pixels {
    pub rgba: RgbaImage,
    pub exif: Option<Vec<u8>>,
    pub image_format: Option<ImageFormat>,
}

struct StillImage {
    img: DynamicImage,
    format: String,
    exif: Option<Vec<u8>>,
    image_format: Option<ImageFormat>,
}

/// Decodes a still image, already oriented and in sRGB.
pub fn pixels(path: &Path) -> Result<Pixels, String> {
    let s = still(path)?;
    Ok(Pixels { rgba: s.img.into_rgba8(), exif: s.exif, image_format: s.image_format })
}

/// Like `pixels`, but keeps 3-channel RGB when the image is opaque.
fn still(path: &Path) -> Result<StillImage, String> {
    let head = read_head(path).map_err(|e| e.to_string())?;
    let err = |e: image::ImageError| e.to_string();
    if is_heif(&head) {
        let (rgba, icc) = crate::heif::decode(path)?;
        let img = to_srgb(DynamicImage::ImageRgba8(rgba), icc.as_deref());
        let format = if &head[8..11] == b"avi" { "AVIF" } else { "HEIC" };
        return Ok(StillImage { img, format: format.into(), exif: None, image_format: None });
    }
    if is_jxl(&head) {
        let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let mut dec =
            jxl_oxide::integration::JxlDecoder::new(BufReader::new(file)).map_err(|e| e.to_string())?;
        let icc = dec.icc_profile().ok().flatten();
        let img = DynamicImage::from_decoder(dec).map_err(err)?;
        // jxl-oxide returns values already encoded with the profile's curve.
        let img = if img.color().has_alpha() { img.into_rgba8().into() } else { img.into_rgb8().into() };
        let img = to_srgb(img, icc.as_deref());
        return Ok(StillImage { img, format: "JPEG XL".into(), exif: None, image_format: None });
    }

    let mut reader = ImageReader::open(path)
        .and_then(|r| r.with_guessed_format())
        .map_err(|e| e.to_string())?;
    reader.no_limits();
    let fmt = reader.format();
    let mut dec = reader.into_decoder().map_err(err)?;
    let icc = dec.icc_profile().ok().flatten();
    let exif = dec.exif_metadata().ok().flatten();
    let orientation = dec.orientation().unwrap_or(Orientation::NoTransforms);
    let mut img = DynamicImage::from_decoder(dec).map_err(err)?;
    img.apply_orientation(orientation);
    Ok(StillImage {
        img: to_srgb(img, icc.as_deref()),
        format: fmt.map(format_name).unwrap_or("?").into(),
        exif,
        image_format: fmt,
    })
}

fn format_name(f: ImageFormat) -> &'static str {
    use ImageFormat::*;
    match f {
        Png => "PNG",
        Jpeg => "JPEG",
        Gif => "GIF",
        WebP => "WebP",
        Pnm => "Netpbm",
        Tiff => "TIFF",
        Tga => "TGA",
        Dds => "DDS",
        Bmp => "BMP",
        Ico => "ICO",
        Hdr => "Radiance HDR",
        OpenExr => "OpenEXR",
        Farbfeld => "Farbfeld",
        Avif => "AVIF",
        Qoi => "QOI",
        _ => "?",
    }
}

/// Frames, if the file is an animation with more than one.
fn animation(path: &Path) -> Option<(Vec<(Level, Duration)>, &'static str)> {
    let fmt = image::guess_format(&read_head(path).ok()?).ok()?;
    if !matches!(fmt, ImageFormat::Gif | ImageFormat::WebP | ImageFormat::Png) {
        return None;
    }
    let data = Cursor::new(std::fs::read(path).ok()?);
    let frames = match fmt {
        ImageFormat::Gif => image::codecs::gif::GifDecoder::new(data).ok()?.into_frames(),
        ImageFormat::WebP => {
            let d = image::codecs::webp::WebPDecoder::new(data).ok()?;
            if !d.has_animation() {
                return None;
            }
            d.into_frames()
        }
        _ => {
            let d = image::codecs::png::PngDecoder::new(data).ok()?;
            if !d.is_apng().ok()? {
                return None;
            }
            d.apng().ok()?.into_frames()
        }
    };
    // Frames go to disk: only the visible one stays in RAM.
    let mut spill = Spill::default();
    let mut out = Vec::new();
    for f in frames {
        let Ok(f) = f else { break };
        let (n, d) = f.delay().numer_denom_ms();
        let ms = n as f32 / d.max(1) as f32;
        // Same rule browsers use for absurd delays.
        let ms = if ms < 11.0 { 100.0 } else { ms };
        let buf = f.into_buffer();
        let (w, h) = (buf.width() as usize, buf.height() as usize);
        let mut px = buf.into_raw();
        premultiply(&mut px);
        out.push((w, h, spill.push(px), Duration::from_secs_f32(ms / 1000.0)));
        if spill.len() > MAX_ANIMATION_BYTES || (out.len() == 1 && w * h == 0) {
            break;
        }
    }
    if out.len() < 2 {
        return None;
    }
    let maps = spill.finish(out.iter().map(|f| f.2.clone()));
    let frames = out.into_iter().zip(maps).map(|((w, h, _, t), px)| (Level { w, h, channels: 4, px }, t));
    Some((frames.collect(), format_name(fmt)))
}

/// Without `side`, the light version. With it, full resolution; for SVGs it
/// also says how many pixels to rasterize to.
pub fn load(path: &Path, side: Option<u32>) -> Result<Decoded, String> {
    if is_svg(path) {
        let (img, width, height) = svg(path, side)?;
        return Ok(Decoded {
            width,
            height,
            content: Content::Still(pyramid(img.into())),
            format: "SVG".into(),
            vector: true,
        });
    }
    if let Some((frames, format)) = animation(path) {
        let [w, h] = [frames[0].0.w, frames[0].0.h];
        return Ok(Decoded {
            width: w as u32,
            height: h as u32,
            content: Content::Animated(frames),
            format: format.into(),
            vector: false,
        });
    }
    let _turn = heavy_turn(path);
    let fits = |w: u32, h: u32| {
        let side = w.max(h);
        [1, 2, 4, 8].into_iter().find(|d| side.div_ceil(*d) as usize <= PREVIEW_SIDE).unwrap_or(8)
    };
    if side.is_none()
        && let Some((img, width, height)) = small_jpeg(path, fits)
    {
        let content = Content::Still(pyramid(img));
        let mut img = Decoded { width, height, content, format: "JPEG".into(), vector: false };
        img.reduce();
        return Ok(img);
    }
    let p = still(path)?;
    let mut img = Decoded {
        width: p.img.width(),
        height: p.img.height(),
        content: Content::Still(pyramid(p.img)),
        format: p.format,
        vector: false,
    };
    if side.is_none() {
        img.reduce();
    } else if let Content::Still(levels) = &mut img.content {
        // Whatever exceeds the normal view is kept on disk.
        for l in levels.iter_mut().filter(|l| l.w.max(l.h) > PREVIEW_SIDE) {
            l.px.spill();
        }
    }
    Ok(img)
}

/// Large decodes run one at a time: together they make memory spike.
fn heavy_turn(path: &Path) -> Option<MutexGuard<'static, ()>> {
    static TURN: Mutex<()> = Mutex::new(());
    let small = dimensions(path).is_some_and(|(w, h)| w as u64 * h as u64 <= 6_000_000);
    (!small).then(|| TURN.lock().unwrap_or_else(PoisonError::into_inner))
}

/// JPEG decoded straight to 1/2, 1/4 or 1/8 without going through full size.
/// `pick` receives the real size and returns the divisor. Also returns the
/// real oriented size; `None` if not worthwhile or the JPEG is unusual.
fn small_jpeg(path: &Path, pick: impl Fn(u32, u32) -> u32) -> Option<(DynamicImage, u32, u32)> {
    if !read_head(path).ok()?.starts_with(&[0xff, 0xd8, 0xff]) {
        return None;
    }
    let mut meta = ImageReader::open(path).ok()?.with_guessed_format().ok()?.into_decoder().ok()?;
    let icc = meta.icc_profile().ok().flatten();
    let orientation = meta.orientation().unwrap_or(Orientation::NoTransforms);
    let (w, h) = meta.dimensions();
    drop(meta);
    let div = pick(w, h);
    if div < 2 {
        return None;
    }
    let mut dec = jpeg_decoder::Decoder::new(BufReader::new(std::fs::File::open(path).ok()?));
    let ask = |v: u32| v.div_ceil(div).min(u16::MAX as u32) as u16;
    let (sw, sh) = dec.scale(ask(w), ask(h)).ok()?;
    let raw = dec.decode().ok()?;
    let mut img = match dec.info()?.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => DynamicImage::ImageRgb8(RgbImage::from_raw(sw.into(), sh.into(), raw)?),
        jpeg_decoder::PixelFormat::L8 => DynamicImage::ImageLuma8(GrayImage::from_raw(sw.into(), sh.into(), raw)?),
        _ => return None,
    };
    img.apply_orientation(orientation);
    use Orientation::*;
    let turned = matches!(orientation, Rotate90 | Rotate270 | Rotate90FlipH | Rotate270FlipH);
    let (w, h) = if turned { (h, w) } else { (w, h) };
    Some((to_srgb(img, icc.as_deref()), w, h))
}

/// Square thumbnail, cropped to the center.
pub fn thumbnail(path: &Path, side: u32) -> Option<ColorImage> {
    let _turn = heavy_turn(path);
    let fits = |w: u32, h: u32| [8, 4, 2].into_iter().find(|d| w.min(h) / d >= side).unwrap_or(1);
    let img = if is_svg(path) {
        svg(path, Some(side * 2)).ok()?.0
    } else if let Some((img, ..)) = small_jpeg(path, fits) {
        img.into_rgba8()
    } else {
        pixels(path).ok()?.rgba
    };
    let (w, h) = img.dimensions();
    let s = w.min(h);
    let crop = image::imageops::crop_imm(&img, (w - s) / 2, (h - s) / 2, s, s);
    let small = image::imageops::thumbnail(&*crop, side, side);
    Some(ColorImage::from_rgba_unmultiplied([side as usize; 2], small.as_raw()))
}

/// Oriented dimensions, without decoding the pixels.
pub fn dimensions(path: &Path) -> Option<(u32, u32)> {
    let mut dec = ImageReader::open(path).ok()?.with_guessed_format().ok()?.into_decoder().ok()?;
    let (w, h) = dec.dimensions();
    use Orientation::*;
    match dec.orientation().unwrap_or(NoTransforms) {
        Rotate90 | Rotate270 | Rotate90FlipH | Rotate270FlipH => Some((h, w)),
        _ => Some((w, h)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_is_light_and_keeps_real_size() {
        let path = std::env::temp_dir().join(format!("pane-viewer-big-{}.png", std::process::id()));
        RgbaImage::from_pixel(6000, 3000, image::Rgba([9, 8, 7, 255])).save(&path).unwrap();
        let light = load(&path, None).unwrap();
        let full = load(&path, Some(6000)).unwrap();
        std::fs::remove_file(&path).unwrap();
        // JPEG: decoded straight to half size.
        let jpg = path.with_extension("jpg");
        RgbImage::from_fn(5000, 2600, |x, _| image::Rgb([if x < 2500 { 250 } else { 5 }, 90, 40])).save(&jpg).unwrap();
        let j = load(&jpg, None).unwrap();
        std::fs::remove_file(&jpg).unwrap();
        assert_eq!((j.width, j.height, j.detail()), (5000, 2600, 2500));
        let Content::Still(l) = &j.content else { panic!() };
        assert!(l[0].px[0].abs_diff(250) < 4 && l[0].px[2499 * 3].abs_diff(5) < 4);
        assert_eq!((light.width, light.height, light.detail()), (6000, 3000, 1500));
        assert_eq!((full.width, full.detail()), (6000, 6000));
        full.forget_pages();
        let Content::Still(l) = &full.content else { panic!() };
        assert_eq!((l[0].channels, l[0].px.len()), (3, 6000 * 3000 * 3));
        assert!(l[0].px.chunks_exact(3).all(|p| p == [9, 8, 7]));
    }

    #[test]
    fn installer_registers_every_extension() {
        let nsi = include_str!("../data/windows.nsi");
        let listed: Vec<&str> = nsi.lines().filter_map(|l| l.trim().strip_prefix("!insertmacro ${DO} ")).collect();
        assert_eq!(listed, EXTENSIONS);
    }
}
