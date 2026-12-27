//! Background loading: priority queue, image cache and thumbnails.

use crate::decode::{self, Decoded};
use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use std::collections::{HashMap, HashSet, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

pub const THUMB_SIDE: u32 = 128;

pub struct Loaded {
    /// Unique id of these pixels (texture key).
    pub uid: u64,
    pub img: Arc<Decoded>,
}

pub enum Slot {
    Loading(Instant),
    Ready(Loaded),
    Failed(String),
}

type Job = Box<dyn FnOnce() + Send>;

/// Shared queue; the key allows dropping jobs nobody wants anymore.
struct Queue {
    jobs: Mutex<VecDeque<(PathBuf, Job)>>,
    ready: Condvar,
}

impl Queue {
    fn start(threads: usize) -> Arc<Self> {
        let q = Arc::new(Self { jobs: Mutex::new(VecDeque::new()), ready: Condvar::new() });
        for _ in 0..threads {
            let q = q.clone();
            std::thread::spawn(move || {
                loop {
                    let mut jobs = q.jobs.lock().unwrap();
                    let job = loop {
                        match jobs.pop_front() {
                            Some((_, j)) => break j,
                            None => jobs = q.ready.wait(jobs).unwrap(),
                        }
                    };
                    drop(jobs);
                    job();
                }
            });
        }
        q
    }

    fn push(&self, key: PathBuf, urgent: bool, job: Job) {
        let mut jobs = self.jobs.lock().unwrap();
        if urgent { jobs.push_front((key, job)) } else { jobs.push_back((key, job)) }
        self.ready.notify_one();
    }

    /// Drops whatever fails `keep` and returns the removed keys.
    fn retain(&self, keep: impl Fn(&Path) -> bool) -> Vec<PathBuf> {
        let mut dropped = Vec::new();
        self.jobs.lock().unwrap().retain(|(k, _)| {
            let k_ok = keep(k);
            if !k_ok {
                dropped.push(k.clone());
            }
            k_ok
        });
        dropped
    }
}

enum Done {
    Image(PathBuf, Result<Decoded, String>),
    Thumb(PathBuf, Option<ColorImage>),
}

pub struct Store {
    ctx: Context,
    slots: HashMap<PathBuf, Slot>,
    rerender: HashSet<PathBuf>,
    thumbs: HashMap<PathBuf, Option<TextureHandle>>,
    images: Arc<Queue>,
    thumb_jobs: Arc<Queue>,
    tx: Sender<Done>,
    rx: Receiver<Done>,
    next_uid: u64,
}

fn guarded<T>(f: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    catch_unwind(AssertUnwindSafe(f))
        .unwrap_or_else(|_| Err(crate::i18n::t("El archivo está dañado", "The file is damaged").into()))
}

/// Gives the memory freed by decoding back to the system.
fn release_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: malloc_trim has no preconditions and is thread-safe.
    unsafe {
        libc::malloc_trim(0);
    }
}

impl Store {
    pub fn new(ctx: Context) -> Self {
        let (tx, rx) = channel();
        Self {
            ctx,
            slots: HashMap::new(),
            rerender: HashSet::new(),
            thumbs: HashMap::new(),
            images: Queue::start(3),
            thumb_jobs: Queue::start(2),
            tx,
            rx,
            next_uid: 1,
        }
    }

    pub fn get(&self, path: &Path) -> Option<&Slot> {
        self.slots.get(path)
    }

    pub fn ready(&self, path: &Path) -> Option<&Loaded> {
        match self.slots.get(path) {
            Some(Slot::Ready(l)) => Some(l),
            _ => None,
        }
    }

    fn enqueue(&self, path: &Path, urgent: bool, side: Option<u32>) {
        let (tx, ctx, p) = (self.tx.clone(), self.ctx.clone(), path.to_owned());
        self.images.push(
            path.to_owned(),
            urgent,
            Box::new(move || {
                let res = guarded(|| decode::load(&p, side));
                _ = tx.send(Done::Image(p, res));
                ctx.request_repaint();
            }),
        );
    }

    pub fn request(&mut self, path: &Path, urgent: bool) {
        if !self.slots.contains_key(path) {
            self.slots.insert(path.to_owned(), Slot::Loading(Instant::now()));
            self.enqueue(path, urgent, None);
        }
    }

    /// Re-reads a file that changed, without removing what is on screen.
    pub fn reload(&mut self, path: &Path) {
        self.thumbs.remove(path);
        self.rerender.remove(path);
        if self.slots.contains_key(path) {
            self.enqueue(path, true, None);
        }
    }

    /// Asks for more detail after zooming in. Does not ask twice.
    pub fn sharpen(&mut self, path: &Path, side: u32) {
        if self.rerender.insert(path.to_owned()) {
            self.enqueue(path, true, Some(side));
        }
    }

    /// Keeps only the given images (the visible one and its neighbors).
    pub fn keep_only(&mut self, keep: &[&Path]) {
        for p in self.images.retain(|p| keep.contains(&p)) {
            self.rerender.remove(&p);
        }
        self.slots.retain(|p, _| keep.contains(&p.as_path()));
        self.rerender.retain(|p| keep.contains(&p.as_path()));
        // Neighbors are not zoomed in: the light version is enough.
        for p in keep.iter().skip(1) {
            if let Some(Slot::Ready(l)) = self.slots.get_mut(*p)
                && !l.img.vector
                && let Some(img) = Arc::get_mut(&mut l.img)
                && img.reduce()
            {
                self.next_uid += 1;
                l.uid = self.next_uid;
            }
        }
        release_memory();
    }

    pub fn thumb(&mut self, path: &Path) -> Option<&TextureHandle> {
        if !self.thumbs.contains_key(path) {
            self.thumbs.insert(path.to_owned(), None);
            let (tx, ctx, p) = (self.tx.clone(), self.ctx.clone(), path.to_owned());
            self.thumb_jobs.push(
                path.to_owned(),
                true,
                Box::new(move || {
                    let img = guarded(|| Ok(decode::thumbnail(&p, THUMB_SIDE))).ok().flatten();
                    _ = tx.send(Done::Thumb(p, img));
                    ctx.request_repaint();
                }),
            );
        }
        self.thumbs.get(path)?.as_ref()
    }

    /// Forgets pending thumbnails that are no longer visible.
    pub fn keep_thumbs(&mut self, visible: &[PathBuf]) {
        for p in self.thumb_jobs.retain(|p| visible.iter().any(|v| v == p)) {
            self.thumbs.remove(&p);
        }
        if self.thumbs.len() > 600 {
            self.thumbs.retain(|p, t| t.is_none() || visible.contains(p));
        }
    }

    pub fn poll(&mut self) {
        let mut any = false;
        while let Ok(done) = self.rx.try_recv() {
            any = true;
            match done {
                Done::Image(p, res) => {
                    let Some(slot) = self.slots.get_mut(&p) else { continue };
                    match res {
                        Ok(img) => {
                            self.rerender.remove(&p);
                            self.next_uid += 1;
                            *slot = Slot::Ready(Loaded { uid: self.next_uid, img: Arc::new(img) });
                        }
                        Err(_) if matches!(slot, Slot::Ready(_)) => {}
                        Err(e) => *slot = Slot::Failed(e),
                    }
                }
                Done::Thumb(p, Some(img)) => {
                    let tex = self.ctx.load_texture("thumb", img, TextureOptions::LINEAR);
                    self.thumbs.insert(p, Some(tex));
                }
                Done::Thumb(..) => {}
            }
        }
        if any {
            release_memory();
        }
    }
}
