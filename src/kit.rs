//! Theme and controls: buttons, menus and panels with a glass look.

use crate::glass::{Glass, Material};
use crate::icons::{Icon, Icons};
use egui::{
    self, Align2, Color32, CornerRadius, FontFamily, FontId, Id, Key, Painter, Pos2, Rect, Response, Role, Sense, Stroke,
    StrokeKind, Ui, Vec2, WidgetInfo, pos2, vec2,
};

#[derive(Clone, Copy, PartialEq)]
pub struct Theme {
    pub dark: bool,
    /// From light (0) to dark (1); in between during the fade.
    pub shade: f32,
    pub canvas: Color32,
    pub text: Color32,
    pub secondary: Color32,
    pub accent: Color32,
    pub danger: Color32,
    pub hairline: Color32,
    /// Fill of the controls on hover; doubled when pressed.
    pub fill: Color32,
}

impl Theme {
    pub fn new(dark: bool) -> Self {
        let c = Color32::from_rgb;
        let a = Color32::from_rgba_unmultiplied;
        if dark {
            Self {
                dark,
                shade: 1.0,
                canvas: c(28, 28, 30),
                text: c(245, 245, 247),
                secondary: a(235, 235, 245, 168),
                accent: c(10, 132, 255),
                danger: c(255, 105, 97),
                hairline: a(255, 255, 255, 26),
                fill: a(255, 255, 255, 30),
            }
        } else {
            Self {
                dark,
                shade: 0.0,
                canvas: c(242, 242, 245),
                text: c(29, 29, 31),
                secondary: a(40, 40, 46, 184),
                accent: c(0, 106, 230),
                danger: c(201, 26, 20),
                hairline: a(0, 0, 0, 28),
                fill: a(0, 0, 0, 22),
            }
        }
    }

    /// In-between theme of the fade; `dark` is the target theme.
    pub fn mix(shade: f32, dark: bool) -> Self {
        let (a, b) = (Self::new(false), Self::new(true));
        let m = |x: Color32, y: Color32| x.lerp_to_gamma(y, shade);
        // Text crosses the middle quickly: grey on grey cannot be read.
        let quick = ((shade - 0.44) / 0.12).clamp(0.0, 1.0);
        let ink = |x: Color32, y: Color32| x.lerp_to_gamma(y, quick);
        Self {
            dark,
            shade,
            canvas: m(a.canvas, b.canvas),
            text: ink(a.text, b.text),
            secondary: ink(a.secondary, b.secondary),
            accent: m(a.accent, b.accent),
            danger: m(a.danger, b.danger),
            hairline: ink(a.hairline, b.hairline),
            fill: ink(a.fill, b.fill),
        }
    }

    fn pick(&self, light: f32, dark: f32) -> f32 {
        light + (dark - light) * self.shade
    }

    fn material(&self, density: f32, shadow: f32) -> Material {
        let tint = Color32::from_rgb(250, 250, 252).lerp_to_gamma(Color32::from_rgb(44, 45, 52), self.shade);
        Material { tint, density, blur: 22.0, rim: self.pick(0.5, 0.34), shadow }
    }

    /// Floating controls: they let the image through.
    pub fn floating(&self) -> Material {
        self.material(self.pick(0.64, 0.58), 0.22)
    }

    /// Menus and panels with text: denser, so they are always readable.
    pub fn panel(&self) -> Material {
        Material { blur: 34.0, ..self.material(self.pick(0.82, 0.8), 0.34) }
    }

    pub fn bar(&self) -> Material {
        let tint = Color32::from_rgb(248, 248, 250).lerp_to_gamma(Color32::from_rgb(38, 38, 41), self.shade);
        Material { tint, density: 0.78, blur: 34.0, rim: 0.0, shadow: 0.0 }
    }
}

pub fn regular(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}
pub fn medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("medium".into()))
}
pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

pub struct Kit {
    pub theme: Theme,
    pub glass: Glass,
    pub icons: Icons,
    pub calm: bool,
}

/// Truncates the text with an ellipsis in the middle, like Finder.
pub fn elide(painter: &Painter, text: &str, font: &FontId, width: f32) -> String {
    let measure = |s: &str| painter.layout_no_wrap(s.to_owned(), font.clone(), Color32::WHITE).size().x;
    if measure(text) <= width {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let cut = |n: usize| -> String {
        let head = n.div_ceil(2);
        chars[..head].iter().chain(&['…']).chain(&chars[chars.len() - (n - head)..]).collect()
    };
    let (mut lo, mut hi) = (0, chars.len());
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if measure(&cut(mid)) <= width { lo = mid } else { hi = mid - 1 }
    }
    cut(lo)
}

impl Kit {
    pub fn focus_ring(&self, painter: &Painter, r: &Response, radius: f32) {
        if r.has_focus() {
            painter.rect_stroke(
                r.rect.expand(1.0),
                CornerRadius::same(radius as u8),
                Stroke::new(2.5, self.theme.accent),
                StrokeKind::Outside,
            );
        }
    }

    /// Animated state fill: idle, hovered, pressed or active.
    fn state_fill(&self, ui: &Ui, r: &Response, active: bool, idle: f32) -> Color32 {
        let hover = ui.ctx().animate_bool_with_time(r.id.with("h"), r.hovered() || active, 0.12);
        let press = if r.is_pointer_button_down_on() { 1.8 } else { 1.0 };
        self.theme.fill.gamma_multiply((idle + hover * (1.0 - idle)) * press)
    }

    #[allow(clippy::too_many_arguments)]
    fn button_core(
        &mut self,
        ui: &Ui,
        rect: Rect,
        icon: Icon,
        size: f32,
        label: &str,
        enabled: bool,
        active: bool,
        idle: f32,
        radius: f32,
        hint: bool,
    ) -> Response {
        let sense = if enabled { Sense::click() } else { Sense::hover() };
        let r = ui.interact(rect, ui.scope_id().with(label), sense);
        r.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
        let p = ui.painter();
        if enabled {
            let fill = self.state_fill(ui, &r, active, idle);
            p.rect_filled(rect, CornerRadius::same(radius as u8), fill);
        }
        let color = if active { self.theme.accent } else { self.theme.text };
        self.icons.paint(p, icon, rect.center(), size, color.gamma_multiply(if enabled { 1.0 } else { 0.32 }));
        self.focus_ring(p, &r, radius);
        if hint && enabled { r.on_hover_text(label) } else { r }
    }

    /// Square toolbar button.
    pub fn icon_button(&mut self, ui: &Ui, center: Pos2, icon: Icon, label: &str, active: bool) -> Response {
        self.button_core(ui, Rect::from_center_size(center, Vec2::splat(34.0)), icon, 19.0, label, true, active, 0.0, 9.0, true)
    }

    /// Round window button, always with a background.
    pub fn window_button(&mut self, ui: &Ui, center: Pos2, icon: Icon, label: &str) -> Response {
        self.button_core(ui, Rect::from_center_size(center, Vec2::splat(24.0)), icon, 17.0, label, true, false, 0.55, 12.0, false)
    }

    /// Segment of a glass capsule.
    #[allow(clippy::too_many_arguments)]
    pub fn pill_button(&mut self, ui: &Ui, rect: Rect, icon: Icon, size: f32, label: &str, enabled: bool, active: bool) -> Response {
        let r = rect.height() / 2.0 - 4.0;
        self.button_core(ui, rect.shrink(4.0), icon, size, label, enabled, active, 0.0, r, true)
    }

    pub fn text_button(&mut self, ui: &Ui, rect: Rect, label: &str, primary: bool, enabled: bool) -> Response {
        let r = ui.interact(rect, ui.scope_id().with(label), if enabled { Sense::click() } else { Sense::hover() });
        r.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
        let p = ui.painter();
        let radius = rect.height() / 2.0;
        let k = if enabled { 1.0 } else { 0.4 };
        if primary {
            let press = if r.is_pointer_button_down_on() { 0.8 } else if r.hovered() { 0.92 } else { 1.0 };
            p.rect_filled(rect, CornerRadius::same(radius as u8), self.theme.accent.gamma_multiply(press * k));
        } else {
            p.rect_filled(rect, CornerRadius::same(radius as u8), self.state_fill(ui, &r, false, 0.6));
        }
        let color = if primary { Color32::WHITE } else { self.theme.text };
        p.text(rect.center(), Align2::CENTER_CENTER, label, medium(13.0), color.gamma_multiply(k));
        self.focus_ring(p, &r, radius);
        r
    }

    /// Switch. Returns `true` when pressed.
    pub fn switch(&mut self, ui: &Ui, rect: Rect, label: &str, on: bool) -> bool {
        let r = ui.interact(rect, ui.scope_id().with(("switch", label)), Sense::click());
        r.widget_info(|| WidgetInfo::selected(Role::Switch, true, on, label));
        let time = if self.calm { 0.0 } else { 0.16 };
        let t = ui.ctx().animate_bool_with_time(r.id.with("on"), on, time);
        let p = ui.painter();
        let radius = rect.height() / 2.0;
        let corner = CornerRadius::same(radius as u8);
        p.rect_filled(rect, corner, self.theme.fill.gamma_multiply(1.9));
        p.rect_filled(rect, corner, self.theme.accent.gamma_multiply(t));
        let x = rect.min.x + radius + (rect.width() - radius * 2.0) * t;
        p.circle(pos2(x, rect.center().y), radius - 2.5, Color32::WHITE, Stroke::new(0.5, Color32::from_black_alpha(40)));
        self.focus_ring(p, &r, radius);
        r.clicked()
    }

    /// Selector of one option among several: the pill slides to the chosen one
    /// on a spring. Returns the pressed one.
    pub fn segments(&mut self, ui: &Ui, id: &str, track: Rect, cells: &[(&str, f32)], on: Option<usize>) -> Option<usize> {
        let ctx = ui.ctx();
        let th = self.theme;
        let id = ui.scope_id().with(("segments", id));
        let mut x = track.min.x;
        let rects: Vec<Rect> = cells
            .iter()
            .map(|(_, w)| {
                let r = Rect::from_min_size(pos2(x, track.min.y), vec2(*w, track.height()));
                x += w;
                r
            })
            .collect();

        let mut thumb = None;
        if let Some(goal) = on.map(|i| rects[i]) {
            let pass = ctx.cumulative_pass_nr();
            let goal = [goal.min.x - track.min.x, goal.width()];
            let mut s = ctx
                .data(|d| d.get_temp::<Thumb>(id))
                .filter(|s| pass - s.pass <= 1 && !self.calm)
                .unwrap_or(Thumb { at: goal, speed: [0.0; 2], pass });
            if s.step(goal, ctx.input(|i| i.stable_dt)) {
                ctx.request_repaint();
            }
            s.pass = pass;
            ctx.data_mut(|d| d.insert_temp(id, s));
            // It stretches a little with speed, like a droplet.
            let stretch = (s.speed[0].abs() * 0.012).min(9.0);
            let r = Rect::from_min_size(pos2(track.min.x + s.at[0], track.min.y), vec2(s.at[1], track.height()));
            let r = r.expand2(vec2(stretch * 0.5, -stretch * 0.12)).intersect(track);
            let corner = CornerRadius::same((r.height() / 2.0) as u8);
            let p = ui.painter();
            let drop = Color32::from_black_alpha(56);
            p.add(egui::Shadow { offset: [0, 2], blur: 7, spread: 0, color: drop }.as_shape(r, corner));
            p.rect_filled(r, corner, Color32::WHITE.lerp_to_gamma(Color32::from_rgb(104, 105, 112), th.shade));
            thumb = Some(r);
        }

        let mut clicked = None;
        for (i, (rect, (label, _))) in rects.into_iter().zip(cells).enumerate() {
            let r = ui.interact(rect, id.with(label), Sense::click());
            r.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, on == Some(i), *label));
            // Text lights up as the pill covers it.
            let k = thumb.map_or(0.0, |t| (t.intersect(rect).width() / rect.width()).clamp(0.0, 1.0));
            let k = if r.hovered() { k.max(0.7) } else { k };
            let color = th.secondary.lerp_to_gamma(th.text, k);
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, *label, medium(13.0), color);
            self.focus_ring(ui.painter(), &r, rect.height() / 2.0);
            if r.clicked() {
                clicked = Some(i);
            }
        }
        clicked
    }
}

/// Selector pill: position and width driven by a spring.
#[derive(Clone, Copy)]
struct Thumb {
    at: [f32; 2],
    speed: [f32; 2],
    pass: u64,
}

impl Thumb {
    /// Moves towards `goal`. Returns `true` while still moving.
    fn step(&mut self, goal: [f32; 2], dt: f32) -> bool {
        const STIFFNESS: f32 = 420.0;
        const DAMPING: f32 = 32.0;
        let n = 4;
        let dt = dt.min(1.0 / 30.0) / n as f32;
        for _ in 0..n {
            for i in 0..2 {
                self.speed[i] += ((goal[i] - self.at[i]) * STIFFNESS - self.speed[i] * DAMPING) * dt;
                self.at[i] += self.speed[i] * dt;
            }
        }
        let still = (0..2).all(|i| (goal[i] - self.at[i]).abs() < 0.1 && self.speed[i].abs() < 4.0);
        if still {
            self.at = goal;
            self.speed = [0.0; 2];
        }
        !still
    }
}

pub enum Entry<A> {
    Item { icon: Icon, label: &'static str, keys: &'static str, action: A, enabled: bool, danger: bool, checked: bool },
    Separator,
}

impl<A> Entry<A> {
    pub fn new(icon: Icon, label: &'static str, keys: &'static str, action: A) -> Self {
        Entry::Item { icon, label, keys, action, enabled: true, danger: false, checked: false }
    }
    pub fn enabled(mut self, on: bool) -> Self {
        if let Entry::Item { enabled, .. } = &mut self {
            *enabled = on;
        }
        self
    }
    pub fn danger(mut self) -> Self {
        if let Entry::Item { danger, .. } = &mut self {
            *danger = true;
        }
        self
    }
    pub fn checked(mut self, on: bool) -> Self {
        if let Entry::Item { checked, .. } = &mut self {
            *checked = on;
        }
        self
    }
    fn height(&self) -> f32 {
        if matches!(self, Entry::Separator) { 11.0 } else { 30.0 }
    }
}

pub const MENU_WIDTH: f32 = 278.0;
const PAD: f32 = 7.0;

pub enum MenuResult<A> {
    Open,
    Dismissed,
    Chosen(A),
}

impl Kit {
    /// Glass menu. `pivot` is the menu corner that touches `anchor`.
    /// `cursor` is the row highlighted with the keyboard.
    pub fn menu<A: Copy>(
        &mut self,
        ctx: &egui::Context,
        anchor: Pos2,
        pivot: Align2,
        age: f32,
        cursor: &mut Option<usize>,
        entries: &[Entry<A>],
    ) -> MenuResult<A> {
        let height = entries.iter().map(Entry::height).sum::<f32>() + PAD * 2.0;
        let screen = ctx.content_rect().shrink(8.0);
        let mut rect = pivot.anchor_size(anchor, vec2(MENU_WIDTH, height));
        let fix = (screen.min - rect.min).max(Vec2::ZERO) - (rect.max - screen.max).max(Vec2::ZERO);
        rect = rect.translate(vec2(fix.x, if height > screen.height() { screen.min.y - rect.min.y } else { fix.y }));

        let t = if self.calm { 1.0 } else { (age / 0.16).clamp(0.0, 1.0) };
        let ease = 1.0 - (1.0 - t).powi(3);
        if t < 1.0 {
            ctx.request_repaint();
        }

        // Keyboard: arrows to move, Enter to choose.
        let selectable: Vec<usize> = entries
            .iter()
            .enumerate()
            .filter(|(_, e)| matches!(e, Entry::Item { enabled: true, .. }))
            .map(|(i, _)| i)
            .collect();
        let (mut step, mut enter, mut esc) = (0i32, false, false);
        ctx.input_mut(|i| {
            use egui::Modifiers as M;
            step += i32::from(i.consume_key(M::NONE, Key::ArrowDown)) - i32::from(i.consume_key(M::NONE, Key::ArrowUp));
            enter = i.consume_key(M::NONE, Key::Enter);
            esc = i.consume_key(M::NONE, Key::Escape);
        });
        if step != 0 && !selectable.is_empty() {
            let n = selectable.len() as i32;
            let at = cursor.and_then(|c| selectable.iter().position(|&i| i == c)).map(|p| p as i32);
            let next = at.map_or(if step > 0 { 0 } else { n - 1 }, |p| (p + step).rem_euclid(n));
            *cursor = Some(selectable[next as usize]);
        }

        let mut result = if esc { MenuResult::Dismissed } else { MenuResult::Open };
        egui::Area::new(Id::unique("menu"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos2(0.0, 0.0))
            .constrain(false)
            .fade_in(false)
            .show(ctx, |ui| {
                // Any click outside closes it and does not reach the image.
                let full = ctx.content_rect();
                ui.set_clip_rect(full);
                let back = ui.interact(full, Id::unique("menu-back"), Sense::click_and_drag());
                if back.clicked() || back.secondary_clicked() || back.drag_started() {
                    result = MenuResult::Dismissed;
                }
                ui.interact(rect, Id::unique("menu-body"), Sense::click());
                ui.set_opacity(ease);
                self.glass.panel(ui.painter(), rect, 16.0, self.theme.panel());
                let moved = ctx.input(|i| i.pointer.is_moving());
                let mut y = rect.min.y + PAD;
                for (i, e) in entries.iter().enumerate() {
                    let row = Rect::from_min_size(pos2(rect.min.x + PAD, y), vec2(rect.width() - PAD * 2.0, e.height()));
                    y += e.height();
                    let Entry::Item { icon, label, keys, action, enabled, danger, checked } = e else {
                        ui.painter().hline(row.shrink(9.0).x_range(), row.center().y, Stroke::new(1.0, self.theme.hairline));
                        continue;
                    };
                    let r = ui.interact(row, Id::unique(("menu-item", i)), if *enabled { Sense::click() } else { Sense::hover() });
                    r.widget_info(|| WidgetInfo::labeled(Role::Button, *enabled, *label));
                    if r.hovered() && moved {
                        *cursor = enabled.then_some(i);
                    }
                    let hot = *cursor == Some(i) && *enabled;
                    let p = ui.painter();
                    if hot {
                        p.rect_filled(row, CornerRadius::same(9), self.theme.accent);
                    }
                    let k = if *enabled { 1.0 } else { 0.38 };
                    let color = match (hot, danger) {
                        (true, _) => Color32::WHITE,
                        (_, true) => self.theme.danger,
                        _ => self.theme.text,
                    }
                    .gamma_multiply(k);
                    self.icons.paint(p, if *checked { Icon::Check } else { *icon }, pos2(row.min.x + 18.0, row.center().y), 17.0, color);
                    p.text(pos2(row.min.x + 36.0, row.center().y), Align2::LEFT_CENTER, *label, regular(13.0), color);
                    let sub = if hot { Color32::from_white_alpha(215) } else { self.theme.secondary.gamma_multiply(k) };
                    p.text(pos2(row.max.x - 10.0, row.center().y), Align2::RIGHT_CENTER, *keys, regular(12.0), sub);
                    if r.clicked() || (hot && enter) {
                        result = MenuResult::Chosen(*action);
                    }
                }
            });
        result
    }
}
