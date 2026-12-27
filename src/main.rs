//! Pane Viewer: a lightweight image viewer with a glass look.

// No console behind the window.
#![cfg_attr(all(windows, not(feature = "uitest")), windows_subsystem = "windows")]

mod app;
mod decode;
mod desktop;
mod edit;
mod folder;
mod glass;
#[cfg_attr(windows, path = "heif_windows.rs")]
mod heif;
mod i18n;
mod icons;
mod kit;
mod meta;
mod pixels;
mod raster;
#[cfg(feature = "uitest")]
mod script;
mod store;
mod view;
#[cfg(target_os = "linux")]
mod wayland;
mod window;

use egui::epaint::text::{FallbackRequest, FontInsert, FontProvider};
use egui::{self, FontData, FontDefinitions, FontFamily, vec2};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

pub fn install_fonts(ctx: &egui::Context) {
    let mut f = FontDefinitions::empty();
    let faces: [(&str, &'static [u8]); 3] = [
        ("regular", include_bytes!("../assets/fonts/Inter-Regular.ttf")),
        ("medium", include_bytes!("../assets/fonts/Inter-Medium.ttf")),
        ("semibold", include_bytes!("../assets/fonts/Inter-SemiBold.ttf")),
    ];
    for (name, data) in faces {
        f.font_data.insert(name.into(), Arc::new(FontData::from_static(data)));
        f.families.insert(FontFamily::Name(name.into()), vec![name.into()]);
    }
    f.families.insert(FontFamily::Proportional, vec!["regular".into()]);
    f.families.insert(FontFamily::Monospace, vec!["regular".into()]);
    ctx.set_fonts(f);
    ctx.add_font_provider(Arc::new(SystemFonts::default()));
}

/// System fonts for whatever Inter lacks (Chinese, Arabic, emoji…).
/// Listing them costs memory: only done when the first such character shows up.
#[derive(Default)]
struct SystemFonts(OnceLock<egui_system_font_provider::SystemFontProvider>);

impl FontProvider for SystemFonts {
    fn font_for(&self, request: &FallbackRequest<'_>) -> Option<FontInsert> {
        self.0.get_or_init(Default::default).font_for(request)
    }
}

/// The window starts with the image's proportions, within limits.
fn window_size(first: Option<&PathBuf>) -> egui::Vec2 {
    let Some((w, h)) = first.and_then(|p| decode::dimensions(p)) else {
        return vec2(1000.0, 720.0);
    };
    let (w, h) = (w as f32, h as f32);
    let k = (1240.0 / w).min(780.0 / h).min(1.0);
    vec2((w * k).max(720.0), (h * k).max(480.0) + app::HEADER)
}

/// Makes large buffers go back to the system as soon as they are freed.
fn tune_allocator() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: called before creating threads, with valid glibc options.
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, 256 * 1024);
        libc::mallopt(libc::M_ARENA_MAX, 2);
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    tune_allocator();
    #[cfg(windows)]
    desktop::attach_console();
    let mut paths = Vec::new();
    for a in std::env::args_os().skip(1) {
        match a.to_str() {
            Some("--version" | "-V") => {
                println!("pane-viewer {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            Some("--help" | "-h") => {
                println!("{}", i18n::t("Uso: pane-viewer [IMAGEN o CARPETA]…", "Usage: pane-viewer [IMAGE or FOLDER]…"));
                return Ok(());
            }
            // Desktop launchers may pass URIs.
            Some(s) if s.starts_with("file://") => paths.extend(desktop::path_from_uri(s)),
            _ => paths.push(PathBuf::from(a)),
        }
    }
    let builder = egui::ViewportBuilder::default()
        .with_title("Pane Viewer")
        .with_app_id("pane-viewer")
        .with_decorations(false)
        // On Windows the system provides the corners and the shadow.
        .with_transparent(!cfg!(windows))
        .with_inner_size(window_size(paths.first()))
        .with_min_inner_size(vec2(480.0, 360.0));
    window::run(builder, paths)
}
