//! Wayland presentation through shared memory (`wl_shm`) with transparency,
//! which `softbuffer` does not offer.

use memmap2::MmapMut;
use std::fs::File;
use std::os::fd::{AsFd, FromRawFd};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use wayland_backend::client::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_buffer, wl_registry, wl_shm, wl_shm_pool, wl_surface};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use winit::window::Window;

/// With more busy buffers than this, wait for the compositor.
const MAX_BUFFERS: usize = 3;

struct State;

struct Buffer {
    map: MmapMut,
    buffer: wl_buffer::WlBuffer,
    size: [u32; 2],
    free: Arc<AtomicBool>,
}

impl Drop for Buffer {
    fn drop(&mut self) {
        self.buffer.destroy();
    }
}

pub struct Surface {
    buffers: Vec<Buffer>,
    surface: wl_surface::WlSurface,
    shm: wl_shm::WlShm,
    queue: EventQueue<State>,
    conn: Connection,
    /// Owns the Wayland pointers: dropped last.
    window: Arc<Window>,
}

type Res<T> = Result<T, Box<dyn std::error::Error>>;

impl Surface {
    /// `None` if the window is not a Wayland one.
    pub fn new(window: &Arc<Window>) -> Res<Option<Self>> {
        let (RawDisplayHandle::Wayland(d), RawWindowHandle::Wayland(s)) =
            (window.display_handle()?.as_raw(), window.window_handle()?.as_raw())
        else {
            return Ok(None);
        };
        // SAFETY: both pointers are valid while `window`, which we keep, is alive.
        let conn = Connection::from_backend(unsafe { Backend::from_foreign_display(d.display.as_ptr().cast()) });
        let (globals, queue) = registry_queue_init::<State>(&conn)?;
        let shm = globals.bind(&queue.handle(), 1..=1, ())?;
        // SAFETY: same as above.
        let id = unsafe { ObjectId::from_ptr(wl_surface::WlSurface::interface(), s.surface.as_ptr().cast())? };
        let surface = wl_surface::WlSurface::from_id(&conn, id)?;
        Ok(Some(Self { buffers: Vec::new(), surface, shm, queue, conn, window: window.clone() }))
    }

    fn create(&self, [w, h]: [u32; 2]) -> Res<Buffer> {
        let bytes = w as usize * h as usize * 4;
        // SAFETY: null-terminated name; the new descriptor is owned by `File`.
        let file = unsafe {
            let fd = libc::memfd_create(c"pane-viewer".as_ptr(), libc::MFD_CLOEXEC);
            if fd < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            File::from_raw_fd(fd)
        };
        file.set_len(bytes as u64)?;
        // SAFETY: the file is anonymous and only shared with the compositor.
        let map = unsafe { MmapMut::map_mut(&file)? };
        let qh = self.queue.handle();
        let free = Arc::new(AtomicBool::new(true));
        let pool = self.shm.create_pool(file.as_fd(), bytes as i32, &qh, ());
        let format = wl_shm::Format::Argb8888;
        let buffer = pool.create_buffer(0, w as i32, h as i32, w as i32 * 4, format, &qh, free.clone());
        pool.destroy();
        Ok(Buffer { map, buffer, size: [w, h], free })
    }

    /// Paints with `draw` into a free buffer and shows it.
    pub fn present(&mut self, size: [u32; 2], draw: impl FnOnce(&mut [u32])) -> Res<()> {
        self.queue.dispatch_pending(&mut State)?;
        let i = loop {
            // The compositor may still be reading the busy ones: leave them alone.
            self.buffers.retain(|b| b.size == size || !b.free.load(Ordering::Acquire));
            if let Some(i) = self.buffers.iter().position(|b| b.free.load(Ordering::Acquire)) {
                break i;
            }
            if self.buffers.len() < MAX_BUFFERS {
                let b = self.create(size)?;
                self.buffers.push(b);
                break self.buffers.len() - 1;
            }
            self.queue.blocking_dispatch(&mut State)?;
        };
        let b = &mut self.buffers[i];
        draw(bytemuck::cast_slice_mut(&mut b.map));
        self.window.pre_present_notify();
        b.free.store(false, Ordering::Release);
        self.surface.attach(Some(&b.buffer), 0, 0);
        if self.surface.version() >= 4 {
            self.surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
        } else {
            self.surface.damage(0, 0, i32::MAX, i32::MAX);
        }
        self.surface.commit();
        self.conn.flush()?;
        Ok(())
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm::WlShm, ()> for State {
    fn event(_: &mut Self, _: &wl_shm::WlShm, _: wl_shm::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<wl_shm_pool::WlShmPool, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_shm_pool::WlShmPool,
        _: wl_shm_pool::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_buffer::WlBuffer, Arc<AtomicBool>> for State {
    fn event(
        _: &mut Self,
        _: &wl_buffer::WlBuffer,
        event: wl_buffer::Event,
        free: &Arc<AtomicBool>,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event {
            free.store(true, Ordering::Release);
        }
    }
}
