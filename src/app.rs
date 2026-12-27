//! Application state and window composition.

use crate::edit::{self, Edit};
use crate::folder::{self, Change, Folder};
use crate::glass::Glass;
use crate::i18n::t;
use crate::icons::{Icon, Icons};
use crate::kit::{Entry, Kit, MenuResult, Theme, elide, medium, regular, semibold};
use crate::meta::{self, Info};
use crate::desktop::{self, Appearance};
use crate::store::{Slot, Store};
use crate::raster::{self, Placement};
use crate::view::{MAX_SCALE, Space, View, fit_scale};
use crate::decode::Content;
use egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, Event, Id, Key, Modifiers, MouseWheelSource, MouseWheelUnit, Pos2,
    Rect, ResizeDirection, Sense, Stroke, StrokeKind, Ui, Vec2, ViewportCommand, pos2, vec2,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

pub const HEADER: f32 = 46.0;
pub const RADIUS: f32 = 13.0;
const MARGIN: f32 = 18.0;
const PILL: f32 = 42.0;
const STRIP: f32 = 60.0;
const ZOOM_W: f32 = 82.0;
/// How much the zoom capsule grows when showing − and +.
const ZOOM_EXTRA: f32 = 80.0;
const INFO_W: f32 = 292.0;
const PAGE_GAP: f32 = 24.0;
const SLIDE_SECONDS: f32 = 4.0;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq)]
enum Look {
    System,
    Light,
    Dark,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Prefs {
    theme: Look,
    glass: bool,
    filmstrip: bool,
    info: bool,
    /// Last theme seen on the system: avoids a flash at startup.
    dark: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self { theme: Look::System, glass: true, filmstrip: false, info: false, dark: true }
    }
}

impl Prefs {
    fn is_dark(&self) -> bool {
        match self.theme {
            Look::System => self.dark,
            Look::Light => false,
            Look::Dark => true,
        }
    }
    fn path() -> Option<PathBuf> {
        Some(desktop::config_dir()?.join("prefs.json"))
    }
    fn load() -> Self {
        Self::path()
            // Before being called Pane Viewer, they were stored under "rustpics".
            .and_then(|p| std::fs::read(&p).ok().or_else(|| std::fs::read(p.parent()?.with_file_name("rustpics").join("prefs.json")).ok()))
            .and_then(|d| serde_json::from_slice(&d).ok())
            .unwrap_or_default()
    }
    fn save(&self) {
        if let Some(p) = Self::path() {
            _ = p.parent().map(std::fs::create_dir_all);
            _ = serde_json::to_vec_pretty(self).map(|d| std::fs::write(p, d));
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Action {
    Open,
    NewWindow,
    OpenWith,
    ShowInFiles,
    Copy,
    Paste,
    Wallpaper,
    Print,
    Trash,
    Rotate(i32),
    ZoomIn,
    ZoomOut,
    Fit,
    Zoom(f32),
    Slideshow,
    Filmstrip,
    Info,
    Edit,
    Preferences,
    Shortcuts,
    About,
    Fullscreen,
    Go(isize),
    First,
    Last,
    Menu,
    TogglePlay,
    Escape,
    Close,
    Save,
    SaveCopy,
}

enum Undo {
    Trash(PathBuf),
    Overwrite(PathBuf, Vec<u8>),
}

struct Toast {
    text: String,
    undo: Option<Undo>,
    born: Instant,
    secs: f32,
}

enum Msg {
    Opened(Vec<PathBuf>),
    Listing { dir: PathBuf, files: Vec<PathBuf>, focus: Option<PathBuf> },
    Disk(Change),
    Info(PathBuf, Info),
    Look(Appearance),
    Toast(String, Option<Undo>),
    TrashFailed(String),
    CopyTarget(PathBuf),
    Saved(PathBuf, Option<Vec<u8>>),
    SaveFailed(String),
}

#[derive(Clone)]
struct Mailer {
    tx: Sender<Msg>,
    ctx: egui::Context,
}

impl Mailer {
    fn send(&self, m: Msg) {
        _ = self.tx.send(m);
        self.ctx.request_repaint();
    }
    fn failure(&self) -> impl FnOnce(String) + Send + 'static + use<> {
        let me = self.clone();
        move |e| me.send(Msg::Toast(e, None))
    }
}

#[derive(Clone, Copy, PartialEq)]
enum PopupKind {
    Main,
    Context,
    Zoom,
}

struct Popup {
    kind: PopupKind,
    at: Pos2,
    pivot: Align2,
    cursor: Option<usize>,
    opened: Instant,
}

#[derive(Clone, Copy, PartialEq)]
enum Dialog {
    Preferences,
    Shortcuts,
    About,
}

struct Editing {
    path: PathBuf,
    edit: Edit,
    angle: f32,
    /// Distance from the pointer to the handle when the drag started.
    grab: Vec2,
    dragging: bool,
    overwrite: bool,
    saving: bool,
}

#[derive(Default)]
struct Playback {
    uid: u64,
    frame: usize,
    due: Option<Instant>,
    paused: bool,
}

pub struct App {
    kit: Kit,
    store: Store,
    folder: Folder,
    _watcher: Option<notify::RecommendedWatcher>,
    mail: Mailer,
    rx: Receiver<Msg>,
    prefs: Prefs,

    view: View,
    slide: f32,
    swiping: bool,
    last_swipe: Instant,
    playback: Playback,
    zoom_hud: Option<Instant>,
    strip_pos: f32,

    info: Option<(PathBuf, Option<Info>)>,
    popup: Option<Popup>,
    dialog: Option<(Dialog, Instant)>,
    toast: Option<Toast>,
    editing: Option<Editing>,
    slideshow: Option<Instant>,
    /// The slideshow did get to be seen in full screen.
    slideshow_shown: bool,
    /// It was already in full screen before the slideshow.
    was_fullscreen: bool,
    /// − and + controls unfolded next to the magnifier.
    zoom_open: bool,
    fullscreen: bool,
    maximized: bool,
    last_move: Instant,
    title: String,
    listing_due: Option<Instant>,
    #[cfg(feature = "uitest")]
    script: Option<crate::script::Script>,
}

impl App {
    pub fn new(ctx: &egui::Context, paths: Vec<PathBuf>) -> Self {
        let ctx = ctx.clone();
        crate::install_fonts(&ctx);
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let prefs = Prefs::load();
        let (tx, rx) = channel();
        let mail = Mailer { tx, ctx: ctx.clone() };
        let m = mail.clone();
        desktop::follow_appearance(move |a| m.send(Msg::Look(a)));
        let mut app = Self {
            kit: Kit { theme: Theme::new(prefs.is_dark()), glass: Glass { enabled: prefs.glass }, icons: Icons::default(), calm: false },
            store: Store::new(ctx.clone()),
            folder: Folder::default(),
            _watcher: None,
            mail,
            rx,
            prefs,
            view: View::default(),
            slide: 0.0,
            swiping: false,
            last_swipe: Instant::now(),
            playback: Playback::default(),
            zoom_hud: None,
            strip_pos: 0.0,
            info: None,
            popup: None,
            dialog: None,
            toast: None,
            editing: None,
            slideshow: None,
            slideshow_shown: false,
            was_fullscreen: false,
            zoom_open: false,
            fullscreen: false,
            maximized: false,
            last_move: Instant::now(),
            title: String::new(),
            listing_due: None,
            #[cfg(feature = "uitest")]
            script: crate::script::Script::from_env(),
        };
        app.apply_theme(&ctx);
        app.open(paths);
        app
    }

    fn apply_theme(&self, ctx: &egui::Context) {
        let th = Theme::new(self.prefs.is_dark());
        let mut v = if th.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
        v.override_text_color = Some(th.text);
        v.window_fill = if th.dark { Color32::from_rgb(52, 52, 56) } else { Color32::from_rgb(252, 252, 253) };
        v.window_stroke = Stroke::new(1.0, th.hairline);
        v.menu_corner_radius = CornerRadius::same(9);
        v.window_corner_radius = CornerRadius::same(9);
        ctx.set_theme(if th.dark { egui::Theme::Dark } else { egui::Theme::Light });
        ctx.all_styles_mut(|s| {
            s.visuals = v.clone();
            // Plain coverage: egui's default curve makes the letters look bolder.
            s.visuals.text_options.color_transfer_function = egui::epaint::FontColorTransferFunction::Off;
            s.interaction.selectable_labels = false;
            s.interaction.tooltip_delay = 0.6;
        });
    }

    // ── Navigation ──────────────────────────────────────────────────────

    fn open(&mut self, paths: Vec<PathBuf>) {
        let paths: Vec<PathBuf> = paths.into_iter().filter_map(|p| std::path::absolute(p).ok()).collect();
        let Some(first) = paths.first().cloned() else { return };
        self.editing = None;
        self.dialog = None;
        if paths.len() > 1 {
            self.folder = Folder { files: paths.into_iter().filter(|p| p.is_file()).collect(), index: 0, dir: None };
            self._watcher = None;
        } else if first.is_dir() {
            self.folder = Folder { files: Vec::new(), index: 0, dir: Some(first.clone()) };
            self.follow(&first, None);
        } else {
            let dir = first.parent().map(Path::to_owned);
            self.folder = Folder { files: vec![first.clone()], index: 0, dir: dir.clone() };
            if let Some(d) = dir {
                self.follow(&d, Some(first));
            }
        }
        self.strip_pos = 0.0;
        self.arrived();
    }

    /// Lists the directory and watches its changes.
    fn follow(&mut self, dir: &Path, focus: Option<PathBuf>) {
        let m = self.mail.clone();
        self._watcher = folder::watch(dir, move |c| m.send(Msg::Disk(c)));
        self.rescan(focus);
    }

    fn rescan(&self, focus: Option<PathBuf>) {
        if let Some(dir) = self.folder.dir.clone() {
            let m = self.mail.clone();
            std::thread::spawn(move || {
                let files = folder::scan(&dir);
                m.send(Msg::Listing { dir, files, focus });
            });
        }
    }

    /// Prepares everything for the image just reached.
    fn arrived(&mut self) {
        self.view = View::default();
        self.playback = Playback::default();
        self.preload();
        let title = self.current_name().unwrap_or_else(|| "Pane Viewer".into());
        self.mail.ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
        self.title = title;
        self.refresh_info();
        if self.slideshow.is_some() {
            self.slideshow = Some(Instant::now());
        }
    }

    fn preload(&mut self) {
        let near: Vec<PathBuf> = [0, 1, -1].iter().filter_map(|d| self.folder.at(*d)).map(Path::to_owned).collect();
        let refs: Vec<&Path> = near.iter().map(PathBuf::as_path).collect();
        self.store.keep_only(&refs);
        for (i, p) in near.iter().enumerate() {
            self.store.request(p, i == 0);
        }
    }

    fn current(&self) -> Option<PathBuf> {
        self.folder.current().map(Path::to_owned)
    }

    fn current_name(&self) -> Option<String> {
        self.folder.current()?.file_name().map(|n| n.to_string_lossy().into_owned())
    }

    fn go_to(&mut self, index: usize) {
        if index < self.folder.files.len() && index != self.folder.index {
            self.folder.index = index;
            self.slide = 0.0;
            self.arrived();
        }
    }

    fn step_page(&mut self, delta: isize, width: f32) {
        if self.folder.at(delta).is_some() {
            self.folder.index = self.folder.index.wrapping_add_signed(delta);
            self.slide += (width + PAGE_GAP) * delta as f32;
            self.arrived();
        }
    }

    fn refresh_info(&mut self) {
        if !self.prefs.info {
            return;
        }
        let Some(path) = self.current() else {
            self.info = None;
            return;
        };
        // The previous content stays until the new one arrives.
        let old = self.info.take().and_then(|(_, i)| i);
        self.info = Some((path.clone(), old));
        let m = self.mail.clone();
        std::thread::spawn(move || {
            let info = meta::read(&path);
            m.send(Msg::Info(path, info));
        });
    }

    fn toast(&mut self, text: impl Into<String>, undo: Option<Undo>) {
        let secs = if undo.is_some() { 8.0 } else { 3.0 };
        self.toast = Some(Toast { text: text.into(), undo, born: Instant::now(), secs });
    }

    // ── Messages ────────────────────────────────────────────────────────

    fn receive(&mut self, ctx: &egui::Context) {
        self.store.poll();
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Opened(p) => self.open(p),
                Msg::Listing { dir, mut files, focus } => {
                    if self.folder.dir.as_ref() != Some(&dir) {
                        continue;
                    }
                    let want = focus.clone().or_else(|| self.current());
                    // A file opened by hand is kept even if its extension is not an image one.
                    if let Some(w) = &want
                        && w.is_file()
                        && !files.contains(w)
                    {
                        files.push(w.clone());
                        folder::sort(&mut files);
                    }
                    let before = self.current();
                    self.folder.replace(files);
                    if let Some(i) = focus.and_then(|f| self.folder.files.iter().position(|p| *p == f)) {
                        self.folder.index = i;
                    }
                    self.strip_pos = self.folder.index as f32;
                    if self.current() == before { self.preload() } else { self.arrived() }
                }
                Msg::Disk(Change::Listing) => self.listing_due = Some(Instant::now() + Duration::from_millis(200)),
                Msg::Disk(Change::Written(p)) => {
                    self.store.reload(&p);
                    self.listing_due = Some(Instant::now() + Duration::from_millis(200));
                    if self.current().as_deref() == Some(&p) {
                        self.refresh_info();
                    }
                }
                Msg::Info(p, i) => {
                    if self.info.as_ref().is_some_and(|(cur, _)| *cur == p) {
                        self.info = Some((p, Some(i)));
                    }
                }
                Msg::Look(Appearance::Dark(d)) => self.set_dark(ctx, d),
                Msg::Look(Appearance::ReducedMotion(c)) => self.kit.calm = c,
                Msg::Toast(s, u) => self.toast(s, u),
                Msg::TrashFailed(e) => {
                    self.rescan(None);
                    self.toast(e, None);
                }
                Msg::CopyTarget(dest) => self.save(Some(dest)),
                Msg::Saved(p, backup) => {
                    self.editing = None;
                    let same = self.current().as_deref() == Some(&p);
                    self.store.reload(&p);
                    if same {
                        self.view = View::default();
                        self.refresh_info();
                    } else if self.folder.dir.as_deref() == p.parent() {
                        self.rescan(Some(p.clone()));
                    }
                    let undo = backup.map(|b| Undo::Overwrite(p, b));
                    self.toast(t("Cambios guardados", "Changes saved"), undo);
                }
                Msg::SaveFailed(e) => {
                    if let Some(ed) = &mut self.editing {
                        ed.saving = false;
                    }
                    self.toast(e, None);
                }
            }
        }
        if let Some(due) = self.listing_due {
            match due.checked_duration_since(Instant::now()) {
                Some(d) => ctx.request_repaint_after(d),
                None => {
                    self.listing_due = None;
                    self.rescan(None);
                }
            }
        }
    }

    fn set_dark(&mut self, ctx: &egui::Context, dark: bool) {
        if self.prefs.dark != dark {
            self.prefs.dark = dark;
            self.prefs.save();
        }
        self.sync_look(ctx);
    }

    /// Applies the chosen theme and material.
    fn sync_look(&mut self, ctx: &egui::Context) {
        self.kit.glass.enabled = self.prefs.glass;
        if self.kit.theme.dark != self.prefs.is_dark() {
            // Colors arrive with a fade (see `ui`).
            self.kit.theme.dark = self.prefs.is_dark();
            self.apply_theme(ctx);
        }
    }

    // ── Actions ─────────────────────────────────────────────────────────

    fn shortcuts(&self, ctx: &egui::Context, out: &mut Vec<Action>) {
        if self.popup.is_some() {
            return; // The menu handles its own keyboard.
        }
        let focused = ctx.memory(|m| m.focused().is_some());
        const N: Modifiers = Modifiers::NONE;
        const C: Modifiers = Modifiers::COMMAND;
        let cs = Modifiers::COMMAND | Modifiers::SHIFT;
        use Action as A;
        ctx.input_mut(|i| {
            // Shortcuts with more modifiers go first: egui ignores the extra ones.
            let editing = self.editing.is_some();
            let mut on = |m: Modifiers, k: Key, a: Action| {
                if i.consume_key(m, k) {
                    out.push(a);
                }
            };
            on(C, Key::Q, A::Close);
            on(C, Key::W, A::Close);
            on(N, Key::F11, A::Fullscreen);
            on(N, Key::Escape, A::Escape);
            on(cs, Key::R, A::Rotate(-1));
            on(C, Key::R, A::Rotate(1));
            if editing {
                on(cs, Key::S, A::SaveCopy);
                on(C, Key::S, A::Save);
                if !focused {
                    on(N, Key::Enter, A::Save);
                }
                return;
            }
            on(C, Key::O, A::Open);
            on(C, Key::N, A::NewWindow);
            on(C, Key::E, A::Edit);
            on(C, Key::P, A::Print);
            on(C, Key::F8, A::Wallpaper);
            on(C, Key::Comma, A::Preferences);
            on(C, Key::Questionmark, A::Shortcuts);
            on(C, Key::Slash, A::Shortcuts);
            on(N, Key::F1, A::Shortcuts);
            on(N, Key::F5, A::Slideshow);
            on(N, Key::F9, A::Info);
            on(Modifiers::ALT, Key::Enter, A::Info);
            on(N, Key::F10, A::Menu);
            on(N, Key::T, A::Filmstrip);
            on(N, Key::Delete, A::Trash);
            for (k, a) in [
                (Key::Plus, A::ZoomIn),
                (Key::Equals, A::ZoomIn),
                (Key::Minus, A::ZoomOut),
                (Key::Num0, A::Fit),
                (Key::Num1, A::Zoom(1.0)),
                (Key::Num2, A::Zoom(2.0)),
            ] {
                on(C, k, a);
                on(N, k, a);
            }
            if !focused {
                on(N, Key::ArrowLeft, A::Go(-1));
                on(N, Key::ArrowRight, A::Go(1));
                on(N, Key::PageUp, A::Go(-1));
                on(N, Key::PageDown, A::Go(1));
                on(N, Key::Backspace, A::Go(-1));
                on(N, Key::Home, A::First);
                on(N, Key::End, A::Last);
                on(N, Key::Space, A::TogglePlay);
            }
            for e in &i.events {
                match e {
                    Event::Copy => out.push(A::Copy),
                    Event::Paste(_) => out.push(A::Paste),
                    _ => {}
                }
            }
        });
    }

    fn act(&mut self, ctx: &egui::Context, a: Action, space: Option<Space>, width: f32) {
        let fail = self.mail.failure();
        let path = self.current();
        // With a dialog in front, only closing it is handled.
        if self.dialog.is_some() && !matches!(a, Action::Close) {
            self.dialog = None;
            return;
        }
        match a {
            Action::Open => {
                let m = self.mail.clone();
                desktop::open_files(move |p| m.send(Msg::Opened(p)), fail);
            }
            Action::NewWindow => {
                if let Err(e) = std::env::current_exe().and_then(|exe| std::process::Command::new(exe).spawn()) {
                    self.toast(e.to_string(), None);
                }
            }
            Action::OpenWith => _ = path.map(|p| desktop::open_with(p, fail)),
            Action::ShowInFiles => _ = path.map(|p| desktop::show_in_files(p, fail)),
            Action::Print => _ = path.map(|p| desktop::print(p, fail)),
            Action::Wallpaper => _ = path.map(|p| {
                let m = self.mail.clone();
                let done = move || m.send(Msg::Toast(t("Fondo cambiado", "Background changed").into(), None));
                desktop::set_wallpaper(p, done, fail)
            }),
            Action::Copy => {
                if let Some(p) = path.filter(|p| self.store.ready(p).is_some()) {
                    // Always copied at full resolution.
                    let (m, ctx) = (self.mail.clone(), ctx.clone());
                    std::thread::spawn(move || {
                        let res = crate::decode::load(&p, Some(4096)).map(|d| ctx.copy_image(d.to_color_image()));
                        m.send(Msg::Toast(res.err().unwrap_or_else(|| t("Imagen copiada", "Image copied").into()), None));
                    });
                }
            }
            Action::Paste => {
                let paths: Vec<PathBuf> = ctx.input(|i| {
                    i.events
                        .iter()
                        .filter_map(|e| if let Event::Paste(s) = e { Some(s) } else { None })
                        .flat_map(|s| s.lines())
                        .filter_map(desktop::path_from_uri)
                        .filter(|p| p.exists())
                        .collect()
                });
                self.open(paths);
            }
            Action::Trash => {
                if let Some(p) = path {
                    self.folder.remove(&p);
                    self.slide = 0.0;
                    self.arrived();
                    let m = self.mail.clone();
                    std::thread::spawn(move || match desktop::trash(&p) {
                        Ok(()) => m.send(Msg::Toast(
                            t("Movida a la papelera", "Moved to trash").into(),
                            Some(Undo::Trash(p)),
                        )),
                        Err(e) => m.send(Msg::TrashFailed(e)),
                    });
                }
            }
            Action::Rotate(q) => match &mut self.editing {
                Some(e) => e.edit.rotate(q > 0),
                None => self.view.rotate(q),
            },
            Action::ZoomIn | Action::ZoomOut | Action::Fit | Action::Zoom(_) => {
                if let Some(s) = space {
                    match a {
                        Action::ZoomIn => self.view.zoom_by(s, 1.4, Vec2::ZERO),
                        Action::ZoomOut => self.view.zoom_by(s, 1.0 / 1.4, Vec2::ZERO),
                        Action::Zoom(z) => self.view.zoom_to(s, z, Vec2::ZERO),
                        _ => self.view.set_fit(),
                    }
                    self.zoom_hud = Some(Instant::now());
                }
            }
            Action::Slideshow => {
                if self.slideshow.is_some() {
                    self.stop_slideshow(ctx);
                } else if self.folder.files.len() > 1 {
                    self.slideshow = Some(Instant::now());
                    self.slideshow_shown = false;
                    self.was_fullscreen = self.fullscreen;
                    ctx.send_viewport_cmd(ViewportCommand::Fullscreen(true));
                }
            }
            Action::Filmstrip => {
                self.prefs.filmstrip ^= true;
                self.prefs.save();
            }
            Action::Info => {
                self.prefs.info ^= true;
                self.prefs.save();
                self.refresh_info();
            }
            Action::Edit => {
                if let Some(p) = path
                    && let Some(l) = self.store.ready(&p)
                {
                    if l.img.animated() {
                        self.toast(t("Las animaciones no se pueden editar", "Animations can’t be edited"), None);
                        return;
                    }
                    let edit = Edit::new(vec2(l.img.width as f32, l.img.height as f32));
                    let overwrite = edit::can_overwrite(&p);
                    self.stop_slideshow(ctx);
                    self.slide = 0.0;
                    self.editing =
                        Some(Editing { path: p, edit, angle: 0.0, grab: Vec2::ZERO, dragging: false, overwrite, saving: false });
                }
            }
            Action::Preferences => self.dialog = Some((Dialog::Preferences, Instant::now())),
            Action::Shortcuts => self.dialog = Some((Dialog::Shortcuts, Instant::now())),
            Action::About => self.dialog = Some((Dialog::About, Instant::now())),
            Action::Fullscreen if self.slideshow.is_some() => {
                self.was_fullscreen = false;
                self.stop_slideshow(ctx);
            }
            Action::Fullscreen => ctx.send_viewport_cmd(ViewportCommand::Fullscreen(!self.fullscreen)),
            Action::Go(d) => self.step_page(d, width),
            Action::First => self.go_to(0),
            Action::Last => self.go_to(self.folder.files.len().saturating_sub(1)),
            Action::Menu => {
                let r = ctx.content_rect();
                self.popup = Some(Popup {
                    kind: PopupKind::Main,
                    at: pos2(r.max.x - 120.0, HEADER + 4.0),
                    pivot: Align2::RIGHT_TOP,
                    cursor: None,
                    opened: Instant::now(),
                });
            }
            Action::TogglePlay => {
                let animated = path.and_then(|p| self.store.ready(&p)).is_some_and(|l| l.img.animated());
                if animated {
                    self.playback.paused ^= true;
                    self.playback.due = None;
                } else {
                    self.step_page(1, width);
                }
            }
            Action::Escape => {
                if self.editing.as_ref().is_some_and(|e| !e.saving) {
                    self.editing = None;
                } else if self.slideshow.is_some() {
                    self.stop_slideshow(ctx);
                } else if self.fullscreen {
                    ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
                } else if self.prefs.info {
                    self.act(ctx, Action::Info, space, width);
                }
            }
            Action::Close => ctx.send_viewport_cmd(ViewportCommand::Close),
            Action::Save => match &self.editing {
                Some(e) if e.saving => {}
                Some(e) if e.edit.is_identity() => self.editing = None,
                Some(e) if e.overwrite => self.save(None),
                Some(_) => self.act(ctx, Action::SaveCopy, space, width),
                None => {}
            },
            Action::SaveCopy => {
                if let Some(e) = &self.editing
                    && !e.saving
                {
                    let m = self.mail.clone();
                    desktop::save_file(
                        edit::copy_name(&e.path),
                        e.path.parent().map(Path::to_owned),
                        move |p| m.send(Msg::CopyTarget(p)),
                        fail,
                    );
                }
            }
        }
    }

    /// Ends the slideshow and leaves the window as it was before.
    fn stop_slideshow(&mut self, ctx: &egui::Context) {
        if self.slideshow.take().is_some() && !self.was_fullscreen {
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
        }
    }

    fn save(&mut self, dest: Option<PathBuf>) {
        let Some(e) = &mut self.editing else { return };
        e.saving = true;
        let (edit, path, m) = (e.edit.clone(), e.path.clone(), self.mail.clone());
        std::thread::spawn(move || {
            m.send(match edit::save(&edit, &path, dest) {
                Ok((p, backup)) => Msg::Saved(p, backup),
                Err(e) => Msg::SaveFailed(format!("{}: {e}", t("No se pudo guardar", "Couldn’t save"))),
            });
        });
    }

    fn undo(&mut self, u: Undo) {
        let m = self.mail.clone();
        let dir = self.folder.dir.clone();
        std::thread::spawn(move || {
            let (path, res) = match u {
                Undo::Trash(p) => {
                    let r = desktop::untrash(&p);
                    (p, r)
                }
                Undo::Overwrite(p, data) => {
                    let r = edit::write_atomic(&p, &data);
                    (p, r)
                }
            };
            match (res, dir) {
                (Ok(()), Some(dir)) if path.parent() == Some(&dir) => {
                    let files = folder::scan(&dir);
                    m.send(Msg::Listing { dir, files, focus: Some(path.clone()) });
                    m.send(Msg::Disk(Change::Written(path)));
                }
                (Ok(()), _) => m.send(Msg::Opened(vec![path])),
                (Err(e), _) => m.send(Msg::Toast(e, None)),
            }
        });
    }

    // ── Canvas ──────────────────────────────────────────────────────────

    fn space(&self, path: &Path, canvas: Rect, ppp: f32) -> Option<Space> {
        let l = self.store.ready(path)?;
        Some(Space { canvas, image: vec2(l.img.width as f32, l.img.height as f32), ppp, upscale: l.img.vector })
    }

    fn canvas(&mut self, ui: &mut Ui, full: Rect, canvas: Rect, dt: f32, actions: &mut Vec<Action>) {
        let ppp = ui.ctx().pixels_per_point();
        let width = full.width();
        let resp = ui.interact(full, Id::unique("canvas"), Sense::click_and_drag());
        let Some(path) = self.current() else {
            self.empty_state(ui, canvas, actions);
            if resp.drag_started() {
                ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
            }
            return;
        };
        let space = self.space(&path, canvas, ppp);
        let rel = |p: Pos2| p - canvas.center();

        // Click: context menu and quick zoom.
        if resp.secondary_clicked()
            && let Some(p) = resp.interact_pointer_pos()
        {
            self.popup = Some(Popup {
                kind: PopupKind::Context,
                at: p,
                pivot: Align2::LEFT_TOP,
                cursor: None,
                opened: Instant::now(),
            });
        }
        if let (true, Some(s), Some(p)) = (resp.double_clicked(), space, resp.interact_pointer_pos()) {
            if self.view.fit {
                let z = if fit_scale(s, self.view.quarter) > 0.9 { 2.0 } else { 1.0 };
                self.view.zoom_to(s, z, rel(p));
            } else {
                self.view.set_fit();
            }
            self.zoom_hud = Some(Instant::now());
        }

        // Drag: pans if the image does not fit; if it does, turns the page.
        let pannable = space.is_some_and(|s| self.view.pannable(s) && !self.view.fit);
        let dragging = resp.dragged();
        let mut release: Option<f32> = None;
        if dragging {
            let d = resp.drag_delta();
            if pannable { self.view.pan(d) } else { self.swipe(d.x) }
        }
        if resp.drag_stopped() {
            let v = ui.input(|i| i.pointer.velocity());
            if pannable { self.view.fling(v) } else { release = Some(v.x) }
        }
        if pannable && resp.hovered() {
            ui.ctx().set_cursor_icon(if dragging { CursorIcon::Grabbing } else { CursorIcon::Grab });
        }

        // Wheel, touchpad and pinch.
        if resp.contains_pointer() && self.popup.is_none() && self.dialog.is_none() {
            let at = ui.input(|i| i.pointer.hover_pos()).map_or(Vec2::ZERO, rel);
            let events = ui.input(|i| i.events.clone());
            for e in events {
                match e {
                    Event::MouseWheel { unit, delta, source, modifiers, phase } => {
                        let wheel = unit != MouseWheelUnit::Point || source == MouseWheelSource::Wheel;
                        if wheel || modifiers.command || modifiers.ctrl {
                            let steps = if unit == MouseWheelUnit::Point { delta.y / 100.0 } else { delta.y };
                            if let Some(s) = space {
                                self.view.zoom_by(s, 1.25f32.powf(steps), at);
                                self.zoom_hud = Some(Instant::now());
                            }
                        } else if pannable {
                            self.view.pan(delta);
                        } else {
                            self.swipe(delta.x);
                            self.swiping = true;
                            self.last_swipe = Instant::now();
                            if matches!(phase, egui::TouchPhase::End | egui::TouchPhase::Cancel) {
                                self.last_swipe -= Duration::from_secs(1);
                            }
                        }
                    }
                    Event::Zoom(f) => {
                        if let Some(s) = space {
                            self.view.zoom_by(s, f, at);
                            self.zoom_hud = Some(Instant::now());
                        }
                    }
                    _ => {}
                }
            }
            if let (Some(mt), Some(s)) = (ui.input(|i| i.multi_touch()), space) {
                self.view.zoom_by(s, mt.zoom_delta, rel(mt.center_pos));
                self.view.pan(mt.translation_delta);
            }
        }
        if self.swiping {
            if self.last_swipe.elapsed() > Duration::from_millis(90) {
                self.swiping = false;
                release = Some(0.0);
            } else {
                ui.ctx().request_repaint();
            }
        }
        if let Some(v) = release {
            let far = self.slide.abs() > width * 0.16 || (v.abs() > 500.0 && v * self.slide > 0.0);
            if far && self.slide != 0.0 {
                self.step_page(if self.slide > 0.0 { -1 } else { 1 }, width);
            }
        }
        if !dragging && !self.swiping && self.slide != 0.0 {
            self.slide *= if self.kit.calm { 0.0 } else { (-dt * 13.0).exp() };
            if self.slide.abs() < 0.5 { self.slide = 0.0 } else { ui.ctx().request_repaint() }
        }

        // Painting. `step_page` may have changed the image.
        let Some(path) = self.current() else { return };
        let painter = ui.painter().with_clip_rect(full);
        for d in [-1isize, 1] {
            let visible = if d < 0 { self.slide > 0.0 } else { self.slide < 0.0 };
            if let Some(p) = visible.then(|| self.folder.at(d)).flatten()
                && let Some(l) = self.store.ready(p)
                && let Some(s) = self.space(p, canvas, ppp)
            {
                let x = self.slide + (width + PAGE_GAP) * d as f32;
                let at = Placement {
                    center: canvas.center() + vec2(x, 0.0),
                    size: s.image * fit_scale(s, 0) / ppp,
                    angle: 0.0,
                    flip: [false; 2],
                };
                raster::image(&painter, &l.img, at, 0);
            }
        }
        match self.store.get(&path) {
            Some(Slot::Ready(l)) => {
                let s = Space {
                    canvas,
                    image: vec2(l.img.width as f32, l.img.height as f32),
                    ppp,
                    upscale: l.img.vector,
                };
                let moving = self.view.step(s, dt, dragging, self.kit.calm);
                if moving {
                    ui.ctx().request_repaint();
                }
                let size = self.view.size(s);
                let mut center = canvas.center() + self.view.offset + vec2(self.slide, 0.0);
                if !moving && self.slide == 0.0 {
                    // Aligned to physical pixels: truly sharp at 100 %.
                    let half = if self.view.quarter.rem_euclid(2) == 1 { size.yx() } else { size } / 2.0;
                    let snap = |v: f32| (v * ppp).round() / ppp;
                    let min = center - half;
                    center = pos2(snap(min.x), snap(min.y)) + half;
                }
                let at = Placement { center, size, angle: self.view.angle, flip: [false; 2] };

                if let Content::Animated(frames) = &l.img.content {
                    let pb = &mut self.playback;
                    if pb.uid != l.uid {
                        *pb = Playback { uid: l.uid, ..Default::default() };
                    }
                    if !pb.paused {
                        let now = Instant::now();
                        let due = *pb.due.get_or_insert(now + frames[pb.frame].1);
                        if now >= due {
                            pb.frame = (pb.frame + 1) % frames.len();
                            pb.due = Some(now + frames[pb.frame].1);
                        }
                        ui.ctx().request_repaint_after(pb.due.unwrap_or(now).saturating_duration_since(now));
                    }
                }
                raster::image(&painter, &l.img, at, self.playback.frame);

                // When zooming past what is in memory, the rest is requested.
                let (have, real) = (l.img.detail(), l.img.width.max(l.img.height));
                let need = self.view.target() * real as f32;
                if l.img.vector {
                    let need = need.min(8192.0);
                    if !moving && need > have as f32 * 1.1 {
                        self.store.sharpen(&path, need as u32);
                    }
                } else if have < real && need > have as f32 * 1.02 {
                    self.store.sharpen(&path, real);
                }
            }
            Some(Slot::Failed(e)) => {
                let e = e.clone();
                let c = canvas.center() + vec2(self.slide, 0.0);
                let th = self.kit.theme;
                self.kit.icons.paint(&painter, Icon::Warning, c - vec2(0.0, 44.0), 56.0, th.secondary);
                painter.text(c + vec2(0.0, 8.0), Align2::CENTER_CENTER, t("No se puede mostrar esta imagen", "This image can’t be shown"), semibold(17.0), th.text);
                let e = elide(&painter, &e, &regular(13.0), canvas.width() - 60.0);
                painter.text(c + vec2(0.0, 32.0), Align2::CENTER_CENTER, e, regular(13.0), th.secondary);
            }
            Some(Slot::Loading(since)) => {
                // Only shown if loading is noticeable.
                let wait = Duration::from_millis(180);
                if since.elapsed() > wait {
                    let c = canvas.center() + vec2(self.slide, 0.0);
                    spinner(ui, c, self.kit.theme.secondary);
                } else {
                    ui.ctx().request_repaint_after(wait);
                }
            }
            None => {}
        }
    }

    fn swipe(&mut self, dx: f32) {
        // Elastic resistance at both ends.
        let next = self.slide + dx;
        let blocked = self.folder.at(if next > 0.0 { -1 } else { 1 }).is_none();
        self.slide += if blocked { dx * 0.3 } else { dx };
    }

    fn empty_state(&mut self, ui: &mut Ui, canvas: Rect, actions: &mut Vec<Action>) {
        let c = canvas.center();
        let th = self.kit.theme;
        self.kit.icons.paint(ui.painter(), Icon::Photo, c - vec2(0.0, 78.0), 76.0, th.secondary);
        let p = ui.painter();
        p.text(c - vec2(0.0, 14.0), Align2::CENTER_CENTER, t("Abre una imagen", "Open an image"), semibold(21.0), th.text);
        p.text(
            c + vec2(0.0, 14.0),
            Align2::CENTER_CENTER,
            t("Elige un archivo o pega uno copiado con Ctrl+V", "Choose a file, or paste a copied one with Ctrl+V"),
            regular(13.0),
            th.secondary,
        );
        let r = Rect::from_center_size(c + vec2(0.0, 58.0), vec2(150.0, 36.0));
        if self.kit.text_button(ui, r, t("Abrir…", "Open…"), true, true).clicked() {
            actions.push(Action::Open);
        }
    }

    // ── Floating controls ───────────────────────────────────────────────

    fn header(&mut self, ui: &mut Ui, full: Rect, actions: &mut Vec<Action>) {
        let bar = Rect::from_min_size(full.min, vec2(full.width(), HEADER));
        let th = self.kit.theme;
        self.kit.glass.panel(ui.painter(), bar, 0.0, th.bar());
        ui.painter().hline(bar.x_range(), bar.max.y - 0.5, Stroke::new(1.0, th.hairline));

        let drag = ui.interact(bar, Id::unique("header"), Sense::click_and_drag());
        if drag.double_clicked() {
            ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!self.maximized));
        } else if drag.drag_started() {
            ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
        }

        let y = bar.center().y;
        let has = self.folder.current().is_some();
        let (l, r) = (bar.min.x, bar.max.x);
        let fs = self.fullscreen;
        let (icon, label) = if fs {
            (Icon::Shrink, t("Salir de pantalla completa", "Exit Full Screen"))
        } else {
            (Icon::Expand, t("Pantalla completa", "Full Screen"))
        };
        if self.kit.icon_button(ui, pos2(l + 23.0, y), icon, label, false).clicked() {
            actions.push(Action::Fullscreen);
        }
        if self.kit.window_button(ui, pos2(r - 23.0, y), Icon::Close, t("Cerrar", "Close")).clicked() {
            actions.push(Action::Close);
        }
        let (icon, label) = if self.maximized || fs {
            (Icon::Restore, t("Restaurar", "Restore"))
        } else {
            (Icon::Maximize, t("Maximizar", "Maximize"))
        };
        if self.kit.window_button(ui, pos2(r - 60.0, y), icon, label).clicked() {
            if fs {
                actions.push(Action::Fullscreen);
            } else {
                ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!self.maximized));
            }
        }
        if self.kit.window_button(ui, pos2(r - 97.0, y), Icon::Minimize, t("Minimizar", "Minimize")).clicked() {
            ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true));
        }
        let open = self.popup.as_ref().is_some_and(|p| p.kind == PopupKind::Main);
        if self.kit.icon_button(ui, pos2(r - 137.0, y), Icon::Menu, t("Menú", "Menu"), open).clicked() {
            actions.push(Action::Menu);
        }
        if has {
            if self.kit.icon_button(ui, pos2(r - 177.0, y), Icon::Info, t("Información", "Info"), self.prefs.info).clicked() {
                actions.push(Action::Info);
            }
            if self.kit.icon_button(ui, pos2(r - 217.0, y), Icon::Crop, t("Recortar y girar", "Crop & Rotate"), false).clicked() {
                actions.push(Action::Edit);
            }
        }

        // Title centered in the window; if it does not fit, in the free gap.
        let (a, b) = (l + 50.0, r - 242.0);
        let half = (bar.center().x - a).min(b - bar.center().x);
        let (x, w) = if half > 90.0 { (bar.center().x, half * 2.0) } else { ((a + b) / 2.0, b - a) };
        let name = elide(ui.painter(), &self.title, &semibold(14.0), w.max(0.0));
        ui.painter().text(pos2(x, y), Align2::CENTER_CENTER, name, semibold(14.0), th.text);
    }

    fn pills(&mut self, ui: &mut Ui, area: Rect, actions: &mut Vec<Action>) {
        if self.folder.files.is_empty() {
            return;
        }
        let mat = self.kit.theme.floating();
        let y = area.max.y - MARGIN - PILL;

        let nav = Rect::from_min_size(pos2(area.min.x + MARGIN, y), vec2(88.0, PILL));
        self.kit.glass.panel(ui.painter(), nav, PILL / 2.0, mat);
        ui.interact(nav, Id::unique("nav-pill"), Sense::click());
        let (a, b) = nav.split_left_right_at_fraction(0.5);
        let (prev, next) = (self.folder.at(-1).is_some(), self.folder.at(1).is_some());
        if self.kit.pill_button(ui, a, Icon::Left, 21.0, t("Anterior", "Previous"), prev, false).clicked() {
            actions.push(Action::Go(-1));
        }
        if self.kit.pill_button(ui, b, Icon::Right, 21.0, t("Siguiente", "Next"), next, false).clicked() {
            actions.push(Action::Go(1));
        }

        if self.slideshow.is_some() {
            let label = t("Terminar presentación", "End Slideshow");
            let r = Rect::from_center_size(pos2(area.center().x, y + PILL / 2.0), vec2(190.0, PILL));
            self.kit.glass.panel(ui.painter(), r, PILL / 2.0, mat);
            if self.kit.text_button(ui, r.shrink(4.0), label, false, true).clicked() {
                actions.push(Action::Slideshow);
            }
        }

        // The magnifier unfolds − and +; folding them fits the image again.
        let time = if self.kit.calm { 0.0 } else { 0.2 };
        let k = ui.ctx().animate_bool_with_time(Id::unique("zoom-open"), self.zoom_open, time);
        let k = 1.0 - (1.0 - k).powi(3);
        let zoom = Rect::from_min_max(
            pos2(area.max.x - MARGIN - ZOOM_W - ZOOM_EXTRA * k, y),
            pos2(area.max.x - MARGIN, y + PILL),
        );
        self.kit.glass.panel(ui.painter(), zoom, PILL / 2.0, mat);
        ui.interact(zoom, Id::unique("zoom-pill"), Sense::click());
        if k > 0.0 {
            let mut ui = ui.new_child(egui::UiBuilder::new().id_salt("zoom-steps"));
            ui.set_clip_rect(zoom.intersect(ui.clip_rect()));
            ui.multiply_opacity(k);
            let cell = |i: f32| Rect::from_min_size(zoom.min + vec2(4.0 + 38.0 * i, 0.0), vec2(40.0, PILL));
            let (z, open) = (self.view.target(), self.zoom_open);
            // Once fitted to the window it cannot shrink further.
            let less = open && (!self.view.fit || z > 1.0);
            if self.kit.pill_button(&ui, cell(0.0), Icon::Minus, 18.0, t("Alejar", "Zoom Out"), less, false).clicked() {
                actions.push(Action::ZoomOut);
            }
            let more = open && z < MAX_SCALE;
            if self.kit.pill_button(&ui, cell(1.0), Icon::Plus, 18.0, t("Acercar", "Zoom In"), more, false).clicked() {
                actions.push(Action::ZoomIn);
            }
        }
        let (a, b) = Rect::from_min_max(pos2(zoom.max.x - ZOOM_W, y), zoom.max).split_left_right_at_fraction(0.54);
        let label = if self.zoom_open { t("Restablecer zoom", "Reset Zoom") } else { t("Zoom", "Zoom") };
        if self.kit.pill_button(ui, a, Icon::ZoomIn, 20.0, label, true, self.zoom_open).clicked() {
            self.zoom_open ^= true;
            if !self.zoom_open {
                actions.push(Action::Fit);
            }
        }
        if self.kit.pill_button(ui, b, Icon::Down, 16.0, t("Opciones de zoom", "Zoom Options"), true, false).clicked() {
            self.popup = Some(Popup {
                kind: PopupKind::Zoom,
                at: pos2(zoom.max.x, zoom.min.y - 8.0),
                pivot: Align2::RIGHT_BOTTOM,
                cursor: None,
                opened: Instant::now(),
            });
        }

        // Percentage, only while it changes.
        let on = self.zoom_hud.is_some_and(|z| z.elapsed() < Duration::from_millis(1100));
        let k = ui.ctx().animate_bool_with_time(Id::unique("zoom-hud"), on, 0.18);
        if on {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        if k > 0.0 {
            let mut ui = ui.new_child(egui::UiBuilder::new());
            ui.multiply_opacity(k);
            let r = Rect::from_min_size(pos2(zoom.max.x - 82.0, zoom.min.y - 40.0), vec2(82.0, 32.0));
            self.kit.glass.panel(ui.painter(), r, 16.0, mat);
            let pct = format!("{} %", (self.view.target() * 100.0).round());
            ui.painter().text(r.center(), Align2::CENTER_CENTER, pct, medium(13.0), self.kit.theme.text);
        }
    }

    fn filmstrip(&mut self, ui: &mut Ui, area: Rect, dt: f32) {
        const CELL: f32 = 48.0;
        let n = self.folder.files.len();
        let time = if self.kit.calm { 0.0 } else { 0.2 };
        let grown = ui.ctx().animate_bool_with_time(Id::unique("zoom-open"), self.zoom_open, time);
        let side = 88f32.max(ZOOM_W + ZOOM_EXTRA * grown);
        let room = area.width() - 2.0 * (MARGIN + side + 12.0);
        if n == 0 || room < CELL * 2.0 {
            return;
        }
        let w = (n as f32 * CELL + 12.0).min(room);
        let r = Rect::from_center_size(
            pos2(area.center().x, area.max.y - MARGIN - PILL / 2.0),
            vec2(w, STRIP),
        );
        self.kit.glass.panel(ui.painter(), r, 18.0, self.kit.theme.floating());
        ui.interact(r, Id::unique("strip"), Sense::click());

        let goal = self.folder.index as f32;
        let k = if self.kit.calm { 1.0 } else { 1.0 - (-dt * 12.0).exp() };
        self.strip_pos += (goal - self.strip_pos) * k;
        if (goal - self.strip_pos).abs() > 0.01 { ui.ctx().request_repaint() } else { self.strip_pos = goal }

        // The current one stays centered except near the ends.
        let inner = r.shrink2(vec2(6.0, 0.0));
        let span = n as f32 * CELL;
        let scroll = ((self.strip_pos + 0.5) * CELL - inner.width() / 2.0).clamp(0.0, (span - inner.width()).max(0.0));
        let first = (scroll / CELL).floor() as usize;
        let last = ((scroll + inner.width()) / CELL).ceil() as usize;
        let visible: Vec<PathBuf> = self.folder.files[first..last.min(n)].to_vec();
        let painter = ui.painter().with_clip_rect(inner.intersect(ui.clip_rect()));
        let th = self.kit.theme;
        let mut go = None;
        for (i, path) in visible.iter().enumerate() {
            let i = first + i;
            let cell = Rect::from_min_size(pos2(inner.min.x + i as f32 * CELL - scroll, r.center().y - CELL / 2.0), Vec2::splat(CELL));
            let resp = ui.interact(cell.intersect(inner), Id::unique(("thumb", i)), Sense::click());
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name.as_ref()));
            if resp.clicked() {
                go = Some(i);
            }
            let on = i == self.folder.index;
            let pic = cell.shrink(4.0);
            let radius = CornerRadius::same(8);
            match self.store.thumb(path) {
                Some(tex) => {
                    egui::Image::new((tex.id(), pic.size())).corner_radius(radius).paint_at(
                        &ui.new_child(egui::UiBuilder::new()).with_clip(painter.clip_rect()),
                        pic,
                    );
                }
                None => _ = painter.rect_filled(pic, radius, th.fill),
            }
            if on {
                painter.rect_stroke(pic, radius, Stroke::new(2.5, th.accent), StrokeKind::Outside);
            } else if resp.hovered() {
                painter.rect_filled(pic, radius, Color32::from_white_alpha(38));
            }
        }
        self.store.keep_thumbs(&visible);
        if let Some(i) = go {
            self.go_to(i);
        }
    }

    fn info_panel(&mut self, ui: &mut Ui, full: Rect, top: f32, k: f32) {
        let Some((path, info)) = &self.info else { return };
        let th = self.kit.theme;
        let x = full.max.x - (INFO_W + 10.0) * k;
        let mut sections: Vec<(&str, Vec<(&str, String)>)> = Vec::new();
        if let Some(l) = self.store.ready(path) {
            let mp = l.img.width as f64 * l.img.height as f64 / 1e6;
            let mut rows = vec![(t("Dimensiones", "Dimensions"), format!("{} × {}", l.img.width, l.img.height))];
            if mp >= 0.1 && !l.img.vector {
                rows.push((t("Resolución", "Resolution"), format!("{} MP", crate::i18n::num(mp, 1))));
            }
            rows.push((t("Formato", "Format"), l.img.format.clone()));
            if let Content::Animated(f) = &l.img.content {
                rows.push((t("Fotogramas", "Frames"), f.len().to_string()));
            }
            sections.push((t("Imagen", "Image"), rows));
        }
        let location = info.as_ref().and_then(|i| i.location);
        for s in info.iter().flat_map(|i| &i.sections) {
            sections.push((s.title, s.rows.clone()));
        }

        const ROW: f32 = 26.0;
        const HEAD: f32 = 34.0;
        let h = sections.iter().map(|(_, r)| HEAD + ROW * r.len() as f32 + 6.0).sum::<f32>()
            + if location.is_some() { 48.0 } else { 0.0 }
            + 14.0;
        let max = full.max.y - top - 20.0 - MARGIN - PILL;
        let r = Rect::from_min_size(pos2(x, top + 10.0), vec2(INFO_W, h.min(max.max(80.0))));
        self.kit.glass.panel(ui.painter(), r, 20.0, th.panel());
        ui.interact(r, Id::unique("info-panel"), Sense::click_and_drag());

        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r).id_salt("info"));
        child.set_clip_rect(r.shrink2(vec2(0.0, 6.0)).intersect(ui.clip_rect()));
        egui::ScrollArea::vertical().auto_shrink([false; 2]).show(&mut child, |ui| {
            let (area, _) = ui.allocate_exact_size(vec2(INFO_W, h), Sense::hover());
            let mut y = area.min.y + 4.0;
            let p = ui.painter().clone();
            for (title, rows) in &sections {
                p.text(pos2(area.min.x + 18.0, y + 21.0), Align2::LEFT_CENTER, *title, semibold(14.0), th.text);
                y += HEAD;
                for (label, value) in rows {
                    let cy = y + ROW / 2.0;
                    let lr = p.text(pos2(area.min.x + 18.0, cy), Align2::LEFT_CENTER, *label, regular(13.0), th.secondary);
                    let v = elide(&p, value, &regular(13.0), area.max.x - 18.0 - lr.max.x - 14.0);
                    let vr = p.text(pos2(area.max.x - 18.0, cy), Align2::RIGHT_CENTER, &v, regular(13.0), th.text);
                    if v != *value {
                        ui.interact(vr, Id::unique(("info", *label)), Sense::hover()).on_hover_text(value);
                    }
                    y += ROW;
                }
                y += 6.0;
            }
            if let Some((lat, lon)) = location {
                let b = Rect::from_min_size(pos2(area.min.x + 16.0, y + 6.0), vec2(INFO_W - 32.0, 32.0));
                if self.kit.text_button(ui, b, t("Ver en el mapa", "Show on Map"), false, true).clicked() {
                    let url = format!("https://www.openstreetmap.org/?mlat={lat:.6}&mlon={lon:.6}#map=15/{lat:.6}/{lon:.6}");
                    desktop::open_url(url, self.mail.failure());
                }
            }
        });
    }

    // ── Editor ──────────────────────────────────────────────────────────

    fn editor(&mut self, ui: &mut Ui, full: Rect, dt: f32, actions: &mut Vec<Action>) {
        let th = self.kit.theme;
        let Some(ed) = &mut self.editing else { return };
        let ctx = ui.ctx().clone();
        let ppp = ctx.pixels_per_point();
        ui.interact(full, Id::unique("editor-back"), Sense::click_and_drag());

        // Top bar: cancel on the left, save on the right.
        let bar = Rect::from_min_size(full.min, vec2(full.width(), HEADER));
        let wide = full.width() > 640.0;
        let bottom = if wide { 84.0 } else { 136.0 };
        let area = Rect::from_min_max(pos2(full.min.x, bar.max.y), pos2(full.max.x, full.max.y - bottom)).shrink(26.0);

        // Image with animated rotation.
        let size = ed.edit.size();
        let target = ed.edit.quarter as f32 * std::f32::consts::FRAC_PI_2;
        let turning = (target - ed.angle).abs() > 0.004;
        if turning && !self.kit.calm {
            ed.angle += (target - ed.angle) * (1.0 - (-dt * 16.0).exp());
            ctx.request_repaint();
        } else {
            ed.angle = target;
        }
        let fit = |s: Vec2| (area.width() / s.x).min(area.height() / s.y).min(4.0 / ppp).max(1e-4);
        let k = fit(size);
        // While rotating, the scale goes from one fit to the other.
        let mix = ((target - ed.angle).abs() / std::f32::consts::FRAC_PI_2).min(1.0);
        let shown = k + (fit(size.yx()) - k) * mix;
        let c = area.center();
        if let Some(l) = self.store.ready(&ed.path) {
            let at = Placement { center: c, size: ed.edit.source * shown, angle: ed.angle, flip: ed.edit.flip };
            raster::image(&ui.painter().with_clip_rect(full), &l.img, at, 0);
        }

        let origin = c - size * k / 2.0;
        let to_screen = |p: Pos2| origin + p.to_vec2() * k;
        let to_image = |p: Pos2| ((p - origin) / k).to_pos2();
        if !turning {
            let mut crop = Rect::from_min_max(to_screen(ed.edit.crop.min), to_screen(ed.edit.crop.max));
            let mut dragging = false;
            if !ed.saving {
                let body = ui.interact(crop, Id::unique("crop-body"), Sense::drag());
                if body.dragged() {
                    ed.edit.move_by(body.drag_delta() / k);
                    dragging = true;
                }
                if body.hovered() || body.dragged() {
                    ctx.set_cursor_icon(CursorIcon::Move);
                }
                // Sides first, so the corners end up on top.
                for (hx, hy) in [(0, -1), (0, 1), (-1, 0), (1, 0), (-1, -1), (1, -1), (-1, 1), (1, 1)] {
                    let at = crop.center() + vec2(hx as f32 * crop.width() / 2.0, hy as f32 * crop.height() / 2.0);
                    let hit = vec2(
                        if hx == 0 { (crop.width() - 28.0).max(8.0) } else { 28.0 },
                        if hy == 0 { (crop.height() - 28.0).max(8.0) } else { 28.0 },
                    );
                    let h = ui.interact(Rect::from_center_size(at, hit), Id::unique(("crop", hx, hy)), Sense::drag());
                    if h.hovered() || h.dragged() {
                        ctx.set_cursor_icon(match (hx * hy, hx) {
                            (1, _) => CursorIcon::ResizeNwSe,
                            (-1, _) => CursorIcon::ResizeNeSw,
                            (_, 0) => CursorIcon::ResizeVertical,
                            _ => CursorIcon::ResizeHorizontal,
                        });
                    }
                    if let Some(p) = h.interact_pointer_pos() {
                        if h.drag_started() {
                            ed.grab = at - p;
                        }
                        if h.dragged() {
                            ed.edit.drag_handle(hx, hy, to_image(p + ed.grab));
                            dragging = true;
                        }
                    }
                }
                crop = Rect::from_min_max(to_screen(ed.edit.crop.min), to_screen(ed.edit.crop.max));
            }
            ed.dragging = dragging;

            let p = ui.painter();
            let dim = Color32::from_black_alpha(if th.dark { 150 } else { 120 });
            let img = Rect::from_min_size(origin, size * k);
            for r in [
                Rect::from_min_max(img.min, pos2(img.max.x, crop.min.y)),
                Rect::from_min_max(pos2(img.min.x, crop.max.y), img.max),
                Rect::from_min_max(pos2(img.min.x, crop.min.y), pos2(crop.min.x, crop.max.y)),
                Rect::from_min_max(pos2(crop.max.x, crop.min.y), pos2(img.max.x, crop.max.y)),
            ] {
                p.rect_filled(r, 0.0, dim);
            }
            let g = ctx.animate_bool_with_time(Id::unique("thirds"), dragging, 0.15);
            if g > 0.0 {
                let s = Stroke::new(1.0, Color32::from_white_alpha((120.0 * g) as u8));
                for i in 1..3 {
                    let f = i as f32 / 3.0;
                    p.vline(crop.min.x + crop.width() * f, crop.y_range(), s);
                    p.hline(crop.x_range(), crop.min.y + crop.height() * f, s);
                }
            }
            // Dark outline under the white one: visible over any image.
            p.rect_stroke(crop, 0.0, Stroke::new(3.0, Color32::from_black_alpha(70)), StrokeKind::Middle);
            p.rect_stroke(crop, 0.0, Stroke::new(1.2, Color32::WHITE), StrokeKind::Middle);
            let len = 20f32.min(crop.width() / 3.0).min(crop.height() / 3.0);
            for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                let o = crop.center() + vec2(sx * (crop.width() / 2.0 + 1.5), sy * (crop.height() / 2.0 + 1.5));
                let pts = vec![o - vec2(0.0, sy * len), o, o - vec2(sx * len, 0.0)];
                p.line(pts, Stroke::new(4.0, Color32::WHITE));
            }
            if dragging {
                let s = ed.edit.crop.size();
                let text = format!("{} × {}", s.x.round(), s.y.round());
                let r = Rect::from_center_size(crop.center(), vec2(116.0, 30.0));
                self.kit.glass.panel(p, r, 15.0, th.floating());
                p.text(r.center(), Align2::CENTER_CENTER, text, medium(13.0), th.text);
            }
        }

        // Top bar.
        self.kit.glass.panel(ui.painter(), bar, 0.0, th.bar());
        ui.painter().hline(bar.x_range(), bar.max.y - 0.5, Stroke::new(1.0, th.hairline));
        let drag = ui.interact(bar, Id::unique("header"), Sense::click_and_drag());
        if drag.drag_started() {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        let y = bar.center().y;
        let btn = |x0: f32, w: f32| Rect::from_min_size(pos2(x0, y - 15.0), vec2(w, 30.0));
        let (saving, overwrite) = (ed.saving, ed.overwrite);
        let changed = !ed.edit.is_identity();
        if self.kit.text_button(ui, btn(bar.min.x + 10.0, 92.0), t("Cancelar", "Cancel"), false, !saving).clicked() {
            actions.push(Action::Escape);
        }
        let copy = t("Guardar copia…", "Save a Copy…");
        let mut right = bar.max.x - 10.0;
        if overwrite {
            right -= 92.0;
            if self.kit.text_button(ui, btn(right, 92.0), t("Guardar", "Save"), true, changed && !saving).clicked() {
                actions.push(Action::Save);
            }
            right -= 8.0;
        }
        if self.kit.text_button(ui, btn(right - 132.0, 132.0), copy, !overwrite, changed && !saving).clicked() {
            actions.push(Action::SaveCopy);
        }
        if wide {
            ui.painter().text(bar.center(), Align2::CENTER_CENTER, t("Editar", "Edit"), semibold(14.0), th.text);
        }
        if saving {
            spinner(ui, c, Color32::WHITE);
        }

        // Tools: aspect ratio, rotate and flip.
        let Some(ed) = &mut self.editing else { return };
        let original = ed.edit.source.x / ed.edit.source.y;
        let presets: [(&str, Option<f32>, f32); 6] = [
            (t("Libre", "Free"), None, 58.0),
            ("Original", Some(original), 74.0),
            ("1:1", Some(1.0), 46.0),
            ("4:3", Some(4.0 / 3.0), 46.0),
            ("3:2", Some(1.5), 46.0),
            ("16:9", Some(16.0 / 9.0), 52.0),
        ];
        let aw = presets.iter().map(|p| p.2).sum::<f32>() + 10.0;
        let tw = 4.0 * 44.0;
        let cx = full.center().x;
        let (ra, rt) = if wide {
            let x0 = cx - (aw + tw + 10.0) / 2.0;
            let y0 = full.max.y - MARGIN - PILL;
            (
                Rect::from_min_size(pos2(x0, y0), vec2(aw, PILL)),
                Rect::from_min_size(pos2(x0 + aw + 10.0, y0), vec2(tw, PILL)),
            )
        } else {
            let y0 = full.max.y - MARGIN - PILL;
            (
                Rect::from_min_size(pos2(cx - aw / 2.0, y0 - PILL - 10.0), vec2(aw, PILL)),
                Rect::from_min_size(pos2(cx - tw / 2.0, y0), vec2(tw, PILL)),
            )
        };
        self.kit.glass.panel(ui.painter(), ra, PILL / 2.0, th.floating());
        self.kit.glass.panel(ui.painter(), rt, PILL / 2.0, th.floating());
        let same = |a: Option<f32>, b: Option<f32>| match (a, b) {
            (Some(a), Some(b)) => (a - b).abs() < 1e-3 || (a - 1.0 / b).abs() < 1e-3,
            (a, b) => a.is_none() && b.is_none(),
        };
        let on = presets.iter().position(|(_, value, _)| same(ed.edit.aspect, *value));
        let cells = presets.map(|(label, _, w)| (label, w));
        if let Some(i) = self.kit.segments(ui, "aspect", ra.shrink(5.0), &cells, on)
            && !saving
        {
            // Pressing the active one again toggles landscape and portrait.
            let value = if on == Some(i) { ed.edit.aspect.map(|a| 1.0 / a) } else { presets[i].1 };
            ed.edit.set_aspect(value);
        }
        for (i, (icon, label)) in [
            (Icon::RotateLeft, t("Girar a la izquierda", "Rotate Left")),
            (Icon::RotateRight, t("Girar a la derecha", "Rotate Right")),
            (Icon::FlipH, t("Voltear en horizontal", "Flip Horizontal")),
            (Icon::FlipV, t("Voltear en vertical", "Flip Vertical")),
        ]
        .into_iter()
        .enumerate()
        {
            let r = Rect::from_min_size(rt.min + vec2(44.0 * i as f32, 0.0), vec2(44.0, PILL));
            if self.kit.pill_button(ui, r, icon, 19.0, label, !saving, false).clicked() {
                match i {
                    0 | 1 => ed.edit.rotate(i == 1),
                    _ => ed.edit.mirror(i == 2),
                }
            }
        }
    }

    // ── Top layers ──────────────────────────────────────────────────────

    fn popup(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        let Some(pop) = &mut self.popup else { return };
        use Action as A;
        let has = !self.folder.files.is_empty();
        let entries: Vec<Entry<Action>> = if pop.kind == PopupKind::Zoom {
            let z = self.view.target();
            let level = |v: f32| (z - v).abs() < 0.005 && !self.view.fit;
            vec![
                Entry::new(Icon::Plus, t("Acercar", "Zoom In"), "+", A::ZoomIn),
                Entry::new(Icon::Minus, t("Alejar", "Zoom Out"), "−", A::ZoomOut),
                Entry::Separator,
                Entry::new(Icon::Fit, t("Ajustar a la ventana", "Zoom to Fit"), "0", A::Fit).checked(self.view.fit),
                Entry::new(Icon::Actual, t("Tamaño real", "Actual Size"), "1", A::Zoom(1.0)).checked(level(1.0)),
                Entry::new(Icon::ZoomIn, "200 %", "2", A::Zoom(2.0)).checked(level(2.0)),
                Entry::new(Icon::ZoomIn, "400 %", "", A::Zoom(4.0)).checked(level(4.0)),
                Entry::Separator,
                Entry::new(Icon::RotateRight, t("Girar a la derecha", "Rotate Right"), "Ctrl R", A::Rotate(1)),
                Entry::new(Icon::RotateLeft, t("Girar a la izquierda", "Rotate Left"), "Ctrl ⇧ R", A::Rotate(-1)),
            ]
        } else {
            let mut v = vec![
                Entry::new(Icon::Open, t("Abrir…", "Open…"), "Ctrl O", A::Open),
                Entry::new(Icon::OpenWith, t("Abrir con…", "Open With…"), "", A::OpenWith).enabled(has),
                Entry::Separator,
                Entry::new(Icon::Copy, t("Copiar imagen", "Copy Image"), "Ctrl C", A::Copy).enabled(has),
                Entry::new(Icon::Wallpaper, t("Usar como fondo…", "Set as Background…"), "Ctrl F8", A::Wallpaper).enabled(has),
                Entry::new(Icon::Print, t("Imprimir…", "Print…"), "Ctrl P", A::Print).enabled(has),
                Entry::new(Icon::Folder, if cfg!(windows) { t("Mostrar en el Explorador", "Show in Explorer") } else { t("Mostrar en Archivos", "Show in Files") }, "", A::ShowInFiles).enabled(has),
                Entry::Separator,
            ];
            if pop.kind == PopupKind::Context {
                v.push(Entry::new(Icon::Crop, t("Recortar y girar", "Crop & Rotate"), "Ctrl E", A::Edit).enabled(has));
                v.push(Entry::new(Icon::Info, t("Información", "Info"), "F9", A::Info).enabled(has).checked(self.prefs.info));
            } else {
                v.insert(1, Entry::new(Icon::Window, t("Nueva ventana", "New Window"), "Ctrl N", A::NewWindow));
                v.push(Entry::new(Icon::Play, t("Presentación", "Slideshow"), "F5", A::Slideshow).enabled(self.folder.files.len() > 1).checked(self.slideshow.is_some()));
                v.push(Entry::new(Icon::Filmstrip, t("Tira de miniaturas", "Filmstrip"), "T", A::Filmstrip).checked(self.prefs.filmstrip));
            }
            v.push(Entry::Separator);
            v.push(Entry::new(Icon::Trash, t("Mover a la papelera", "Move to Trash"), t("Supr", "Del"), A::Trash).enabled(has).danger());
            if pop.kind == PopupKind::Main {
                v.push(Entry::Separator);
                v.push(Entry::new(Icon::Sliders, t("Preferencias…", "Preferences…"), "Ctrl ,", A::Preferences));
                v.push(Entry::new(Icon::Keyboard, t("Atajos de teclado", "Keyboard Shortcuts"), "F1", A::Shortcuts));
                v.push(Entry::new(Icon::Info, t("Acerca de Pane Viewer", "About Pane Viewer"), "", A::About));
            }
            v
        };
        let age = pop.opened.elapsed().as_secs_f32();
        match self.kit.menu(ctx, pop.at, pop.pivot, age, &mut pop.cursor, &entries) {
            MenuResult::Open => {}
            MenuResult::Dismissed => self.popup = None,
            MenuResult::Chosen(a) => {
                self.popup = None;
                actions.push(a);
            }
        }
    }

    fn dialog(&mut self, ctx: &egui::Context) {
        let Some((kind, since)) = self.dialog else { return };
        let th = self.kit.theme;
        let k = if self.kit.calm { 1.0 } else { (since.elapsed().as_secs_f32() / 0.18).min(1.0) };
        if k < 1.0 {
            ctx.request_repaint();
        }
        let ease = 1.0 - (1.0 - k).powi(3);
        let keys: &[(&str, &str)] = &[
            (t("Anterior / siguiente", "Previous / next"), "← →"),
            (t("Primera / última", "First / last"), t("Inicio  Fin", "Home  End")),
            (t("Acercar / alejar", "Zoom in / out"), "+  −"),
            (t("Ajustar a la ventana", "Zoom to fit"), "0"),
            (t("Tamaño real / 200 %", "Actual size / 200 %"), "1  2"),
            (t("Girar", "Rotate"), "Ctrl R   Ctrl ⇧ R"),
            (t("Recortar y girar", "Crop & rotate"), "Ctrl E"),
            (t("Pantalla completa", "Full screen"), "F11"),
            (t("Presentación", "Slideshow"), "F5"),
            (t("Pausar animación", "Pause animation"), t("Espacio", "Space")),
            (t("Tira de miniaturas", "Filmstrip"), "T"),
            (t("Información", "Info"), "F9"),
            (t("Abrir / nueva ventana", "Open / new window"), "Ctrl O   Ctrl N"),
            (t("Copiar / pegar", "Copy / paste"), "Ctrl C   Ctrl V"),
            (t("Imprimir", "Print"), "Ctrl P"),
            (t("Preferencias", "Preferences"), "Ctrl ,"),
            (t("Mover a la papelera", "Move to trash"), t("Supr", "Del")),
        ];
        egui::Area::new(Id::unique("dialog"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos2(0.0, 0.0))
            .constrain(false)
            .fade_in(false)
            .show(ctx, |ui| {
                let full = ctx.content_rect();
                ui.set_clip_rect(full);
                ui.set_opacity(ease);
                ui.painter().rect_filled(full, 0.0, Color32::from_black_alpha(70));
                if ui.interact(full, Id::unique("dialog-back"), Sense::click_and_drag()).clicked() {
                    self.dialog = None;
                }
                const ROW: f32 = 27.0;
                let size = match kind {
                    Dialog::Preferences => vec2(400.0, 226.0),
                    Dialog::About => vec2(330.0, 262.0),
                    Dialog::Shortcuts => vec2(410.0, keys.len() as f32 * ROW + 74.0),
                }
                .min(full.size() - vec2(24.0, 24.0));
                let r = Rect::from_center_size(full.center(), size);
                self.kit.glass.panel(ui.painter(), r, 22.0, th.panel());
                ui.interact(r, Id::unique("dialog-body"), Sense::click());
                match kind {
                    Dialog::Preferences => self.preferences(ui, r),
                    Dialog::Shortcuts => {
                        let title = pos2(r.center().x, r.min.y + 28.0);
                        ui.painter().text(title, Align2::CENTER_CENTER, t("Atajos de teclado", "Keyboard Shortcuts"), semibold(16.0), th.text);
                        let body = Rect::from_min_max(pos2(r.min.x, r.min.y + 52.0), r.max - vec2(0.0, 14.0));
                        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(body).id_salt("keys"));
                        egui::ScrollArea::vertical().auto_shrink([false; 2]).show(&mut child, |ui| {
                            let (a, _) = ui.allocate_exact_size(vec2(r.width(), keys.len() as f32 * ROW), Sense::hover());
                            for (i, (label, key)) in keys.iter().enumerate() {
                                let y = a.min.y + (i as f32 + 0.5) * ROW;
                                ui.painter().text(pos2(a.min.x + 24.0, y), Align2::LEFT_CENTER, *label, regular(13.0), th.text);
                                ui.painter().text(pos2(a.max.x - 24.0, y), Align2::RIGHT_CENTER, *key, medium(13.0), th.secondary);
                            }
                        });
                    }
                    Dialog::About => {
                        let c = r.center();
                        self.kit.icons.paint_app(ui.painter(), pos2(c.x, r.min.y + 66.0), 72.0);
                        let p = ui.painter();
                        p.text(pos2(c.x, r.min.y + 124.0), Align2::CENTER_CENTER, "Pane Viewer", semibold(21.0), th.text);
                        let version = format!("{} {}", t("Versión", "Version"), env!("CARGO_PKG_VERSION"));
                        p.text(pos2(c.x, r.min.y + 150.0), Align2::CENTER_CENTER, version, regular(13.0), th.secondary);
                        p.text(pos2(c.x, r.min.y + 172.0), Align2::CENTER_CENTER, t("Visor de imágenes en Rust y egui", "Image viewer in Rust and egui"), regular(13.0), th.secondary);
                        let b = Rect::from_center_size(pos2(c.x, r.max.y - 38.0), vec2(110.0, 32.0));
                        if self.kit.text_button(ui, b, t("Listo", "Done"), true, true).clicked() {
                            self.dialog = None;
                        }
                    }
                }
            });
    }

    fn preferences(&mut self, ui: &mut Ui, r: Rect) {
        let th = self.kit.theme;
        let (x0, x1) = (r.min.x + 24.0, r.max.x - 24.0);
        let title = t("Preferencias", "Preferences");
        let p = ui.painter();
        p.text(pos2(r.center().x, r.min.y + 28.0), Align2::CENTER_CENTER, title, semibold(16.0), th.text);

        let mut changed = false;
        let y = r.min.y + 76.0;
        p.text(pos2(x0, y), Align2::LEFT_CENTER, t("Tema", "Theme"), regular(13.0), th.text);
        let options = [
            (t("Automático", "Automatic"), Look::System, 96.0),
            (t("Claro", "Light"), Look::Light, 62.0),
            (t("Oscuro", "Dark"), Look::Dark, 68.0),
        ];
        let w = options.iter().map(|o| o.2).sum::<f32>() + 6.0;
        let track = Rect::from_min_max(pos2(x1 - w, y - 17.0), pos2(x1, y + 17.0));
        p.rect_filled(track, CornerRadius::same(17), th.fill.gamma_multiply(0.7));
        let on = options.iter().position(|o| o.1 == self.prefs.theme);
        let cells = options.map(|(label, _, w)| (label, w));
        if let Some(i) = self.kit.segments(ui, "theme", track.shrink(3.0), &cells, on) {
            self.prefs.theme = options[i].1;
            changed = true;
        }

        let y = r.min.y + 128.0;
        let label = t("Efecto de cristal", "Glass effect");
        let p = ui.painter();
        p.text(pos2(x0, y - 9.0), Align2::LEFT_CENTER, label, regular(13.0), th.text);
        let hint = t("Desenfoca la imagen tras los controles", "Blurs the image behind the controls");
        p.text(pos2(x0, y + 10.0), Align2::LEFT_CENTER, hint, regular(12.0), th.secondary);
        let sw = Rect::from_min_max(pos2(x1 - 44.0, y - 13.0), pos2(x1, y + 13.0));
        if self.kit.switch(ui, sw, label, self.prefs.glass) {
            self.prefs.glass ^= true;
            changed = true;
        }
        if changed {
            self.prefs.save();
            self.sync_look(ui.ctx());
            ui.ctx().request_repaint();
        }

        let b = Rect::from_center_size(pos2(r.center().x, r.max.y - 34.0), vec2(110.0, 32.0));
        if self.kit.text_button(ui, b, t("Listo", "Done"), true, true).clicked() {
            self.dialog = None;
        }
    }

    fn toast_ui(&mut self, ui: &mut Ui, area: Rect, above: f32) {
        let Some(toast) = &self.toast else { return };
        let age = toast.born.elapsed().as_secs_f32();
        if age > toast.secs {
            self.toast = None;
            return;
        }
        let k = (age / 0.2).min((toast.secs - age) / 0.25).clamp(0.0, 1.0);
        if k < 1.0 {
            ui.ctx().request_repaint();
        } else {
            ui.ctx().request_repaint_after_secs((toast.secs - 0.25 - age).max(0.01));
        }
        let th = self.kit.theme;
        let undo_w = if toast.undo.is_some() { 96.0 } else { 0.0 };
        let text = elide(ui.painter(), &toast.text, &medium(13.0), area.width() - 80.0 - undo_w);
        let tw = ui.painter().layout_no_wrap(text.clone(), medium(13.0), th.text).size().x;
        let w = tw + 36.0 + undo_w;
        let y = (area.max.y - above - 42.0 + (1.0 - k) * 10.0).round();
        let r = Rect::from_min_size(pos2(area.center().x - w / 2.0, y), vec2(w, 42.0));
        let mut ui = ui.new_child(egui::UiBuilder::new().id_salt("toast"));
        ui.multiply_opacity(k);
        self.kit.glass.panel(ui.painter(), r, 21.0, th.panel());
        ui.interact(r, Id::unique("toast-body"), Sense::click());
        ui.painter().text(pos2(r.min.x + 18.0, r.center().y), Align2::LEFT_CENTER, text, medium(13.0), th.text);
        if undo_w > 0.0 {
            let b = Rect::from_min_max(pos2(r.max.x - undo_w + 4.0, r.min.y + 6.0), r.max - vec2(6.0, 6.0));
            if self.kit.text_button(&ui, b, t("Deshacer", "Undo"), false, true).clicked()
                && let Some(u) = self.toast.take().and_then(|t| t.undo)
            {
                self.undo(u);
            }
        }
    }

    /// Invisible borders for resizing: the window has no decorations.
    fn resize_edges(&self, ui: &mut Ui, full: Rect) {
        if self.maximized || self.fullscreen {
            return;
        }
        use ResizeDirection as D;
        const E: f32 = 5.0;
        const C: f32 = 14.0;
        let (a, b) = (full.min, full.max);
        let zones = [
            (Rect::from_min_max(a, pos2(b.x, a.y + E)), D::North, CursorIcon::ResizeNorth),
            (Rect::from_min_max(pos2(a.x, b.y - E), b), D::South, CursorIcon::ResizeSouth),
            (Rect::from_min_max(a, pos2(a.x + E, b.y)), D::West, CursorIcon::ResizeWest),
            (Rect::from_min_max(pos2(b.x - E, a.y), b), D::East, CursorIcon::ResizeEast),
            (Rect::from_min_size(a, vec2(C, C)), D::NorthWest, CursorIcon::ResizeNorthWest),
            (Rect::from_min_size(pos2(b.x - C, a.y), vec2(C, C)), D::NorthEast, CursorIcon::ResizeNorthEast),
            (Rect::from_min_size(pos2(a.x, b.y - C), vec2(C, C)), D::SouthWest, CursorIcon::ResizeSouthWest),
            (Rect::from_min_size(b - vec2(C, C), vec2(C, C)), D::SouthEast, CursorIcon::ResizeSouthEast),
        ];
        for (i, (rect, dir, cursor)) in zones.into_iter().enumerate() {
            let r = ui.interact(rect, Id::unique(("edge", i)), Sense::drag());
            if r.hovered() {
                ui.ctx().set_cursor_icon(cursor);
            }
            if r.drag_started() {
                ui.ctx().send_viewport_cmd(ViewportCommand::BeginResize(dir));
            }
        }
    }
}

fn spinner(ui: &Ui, c: Pos2, color: Color32) {
    let time = ui.input(|i| i.time);
    let on = (time * 10.0) as usize % 8;
    for i in 0..8 {
        let d = Vec2::angled(i as f32 / 8.0 * std::f32::consts::TAU);
        let fade = 1.0 - ((on + 8 - i) % 8) as f32 / 9.0;
        ui.painter().line_segment([c + d * 7.0, c + d * 13.0], Stroke::new(2.6, color.gamma_multiply(fade)));
    }
    ui.ctx().request_repaint_after(Duration::from_millis(50));
}

trait WithClip {
    fn with_clip(self, r: Rect) -> Self;
}
impl WithClip for Ui {
    fn with_clip(mut self, r: Rect) -> Self {
        self.set_clip_rect(r);
        self
    }
}

impl App {
    #[cfg(feature = "uitest")]
    pub fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if let Some(s) = &mut self.script {
            s.feed(ctx, raw);
            if let Some(dark) = s.theme.take() {
                self.set_dark(ctx, dark);
            }
        }
    }

    pub fn ui(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let full = ctx.content_rect();
        ui.set_clip_rect(full);
        self.receive(&ctx);

        let dt = ctx.input(|i| i.stable_dt).min(0.05);
        (self.fullscreen, self.maximized) =
            ctx.input(|i| (i.viewport().fullscreen.unwrap_or(false), i.viewport().maximized.unwrap_or(false)));
        if ctx.input(|i| i.pointer.is_moving() || i.pointer.any_down()) {
            self.last_move = Instant::now();
        }
        let dropped: Vec<PathBuf> =
            ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_owned()).collect());
        if !dropped.is_empty() {
            self.open(dropped);
        }

        let fade = if self.kit.calm { 0.0 } else { 0.3 };
        let shade = ctx.animate_bool_with_time(Id::unique("shade"), self.prefs.is_dark(), fade);
        self.kit.theme = Theme::mix(shade, self.prefs.is_dark());

        let mut actions = Vec::new();
        self.shortcuts(&ctx, &mut actions);

        // In full screen the controls retire if the mouse does not move.
        let idle = Duration::from_millis(2200);
        let awake = !self.fullscreen || self.popup.is_some() || self.last_move.elapsed() < idle;
        if self.fullscreen && awake {
            ctx.request_repaint_after(idle);
        }
        let chrome = ctx.animate_bool_with_time(Id::unique("chrome"), awake, if self.kit.calm { 0.0 } else { 0.22 });
        if !awake {
            ctx.set_cursor_icon(CursorIcon::None);
        }

        // Black is for viewing photos in full screen; the home screen and error
        // notices keep the theme background.
        let photo = self.folder.current().is_some_and(|p| !matches!(self.store.get(p), Some(Slot::Failed(_))));
        let black = self.fullscreen && photo && self.editing.is_none();
        ui.painter().rect_filled(full, 0.0, if black { Color32::BLACK } else { self.kit.theme.canvas });

        let time = if self.kit.calm { 0.0 } else { 0.24 };
        let ease = |x: f32| 1.0 - (1.0 - x).powi(3);
        let info_on = self.prefs.info && self.info.is_some() && self.folder.current().is_some();
        let info_k = ease(ctx.animate_bool_with_time(Id::unique("info"), info_on, time));
        let strip_on = self.prefs.filmstrip && !self.folder.files.is_empty() && self.slideshow.is_none();
        let strip_k = ease(ctx.animate_bool_with_time(Id::unique("strip-on"), strip_on, time));

        let top = if self.fullscreen { 0.0 } else { HEADER };
        let area = Rect::from_min_max(full.min, pos2(full.max.x - (INFO_W + 10.0) * info_k, full.max.y));
        let canvas = Rect::from_min_max(
            pos2(area.min.x, area.min.y + top),
            pos2(area.max.x, area.max.y - (STRIP + MARGIN) * strip_k),
        );

        if self.editing.is_some() {
            self.editor(ui, full, dt, &mut actions);
        } else {
            self.canvas(ui, full, canvas, dt, &mut actions);
            if chrome > 0.0 {
                let mut ui = ui.new_child(egui::UiBuilder::new().id_salt("chrome"));
                ui.set_clip_rect(full);
                ui.multiply_opacity(chrome);
                if info_k > 0.0 {
                    self.info_panel(&mut ui, full, HEADER, info_k);
                }
                if strip_k > 0.0 {
                    let off = vec2(0.0, (1.0 - strip_k) * (STRIP + MARGIN * 2.0));
                    self.filmstrip(&mut ui, area.translate(off), dt);
                }
                self.pills(&mut ui, area, &mut actions);
                self.header(&mut ui, full, &mut actions);
            }
        }
        let above = if self.editing.is_some() { 96.0 } else { MARGIN + STRIP * if self.slideshow.is_some() { 1.0 } else { strip_k } };
        self.toast_ui(ui, area, above);
        self.resize_edges(ui, full);
        self.popup(&ctx, &mut actions);
        self.dialog(&ctx);

        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let r = full.shrink(12.0);
            ui.painter().rect_stroke(r, 14.0, Stroke::new(3.0, self.kit.theme.accent), StrokeKind::Inside);
        }

        // Slideshow. Leaving full screen by any means ends it.
        if self.slideshow.is_some() {
            if self.fullscreen {
                self.slideshow_shown = true;
            } else if self.slideshow_shown {
                self.slideshow = None;
            }
        }
        if let Some(since) = self.slideshow {
            let left = SLIDE_SECONDS - since.elapsed().as_secs_f32();
            if left <= 0.0 {
                if self.folder.at(1).is_some() {
                    self.step_page(1, full.width());
                } else {
                    self.go_to(0);
                }
                self.slideshow = Some(Instant::now());
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after_secs(left);
            }
        }

        let ppp = ctx.pixels_per_point();
        for a in actions {
            let space = self.current().and_then(|p| self.space(&p, canvas, ppp));
            self.act(&ctx, a, space, full.width());
            ctx.request_repaint();
        }

        // Last step: window edge and corners, on top of everything.
        if !cfg!(windows) && !self.maximized && !self.fullscreen {
            let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Debug, Id::unique("frame")));
            let edge = Color32::from_black_alpha(46).lerp_to_gamma(Color32::from_white_alpha(38), self.kit.theme.shade);
            p.rect_stroke(full, CornerRadius::same(RADIUS as u8), Stroke::new(1.0, edge), StrokeKind::Inside);
            crate::glass::round_window(&p, full, RADIUS);
        }
    }
}
