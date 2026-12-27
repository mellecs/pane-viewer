//! HEIC / HEIF / AVIF through the system's `libheif`, loaded at run time:
//! if it is not installed, the rest of the viewer works just the same.

use image::RgbaImage;
use libloading::{Library, Symbol};
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;

#[repr(C)]
#[derive(Clone, Copy)]
struct HeifError {
    code: c_int,
    subcode: c_int,
    message: *const c_char,
}

impl HeifError {
    fn check(self) -> Result<(), String> {
        if self.code == 0 {
            return Ok(());
        }
        if self.message.is_null() {
            return Err(format!("libheif: error {}", self.code));
        }
        // SAFETY: libheif guarantees a static, NUL-terminated string.
        Err(unsafe { CStr::from_ptr(self.message) }.to_string_lossy().into_owned())
    }
}

const COLORSPACE_RGB: c_int = 1;
const CHROMA_INTERLEAVED_RGBA: c_int = 11;
const CHANNEL_INTERLEAVED: c_int = 10;

fn library() -> Option<&'static Library> {
    static LIB: OnceLock<Option<Library>> = OnceLock::new();
    // SAFETY: libheif has no initializers with special requirements.
    LIB.get_or_init(|| unsafe { Library::new("libheif.so.1").ok() }).as_ref()
}

type Ptr = *mut c_void;

/// Decodes the primary image. libheif already applies rotation and mirroring.
pub fn decode(path: &Path) -> Result<(RgbaImage, Option<Vec<u8>>), String> {
    let lib = library().ok_or_else(|| {
        crate::i18n::t("Instala libheif1 para abrir HEIC y AVIF", "Install libheif1 to open HEIC and AVIF")
            .to_owned()
    })?;
    let cpath = CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string())?;

    // SAFETY: the signatures match the stable C API of libheif 1.x, and each
    // resource is released exactly once through the guards below.
    unsafe {
        macro_rules! sym {
            ($name:literal, $ty:ty) => {{
                let s: Symbol<$ty> = lib.get($name).map_err(|e| e.to_string())?;
                *s
            }};
        }
        let ctx_alloc = sym!(b"heif_context_alloc\0", unsafe extern "C" fn() -> Ptr);
        let ctx_free = sym!(b"heif_context_free\0", unsafe extern "C" fn(Ptr));
        let ctx_read = sym!(
            b"heif_context_read_from_file\0",
            unsafe extern "C" fn(Ptr, *const c_char, *const c_void) -> HeifError
        );
        let primary = sym!(
            b"heif_context_get_primary_image_handle\0",
            unsafe extern "C" fn(Ptr, *mut Ptr) -> HeifError
        );
        let handle_free = sym!(b"heif_image_handle_release\0", unsafe extern "C" fn(Ptr));
        let decode = sym!(
            b"heif_decode_image\0",
            unsafe extern "C" fn(Ptr, *mut Ptr, c_int, c_int, *const c_void) -> HeifError
        );
        let image_free = sym!(b"heif_image_release\0", unsafe extern "C" fn(Ptr));
        let get_w = sym!(b"heif_image_get_width\0", unsafe extern "C" fn(Ptr, c_int) -> c_int);
        let get_h = sym!(b"heif_image_get_height\0", unsafe extern "C" fn(Ptr, c_int) -> c_int);
        let plane = sym!(
            b"heif_image_get_plane_readonly\0",
            unsafe extern "C" fn(Ptr, c_int, *mut c_int) -> *const u8
        );
        let icc_size = sym!(
            b"heif_image_handle_get_raw_color_profile_size\0",
            unsafe extern "C" fn(Ptr) -> usize
        );
        let icc_get = sym!(
            b"heif_image_handle_get_raw_color_profile\0",
            unsafe extern "C" fn(Ptr, *mut u8) -> HeifError
        );

        struct Guard(Ptr, unsafe extern "C" fn(Ptr));
        impl Drop for Guard {
            fn drop(&mut self) {
                if !self.0.is_null() {
                    unsafe { (self.1)(self.0) }
                }
            }
        }

        let ctx = Guard(ctx_alloc(), ctx_free);
        ctx_read(ctx.0, cpath.as_ptr(), null()).check()?;
        let mut handle = Guard(null_mut(), handle_free);
        primary(ctx.0, &mut handle.0).check()?;
        let mut img = Guard(null_mut(), image_free);
        decode(handle.0, &mut img.0, COLORSPACE_RGB, CHROMA_INTERLEAVED_RGBA, null()).check()?;

        let (w, h) = (get_w(img.0, CHANNEL_INTERLEAVED), get_h(img.0, CHANNEL_INTERLEAVED));
        let mut stride = 0;
        let data = plane(img.0, CHANNEL_INTERLEAVED, &mut stride);
        if data.is_null() || w <= 0 || h <= 0 || stride < w * 4 {
            return Err("libheif: empty image".into());
        }
        let row = w as usize * 4;
        let mut out = Vec::with_capacity(row * h as usize);
        for y in 0..h as usize {
            out.extend_from_slice(std::slice::from_raw_parts(data.add(y * stride as usize), row));
        }

        let n = icc_size(handle.0);
        let icc = (n > 0).then(|| {
            let mut buf = vec![0u8; n];
            icc_get(handle.0, buf.as_mut_ptr()).check().ok().map(|_| buf)
        });
        let rgba = RgbaImage::from_raw(w as u32, h as u32, out).ok_or("libheif: invalid size")?;
        Ok((rgba, icc.flatten()))
    }
}
