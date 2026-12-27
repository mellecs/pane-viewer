//! HEIC / HEIF / AVIF through the Windows codecs (WIC). Windows 11 usually
//! ships them; if missing, they are installed from the Microsoft Store.

use image::metadata::Orientation;
use image::{DynamicImage, RgbaImage};
use std::path::Path;
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppRGBA, IWICBitmapFrameDecode, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom, WICColorContextProfile, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};
use windows::core::{HSTRING, w};

pub fn decode(path: &Path) -> Result<(RgbaImage, Option<Vec<u8>>), String> {
    // SAFETY: COM is initialized and released on this same thread, and the
    // objects created inside `wic` are dropped before that.
    unsafe {
        let com = CoInitializeEx(None, COINIT_MULTITHREADED);
        let res = wic(path);
        if com.is_ok() {
            CoUninitialize();
        }
        res.map_err(|e| {
            let hint = crate::i18n::t(
                "Instala «Extensiones de imagen HEIF» o «AV1» desde Microsoft Store",
                "Install “HEIF Image Extensions” or “AV1 Video Extension” from Microsoft Store",
            );
            format!("{hint} ({})", e.message().trim())
        })
    }
}

unsafe fn wic(path: &Path) -> windows::core::Result<(RgbaImage, Option<Vec<u8>>)> {
    unsafe {
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_ALL)?;
        let file = HSTRING::from(path);
        let decoder = factory.CreateDecoderFromFilename(&file, None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        let frame = decoder.GetFrame(0)?;
        let (mut w, mut h) = (0, 0);
        frame.GetSize(&mut w, &mut h)?;
        let conv = factory.CreateFormatConverter()?;
        conv.Initialize(
            &frame,
            &GUID_WICPixelFormat32bppRGBA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        let mut px = vec![0u8; w as usize * h as usize * 4];
        conv.CopyPixels(std::ptr::null(), w * 4, &mut px)?;
        let mut img = RgbaImage::from_raw(w, h, px).unwrap_or_default();
        if let Some(o) = orientation(&frame).and_then(Orientation::from_exif)
            && !already_turned(path, (w, h), o)
        {
            let mut d = DynamicImage::ImageRgba8(img);
            d.apply_orientation(o);
            img = d.into_rgba8();
        }
        Ok((img, profile(&factory, &frame)))
    }
}

unsafe fn orientation(frame: &IWICBitmapFrameDecode) -> Option<u8> {
    unsafe {
        let meta = frame.GetMetadataQueryReader().ok()?;
        let mut v = PROPVARIANT::default();
        meta.GetMetadataByName(w!("/heifProps/Orientation"), &mut v).ok()?;
        u16::try_from(&v).ok()?.try_into().ok()
    }
}

/// The documentation does not say whether WIC returns the image already
/// rotated: compare its size with the one the file declares, always unrotated.
fn already_turned(path: &Path, got: (u32, u32), o: Orientation) -> bool {
    use Orientation::*;
    matches!(o, Rotate90 | Rotate270 | Rotate90FlipH | Rotate270FlipH)
        && std::fs::read(path).ok().and_then(|d| declared_size(&d)).is_some_and(|(w, h)| w != h && got == (h, w))
}

/// Largest size among the `ispe` boxes: tiles carry their own too.
fn declared_size(data: &[u8]) -> Option<(u32, u32)> {
    let int = |i: usize| Some(u32::from_be_bytes(data.get(i..i + 4)?.try_into().ok()?));
    // Size 20, type, version and flags set to zero.
    let head = b"\0\0\0\x14ispe\0\0\0\0";
    data.windows(head.len())
        .enumerate()
        .filter(|(_, w)| w == head)
        .filter_map(|(i, _)| Some((int(i + 12)?, int(i + 16)?)))
        .max_by_key(|(w, h)| *w as u64 * *h as u64)
}

unsafe fn profile(factory: &IWICImagingFactory, frame: &IWICBitmapFrameDecode) -> Option<Vec<u8>> {
    unsafe {
        let mut n = 0;
        frame.GetColorContexts(&mut [], &mut n).ok()?;
        let mut list = (0..n).map(|_| factory.CreateColorContext().ok()).collect::<Vec<_>>();
        frame.GetColorContexts(&mut list, &mut n).ok()?;
        list.into_iter().flatten().find_map(|c| {
            if c.GetType().ok()? != WICColorContextProfile {
                return None;
            }
            let mut len = 0;
            _ = c.GetProfileBytes(&mut [], &mut len);
            let mut buf = vec![0; len as usize];
            c.GetProfileBytes(&mut buf, &mut len).ok()?;
            Some(buf)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_main_size_among_tiles() {
        let ispe = |w: u32, h: u32| [b"\0\0\0\x14ispe\0\0\0\0".as_slice(), &w.to_be_bytes(), &h.to_be_bytes()].concat();
        let data = [b"xx".to_vec(), ispe(512, 512), ispe(4032, 3024)].concat();
        assert_eq!(declared_size(&data), Some((4032, 3024)));
        assert_eq!(declared_size(b"nothing"), None);
    }
}
