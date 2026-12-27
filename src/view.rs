//! Camera over the image: fit, anchored zoom, inertia and rotation.

use egui::{Rect, Vec2, vec2};
use std::f32::consts::FRAC_PI_2;

pub const MAX_SCALE: f32 = 40.0;

/// `scale` is physical pixels per image pixel: 1.0 is 100 %.
#[derive(Clone)]
pub struct View {
    pub scale: f32,
    pub offset: Vec2,
    pub angle: f32,
    pub quarter: i32,
    pub fit: bool,
    target: f32,
    /// Point (relative to the center) that must stay still while zooming.
    anchor: Vec2,
    velocity: Vec2,
    snap: bool,
}

#[derive(Clone, Copy)]
pub struct Space {
    pub canvas: Rect,
    pub image: Vec2,
    pub ppp: f32,
    /// Vector images may grow to fill the window.
    pub upscale: bool,
}

impl Default for View {
    fn default() -> Self {
        Self {
            scale: 1.0,
            offset: Vec2::ZERO,
            angle: 0.0,
            quarter: 0,
            fit: true,
            target: 1.0,
            anchor: Vec2::ZERO,
            velocity: Vec2::ZERO,
            snap: true,
        }
    }
}

pub fn fit_scale(s: Space, quarter: i32) -> f32 {
    let i = if quarter.rem_euclid(2) == 1 { s.image.yx() } else { s.image };
    let c = s.canvas.size().max(vec2(1.0, 1.0)) * s.ppp;
    let f = (c.x / i.x).min(c.y / i.y);
    if s.upscale { f } else { f.min(s.ppp.max(1.0)) }
}

impl View {
    pub fn target(&self) -> f32 {
        self.target
    }

    fn min_scale(s: Space, quarter: i32) -> f32 {
        fit_scale(s, quarter).min(1.0) * 0.999
    }

    pub fn zoom_to(&mut self, s: Space, scale: f32, anchor: Vec2) {
        let fit = fit_scale(s, self.quarter);
        self.target = scale.clamp(Self::min_scale(s, self.quarter), MAX_SCALE);
        self.fit = self.target <= fit * 1.001 && self.target >= fit * 0.998;
        self.anchor = anchor;
        self.velocity = Vec2::ZERO;
    }

    pub fn zoom_by(&mut self, s: Space, factor: f32, anchor: Vec2) {
        self.zoom_to(s, self.target * factor, anchor);
    }

    pub fn set_fit(&mut self) {
        self.fit = true;
        self.anchor = Vec2::ZERO;
        self.velocity = Vec2::ZERO;
    }

    pub fn rotate(&mut self, quarters: i32) {
        self.quarter += quarters;
        self.set_fit();
    }

    pub fn pan(&mut self, d: Vec2) {
        self.offset += d;
        self.velocity = Vec2::ZERO;
    }

    pub fn fling(&mut self, v: Vec2) {
        self.velocity = v;
    }

    pub fn size(&self, s: Space) -> Vec2 {
        s.image * self.scale / s.ppp
    }

    /// How far the image can move on each axis before showing its edge.
    pub fn slack(&self, s: Space) -> Vec2 {
        let size = if self.quarter.rem_euclid(2) == 1 { self.size(s).yx() } else { self.size(s) };
        ((size - s.canvas.size()) * 0.5).max(Vec2::ZERO)
    }

    pub fn pannable(&self, s: Space) -> bool {
        let k = self.slack(s);
        k.x > 0.5 || k.y > 0.5
    }

    /// Advances the animation. Returns `true` while still moving.
    pub fn step(&mut self, s: Space, dt: f32, dragging: bool, instant: bool) -> bool {
        let fit = fit_scale(s, self.quarter);
        if self.fit {
            self.target = fit;
        }
        self.target = self.target.clamp(Self::min_scale(s, self.quarter), MAX_SCALE);
        let angle = self.quarter as f32 * FRAC_PI_2;
        if self.snap || instant {
            let ratio = self.target / self.scale;
            self.offset = if self.fit { Vec2::ZERO } else { self.anchor + (self.offset - self.anchor) * ratio };
            self.scale = self.target;
            self.angle = angle;
            self.snap = false;
        }
        let k = 1.0 - (-dt * 16.0).exp();
        let mut moving = false;

        let log = (self.target / self.scale).ln();
        if log.abs() > 0.0008 {
            let ratio = (log * k).exp();
            self.scale *= ratio;
            self.offset = self.anchor + (self.offset - self.anchor) * ratio;
            moving = true;
        } else {
            self.scale = self.target;
        }
        if (angle - self.angle).abs() > 0.002 {
            self.angle += (angle - self.angle) * k;
            moving = true;
        } else {
            self.angle = angle;
        }

        if self.velocity.length() > 20.0 && !dragging {
            self.offset += self.velocity * dt;
            self.velocity *= (-dt * 5.0).exp();
            moving = true;
        } else {
            self.velocity = Vec2::ZERO;
        }
        if !dragging {
            let lim = self.slack(s);
            let goal = if self.fit { Vec2::ZERO } else { self.offset.clamp(-lim, lim) };
            let d = goal - self.offset;
            if d.length() > 0.2 {
                self.offset += d * k;
                moving = true;
            } else {
                self.offset = goal;
            }
        }
        moving
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::pos2;

    fn space() -> Space {
        Space {
            canvas: Rect::from_min_max(pos2(0.0, 0.0), pos2(800.0, 600.0)),
            image: vec2(4000.0, 2000.0),
            ppp: 1.0,
            upscale: false,
        }
    }

    fn settle(v: &mut View, s: Space) {
        for _ in 0..400 {
            if !v.step(s, 1.0 / 60.0, false, false) {
                return;
            }
        }
        panic!("the animation never ends");
    }

    #[test]
    fn fits_and_accounts_for_rotation() {
        let mut v = View::default();
        settle(&mut v, space());
        assert!((v.scale - 0.2).abs() < 1e-3);
        v.rotate(1);
        settle(&mut v, space());
        assert!((v.scale - 0.15).abs() < 1e-3);
    }

    #[test]
    fn small_images_are_not_enlarged() {
        let s = Space { image: vec2(100.0, 100.0), ..space() };
        assert_eq!(fit_scale(s, 0), 1.0);
        assert_eq!(fit_scale(Space { upscale: true, ..s }, 0), 6.0);
    }

    #[test]
    fn zoom_keeps_anchor_still() {
        let (s, mut v) = (space(), View::default());
        settle(&mut v, s);
        let anchor = vec2(100.0, -50.0);
        let before = (anchor - v.offset) / v.scale;
        v.zoom_to(s, 2.0, anchor);
        settle(&mut v, s);
        let after = (anchor - v.offset) / v.scale;
        assert!((before - after).length() < 1.0, "{before:?} {after:?}");
        assert!(!v.fit);
    }

    #[test]
    fn panning_springs_back_to_bounds() {
        let (s, mut v) = (space(), View::default());
        settle(&mut v, s);
        v.zoom_to(s, 1.0, Vec2::ZERO);
        settle(&mut v, s);
        v.pan(vec2(9999.0, 0.0));
        settle(&mut v, s);
        assert!((v.offset.x - v.slack(s).x).abs() < 0.5);
    }
}
