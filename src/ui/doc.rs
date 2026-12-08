//! One open file, shared by every pane that shows it: its render thread, the
//! rendered pages and what has been learned about it.

use super::pane::Pane;
use ghostpdf::cache::Cache;
use ghostpdf::edit::{self, History, Item, Plan, Stamp};
use ghostpdf::engine::{Heading, Link};
use ghostpdf::marks::{Field, Seen};
use ghostpdf::worker::{self, Handle, Job, Reply, Request};
use gtk4::prelude::*;
use gtk4::{cairo, gio, glib};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::Duration;

/// Marks with the page each is on.
pub type PageMarks = Rc<Vec<(usize, Seen)>>;
pub type PageFields = Rc<Vec<(usize, Field)>>;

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
    marks: RefCell<HashMap<usize, Rc<Vec<Seen>>>>,
    marks_asked: RefCell<HashSet<usize>>,
    /// Every mark in the file, once the panel has asked.
    pub all_marks: RefCell<Option<PageMarks>>,
    all_asked: Cell<bool>,
    /// The form fields, if the file has a form.
    pub fields: RefCell<Option<PageFields>>,
    /// Rises when marks change, so pages are drawn again.
    pub rev: Cell<u32>,
    /// The pages on show, to tell a change of marks from a change of pages.
    shown: RefCell<Vec<Item>>,
    keep_pictures: Cell<bool>,
    failed: RefCell<HashSet<Job>>,
    sent: RefCell<Vec<Job>>,
    panes: RefCell<Vec<Weak<Pane>>>,
    monitor: RefCell<Option<gio::FileMonitor>>,
    reload_due: Cell<bool>,
    history: RefCell<History>,
    /// The file as it was read or last saved.
    stamp: Cell<Option<Stamp>>,
    after_save: RefCell<Option<Box<dyn FnOnce()>>>,
    /// While the file is being written, no further edits are taken.
    saving: Cell<bool>,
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
            marks: RefCell::default(),
            marks_asked: RefCell::default(),
            all_marks: RefCell::default(),
            all_asked: Cell::new(false),
            fields: RefCell::default(),
            rev: Cell::new(0),
            shown: RefCell::default(),
            keep_pictures: Cell::new(false),
            failed: RefCell::default(),
            sent: RefCell::default(),
            panes: RefCell::default(),
            monitor: RefCell::default(),
            reload_due: Cell::new(false),
            history: RefCell::default(),
            stamp: Cell::default(),
            after_save: RefCell::default(),
            saving: Cell::new(false),
        });
        doc.start();
        doc.watch();
        doc
    }

    /// Start (or restart) the render thread and forget what came from the old one.
    fn start(self: &Rc<Self>) {
        self.history.borrow_mut().clear();
        self.shown.borrow_mut().clear();
        self.keep_pictures.set(false);
        self.stamp.set(edit::stamp(&self.path));
        self.forget_renders();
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

    fn forget_renders(&self) {
        // Where fields are depends on the pages; values alone may linger.
        self.fields.borrow_mut().take();
        self.pages.borrow_mut().clear();
        self.thumbs.borrow_mut().clear();
        self.forget_details();
    }

    /// What was learned about the pages, but not their pictures.
    fn forget_details(&self) {
        self.marks.borrow_mut().clear();
        self.marks_asked.borrow_mut().clear();
        self.all_marks.borrow_mut().take();
        self.all_asked.set(false);
        self.links.borrow_mut().clear();
        self.links_asked.borrow_mut().clear();
        self.failed.borrow_mut().clear();
        self.sent.borrow_mut().clear();
    }

    /// Unsaved page edits.
    pub fn dirty(&self) -> bool {
        self.history.borrow().dirty()
    }

    /// The pages as they are now; `None` while loading or saving.
    pub fn plan(&self) -> Option<Plan> {
        if self.saving.get() {
            return None;
        }
        self.history.borrow().current().cloned()
    }

    fn show(&self, plan: Option<Plan>) {
        if let Some(plan) = plan {
            let moved = *self.shown.borrow() != plan.pages;
            for pane in self.live_panes() {
                pane.before_reload(moved);
            }
            // With the same pages, the old pictures serve until the new arrive.
            self.keep_pictures.set(!moved);
            *self.shown.borrow_mut() = plan.pages.clone();
            self.send(Request::Edit(plan));
        }
    }

    pub fn apply(&self, plan: Plan) {
        self.history.borrow_mut().push(plan.clone());
        self.show(Some(plan));
    }

    pub fn undo(self: &Rc<Self>) {
        if self.saving.get() {
            return;
        }
        let plan = self.history.borrow_mut().undo().cloned();
        // Back to the file itself, which someone else may have changed since.
        if plan.is_some() && !self.dirty() && edit::stamp(&self.path) != self.stamp.get() {
            self.reload();
        } else {
            self.show(plan);
        }
    }

    pub fn redo(&self) {
        if self.saving.get() {
            return;
        }
        let plan = self.history.borrow_mut().redo().cloned();
        self.show(plan);
    }

    /// Save over the file itself, then run `then` if it worked.
    pub fn save(&self, then: impl FnOnce() + 'static) {
        let Some(plan) = self.plan() else { return };
        *self.after_save.borrow_mut() = Some(Box::new(then));
        self.saving.set(true);
        self.send(Request::Save {
            plan,
            to: self.path.clone(),
            expect: self.stamp.get(),
        });
    }

    /// Write `plan` to another file; the open one stays as it is.
    pub fn save_as(&self, plan: Plan, to: PathBuf) {
        if to == self.path {
            self.save(|| ());
        } else {
            self.send(Request::Save {
                plan,
                to,
                expect: None,
            });
        }
    }

    fn reload(self: &Rc<Self>) {
        for pane in self.live_panes() {
            pane.before_reload(true);
        }
        self.start();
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
                // Our own save leaves the stamp matching.
                if !doc.path.is_file() || edit::stamp(&doc.path) == doc.stamp.get() {
                    return;
                }
                if doc.dirty() {
                    for pane in doc.live_panes() {
                        pane.message("changed on disk · Ctrl+Shift+S saves your version elsewhere");
                    }
                } else {
                    doc.reload();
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

    pub fn marks_on(&self, page: usize) -> Option<Rc<Vec<Seen>>> {
        self.marks.borrow().get(&page).cloned()
    }

    pub fn mark(&self, page: usize, index: usize) -> Option<Seen> {
        self.marks_on(page)?.get(index).cloned()
    }

    pub fn want_marks(&self, page: usize) {
        if self.marks_asked.borrow_mut().insert(page) {
            self.send(Request::Marks(page));
        }
    }

    pub fn want_all_marks(&self) {
        if matches!(*self.status.borrow(), Status::Ready) && !self.all_asked.replace(true) {
            self.send(Request::AllMarks);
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
            // What is on screen or next to it stays cached, or it would be
            // rendered again and again.
            pages.pin(
                wants
                    .iter()
                    .flat_map(|w| w.visible.iter().chain(&w.ahead).copied())
                    .collect(),
            );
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
        thumbs.pin(
            wants
                .iter()
                .flat_map(|w| w.thumbs.iter().copied())
                .collect(),
        );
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

    fn receive(self: &Rc<Self>, reply: Reply) {
        let panes = self.live_panes();
        match reply {
            Reply::NeedPassword { wrong } => self.set_status(Status::Password { wrong }),
            Reply::Failed(why) => self.set_status(Status::Failed(why)),
            Reply::Opened {
                sizes,
                outline,
                form,
            } => {
                if self.history.borrow().current().is_none() {
                    self.history.borrow_mut().reset(sizes.len());
                    *self.shown.borrow_mut() = Plan::unchanged(sizes.len()).pages;
                }
                if self.keep_pictures.take() {
                    self.rev.set(self.rev.get().wrapping_add(1));
                    self.forget_details();
                } else {
                    self.forget_renders();
                }
                if form {
                    self.send(Request::Fields);
                }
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
                    // Asked for before an edit took pages away.
                    Err(_) if job.page >= self.sizes.borrow().len() => {}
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
            Reply::Marks { page, marks } => {
                self.marks.borrow_mut().insert(page, Rc::new(marks));
                for pane in &panes {
                    pane.view.area.queue_draw();
                }
            }
            Reply::Fields(fields) => {
                let first = self.fields.borrow().is_none();
                *self.fields.borrow_mut() = Some(Rc::new(fields));
                for pane in &panes {
                    if first && !self.dirty() {
                        pane.message("this file has a form · Tab moves between fields");
                    }
                    pane.view.area.queue_draw();
                }
            }
            Reply::AllMarks(marks) => {
                *self.all_marks.borrow_mut() = Some(Rc::new(marks));
                for pane in &panes {
                    pane.marks_listed();
                }
            }
            Reply::EditFailed(why) => {
                self.history.borrow_mut().undo();
                for pane in &panes {
                    pane.update_status();
                    pane.message(&why);
                }
            }
            Reply::Saved { to, pages, result } => {
                let own = to == self.path;
                let then = own.then(|| self.after_save.borrow_mut().take()).flatten();
                let text = match &result {
                    Ok(()) => format!("saved {pages} pages to {}", to.display()),
                    Err(why) => format!("not saved: {why}"),
                };
                if own {
                    self.saving.set(false);
                }
                if own && result.is_ok() {
                    // The saved file's pages are now simply its own.
                    *self.shown.borrow_mut() = Plan::unchanged(pages).pages;
                    self.history.borrow_mut().reset(pages);
                    self.stamp.set(edit::stamp(&self.path));
                }
                for pane in &panes {
                    pane.update_status();
                    pane.message(&text);
                }
                if let (Some(then), true) = (then, result.is_ok()) {
                    then();
                }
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
