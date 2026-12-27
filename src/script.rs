//! Scripted driving for visual tests (`--features uitest`).
//!
//! `PANE_VIEWER_SCRIPT` points to a file with one command per line:
//! `wait ms`, `move x y`, `down x y`, `up x y`, `click x y`, `rclick x y`,
//! `wheel dy`, `swipe dx dy`, `key Name [ctrl|shift|alt]…`, `size w h`,
//! `max`, `rec prefix n`, `theme dark|light`, `shot file.png`, `quit`.

use egui::{
    Context, Event, Key, Modifiers, MouseWheelSource, MouseWheelUnit, PointerButton, Pos2, RawInput, TouchPhase,
    ViewportCommand, pos2, vec2,
};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

pub struct Script {
    lines: VecDeque<String>,
    until: Instant,
    pointer: Pos2,
    pending_up: Option<(Pos2, PointerButton)>,
    pub theme: Option<bool>,
    record: Option<(String, usize, usize)>,
}

impl Script {
    pub fn from_env() -> Option<Self> {
        let text = std::fs::read_to_string(std::env::var_os("PANE_VIEWER_SCRIPT")?).ok()?;
        Some(Self {
            lines: text.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect(),
            until: Instant::now(),
            pointer: pos2(0.0, 0.0),
            pending_up: None,
            theme: None,
            record: None,
        })
    }

    pub fn feed(&mut self, ctx: &Context, raw: &mut RawInput) {
        ctx.request_repaint();
        // The real pointer must not interfere.
        raw.events.retain(|e| !matches!(e, Event::PointerMoved(_) | Event::PointerGone | Event::MouseMoved(_)));
        if let Some((prefix, i, n)) = &mut self.record {
            let path = format!("{prefix}{i:02}.png");
            ctx.request_screenshot(move |img| save(&path, &img));
            *i += 1;
            if i == n {
                self.record = None;
            }
        }
        let button = |pos, button, pressed| Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE };
        if let Some((p, b)) = self.pending_up.take() {
            raw.events.push(button(p, b, false));
            return;
        }
        if Instant::now() < self.until {
            return;
        }
        let Some(line) = self.lines.pop_front() else { return };
        let w: Vec<&str> = line.split_whitespace().collect();
        let n = |i: usize| w.get(i).and_then(|s| s.parse::<f32>().ok()).unwrap_or(0.0);
        let wheel = |unit, delta, source| Event::MouseWheel {
            unit,
            delta,
            phase: TouchPhase::Move,
            source,
            modifiers: Modifiers::NONE,
        };
        match w[0] {
            "wait" => self.until = Instant::now() + Duration::from_millis(n(1) as u64),
            "move" | "down" | "up" | "click" | "rclick" => {
                let p = pos2(n(1), n(2));
                self.pointer = p;
                raw.events.push(Event::PointerMoved(p));
                match w[0] {
                    "down" => raw.events.push(button(p, PointerButton::Primary, true)),
                    "up" => raw.events.push(button(p, PointerButton::Primary, false)),
                    "click" | "rclick" => {
                        let b = if w[0] == "click" { PointerButton::Primary } else { PointerButton::Secondary };
                        raw.events.push(button(p, b, true));
                        self.pending_up = Some((p, b));
                    }
                    _ => {}
                }
            }
            "wheel" => raw.events.push(wheel(MouseWheelUnit::Line, vec2(0.0, n(1)), MouseWheelSource::Unknown)),
            "swipe" => raw.events.push(wheel(MouseWheelUnit::Point, vec2(n(1), n(2)), MouseWheelSource::Unknown)),
            "key" => {
                let mut m = Modifiers::NONE;
                for k in &w[2..] {
                    match *k {
                        "ctrl" => m = m | Modifiers::CTRL | Modifiers::COMMAND,
                        "shift" => m = m | Modifiers::SHIFT,
                        _ => m = m | Modifiers::ALT,
                    }
                }
                raw.events.push(Event::ModifiersChanged(m));
                if let Some(key) = Key::from_name(w[1]) {
                    for pressed in [true, false] {
                        raw.events.push(Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: m });
                    }
                }
                raw.events.push(Event::ModifiersChanged(Modifiers::NONE));
            }
            "size" => ctx.send_viewport_cmd(ViewportCommand::InnerSize(vec2(n(1), n(2)))),
            "max" => ctx.send_viewport_cmd(ViewportCommand::Maximized(true)),
            "theme" => self.theme = Some(w[1] == "dark"),
            "shot" => {
                let path = w[1].to_owned();
                ctx.request_screenshot(move |img| save(&path, &img));
                self.until = Instant::now() + Duration::from_millis(150);
            }
            // Records `n` consecutive frames: `rec prefix n`.
            "rec" => self.record = Some((w[1].to_owned(), 0, n(2) as usize)),
            "quit" => ctx.send_viewport_cmd(ViewportCommand::Close),
            other => eprintln!("orden desconocida: {other}"),
        }
    }
}

fn save(path: &str, img: &egui::ColorImage) {
    let raw: Vec<u8> = img.pixels().iter().flat_map(|c| c.to_srgba_unmultiplied()).collect();
    let r = image::save_buffer(path, &raw, img.width() as u32, img.height() as u32, image::ColorType::Rgba8);
    println!("shot {path}: {r:?}");
}
