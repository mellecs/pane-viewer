//! Window and event loop: ties together winit, egui and the CPU painter.

use crate::app::App;
use crate::raster::{self, Renderer};
#[cfg(target_os = "linux")]
use crate::wayland;
use egui::{ViewportBuilder, ViewportId, ViewportInfo};
use egui_winit::ActionRequested;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::{Window, WindowId};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

enum Event {
    Repaint { when: Instant, pass: u64 },
    Access(accesskit_winit::Event),
}

impl From<accesskit_winit::Event> for Event {
    fn from(e: accesskit_winit::Event) -> Self {
        Self::Access(e)
    }
}

enum Surface {
    #[cfg(target_os = "linux")]
    Wayland(wayland::Surface),
    Other(softbuffer::Surface<Arc<Window>, Arc<Window>>),
}

impl Surface {
    fn new(window: &Arc<Window>) -> Res<Self> {
        #[cfg(target_os = "linux")]
        if let Some(s) = wayland::Surface::new(window)? {
            return Ok(Self::Wayland(s));
        }
        let ctx = softbuffer::Context::new(window.clone())?;
        Ok(Self::Other(softbuffer::Surface::new(&ctx, window.clone())?))
    }

    fn present(&mut self, window: &Window, [w, h]: [u32; 2], draw: impl FnOnce(&mut [u32])) -> Res<()> {
        match self {
            #[cfg(target_os = "linux")]
            Self::Wayland(s) => s.present([w, h], draw),
            Self::Other(s) => {
                let (Some(w), Some(h)) = (NonZeroU32::new(w), NonZeroU32::new(h)) else { return Ok(()) };
                s.resize(w, h)?;
                let mut b = s.buffer_mut()?;
                draw(&mut b);
                window.pre_present_notify();
                b.present()?;
                // Wait for Windows to compose: this paces the animations.
                #[cfg(windows)]
                crate::desktop::wait_for_composition();
                Ok(())
            }
        }
    }
}

struct Running {
    // Order matters: the surface is dropped before the window.
    surface: Surface,
    input: egui_winit::State,
    window: Arc<Window>,
    info: ViewportInfo,
    renderer: Renderer,
    app: App,
    #[cfg(windows)]
    ctrl: bool,
}

struct Host {
    ctx: egui::Context,
    proxy: EventLoopProxy<Event>,
    builder: ViewportBuilder,
    paths: Vec<PathBuf>,
    running: Option<Running>,
    next: Option<Instant>,
    error: Option<Box<dyn std::error::Error>>,
}

impl Host {
    fn start(&mut self, el: &ActiveEventLoop) -> Res<Running> {
        // AccessKit must be hooked up before the window becomes visible.
        let builder = self.builder.clone().with_visible(false);
        let window = Arc::new(egui_winit::create_window(&self.ctx, el, &builder)?);
        let scale = Some(window.scale_factor() as f32);
        // Also limits the width of the glyph atlas, which egui allocates whole.
        let mut input = egui_winit::State::new(self.ctx.clone(), ViewportId::ROOT, el, scale, None, Some(2048));
        input.init_accesskit(el, &window, self.proxy.clone());
        #[cfg(windows)]
        crate::desktop::dress_window(&window);
        window.set_visible(true);
        let surface = Surface::new(&window)?;
        let mut info = ViewportInfo::default();
        egui_winit::update_viewport_info(&mut info, &self.ctx, &window, true);
        let app = App::new(&self.ctx, std::mem::take(&mut self.paths));
        window.request_redraw();
        Ok(Running {
            surface,
            input,
            window,
            info,
            renderer: Renderer::default(),
            app,
            #[cfg(windows)]
            ctrl: false,
        })
    }

    fn fail(&mut self, el: &ActiveEventLoop, e: Box<dyn std::error::Error>) {
        self.error = Some(e);
        el.exit();
    }
}

impl Running {
    /// Runs the interface and paints. Returns `true` if it should close.
    fn frame(&mut self, ctx: &egui::Context, el: &ActiveEventLoop) -> Res<bool> {
        #[cfg(feature = "uitest")]
        let began = Instant::now();
        egui_winit::update_viewport_info(&mut self.info, ctx, &self.window, false);
        let mut raw = self.input.take_egui_input(&self.window);
        raw.viewports = std::iter::once((ViewportId::ROOT, self.info.clone())).collect();
        #[cfg(feature = "uitest")]
        self.app.raw_input_hook(ctx, &mut raw);
        let mut out = ctx.run_ui(raw, |ui| self.app.ui(ui));
        self.info.events.clear();
        self.input.handle_platform_output_with_event_loop(&self.window, el, out.platform_output);

        self.renderer.update(&mut out.textures_delta);
        let scene = ctx.tessellate(out.shapes, out.pixels_per_point);
        let size: [u32; 2] = self.window.inner_size().into();
        let mut actions = Vec::new();
        for (_, v) in out.viewport_output {
            egui_winit::process_viewport_commands(ctx, &mut self.info, v.commands, &self.window, &mut actions);
        }
        if size[0] > 0 && size[1] > 0 {
            let (r, w) = (&self.renderer, size[0] as usize);
            self.surface.present(&self.window, size, |screen| {
                r.paint(screen, w, out.pixels_per_point, &scene);
                #[cfg(feature = "uitest")]
                if std::env::var_os("PANE_VIEWER_TIMES").is_some() {
                    println!("frame {w} {}", began.elapsed().as_micros());
                }
                let wanted = |a: &ActionRequested| matches!(a, ActionRequested::Screenshot(_));
                if actions.iter().any(wanted) {
                    let shot = Arc::new(raster::screenshot(screen, w));
                    for a in actions.extract_if(.., |a| wanted(a)) {
                        if let ActionRequested::Screenshot(cb) = a {
                            cb.complete(shot.clone());
                        }
                    }
                }
            })?;
        }
        self.renderer.free(&mut out.textures_delta);
        Ok(self.info.close_requested())
    }
}

impl ApplicationHandler<Event> for Host {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.running.is_none() {
            match self.start(el) {
                Ok(r) => self.running = Some(r),
                Err(e) => self.fail(el, e),
            }
        }
    }

    fn new_events(&mut self, _: &ActiveEventLoop, _: StartCause) {
        if self.next.is_some_and(|t| t <= Instant::now()) {
            self.next = None;
            if let Some(r) = &self.running {
                r.window.request_redraw();
            }
        }
    }

    fn user_event(&mut self, _: &ActiveEventLoop, event: Event) {
        let Some(r) = &mut self.running else { return };
        match event {
            Event::Repaint { when, pass } => {
                // A request older than the last frame has already been served.
                let now = self.ctx.cumulative_pass_nr_for(ViewportId::ROOT);
                if now == pass || now == pass + 1 {
                    if when <= Instant::now() {
                        r.window.request_redraw();
                    } else {
                        self.next = Some(self.next.map_or(when, |t| t.min(when)));
                    }
                }
            }
            Event::Access(e) => {
                use accesskit_winit::WindowEvent as Access;
                match e.window_event {
                    Access::InitialTreeRequested => self.ctx.enable_accesskit(),
                    Access::ActionRequested(req) => r.input.on_accesskit_action_request(req),
                    Access::AccessibilityDeactivated => self.ctx.disable_accesskit(),
                }
                r.window.request_redraw();
            }
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        let Some(r) = &mut self.running else { return };
        #[cfg(windows)]
        if let WindowEvent::ModifiersChanged(m) = &event {
            r.ctrl = m.state().control_key();
        }
        match event {
            WindowEvent::RedrawRequested => match r.frame(&self.ctx, el) {
                Ok(true) => el.exit(),
                Ok(false) => {}
                Err(e) => self.fail(el, e),
            },
            WindowEvent::CloseRequested | WindowEvent::Destroyed => el.exit(),
            // egui only understands text and images; copied files are pasted here.
            #[cfg(windows)]
            WindowEvent::KeyboardInput { event: ref key, .. }
                if key.state.is_pressed()
                    && r.ctrl
                    && key.logical_key.to_text().is_some_and(|k| k.eq_ignore_ascii_case("v"))
                    && let Some(files) = crate::desktop::copied_files() =>
            {
                r.input.egui_input_mut().events.push(egui::Event::Paste(files));
                r.window.request_redraw();
            }
            event => {
                if r.input.on_window_event(&r.window, &event).repaint {
                    r.window.request_redraw();
                }
            }
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        el.set_control_flow(self.next.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        self.running = None;
    }
}

pub fn run(builder: ViewportBuilder, paths: Vec<PathBuf>) -> Res<()> {
    let el = EventLoop::<Event>::with_user_event().build()?;
    let ctx = egui::Context::default();
    ctx.set_embed_viewports(true);
    let proxy = el.create_proxy();
    let p = std::sync::Mutex::new(proxy.clone());
    ctx.set_request_repaint_callback(move |info| {
        // A huge delay means “never”.
        let Some(when) = Instant::now().checked_add(info.delay) else { return };
        if let Ok(p) = p.lock() {
            _ = p.send_event(Event::Repaint { when, pass: info.current_cumulative_pass_nr });
        }
    });
    let mut host = Host { ctx, proxy, builder, paths, running: None, next: None, error: None };
    el.run_app(&mut host)?;
    host.error.map_or(Ok(()), Err)
}
