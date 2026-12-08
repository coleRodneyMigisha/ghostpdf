//! One open file, shared by every pane that shows it: its render thread, the
//! rendered pages and what has been learned about it.

use super::pane::Pane;
use ghostpdf::cache::Cache;
use ghostpdf::engine::{Heading, Link};
use ghostpdf::worker::{self, Handle, Job, Reply, Request};
use gtk4::prelude::*;
use gtk4::{cairo, gio, glib};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::Duration;

const THUMB_BYTES: usize = 12 << 20;

#[derive(Clone, Default)]
pub enum Status {
    #[default]
    Loading,
    Password {
        wrong: bool,
    },
    Ready,
    Failed(String),
}

pub struct Doc {
    pub path: PathBuf,
    handle: RefCell<Option<Handle>>,
    pub status: RefCell<Status>,
    pub sizes: RefCell<Rc<Vec<(f32, f32)>>>,
    pub outline: RefCell<Rc<Vec<Heading>>>,
    pub pages: RefCell<Cache<Job, cairo::ImageSurface>>,
    pub thumbs: RefCell<Cache<Job, cairo::ImageSurface>>,
    pub links: RefCell<HashMap<usize, Vec<Link>>>,
    links_asked: RefCell<HashSet<usize>>,
    failed: RefCell<HashSet<Job>>,
    sent: RefCell<Vec<Job>>,
    panes: RefCell<Vec<Weak<Pane>>>,
    cache_bytes: usize,
    monitor: RefCell<Option<gio::FileMonitor>>,
    reload_due: Cell<bool>,
}

impl Doc {
    pub fn open(path: PathBuf, cache_mb: usize) -> Rc<Doc> {
        let doc = Rc::new(Doc {
            path,
            handle: RefCell::default(),
            status: RefCell::default(),
            sizes: RefCell::default(),
            outline: RefCell::default(),
            pages: RefCell::new(Cache::new(cache_mb << 20)),
            thumbs: RefCell::new(Cache::new(THUMB_BYTES)),
            links: RefCell::default(),
            links_asked: RefCell::default(),
            failed: RefCell::default(),
            sent: RefCell::default(),
            panes: RefCell::default(),
            cache_bytes: cache_mb << 20,
            monitor: RefCell::default(),
            reload_due: Cell::new(false),
        });
        doc.start();
        doc.watch();
        doc
    }

    /// Start (or restart) the render thread and forget what came from the old one.
    fn start(self: &Rc<Self>) {
        self.pages.borrow_mut().clear();
        self.thumbs.borrow_mut().clear();
        self.links.borrow_mut().clear();
        self.links_asked.borrow_mut().clear();
        self.failed.borrow_mut().clear();
        self.sent.borrow_mut().clear();
        let (handle, replies) = worker::spawn(self.path.clone());
        *self.handle.borrow_mut() = Some(handle);
        let doc = Rc::downgrade(self);
        // Ends when the thread does: after its handle is dropped or replaced.
        glib::spawn_future_local(async move {
            while let Ok(reply) = replies.recv().await {
                let Some(doc) = doc.upgrade() else { break };
                doc.receive(reply);
            }
        });
    }

    /// Reload when another program changes the file, once it has gone quiet.
    fn watch(self: &Rc<Self>) {
        let file = gio::File::for_path(&self.path);
        let Ok(monitor) =
            file.monitor_file(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
        else {
            return;
        };
        let doc = Rc::downgrade(self);
        monitor.connect_changed(move |_, _, _, event| {
            use gio::FileMonitorEvent as E;
            if !matches!(
                event,
                E::ChangesDoneHint | E::Created | E::MovedIn | E::Renamed
            ) {
                return;
            }
            let Some(doc) = doc.upgrade() else { return };
            if doc.reload_due.replace(true) {
                return;
            }
            let doc = Rc::downgrade(&doc);
            glib::timeout_add_local_once(Duration::from_millis(400), move || {
                let Some(doc) = doc.upgrade() else { return };
                doc.reload_due.set(false);
                if doc.path.is_file() {
                    for pane in doc.live_panes() {
                        pane.before_reload();
                    }
                    doc.start();
                }
            });
        });
        *self.monitor.borrow_mut() = Some(monitor);
    }

    pub fn attach(&self, pane: &Rc<Pane>) {
        self.panes.borrow_mut().push(Rc::downgrade(pane));
    }

    pub fn detach(&self, pane: &Pane) {
        self.panes.borrow_mut().retain(|p| {
            p.upgrade()
                .is_some_and(|p| !std::ptr::eq(Rc::as_ptr(&p), pane))
        });
        self.refresh();
    }

    fn live_panes(&self) -> Vec<Rc<Pane>> {
        self.panes
            .borrow()
            .iter()
            .filter_map(Weak::upgrade)
            .collect()
    }

    pub fn send(&self, request: Request) {
        if let Some(handle) = self.handle.borrow().as_ref() {
            handle.send(request);
        }
    }

    pub fn want_links(&self, page: usize) {
        if self.links_asked.borrow_mut().insert(page) {
            self.send(Request::Links(page));
        }
    }

    /// Tell the render thread what the panes need now: pages on screen first,
    /// then their neighbours, then thumbnails.
    pub fn refresh(&self) {
        let panes = self.live_panes();
        let wants: Vec<_> = panes.iter().map(|p| p.wants()).collect();
        let failed = self.failed.borrow();
        let mut list = Vec::new();
        {
            let mut pages = self.pages.borrow_mut();
            // The cache must hold everything wanted, or rendering would never settle.
            let needed: usize = wants
                .iter()
                .flat_map(|w| w.visible.iter().chain(&w.ahead))
                .map(|j| self.bytes_of(j))
                .sum();
            pages.set_budget(self.cache_bytes.max(needed));
            let groups = [
                wants.iter().flat_map(|w| &w.visible).collect::<Vec<_>>(),
                wants.iter().flat_map(|w| &w.ahead).collect(),
            ];
            for job in groups.into_iter().flatten() {
                if pages.get(job).is_none() && !failed.contains(job) && !list.contains(job) {
                    list.push(*job);
                }
            }
        }
        let mut thumbs = self.thumbs.borrow_mut();
        for job in wants.iter().flat_map(|w| &w.thumbs) {
            if thumbs.get(job).is_none() && !failed.contains(job) && !list.contains(job) {
                list.push(*job);
            }
        }
        if *self.sent.borrow() != list {
            *self.sent.borrow_mut() = list.clone();
            self.send(Request::Render(list));
        }
    }

    fn bytes_of(&self, job: &Job) -> usize {
        let (w, h) = self
            .sizes
            .borrow()
            .get(job.page)
            .copied()
            .unwrap_or((1.0, 1.0));
        let width = job.width as usize;
        width * (width as f64 * f64::from(h) / f64::from(w.max(1.0))) as usize * 4
    }

    fn receive(self: &Rc<Self>, reply: Reply) {
        let panes = self.live_panes();
        match reply {
            Reply::NeedPassword { wrong } => self.set_status(Status::Password { wrong }),
            Reply::Failed(why) => self.set_status(Status::Failed(why)),
            Reply::Opened { sizes, outline } => {
                *self.sizes.borrow_mut() = Rc::new(sizes);
                *self.outline.borrow_mut() = Rc::new(outline);
                self.set_status(Status::Ready);
            }
            Reply::Rendered { job, bitmap } => {
                self.sent.borrow_mut().retain(|j| *j != job);
                let surface = bitmap.and_then(|b| {
                    let (w, h) = (b.width as i32, b.height as i32);
                    cairo::ImageSurface::create_for_data(
                        b.pixels,
                        cairo::Format::ARgb32,
                        w,
                        h,
                        w * 4,
                    )
                    .map_err(|e| e.to_string())
                });
                match surface {
                    Ok(surface) => {
                        let size = surface.width() as usize * surface.height() as usize * 4;
                        let thumb = panes.iter().any(|p| p.wants().thumbs.contains(&job));
                        let cache = if thumb { &self.thumbs } else { &self.pages };
                        cache.borrow_mut().insert(job, surface, size);
                        for pane in &panes {
                            pane.rendered();
                        }
                    }
                    Err(why) => {
                        self.failed.borrow_mut().insert(job);
                        for pane in &panes {
                            pane.message(&format!("page {}: {why}", job.page + 1));
                        }
                    }
                }
                self.refresh();
            }
            Reply::Found {
                id,
                page,
                rects,
                left,
            } => {
                for pane in &panes {
                    pane.found(id, page, &rects, left);
                }
            }
            Reply::Selected {
                id,
                page,
                selection,
            } => {
                for pane in &panes {
                    pane.selected(id, page, &selection);
                }
            }
            Reply::Links { page, links } => {
                self.links.borrow_mut().insert(page, links);
            }
        }
    }

    fn set_status(&self, status: Status) {
        *self.status.borrow_mut() = status;
        for pane in self.live_panes() {
            pane.status_changed();
        }
        self.refresh();
    }
}
