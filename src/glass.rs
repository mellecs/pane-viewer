//! Glass material of the panels. The effect itself is painted by `raster`.

use crate::raster::Custom;
use egui::{Color32, CornerRadius, Painter, Rect, Shadow, Stroke, StrokeKind};

#[derive(Clone, Copy)]
pub struct Material {
    pub tint: Color32,
    /// Tint opacity.
    pub density: f32,
    pub blur: f32,
    pub rim: f32,
    pub shadow: f32,
}

#[derive(Clone, Copy)]
pub struct Glass {
    /// Without glass, panels are opaque and the background is not captured.
    pub enabled: bool,
}

impl Glass {
    /// Paints a panel. Must be added before its content.
    pub fn panel(&self, painter: &Painter, rect: Rect, radius: f32, m: Material) {
        let alpha = painter.opacity();
        if alpha <= 0.0 || !rect.is_positive() {
            return;
        }
        if self.enabled {
            let quad = rect.expand(if m.shadow > 0.0 { 28.0 } else { 1.0 });
            Custom::Glass { rect, radius, material: m, alpha }.add(painter, quad);
        } else {
            solid(painter, rect, radius, m);
        }
    }
}

/// Clips everything painted so far to a rounded rectangle.
pub fn round_window(painter: &Painter, rect: Rect, radius: f32) {
    Custom::Round { radius }.add(painter, rect);
}

/// Equivalent opaque panel, with the same shape and shadow.
fn solid(painter: &Painter, rect: Rect, radius: f32, m: Material) {
    let corner = CornerRadius::same(radius.min(rect.height() / 2.0) as u8);
    if m.shadow > 0.0 {
        let color = Color32::from_black_alpha((m.shadow * 255.0) as u8);
        painter.add(Shadow { offset: [0, 4], blur: 18, spread: 0, color }.as_shape(rect, corner));
    }
    painter.rect_filled(rect, corner, m.tint);
    if m.rim > 0.0 {
        let edge = if m.tint.r() < 128 { Color32::from_white_alpha(34) } else { Color32::from_black_alpha(30) };
        painter.rect_stroke(rect, corner, Stroke::new(1.0, edge), StrokeKind::Inside);
    }
}
