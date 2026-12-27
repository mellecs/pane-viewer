//! Rounded stroke icons, rasterized at the exact screen density.

use egui::{Color32, ColorImage, Context, Painter, Pos2, Rect, TextureHandle, TextureOptions, Vec2, pos2};
use resvg::{tiny_skia, usvg};
use std::collections::HashMap;

macro_rules! icons {
    ($($name:ident = $body:expr),+ $(,)?) => {
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
        pub enum Icon { $($name),+ }
        impl Icon {
            fn body(self) -> &'static str { match self { $(Icon::$name => $body),+ } }
            #[cfg(test)]
            const ALL: &'static [Icon] = &[$(Icon::$name),+];
        }
    };
}

icons! {
    Expand = r#"<path d="M14 4h6v6M20 4l-6.5 6.5M10 20H4v-6M4 20l6.5-6.5"/>"#,
    Shrink = r#"<path d="M20 10h-6V4M14 10l6.5-6.5M4 14h6v6M10 14l-6.5 6.5"/>"#,
    Crop = r#"<path d="M7 2.5V15a2 2 0 0 0 2 2h12.5M2.5 7H15a2 2 0 0 1 2 2v12.5"/>"#,
    Info = r#"<circle cx="12" cy="12" r="9"/><path d="M12 11v5.2"/><circle cx="12" cy="7.8" r="1.15" fill="white" stroke="none"/>"#,
    Menu = r#"<path d="M4 7h16M4 12h16M4 17h16"/>"#,
    Minimize = r#"<path d="M7 12h10"/>"#,
    Maximize = r#"<rect x="7.5" y="7.5" width="9" height="9" rx="1.8"/>"#,
    Restore = r#"<rect x="6.5" y="9.5" width="8" height="8" rx="1.6"/><path d="M10 6.5h5.5a2 2 0 0 1 2 2V14"/>"#,
    Close = r#"<path d="M7.5 7.5l9 9M16.5 7.5l-9 9"/>"#,
    Left = r#"<path d="M14.8 4.5 7.6 12l7.2 7.5"/>"#,
    Right = r#"<path d="M9.2 4.5l7.2 7.5-7.2 7.5"/>"#,
    Down = r#"<path d="M6 9.5l6 6 6-6"/>"#,
    ZoomIn = r#"<circle cx="10.5" cy="10.5" r="7"/><path d="M15.8 15.8 21 21M10.5 7.6v5.8M7.6 10.5h5.8"/>"#,
    Plus = r#"<path d="M12 5v14M5 12h14"/>"#,
    Minus = r#"<path d="M5 12h14"/>"#,
    Fit = r#"<rect x="3" y="5" width="18" height="14" rx="3"/><path d="M7.5 12h9M9.6 9.8 7.4 12l2.2 2.2M14.4 9.8l2.2 2.2-2.2 2.2"/>"#,
    Actual = r#"<rect x="3" y="5" width="18" height="14" rx="3"/><path d="M7.4 10.2 8.8 9.4v5.4M15 10.2l1.4-.8v5.4"/><path d="M12 10.7v.02M12 13.7v.02" stroke-width="2.1"/>"#,
    Open = r#"<path d="M3 8V6.5a2 2 0 0 1 2-2h4l2.2 2.5H19a2 2 0 0 1 2 2V17a2.5 2.5 0 0 1-2.5 2.5h-13A2.5 2.5 0 0 1 3 17z"/>"#,
    Window = r#"<rect x="3" y="4.5" width="18" height="15" rx="3"/><path d="M3 9h18"/>"#,
    OpenWith = r#"<path d="M11 5H7a3 3 0 0 0-3 3v9a3 3 0 0 0 3 3h9a3 3 0 0 0 3-3v-4M14.5 3.5h6v6M20.5 3.5 11.5 12.5"/>"#,
    Copy = r#"<rect x="8.5" y="8.5" width="12" height="12" rx="3"/><path d="M15.5 8.5V6.3a2.8 2.8 0 0 0-2.8-2.8H6.3a2.8 2.8 0 0 0-2.8 2.8v6.4a2.8 2.8 0 0 0 2.8 2.8h2.2"/>"#,
    Wallpaper = r#"<rect x="3" y="4.5" width="18" height="12.5" rx="2.6"/><path d="M9 20.5h6M3.5 14.5l4.6-4.3 4.2 4 2.7-2.4 5.4 4.6"/>"#,
    Print = r#"<path d="M7 8.5V4h10v4.5M7 17H5.5A2.5 2.5 0 0 1 3 14.5V11a2.5 2.5 0 0 1 2.5-2.5h13A2.5 2.5 0 0 1 21 11v3.5a2.5 2.5 0 0 1-2.5 2.5H17"/><path d="M7 14h10v6.5H7z"/>"#,
    Folder = r#"<path d="M3 17V6.5a2 2 0 0 1 2-2h4l2.2 2.5H19a2 2 0 0 1 2 2V17a2.5 2.5 0 0 1-2.5 2.5h-13A2.5 2.5 0 0 1 3 17zM3 11h18"/>"#,
    Trash = r#"<path d="M4.5 6.5h15M9 6.5V5a1.5 1.5 0 0 1 1.5-1.5h3A1.5 1.5 0 0 1 15 5v1.5M6.3 6.5l.8 11.3a2.4 2.4 0 0 0 2.4 2.2h5a2.4 2.4 0 0 0 2.4-2.2l.8-11.3M10 10.5v5.5M14 10.5v5.5"/>"#,
    Play = r#"<path d="M7.5 5.2v13.6a.9.9 0 0 0 1.4.75l10-6.8a.9.9 0 0 0 0-1.5l-10-6.8a.9.9 0 0 0-1.4.75z"/>"#,
    Filmstrip = r#"<rect x="3" y="4" width="18" height="9.5" rx="2.4"/><path d="M4 18.8h2.6M10.7 18.8h2.6M17.4 18.8H20" stroke-width="2.6"/>"#,
    Keyboard = r#"<rect x="2.5" y="6" width="19" height="12" rx="3"/><path d="M8 14.6h8M6.5 10v.02M10.2 10v.02M13.8 10v.02M17.5 10v.02"/>"#,
    RotateLeft = r#"<path d="M4 9.5h10a5.5 5.5 0 0 1 0 11h-3M8 5 3.7 9.5 8 14"/>"#,
    RotateRight = r#"<path d="M20 9.5H10a5.5 5.5 0 0 0 0 11h3M16 5l4.3 4.5L16 14"/>"#,
    FlipH = r#"<path d="M12 3.5v17"/><path d="M8.5 7v10.5H3.2zM15.5 7v10.5h5.3z"/>"#,
    FlipV = r#"<path d="M3.5 12h17"/><path d="M7 8.5h10.5V3.2zM7 15.5h10.5v5.3z"/>"#,
    Sliders = r#"<path d="M4 7.500h8.500M18 7.500h2M4 16.500h2M11.500 16.500H20"/><circle cx="15.200" cy="7.500" r="2.600"/><circle cx="8.800" cy="16.500" r="2.600"/>"#,
    Check = r#"<path d="M5 12.8l4.6 4.7L19.2 7"/>"#,
    Photo = r#"<rect x="3" y="4.5" width="18" height="15" rx="3.6"/><circle cx="8.4" cy="9.6" r="1.6"/><path d="M3.5 17l4.9-4.6 3.6 3.4 3.6-3.8 5.2 4.8"/>"#,
    Warning = r#"<path d="M12 4 2.8 19.5h18.4zM12 10v4.4"/><circle cx="12" cy="17" r="1" fill="white" stroke="none"/>"#,
}

#[derive(Default)]
pub struct Icons {
    cache: HashMap<(Icon, u32), TextureHandle>,
    app: Option<TextureHandle>,
}

fn raster(icon: Icon, px: u32, stroke: f32) -> Option<ColorImage> {
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="white" stroke-width="{stroke}" stroke-linecap="round" stroke-linejoin="round">{}</svg>"#,
        icon.body()
    );
    let tree = usvg::Tree::from_str(&svg, &Default::default(), &Default::default()).ok()?;
    let mut pm = tiny_skia::Pixmap::new(px, px)?;
    let s = px as f32 / 24.0;
    resvg::render(&tree, tiny_skia::Transform::from_scale(s, s), &mut pm.as_mut());
    Some(ColorImage::from_rgba_premultiplied([px as usize; 2], pm.data()))
}

impl Icons {
    /// Application icon.
    pub fn paint_app(&mut self, painter: &Painter, center: Pos2, size: f32) {
        let px = (size * painter.pixels_per_point()).round() as u32;
        let stale = self.app.as_ref().is_none_or(|t| t.resolution()[0] != px as usize);
        if stale && let Ok(img) = image::load_from_memory(include_bytes!("../assets/icon-144.png")) {
            let img = img.resize_exact(px, px, image::imageops::FilterType::Lanczos3).into_rgba8();
            let img = ColorImage::from_rgba_unmultiplied([px as usize; 2], img.as_raw());
            self.app = Some(painter.ctx().load_texture("app", img, TextureOptions::LINEAR));
        }
        if let Some(t) = &self.app {
            let rect = Rect::from_center_size(center, Vec2::splat(size));
            painter.image(t.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
    }

    /// Paints the icon centered on `center`, aligned to physical pixels.
    pub fn paint(&mut self, painter: &Painter, icon: Icon, center: Pos2, size: f32, color: Color32) {
        let ppp = painter.pixels_per_point();
        let px = (size * ppp).round().max(1.0) as u32;
        // Optical stroke: large icons do not get proportionally thicker.
        let stroke = if size > 32.0 { 1.1 } else { 1.8 };
        let ctx: &Context = painter.ctx();
        let tex = self.cache.entry((icon, px)).or_insert_with(|| {
            let img = raster(icon, px, stroke).unwrap_or_else(|| ColorImage::filled([1, 1], Color32::TRANSPARENT));
            ctx.load_texture("icon", img, TextureOptions::LINEAR)
        });
        let side = px as f32 / ppp;
        let min = center - Vec2::splat(side / 2.0);
        let snap = |v: f32| (v * ppp).round() / ppp;
        let rect = Rect::from_min_size(pos2(snap(min.x), snap(min.y)), Vec2::splat(side));
        painter.image(tex.id(), rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_draws_something() {
        for &i in Icon::ALL {
            let img = raster(i, 48, 1.8).unwrap_or_else(|| panic!("{i:?} is not a valid SVG"));
            assert!(img.pixels().iter().any(|p| p.a() > 200), "{i:?} is empty");
        }
    }
}
