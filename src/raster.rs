//! CPU painter: egui triangles, images and glass over a premultiplied ARGB
//! buffer. Avoids loading OpenGL, which on its own takes more memory than
//! the rest of the program.

use crate::decode::{Content, Decoded, Level};
use crate::glass::Material;
use egui::epaint::{ClippedPrimitive, ImageData, Mesh, Primitive, Vertex};
use egui::{Color32, ColorImage, Pos2, Rect, TextureFilter, TextureId, TexturesDelta, Vec2, emath::Rot2};
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;

/// Rows per task when splitting the work among threads.
const BAND: usize = 32;

/// On-screen placement: center, unrotated size (in points), rotation and flip.
#[derive(Clone, Copy)]
pub struct Placement {
    pub center: Pos2,
    pub size: Vec2,
    pub angle: f32,
    pub flip: [bool; 2],
}

impl Placement {
    fn bounds(&self) -> Rect {
        Rect::from_center_size(self.center, self.size).rotate_bb_around(self.angle, self.center)
    }
}

trait RotateBb {
    fn rotate_bb_around(self, angle: f32, c: Pos2) -> Rect;
}

impl RotateBb for Rect {
    fn rotate_bb_around(self, angle: f32, c: Pos2) -> Rect {
        let r = Rot2::from_angle(angle);
        let pts = [self.left_top(), self.right_top(), self.right_bottom(), self.left_bottom()].map(|p| c + r * (p - c));
        Rect::from_points(&pts)
    }
}

/// Things to paint that egui cannot express with triangles.
pub enum Custom {
    Image { img: Arc<Decoded>, frame: usize, at: Placement },
    Glass { rect: Rect, radius: f32, material: Material, alpha: f32 },
    /// Clips what is already painted to a rounded rectangle.
    Round { radius: f32 },
}

impl Custom {
    pub fn add(self, painter: &egui::Painter, rect: Rect) {
        painter.add(egui::Shape::Callback(egui::PaintCallback { rect, callback: Arc::new(self) }));
    }
}

/// Adds an image. `frame` is ignored for still ones.
pub fn image(painter: &egui::Painter, img: &Arc<Decoded>, at: Placement, frame: usize) {
    Custom::Image { img: img.clone(), frame, at }.add(painter, at.bounds());
}

// ── Blending ────────────────────────────────────────────────────────────

const RB: u32 = 0x00ff_00ff;

fn pack(r: u8, g: u8, b: u8, a: u8) -> u32 {
    u32::from_be_bytes([a, r, g, b])
}

/// `src` over `dst`, both premultiplied.
#[inline(always)]
fn over(dst: u32, src: u32) -> u32 {
    let a = src >> 24;
    if a == 255 {
        return src;
    }
    let mul = |v: u32| {
        let t = v * (255 - a) + 0x0080_0080;
        ((t + ((t >> 8) & RB)) >> 8) & RB
    };
    let (rb, ag) = (mul(dst & RB), mul((dst >> 8) & RB));
    // With additive colors (more color than alpha) the sum may exceed 255.
    let add = |x: u32, y: u32| {
        let s = x + y;
        let carry = (s >> 8) & 0x0001_0001;
        (s | (carry * 255)) & RB
    };
    add(rb, src & RB) | (add(ag, (src >> 8) & RB) << 8)
}

#[inline(always)]
fn lerp(a: u32, b: u32, f: u32) -> u32 {
    let g = 256 - f;
    let rb = (((a & RB) * g + (b & RB) * f + 0x0080_0080) >> 8) & RB;
    let ag = ((a >> 8) & RB) * g + ((b >> 8) & RB) * f + 0x0080_0080;
    rb | (ag & !RB)
}

// ── Triangles ───────────────────────────────────────────────────────────

struct Texture {
    img: Arc<ColorImage>,
    nearest: bool,
}

impl Texture {
    fn at(&self, x: i32, y: i32) -> [f32; 4] {
        let [w, h] = [self.img.width(), self.img.height()];
        let (x, y) = ((x.max(0) as usize).min(w - 1), (y.max(0) as usize).min(h - 1));
        self.img.pixels()[y * w + x].to_array().map(f32::from)
    }

    fn sample(&self, u: f32, v: f32) -> [f32; 4] {
        if self.nearest {
            return self.at(u.floor() as i32, v.floor() as i32);
        }
        let (u, v) = (u - 0.5, v - 0.5);
        let (x, y) = (u.floor(), v.floor());
        let (fx, fy) = (u - x, v - y);
        let (x, y) = (x as i32, y as i32);
        let (a, b, c, d) = (self.at(x, y), self.at(x + 1, y), self.at(x, y + 1), self.at(x + 1, y + 1));
        std::array::from_fn(|i| {
            let (t, s) = (a[i] + (b[i] - a[i]) * fx, c[i] + (d[i] - c[i]) * fx);
            t + (s - t) * fy
        })
    }
}

/// Clip in pixels: `[x0, y0, x1, y1)`.
type Clip = [i32; 4];

/// Value that varies linearly across the screen.
#[derive(Clone, Copy)]
struct Plane<const N: usize> {
    base: [f32; N],
    dx: [f32; N],
    dy: [f32; N],
}

impl<const N: usize> Plane<N> {
    fn at(&self, x: f32, y: f32) -> [f32; N] {
        std::array::from_fn(|i| self.base[i] + self.dx[i] * x + self.dy[i] * y)
    }
}

enum Fill {
    Flat(u32),
    Shaded(Plane<4>),
    Textured(Plane<4>, Plane<2>),
}

/// Edges in fixed point (1/256 px): `a·x + b·y + c >= 0` inside.
struct Tri<'a> {
    edges: [[i64; 3]; 3],
    origin: Pos2,
    clip: Clip,
    fill: Fill,
    tex: &'a Texture,
}

const SUB: f32 = 256.0;

fn triangle<'a>(v: [&Vertex; 3], ppp: f32, clip: Clip, tex: &'a Texture) -> Option<Tri<'a>> {
    if v.iter().all(|v| v.color == Color32::TRANSPARENT) {
        return None;
    }
    let fix = |f: f32| ((f * ppp).clamp(-1e6, 1e6) * SUB).round() as i64;
    let mut v = v;
    let mut p = v.map(|v| [fix(v.pos.x), fix(v.pos.y)]);
    let area = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[1][1] - p[0][1]) * (p[2][0] - p[0][0]);
    if area == 0 {
        return None;
    }
    if area < 0 {
        v.swap(1, 2);
        p.swap(1, 2);
    }
    let lo = |i: usize| (p.iter().map(|p| p[i]).min().unwrap_or(0) >> 8) as i32;
    let hi = |i: usize| (p.iter().map(|p| p[i]).max().unwrap_or(0) >> 8) as i32 + 1;
    let clip = [clip[0].max(lo(0)), clip[1].max(lo(1)), clip[2].min(hi(0)), clip[3].min(hi(1))];
    if clip[0] >= clip[2] || clip[1] >= clip[3] {
        return None;
    }
    let edges = [0, 1, 2].map(|i| {
        let (s, e) = (p[i], p[(i + 1) % 3]);
        let (dx, dy) = (e[0] - s[0], e[1] - s[1]);
        // Top-left rule: a pixel on a shared edge is painted once.
        let bias = if dy < 0 || (dy == 0 && dx > 0) { 0 } else { 1 };
        [-dy, dx, dy * s[0] - dx * s[1] - bias]
    });

    let pf = p.map(|p| [p[0] as f32 / SUB, p[1] as f32 / SUB]);
    let (e1, e2) = ([pf[1][0] - pf[0][0], pf[1][1] - pf[0][1]], [pf[2][0] - pf[0][0], pf[2][1] - pf[0][1]]);
    let inv = 1.0 / (e1[0] * e2[1] - e1[1] * e2[0]);
    fn plane<const N: usize>(a: [[f32; N]; 3], e1: [f32; 2], e2: [f32; 2], inv: f32) -> Plane<N> {
        let d = |i: usize| (a[1][i] - a[0][i], a[2][i] - a[0][i]);
        Plane {
            base: a[0],
            dx: std::array::from_fn(|i| (d(i).0 * e2[1] - d(i).1 * e1[1]) * inv),
            dy: std::array::from_fn(|i| (d(i).1 * e1[0] - d(i).0 * e2[0]) * inv),
        }
    }
    let [tw, th] = [tex.img.width() as f32, tex.img.height() as f32];
    let same_uv = v[0].uv == v[1].uv && v[1].uv == v[2].uv;
    let same_color = v[0].color == v[1].color && v[1].color == v[2].color;
    let color = v.map(|v| v.color.to_array().map(f32::from));
    let fill = if same_uv {
        let t = tex.sample(v[0].uv.x * tw, v[0].uv.y * th);
        let color = color.map(|c| std::array::from_fn(|i| c[i] * t[i] / 255.0));
        if same_color { Fill::Flat(quantize(color[0])) } else { Fill::Shaded(plane(color, e1, e2, inv)) }
    } else {
        Fill::Textured(plane(color, e1, e2, inv), plane(v.map(|v| [v.uv.x * tw, v.uv.y * th]), e1, e2, inv))
    };
    if matches!(fill, Fill::Flat(0)) {
        return None;
    }
    Some(Tri { edges, origin: Pos2::new(pf[0][0], pf[0][1]), clip, fill, tex })
}

fn quantize(c: [f32; 4]) -> u32 {
    let [r, g, b, a] = c.map(|v| (v + 0.5) as u8);
    pack(r, g, b, a)
}

impl Tri<'_> {
    /// Span of row `y` whose pixel centers fall inside.
    fn span(&self, y: i32) -> (i32, i32) {
        let (mut x0, mut x1) = (self.clip[0] as i64, self.clip[2] as i64);
        let py = y as i64 * 256 + 128;
        for [a, b, c] in self.edges {
            let rest = a * 128 + b * py + c;
            let step = a * 256;
            match step.signum() {
                1 => x0 = x0.max(-rest.div_euclid(step)),
                -1 => x1 = x1.min(rest.div_euclid(-step) + 1),
                _ if rest < 0 => return (0, 0),
                _ => {}
            }
        }
        (x0 as i32, x1 as i32)
    }

    fn draw(&self, band: &mut [u32], w: usize, y0: i32) {
        let y1 = y0 + (band.len() / w) as i32;
        for y in self.clip[1].max(y0)..self.clip[3].min(y1) {
            let (x0, x1) = self.span(y);
            if x0 >= x1 {
                continue;
            }
            let start = (y - y0) as usize * w;
            let row = &mut band[start + x0 as usize..start + x1 as usize];
            let fy = y as f32 + 0.5 - self.origin.y;
            let fx = x0 as f32 + 0.5 - self.origin.x;
            match &self.fill {
                Fill::Flat(c) if c >> 24 == 255 => row.fill(*c),
                Fill::Flat(c) => row.iter_mut().for_each(|d| *d = over(*d, *c)),
                Fill::Shaded(color) => {
                    for (i, d) in row.iter_mut().enumerate() {
                        *d = over(*d, quantize(color.at(fx + i as f32, fy)));
                    }
                }
                Fill::Textured(color, uv) => {
                    for (i, d) in row.iter_mut().enumerate() {
                        let x = fx + i as f32;
                        let [u, v] = uv.at(x, fy);
                        let t = self.tex.sample(u, v);
                        if t != [0.0; 4] {
                            let c = color.at(x, fy);
                            *d = over(*d, quantize(std::array::from_fn(|i| c[i] * t[i] / 255.0)));
                        }
                    }
                }
            }
        }
    }
}

// ── Images ──────────────────────────────────────────────────────────────

struct Picture<'a> {
    level: &'a Level,
    clip: Clip,
    /// Texel of pixel (0, 0) and step per column and per row.
    base: [f64; 2],
    dx: [f64; 2],
    dy: [f64; 2],
    nearest: bool,
    /// Samples per axis; more than one only for downscaled animations.
    taps: usize,
}

fn picture<'a>(img: &'a Decoded, frame: usize, at: Placement, ppp: f32, clip: Clip) -> Option<Picture<'a>> {
    let wide = (at.size.x * ppp).max(1.0);
    let (level, taps) = match &img.content {
        Content::Animated(f) => {
            let l = &f[frame % f.len()].0;
            (l, (l.w as f32 / wide).ceil().clamp(1.0, 4.0) as usize)
        }
        Content::Still(levels) => {
            let ratio = levels[0].w as f32 / wide;
            let want = (ratio.log2() + 0.02).floor().max(0.0) as usize;
            (&levels[want.min(levels.len() - 1)], 1)
        }
    };
    // From 8× on, one wants to see pixels, not a blur.
    let nearest = !img.vector && img.width as f32 / wide < 1.0 / 7.9;
    let b = at.bounds() * ppp;
    let clip = [
        clip[0].max(b.min.x.floor() as i32),
        clip[1].max(b.min.y.floor() as i32),
        clip[2].min(b.max.x.ceil() as i32),
        clip[3].min(b.max.y.ceil() as i32),
    ];
    if clip[0] >= clip[2] || clip[1] >= clip[3] {
        return None;
    }
    let (mut s, mut c) = (at.angle as f64).sin_cos();
    // Exact quarter turns must leave no residue.
    for v in [&mut s, &mut c] {
        if (*v - v.round()).abs() < 1e-6 {
            *v = v.round();
        }
    }
    let k = |size: f32, n: usize, flip: bool| n as f64 / (size * ppp) as f64 * if flip { -1.0 } else { 1.0 };
    let (ku, kv) = (k(at.size.x, level.w, at.flip[0]), k(at.size.y, level.h, at.flip[1]));
    let (dx, dy) = ([c * ku, -s * kv], [s * ku, c * kv]);
    let center = [(at.center.x * ppp) as f64, (at.center.y * ppp) as f64];
    let half = [level.w as f64 / 2.0, level.h as f64 / 2.0];
    let base = [0, 1].map(|i| half[i] + (0.5 - center[0]) * dx[i] + (0.5 - center[1]) * dy[i]);
    Some(Picture { level, clip, base, dx, dy, nearest, taps })
}

#[inline(always)]
fn texel<const CH: usize>(px: &[u8], i: usize) -> u32 {
    let p = &px[i * CH..i * CH + CH];
    pack(p[0], p[1], p[2], if CH == 4 { p[3] } else { 255 })
}

impl Picture<'_> {
    fn draw(&self, band: &mut [u32], w: usize, y0: i32) {
        if self.level.channels == 3 { self.rows::<3>(band, w, y0) } else { self.rows::<4>(band, w, y0) }
    }

    fn rows<const CH: usize>(&self, band: &mut [u32], w: usize, y0: i32) {
        let l = self.level;
        let y1 = y0 + (band.len() / w) as i32;
        let size = [l.w as f64, l.h as f64];
        for y in self.clip[1].max(y0)..self.clip[3].min(y1) {
            let at0 = [0, 1].map(|i| self.base[i] + self.dy[i] * y as f64);
            // Columns whose texel falls inside the image.
            let (mut a, mut b) = (self.clip[0] as f64, self.clip[2] as f64);
            for i in 0..2 {
                let d = self.dx[i];
                if d.abs() < 1e-12 {
                    if at0[i] < 0.0 || at0[i] >= size[i] {
                        b = a;
                    }
                } else {
                    let (p, q) = (-at0[i] / d, (size[i] - at0[i]) / d);
                    a = a.max((p.min(q) - 1e-6).ceil());
                    b = b.min((p.max(q) - 1e-6).ceil());
                }
            }
            if a >= b {
                continue;
            }
            let start = (y - y0) as usize * w;
            let row = &mut band[start + a as usize..start + b as usize];
            let first = [0, 1].map(|i| at0[i] + self.dx[i] * a);
            if self.taps > 1 {
                self.averaged::<CH>(row, first);
            } else {
                self.filtered::<CH>(row, first);
            }
        }
    }

    fn filtered<const CH: usize>(&self, row: &mut [u32], first: [f64; 2]) {
        let l = self.level;
        let px: &[u8] = &l.px;
        let shift = if self.nearest { 0.0 } else { 0.5 };
        let fix = |v: f64| (v * 65536.0).round() as i64;
        // Half of 1/256 extra: the fraction is truncated to 8 bits.
        let (mut u, mut v) = (fix(first[0] - shift) + 128, fix(first[1] - shift) + 128);
        let (du, dv) = (fix(self.dx[0]), fix(self.dx[1]));
        let (mx, my) = (l.w as i64 - 1, l.h as i64 - 1);
        for d in row {
            let (x, y) = (u >> 16, v >> 16);
            let (x0, y0) = (x.clamp(0, mx) as usize, y.clamp(0, my) as usize);
            let c = if self.nearest {
                texel::<CH>(px, y0 * l.w + x0)
            } else {
                let (x1, y1) = ((x + 1).clamp(0, mx) as usize, (y + 1).clamp(0, my) as usize);
                let (fx, fy) = ((u >> 8) as u32 & 255, (v >> 8) as u32 & 255);
                let top = lerp(texel::<CH>(px, y0 * l.w + x0), texel::<CH>(px, y0 * l.w + x1), fx);
                if fy == 0 {
                    top
                } else {
                    lerp(top, lerp(texel::<CH>(px, y1 * l.w + x0), texel::<CH>(px, y1 * l.w + x1), fx), fy)
                }
            };
            *d = over(*d, c);
            u += du;
            v += dv;
        }
    }

    fn averaged<const CH: usize>(&self, row: &mut [u32], first: [f64; 2]) {
        let l = self.level;
        let px: &[u8] = &l.px;
        let n = self.taps;
        let total = (n * n) as u32;
        for (i, d) in row.iter_mut().enumerate() {
            let mut sum = [0u32; 4];
            for sy in 0..n {
                for sx in 0..n {
                    let (ox, oy) = ((sx as f64 + 0.5) / n as f64 - 0.5, (sy as f64 + 0.5) / n as f64 - 0.5);
                    let [u, v] = [0, 1].map(|k| first[k] + self.dx[k] * (i as f64 + ox) + self.dy[k] * oy);
                    let (x, y) = ((u.max(0.0) as usize).min(l.w - 1), (v.max(0.0) as usize).min(l.h - 1));
                    for (s, c) in sum.iter_mut().zip(texel::<CH>(px, y * l.w + x).to_be_bytes()) {
                        *s += c as u32;
                    }
                }
            }
            *d = over(*d, u32::from_be_bytes(sum.map(|s| ((s + total / 2) / total) as u8)));
        }
    }
}

// ── Glass ───────────────────────────────────────────────────────────────

fn sd_round(x: f32, y: f32, half: [f32; 2], r: f32) -> f32 {
    let (qx, qy) = (x.abs() - half[0] + r, y.abs() - half[1] + r);
    qx.max(qy).min(0.0) + qx.max(0.0).hypot(qy.max(0.0)) - r
}

/// Downscaled, blurred background of a screen area.
struct Backdrop {
    w: usize,
    h: usize,
    px: Vec<[f32; 4]>,
    origin: [f32; 2],
    factor: f32,
}

impl Backdrop {
    fn capture(screen: &[u32], w: usize, zone: Clip, blur: f32) -> Self {
        let f = ((blur * 0.25) as usize).clamp(1, 8);
        let [x0, y0, x1, y1] = zone.map(|v| v as usize);
        // Grid fixed to the screen: if the panel moves, the background is steady.
        let (x0, y0) = (x0 - x0 % f, y0 - y0 % f);
        let (sw, sh) = ((x1 - x0).div_ceil(f), (y1 - y0).div_ceil(f));
        let mut px = vec![[0f32; 4]; sw * sh];
        px.par_chunks_exact_mut(sw).enumerate().for_each(|(sy, out)| {
            let ys = y0 + sy * f..(y0 + (sy + 1) * f).min(y1);
            for (sx, out) in out.iter_mut().enumerate() {
                let (a, b) = (x0 + sx * f, (x0 + (sx + 1) * f).min(x1));
                let mut sum = [0u32; 3];
                for y in ys.clone() {
                    for c in &screen[y * w + a..y * w + b] {
                        sum[0] += (c >> 16) & 255;
                        sum[1] += (c >> 8) & 255;
                        sum[2] += c & 255;
                    }
                }
                let n = 1.0 / (255 * (b - a) * ys.len()) as f32;
                *out = [sum[0] as f32 * n, sum[1] as f32 * n, sum[2] as f32 * n, 0.0];
            }
        });
        let sigma = (blur * 0.5 / f as f32).max(0.5);
        let r = (sigma * 2.6).ceil() as usize;
        let mut kernel: Vec<f32> = (0..=2 * r).map(|i| (-((i as f32 - r as f32) / sigma).powi(2) / 2.0).exp()).collect();
        let sum: f32 = kernel.iter().sum();
        kernel.iter_mut().for_each(|k| *k /= sum);
        let mix = |get: &dyn Fn(usize) -> [f32; 4], i: usize, n: usize| {
            let mut acc = [0f32; 4];
            for (j, k) in kernel.iter().enumerate() {
                let c = get((i + j).saturating_sub(r).min(n - 1));
                (0..4).for_each(|t| acc[t] += c[t] * k);
            }
            acc
        };
        let mut tmp = vec![[0f32; 4]; sw * sh];
        tmp.par_chunks_exact_mut(sw).zip(px.par_chunks_exact(sw)).for_each(|(out, src)| {
            out.iter_mut().enumerate().for_each(|(x, o)| *o = mix(&|i| src[i], x, sw));
        });
        px.par_chunks_exact_mut(sw).enumerate().for_each(|(y, out)| {
            out.iter_mut().enumerate().for_each(|(x, o)| *o = mix(&|i| tmp[i * sw + x], y, sh));
        });
        Self { w: sw, h: sh, px, origin: [x0 as f32, y0 as f32], factor: f as f32 }
    }

    fn sample(&self, x: f32, y: f32) -> [f32; 3] {
        let u = ((x - self.origin[0]) / self.factor - 0.5).clamp(0.0, (self.w - 1) as f32);
        let v = ((y - self.origin[1]) / self.factor - 0.5).clamp(0.0, (self.h - 1) as f32);
        let (x0, y0) = (u as usize, v as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (fx, fy) = (u - x0 as f32, v - y0 as f32);
        let g = |x: usize, y: usize| self.px[y * self.w + x];
        let (a, b, c, d) = (g(x0, y0), g(x1, y0), g(x0, y1), g(x1, y1));
        std::array::from_fn(|i| {
            let (t, s) = (a[i] + (b[i] - a[i]) * fx, c[i] + (d[i] - c[i]) * fx);
            t + (s - t) * fy
        })
    }
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Blurs what is behind the panel, refracts it at the edge and adds tint,
/// a bright rim and shadow.
#[allow(clippy::too_many_arguments)]
fn glass(screen: &mut [u32], w: usize, clip: Clip, s: f32, rect: Rect, radius: f32, m: Material, alpha: f32) {
    let h = screen.len() / w;
    let grow = |by: f32, c: Clip| {
        [
            c[0].max((rect.min.x * s - by).floor() as i32),
            c[1].max((rect.min.y * s - by).floor() as i32),
            c[2].min((rect.max.x * s + by).ceil() as i32),
            c[3].min((rect.max.y * s + by).ceil() as i32),
        ]
    };
    // On appearing, the material forms gradually: blur, tint, lens and shadow
    // grow. Blending opacities would let the sharp photo show underneath.
    let m = Material { tint: m.tint, density: m.density * alpha, blur: m.blur * alpha, rim: m.rim * alpha, shadow: m.shadow * alpha };
    let blur = (m.blur * s).max(1.0);
    let area = grow(if m.shadow > 0.0 { 28.0 * s } else { 1.0 }, clip);
    let zone = grow(blur * 1.6 + 24.0 * s, [0, 0, w as i32, h as i32]);
    if area[0] >= area[2] || area[1] >= area[3] || zone[0] >= zone[2] || zone[1] >= zone[3] {
        return;
    }
    let back = Backdrop::capture(screen, w, zone, blur);
    let half = [rect.width() * 0.5 * s, rect.height() * 0.5 * s];
    let center = rect.center() * s;
    let r = (radius * s).min(half[0]).min(half[1]);
    let tint = m.tint.to_array().map(|c| c as f32 / 255.0);
    let bevel = 12.0 * s;
    let rows = area[1] as usize * w..area[3] as usize * w;
    screen[rows].par_chunks_exact_mut(w).enumerate().for_each(|(i, row)| {
        let y = area[1] as f32 + i as f32 + 0.5;
        let py = y - center.y;
        for (x, dst) in (area[0]..area[2]).zip(&mut row[area[0] as usize..area[2] as usize]) {
            let x = x as f32 + 0.5;
            let px = x - center.x;
            let d = sd_round(px, py, half, r);
            let cover = (0.5 - d).clamp(0.0, 1.0);
            let mut shadow = 0.0;
            if cover < 1.0 && m.shadow > 0.0 {
                let ds = sd_round(px, py - 4.0 * s, half, r);
                shadow = (1.0 - smoothstep(-6.0 * s, 20.0 * s, ds)).powi(2) * m.shadow * (1.0 - cover);
            }
            let mut col = [0f32; 3];
            if cover > 0.0 {
                // The edge behaves like a convex lens.
                let k = (1.0 + d / bevel).clamp(0.0, 1.0);
                let (mut n, mut lens) = ([0f32; 2], 0.0);
                if k > 0.0 {
                    let gx = sd_round(px + 1.0, py, half, r) - sd_round(px - 1.0, py, half, r);
                    let gy = sd_round(px, py + 1.0, half, r) - sd_round(px, py - 1.0, half, r);
                    let len = gx.hypot(gy);
                    if len > 1e-4 {
                        n = [gx / len, gy / len];
                    }
                    lens = k * k * bevel * 1.6 * alpha;
                }
                let bg = back.sample(x - n[0] * lens, y - n[1] * lens);
                let luma = bg[0] * 0.2126 + bg[1] * 0.7152 + bg[2] * 0.0722;
                let mut light = 0.0;
                if k > 0.0 {
                    // Bright rim: stronger where the light hits.
                    let line = smoothstep(-1.6 * s, -0.5 * s, d);
                    let facing = (n[0] * -0.5524 + n[1] * -0.8336).abs().powf(1.5);
                    light = line * m.rim * (0.35 + 0.65 * facing) + k * k * m.rim * 0.12;
                }
                for i in 0..3 {
                    let c = (luma + (bg[i] - luma) * (1.0 + 0.45 * alpha)).clamp(0.0, 1.0);
                    col[i] = (c + (tint[i] - c) * m.density + light).clamp(0.0, 1.0);
                }
            }
            let a = cover + shadow;
            if a > 0.0 {
                let k = cover * 255.0;
                *dst = over(*dst, quantize([col[0] * k, col[1] * k, col[2] * k, a * 255.0]));
            }
        }
    });
}

fn round_corners(screen: &mut [u32], w: usize, radius: f32) {
    let h = screen.len() / w;
    let r = (radius.ceil() as usize).min(w / 2).min(h / 2);
    let half = [w as f32 / 2.0, h as f32 / 2.0];
    for y in (0..r).chain(h - r..h) {
        for x in (0..r).chain(w - r..w) {
            let d = sd_round(x as f32 + 0.5 - half[0], y as f32 + 0.5 - half[1], half, radius);
            let k = ((0.5 - d).clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
            let c = &mut screen[y * w + x];
            *c = u32::from_be_bytes(c.to_be_bytes().map(|v| ((v as u32 * k + 127) / 255) as u8));
        }
    }
}

// ── Scene ───────────────────────────────────────────────────────────────

enum Item<'a> {
    Mesh(Vec<Tri<'a>>),
    Picture(Picture<'a>),
}

#[derive(Default)]
pub struct Renderer {
    textures: HashMap<TextureId, Texture>,
}

impl Renderer {
    /// Applies new or changed textures. Unneeded ones are removed with `free`.
    pub fn update(&mut self, delta: &mut TexturesDelta) {
        for (id, changes) in delta.set.drain() {
            for d in changes {
                let ImageData::Color(img) = d.image;
                match (d.pos, self.textures.get_mut(&id)) {
                    (Some([x, y]), Some(t)) => {
                        let dst = Arc::make_mut(&mut t.img);
                        let (stride, w) = (dst.width(), img.width());
                        for (i, row) in img.pixels().chunks_exact(w).enumerate() {
                            let at = (y + i) * stride + x;
                            dst.pixels_mut()[at..at + w].copy_from_slice(row);
                        }
                    }
                    _ => {
                        let nearest = d.options.magnification == TextureFilter::Nearest;
                        self.textures.insert(id, Texture { img, nearest });
                    }
                }
            }
        }
    }

    pub fn free(&mut self, delta: &mut TexturesDelta) {
        for id in delta.free.drain() {
            self.textures.remove(&id);
        }
    }

    fn mesh<'a>(&'a self, mesh: &Mesh, ppp: f32, clip: Clip) -> Option<Item<'a>> {
        let tex = self.textures.get(&mesh.texture_id)?;
        let v = |i: u32| &mesh.vertices[i as usize];
        let tris: Vec<_> = mesh
            .indices
            .chunks_exact(3)
            .filter_map(|t| triangle([v(t[0]), v(t[1]), v(t[2])], ppp, clip, tex))
            .collect();
        (!tris.is_empty()).then_some(Item::Mesh(tris))
    }

    /// Paints the whole scene into `screen`, `w` pixels wide.
    pub fn paint(&self, screen: &mut [u32], w: usize, ppp: f32, scene: &[ClippedPrimitive]) {
        let h = screen.len() / w;
        screen.fill(0);
        // What does not read the screen is batched and painted at once in bands.
        let mut batch: Vec<Item<'_>> = Vec::new();
        for p in scene {
            let c = p.clip_rect * ppp;
            let clip = [
                (c.min.x.round() as i32).max(0),
                (c.min.y.round() as i32).max(0),
                (c.max.x.round() as i32).min(w as i32),
                (c.max.y.round() as i32).min(h as i32),
            ];
            if clip[0] >= clip[2] || clip[1] >= clip[3] {
                continue;
            }
            match &p.primitive {
                Primitive::Mesh(m) => batch.extend(self.mesh(m, ppp, clip)),
                Primitive::Callback(cb) => match cb.callback.downcast_ref::<Custom>() {
                    Some(Custom::Image { img, frame, at }) => {
                        batch.extend(picture(img, *frame, *at, ppp, clip).map(Item::Picture));
                    }
                    Some(Custom::Glass { rect, radius, material, alpha }) => {
                        flush(&mut batch, screen, w);
                        glass(screen, w, clip, ppp, *rect, *radius, *material, *alpha);
                    }
                    Some(Custom::Round { radius }) => {
                        flush(&mut batch, screen, w);
                        round_corners(screen, w, radius * ppp);
                    }
                    None => {}
                },
                // Only useful for embedded viewports, not used here.
                _ => {}
            }
        }
        flush(&mut batch, screen, w);
        for p in scene {
            if let Primitive::Callback(cb) = &p.primitive
                && let Some(Custom::Image { img, .. }) = cb.callback.downcast_ref()
            {
                img.forget_pages();
            }
        }
    }
}

fn flush(batch: &mut Vec<Item<'_>>, screen: &mut [u32], w: usize) {
    if batch.is_empty() {
        return;
    }
    screen.par_chunks_mut(w * BAND).enumerate().for_each(|(i, band)| {
        let y0 = (i * BAND) as i32;
        for item in batch.iter() {
            match item {
                Item::Mesh(tris) => tris.iter().for_each(|t| t.draw(band, w, y0)),
                Item::Picture(p) => p.draw(band, w, y0),
            }
        }
    });
    batch.clear();
}

/// Copy of the screen for captures.
pub fn screenshot(screen: &[u32], w: usize) -> ColorImage {
    let px = screen
        .iter()
        .map(|c| {
            let [a, r, g, b] = c.to_be_bytes();
            Color32::from_rgba_premultiplied(r, g, b, a)
        })
        .collect();
    ColorImage::new([w, screen.len() / w], px)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{epaint::WHITE_UV, pos2, vec2};

    fn white() -> Texture {
        Texture { img: Arc::new(ColorImage::filled([1, 1], Color32::WHITE)), nearest: false }
    }

    #[test]
    fn shared_edges_paint_once() {
        // Two translucent triangles sharing a diagonal: no double or empty pixel.
        let tex = white();
        let color = Color32::from_rgba_premultiplied(100, 0, 0, 100);
        let v = [(3.3, 2.1), (40.7, 5.9), (44.2, 37.5), (1.6, 33.3)]
            .map(|(x, y)| Vertex { pos: pos2(x, y), uv: WHITE_UV, color });
        let mut px = vec![0xff00_0000u32; 50 * 50];
        for t in [[0, 1, 2], [0, 2, 3]] {
            triangle(t.map(|i: usize| &v[i]), 1.0, [0, 0, 50, 50], &tex).unwrap().draw(&mut px, 50, 0);
        }
        let mut seen: Vec<u32> = px.clone();
        seen.sort();
        seen.dedup();
        assert_eq!(seen, [0xff00_0000, 0xff64_0000]);
        assert_eq!(px[20 * 50 + 20], 0xff64_0000);
    }

    #[test]
    fn blending_is_exact_at_the_ends() {
        assert_eq!(over(0xff12_3456, 0), 0xff12_3456);
        assert_eq!(over(0xff12_3456, 0xffab_cdef), 0xffab_cdef);
        assert_eq!(over(0xffff_ffff, 0x8080_8080), 0xffff_ffff);
        assert_eq!(over(0xffff_ffff, 0x0020_2020), 0xffff_ffff);
    }

    #[test]
    fn images_at_100_percent_are_untouched_in_any_quarter_turn() {
        let (w, h) = (37usize, 21usize);
        let px: Vec<u8> = (0..w * h * 3).map(|i| (i * 7 % 251) as u8).collect();
        let img = Decoded {
            width: w as u32,
            height: h as u32,
            content: Content::Still(vec![Level { w, h, channels: 3, px: px.clone().into() }]),
            format: String::new(),
            vector: false,
        };
        let get = |x: usize, y: usize| texel::<3>(&px, y * w + x);
        for q in 0..4usize {
            let (ow, oh) = if q % 2 == 1 { (h, w) } else { (w, h) };
            let at = Placement {
                center: pos2(ow as f32 / 2.0, oh as f32 / 2.0),
                size: vec2(w as f32, h as f32),
                angle: q as f32 * std::f32::consts::FRAC_PI_2,
                flip: [false; 2],
            };
            let mut out = vec![0; ow * oh];
            picture(&img, 0, at, 1.0, [0, 0, ow as i32, oh as i32]).unwrap().draw(&mut out, ow, 0);
            for y in 0..oh {
                for x in 0..ow {
                    let want = match q {
                        0 => get(x, y),
                        1 => get(y, h - 1 - x),
                        2 => get(w - 1 - x, h - 1 - y),
                        _ => get(w - 1 - y, x),
                    };
                    assert_eq!(out[y * ow + x], want, "turn {q}, pixel {x},{y}");
                }
            }
        }
    }
}
