//! The pages themselves: one column, drawn only where it is visible.

use super::filling::HANDLE;
use super::marking::Tool;
use super::pane::Pane;
use ghostpdf::engine::{Rect, Selection, Target};
use ghostpdf::layout::{Layout, MAX_ZOOM, MIN_ZOOM};
use ghostpdf::marks::{COLOURS, FieldKind, Kind};
use ghostpdf::theme::Rgb;
use ghostpdf::worker::{Job, Request};
use gtk4::prelude::*;
use gtk4::{cairo, gdk, gio, glib};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Space beside and above the pages, and between them.
const MARGIN: f64 = 12.0;
const GAP: f64 = 12.0;
/// The largest bitmap rendered for one page; beyond it the page is scaled up.
const MAX_PIXELS: f64 = 12.0e6;

#[derive(Default)]
struct Selecting {
    /// Replies for older drags are ignored.
    id: u64,
    page: usize,
    from: (f32, f32),
    waiting: bool,
    /// The end point to ask for once the current answer arrives.
    next: Option<(f32, f32)>,
    result: Selection,
}

pub struct View {
    pub root: gtk4::Box,
    pub area: gtk4::DrawingArea,
    /// Holds the area, with the mark bar and note editor floating over it.
    pub overlay: gtk4::Overlay,
    pub vadj: gtk4::Adjustment,
    pub hadj: gtk4::Adjustment,
    sizes: RefCell<Rc<Vec<(f32, f32)>>>,
    layout: RefCell<Option<Layout>>,
    zoom: Cell<f64>,
    /// Where to be once there is a layout.
    pending: Cell<Option<(usize, f64)>>,
    history: RefCell<Vec<(usize, f64)>>,
    selecting: RefCell<Selecting>,
    pointer: Cell<(f64, f64)>,
}

impl View {
    pub fn new() -> View {
        let area = gtk4::DrawingArea::new();
        area.set_hexpand(true);
        area.set_vexpand(true);
        area.set_focusable(true);
        let vadj = gtk4::Adjustment::new(0.0, 0.0, 0.0, 40.0, 0.0, 0.0);
        let hadj = gtk4::Adjustment::new(0.0, 0.0, 0.0, 40.0, 0.0, 0.0);
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        let overlay = gtk4::Overlay::new();
        overlay.set_child(Some(&area));
        overlay.set_hexpand(true);
        row.append(&overlay);
        row.append(&gtk4::Scrollbar::new(
            gtk4::Orientation::Vertical,
            Some(&vadj),
        ));
        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        root.append(&row);
        let hbar = gtk4::Scrollbar::new(gtk4::Orientation::Horizontal, Some(&hadj));
        hbar.set_visible(false);
        root.append(&hbar);
        hadj.connect_changed(move |a| hbar.set_visible(a.upper() > a.page_size() + 0.5));
        View {
            root,
            area,
            overlay,
            vadj,
            hadj,
            sizes: RefCell::default(),
            layout: RefCell::default(),
            zoom: Cell::new(1.0),
            pending: Cell::default(),
            history: RefCell::default(),
            selecting: RefCell::default(),
            pointer: Cell::default(),
        }
    }

    pub fn connect(pane: &Rc<Pane>) {
        let view = &pane.view;
        let weak = Rc::downgrade(pane);
        view.area.set_draw_func(move |_, cr, w, h| {
            if let Some(pane) = weak.upgrade() {
                pane.view.draw(&pane, cr, f64::from(w), f64::from(h));
            }
        });
        let weak = Rc::downgrade(pane);
        view.area.connect_resize(move |_, _, _| {
            if let Some(pane) = weak.upgrade() {
                // Changing adjustments during an allocation is not allowed.
                glib::idle_add_local_once(move || pane.view.relayout(&pane));
            }
        });
        for adj in [&view.vadj, &view.hadj] {
            let weak = Rc::downgrade(pane);
            adj.connect_value_changed(move |_| {
                if let Some(pane) = weak.upgrade() {
                    pane.view.moved(&pane);
                }
            });
        }

        let focus = gtk4::EventControllerFocus::new();
        let weak = Rc::downgrade(pane);
        focus.connect_enter(move |_| {
            if let Some(pane) = weak.upgrade()
                && let Some(win) = pane.win.upgrade()
            {
                win.focused(&pane);
            }
        });
        view.area.add_controller(focus);

        let scroll = gtk4::EventControllerScroll::new(gtk4::EventControllerScrollFlags::BOTH_AXES);
        let weak = Rc::downgrade(pane);
        scroll.connect_scroll(move |ctl, dx, dy| {
            let Some(pane) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let view = &pane.view;
            let mods = ctl.current_event_state();
            if mods.contains(gdk::ModifierType::CONTROL_MASK) {
                view.set_zoom(&pane, view.zoom.get() * 1.1f64.powf(-dy));
                return glib::Propagation::Stop;
            }
            // A touchpad reports pixels, a wheel reports notches.
            let unit = if ctl.unit() == gdk::ScrollUnit::Surface {
                1.0
            } else {
                60.0
            };
            let (dx, dy) = if mods.contains(gdk::ModifierType::SHIFT_MASK) {
                (dy, dx)
            } else {
                (dx, dy)
            };
            view.scroll_by(dx * unit, dy * unit);
            glib::Propagation::Stop
        });
        view.area.add_controller(scroll);

        let drag = gtk4::GestureDrag::new();
        drag.set_button(gdk::BUTTON_PRIMARY);
        let weak = Rc::downgrade(pane);
        drag.connect_drag_begin(move |_, x, y| {
            let Some(pane) = weak.upgrade() else { return };
            pane.view.area.grab_focus();
            pane.view.clear_selection();
            pane.place_bar();
            // Clicking away keeps what was typed.
            pane.keep_note();
            pane.keep_typed();
            pane.keep_field();
            if pane.marking.tool.get() == Tool::Draw {
                pane.pen(x, y, true);
                return;
            }
            if pane.marking.tool.get() == Tool::None && pane.start_move(x, y) {
                return;
            }
            if let Some((page, point)) = pane.view.page_point(x, y) {
                let mut s = pane.view.selecting.borrow_mut();
                s.page = page;
                s.from = point;
            }
            pane.view.area.queue_draw();
        });
        let weak = Rc::downgrade(pane);
        drag.connect_drag_update(move |g, dx, dy| {
            let (Some(pane), Some((x, y))) = (weak.upgrade(), g.start_point()) else {
                return;
            };
            if pane.filling.moving.get().is_some() {
                pane.drag_move(dx, dy);
            } else if pane.marking.tool.get() == Tool::Draw {
                pane.pen(x + dx, y + dy, false);
            } else if dx.abs() + dy.abs() > 4.0 {
                pane.view.drag_to(&pane, x + dx, y + dy);
            }
        });
        let weak = Rc::downgrade(pane);
        drag.connect_drag_end(move |g, dx, dy| {
            let (Some(pane), Some((x, y))) = (weak.upgrade(), g.start_point()) else {
                return;
            };
            let still = dx.abs() + dy.abs() <= 4.0;
            if pane.filling.moving.get().is_some() {
                pane.end_move();
                return;
            }
            match pane.marking.tool.get() {
                Tool::Draw => pane.pen_up(),
                Tool::Note if still => {
                    if let Some((page, (px, py))) = pane.view.page_point(x, y) {
                        pane.note_at(page, px, py);
                    }
                }
                Tool::Text if still => {
                    if let Some((page, (px, py))) = pane.view.page_point(x, y) {
                        pane.type_at(page, px, py);
                    }
                }
                Tool::Sign if still => {
                    if let Some((page, (px, py))) = pane.view.page_point(x, y) {
                        pane.place_signature(page, px, py);
                    }
                }
                _ if still => pane.view.click(&pane, x, y),
                _ => {}
            }
        });
        view.area.add_controller(drag);

        let motion = gtk4::EventControllerMotion::new();
        let weak = Rc::downgrade(pane);
        motion.connect_motion(move |_, x, y| {
            let Some(pane) = weak.upgrade() else { return };
            pane.view.pointer.set((x, y));
            if pane.marking.tool.get() == Tool::Sign {
                pane.filling.ghost.set(Some((x, y)));
                pane.view.area.queue_draw();
            }
            let name = match (pane.view.link_at(&pane, x, y), pane.view.page_point(x, y)) {
                (Some(_), _) => "pointer",
                (None, Some(_)) => "text",
                _ => "default",
            };
            if pane.marking.tool.get() == Tool::None {
                pane.view.area.set_cursor_from_name(Some(name));
            }
        });
        view.area.add_controller(motion);
    }

    pub fn reset(&self, place: Option<(usize, f64)>) {
        *self.sizes.borrow_mut() = Rc::default();
        *self.layout.borrow_mut() = None;
        self.history.borrow_mut().clear();
        self.clear_selection();
        self.pending.set(place);
        self.vadj.set_value(0.0);
        self.area.queue_draw();
    }

    /// Before a reload: come back to the same place.
    pub fn keep_place(&self) {
        self.pending.set(self.place());
        self.clear_selection();
    }

    pub fn set_pages(&self, sizes: Rc<Vec<(f32, f32)>>) {
        let same = **self.sizes.borrow() == *sizes && self.layout.borrow().is_some();
        *self.sizes.borrow_mut() = sizes;
        if !same {
            *self.layout.borrow_mut() = None;
        }
        // The pane that owns this view lays it out; a resize may not follow.
        self.area.queue_draw();
    }

    pub fn page_count(&self) -> usize {
        self.sizes.borrow().len()
    }

    pub fn zoom(&self) -> f64 {
        self.zoom.get()
    }

    fn fit_width(&self) -> f64 {
        (f64::from(self.area.width()) - 2.0 * MARGIN).max(50.0)
    }

    /// Where we are, as (page, fraction down it).
    pub fn place(&self) -> Option<(usize, f64)> {
        let layout = self.layout.borrow();
        let Some(layout) = layout.as_ref() else {
            return self.pending.get();
        };
        Some(layout.anchor((self.vadj.value() - MARGIN).max(0.0)))
    }

    /// The page that fills the top third of the view.
    pub fn current_page(&self) -> usize {
        let layout = self.layout.borrow();
        let Some(layout) = layout.as_ref() else {
            return 0;
        };
        let probe = self.vadj.value() + self.vadj.page_size() / 3.0 - MARGIN;
        layout.page_at(probe.max(0.0))
    }

    /// Rebuild the layout for the present width and zoom, staying in place.
    pub fn relayout(&self, pane: &Pane) {
        if self.area.width() <= 0 || self.sizes.borrow().is_empty() {
            return;
        }
        let place = self.pending.take().or_else(|| self.place());
        let layout = Layout::new(&self.sizes.borrow(), self.fit_width(), self.zoom.get(), GAP);
        let (w, h) = (f64::from(self.area.width()), f64::from(self.area.height()));
        let total = layout.total_height() + 2.0 * MARGIN;
        let wide = self.fit_width() * self.zoom.get() + 2.0 * MARGIN;
        let scroll = place.map_or(0.0, |p| {
            let y = layout.scroll_for(p);
            if p == (0, 0.0) { 0.0 } else { y + MARGIN }
        });
        *self.layout.borrow_mut() = Some(layout);
        // Keep the middle of a zoomed page in the middle.
        let hmid = (wide - w).max(0.0) / 2.0;
        self.hadj
            .configure(hmid, 0.0, wide.max(w), 40.0, w * 0.9, w);
        self.vadj.configure(
            scroll.min(total - h).max(0.0),
            0.0,
            total.max(h),
            40.0,
            h * 0.9,
            h,
        );
        self.moved(pane);
    }

    fn moved(&self, pane: &Pane) {
        self.area.queue_draw();
        pane.place_bar();
        pane.update_status();
        if let Some(doc) = pane.doc() {
            doc.refresh();
        }
        if let Some(win) = pane.win.upgrade() {
            win.scrolled(pane);
        }
    }

    pub fn set_zoom(&self, pane: &Pane, zoom: f64) {
        let zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let zoom = if (zoom - 1.0).abs() < 0.03 { 1.0 } else { zoom };
        if zoom != self.zoom.get() {
            self.zoom.set(zoom);
            self.relayout(pane);
        }
    }

    pub fn start_zoom(&self, zoom: f64) {
        self.zoom.set(zoom.clamp(MIN_ZOOM, MAX_ZOOM));
    }

    pub fn scroll_by(&self, dx: f64, dy: f64) {
        self.hadj.set_value(self.hadj.value() + dx);
        self.vadj.set_value(self.vadj.value() + dy);
    }

    /// One screen up or down, keeping a little of the last one.
    pub fn screen(&self, direction: f64) {
        self.scroll_by(0.0, direction * (self.vadj.page_size() - 40.0).max(40.0));
    }

    pub fn to_end(&self, end: bool) {
        self.remember_place();
        self.vadj
            .set_value(if end { self.vadj.upper() } else { 0.0 });
    }

    pub fn go_to(&self, (page, fraction): (usize, f64)) {
        let layout = self.layout.borrow();
        let Some(layout) = layout.as_ref() else {
            self.pending.set(Some((page, fraction)));
            return;
        };
        let y = layout.scroll_for((page, fraction)) + MARGIN;
        let y = if fraction == 0.0 { y - MARGIN / 2.0 } else { y };
        self.vadj.set_value(y);
    }

    /// Note the present place for Alt+Left.
    pub fn remember_place(&self) {
        if let Some(place) = self.place() {
            let mut history = self.history.borrow_mut();
            history.push(place);
            if history.len() > 100 {
                history.remove(0);
            }
        }
    }

    pub fn back(&self) {
        let place = self.history.borrow_mut().pop();
        if let Some(place) = place {
            self.go_to(place);
        }
    }

    /// Scroll so that a rectangle of a page is on screen.
    pub fn reveal(&self, page: usize, rect: Rect) {
        let target = {
            let layout = self.layout.borrow();
            let Some(layout) = layout.as_ref() else {
                return;
            };
            let top = MARGIN + layout.top(page) + f64::from(rect.y0) * layout.scale(page);
            let left =
                self.page_left() + f64::from(rect.x0) * layout.scale(page) + self.hadj.value();
            (top, left)
        };
        let (top, left) = target;
        let (y, h) = (self.vadj.value(), self.vadj.page_size());
        if top < y + 40.0 || top > y + h - 60.0 {
            self.vadj.set_value(top - h / 3.0);
        }
        let (x, w) = (self.hadj.value(), self.hadj.page_size());
        if left < x || left > x + w - 80.0 {
            self.hadj.set_value(left - w / 3.0);
        }
    }

    /// The x of the pages' left edge in the area.
    fn page_left(&self) -> f64 {
        let wide = self.fit_width() * self.zoom.get();
        let free = f64::from(self.area.width()) - wide;
        if free >= 2.0 * MARGIN {
            free / 2.0
        } else {
            MARGIN - self.hadj.value()
        }
    }

    /// A point of a page, in the area's coordinates.
    pub fn to_area(&self, page: usize, x: f32, y: f32) -> Option<(f64, f64)> {
        let layout = self.layout.borrow();
        let layout = layout.as_ref()?;
        let scale = layout.scale(page);
        Some((
            self.page_left() + f64::from(x) * scale,
            MARGIN + layout.top(page) + f64::from(y) * scale - self.vadj.value(),
        ))
    }

    /// Logical pixels per point on a page.
    pub fn scale_of(&self, page: usize) -> f64 {
        self.layout.borrow().as_ref().map_or(1.0, |l| l.scale(page))
    }

    /// The selected text and its page.
    pub fn selection(&self) -> Option<(usize, Selection)> {
        let s = self.selecting.borrow();
        (!s.result.rects.is_empty()).then(|| (s.page, s.result.clone()))
    }

    /// The page under a point of the area, and the point in page units.
    pub fn page_point(&self, x: f64, y: f64) -> Option<(usize, (f32, f32))> {
        let layout = self.layout.borrow();
        let layout = layout.as_ref()?;
        let down = y + self.vadj.value() - MARGIN;
        let page = layout.page_at(down.max(0.0));
        let scale = layout.scale(page);
        let (px, py) = (
            (x - self.page_left()) / scale,
            (down - layout.top(page)) / scale,
        );
        let (w, h) = *self.sizes.borrow().get(page)?;
        let inside = px >= 0.0 && py >= 0.0 && px <= f64::from(w) && py <= f64::from(h);
        inside.then_some((page, (px as f32, py as f32)))
    }

    fn link_at(&self, pane: &Pane, x: f64, y: f64) -> Option<Target> {
        let (page, (px, py)) = self.page_point(x, y)?;
        let doc = pane.doc()?;
        let links = doc.links.borrow();
        links
            .get(&page)?
            .iter()
            .find(|l| l.rect.contains(px, py))
            .map(|l| l.target.clone())
    }

    /// A click without a drag: follow a link if there is one.
    fn click(&self, pane: &Rc<Pane>, x: f64, y: f64) {
        if let Some((page, field)) = pane.field_at(x, y) {
            pane.marking.chosen.set(None);
            pane.enter_field(page, &field);
            // A tick box or round button acts at once.
            if field.kind == FieldKind::Toggle {
                pane.press_field();
            }
            return;
        }
        pane.filling.focus.set(None);
        if pane.choose_mark_at(x, y) {
            return;
        }
        match self.link_at(pane, x, y) {
            Some(Target::Page(p)) => {
                self.remember_place();
                self.go_to((p, 0.0));
            }
            Some(Target::Uri(uri)) => {
                // Only the web and mail: a document must not launch local things.
                let web = ["http://", "https://", "mailto:"];
                if web.iter().any(|s| uri.starts_with(s)) {
                    let _ = gio::AppInfo::launch_default_for_uri(&uri, gio::AppLaunchContext::NONE);
                } else {
                    pane.message(&format!("not opening {uri}"));
                }
            }
            None => {}
        }
    }

    fn drag_to(&self, pane: &Pane, x: f64, y: f64) {
        let Some(doc) = pane.doc() else { return };
        let layout = self.layout.borrow();
        let Some(layout) = layout.as_ref() else {
            return;
        };
        let mut s = self.selecting.borrow_mut();
        // A selection stays on the page where it started.
        let scale = layout.scale(s.page);
        let down = y + self.vadj.value() - MARGIN - layout.top(s.page);
        let to = (
            ((x - self.page_left()) / scale) as f32,
            (down / scale) as f32,
        );
        if s.waiting {
            s.next = Some(to);
        } else {
            s.waiting = true;
            doc.send(Request::Select {
                id: s.id,
                page: s.page,
                a: s.from,
                b: to,
            });
        }
    }

    pub fn selected(&self, pane: &Pane, id: u64, page: usize, selection: &Selection) {
        let mut s = self.selecting.borrow_mut();
        if s.id != id || s.page != page || !s.waiting {
            return;
        }
        s.result = selection.clone();
        s.waiting = false;
        if let (Some(to), Some(doc)) = (s.next.take(), pane.doc()) {
            s.waiting = true;
            doc.send(Request::Select {
                id,
                page,
                a: s.from,
                b: to,
            });
        }
        drop(s);
        pane.place_bar();
        self.area.queue_draw();
    }

    pub fn clear_selection(&self) {
        let mut s = self.selecting.borrow_mut();
        // Ids differ between panes that share a document.
        let id = glib::monotonic_time() as u64;
        *s = Selecting {
            id,
            ..Selecting::default()
        };
    }

    pub fn copy(&self) -> bool {
        let text = self.selecting.borrow().result.text.clone();
        if text.is_empty() {
            return false;
        }
        self.area.clipboard().set_text(&text);
        true
    }

    fn scale_factor(&self) -> f64 {
        self.area
            .native()
            .and_then(|n| n.surface())
            .map_or(f64::from(self.area.scale_factor()), |s| s.scale())
    }

    fn job(&self, layout: &Layout, page: usize, dark: Option<(Rgb, Rgb)>, rev: u32) -> Option<Job> {
        let (w, h) = *self.sizes.borrow().get(page)?;
        let wanted = f64::from(w) * layout.scale(page) * self.scale_factor();
        let most = (MAX_PIXELS * f64::from(w) / f64::from(h.max(1.0))).sqrt();
        let width = wanted.min(most).round().max(1.0) as u32;
        Some(Job {
            rev,
            page,
            width,
            dark,
        })
    }

    /// Renders needed for the screen, and for one page either side of it.
    pub fn jobs(&self, pane: &Pane) -> (Vec<Job>, Vec<Job>) {
        let layout = self.layout.borrow();
        let Some(layout) = layout.as_ref() else {
            return Default::default();
        };
        let dark = pane.win.upgrade().and_then(|w| w.dark_colours());
        let rev = pane.doc().map_or(0, |d| d.rev.get());
        let seen = layout.visible((self.vadj.value() - MARGIN).max(0.0), self.vadj.page_size());
        let visible = seen
            .clone()
            .filter_map(|p| self.job(layout, p, dark, rev))
            .collect();
        let ahead = [Some(seen.end), seen.start.checked_sub(1)]
            .into_iter()
            .flatten()
            .filter_map(|p| self.job(layout, p, dark, rev))
            .collect();
        (visible, ahead)
    }

    fn draw(&self, pane: &Rc<Pane>, cr: &cairo::Context, width: f64, height: f64) {
        let Some(win) = pane.win.upgrade() else {
            return;
        };
        let theme = win.theme();
        source(cr, theme.background, 1.0);
        let _ = cr.paint();
        if self.layout.borrow().is_none() {
            if !self.sizes.borrow().is_empty() {
                let pane = pane.clone();
                glib::idle_add_local_once(move || pane.view.relayout(&pane));
            }
            return;
        }
        let Some(doc) = pane.doc() else { return };
        let layout = self.layout.borrow();
        let Some(layout) = layout.as_ref() else {
            return;
        };
        let dark = win.dark_colours();
        let paper = dark.map_or([255, 255, 255], |d| d.0);
        let scale = self.scale_factor();
        let snap = |v: f64| (v * scale).round() / scale;
        let scroll = self.vadj.value();
        let left = self.page_left();
        for page in layout.visible((scroll - MARGIN).max(0.0), height + MARGIN) {
            let Some(job) = self.job(layout, page, dark, doc.rev.get()) else {
                continue;
            };
            let wide = f64::from(self.sizes.borrow()[page].0) * layout.scale(page);
            let (x, y) = (snap(left), snap(MARGIN + layout.top(page) - scroll));
            if x > width || x + wide < 0.0 {
                continue;
            }
            source(cr, paper, 1.0);
            cr.rectangle(x, y, wide, layout.height(page));
            let _ = cr.fill();
            // The exact bitmap, or an older size of this page while it renders.
            let cache = doc.pages.borrow();
            let surface = cache
                .find(|k| *k == job)
                .or_else(|| cache.find(|k| k.page == page && k.dark == dark));
            if let Some(surface) = surface {
                let _ = cr.save();
                cr.translate(x, y);
                let by = wide / f64::from(surface.width());
                cr.scale(by, by);
                if cr.set_source_surface(surface, 0.0, 0.0).is_ok() {
                    cr.source().set_filter(cairo::Filter::Bilinear);
                    let _ = cr.paint();
                }
                let _ = cr.restore();
            }
            drop(cache);
            doc.want_links(page);
            doc.want_marks(page);

            let unit = layout.scale(page);
            let fill = |r: &Rect, colour: Rgb, alpha: f64| {
                source(cr, colour, alpha);
                cr.rectangle(
                    x + f64::from(r.x0) * unit,
                    y + f64::from(r.y0) * unit,
                    f64::from(r.x1 - r.x0) * unit,
                    f64::from(r.y1 - r.y0) * unit,
                );
                let _ = cr.fill();
            };
            let (hits, current) = pane.hits(page);
            for (i, r) in hits.iter().enumerate() {
                fill(r, theme.mark, if current == Some(i) { 0.6 } else { 0.3 });
            }
            let selecting = self.selecting.borrow();
            if selecting.page == page {
                for r in &selecting.result.rects {
                    fill(r, theme.selection, 0.35);
                }
            }
            drop(selecting);
            let boxed = |r: &Rect, pad: f64| {
                cr.rectangle(
                    x + f64::from(r.x0) * unit - pad,
                    y + f64::from(r.y0) * unit - pad,
                    f64::from(r.x1 - r.x0) * unit + 2.0 * pad,
                    f64::from(r.y1 - r.y0) * unit + 2.0 * pad,
                );
            };
            if let Some(fields) = doc.fields.borrow().as_ref() {
                let focus = pane.filling.focus.get();
                for (_, f) in fields.iter().filter(|(p, _)| *p == page) {
                    if f.kind == FieldKind::Other || f.locked {
                        continue;
                    }
                    source(cr, theme.selection, 0.16);
                    boxed(&f.bounds, 0.0);
                    let _ = cr.fill();
                    if focus == Some((page, f.index)) {
                        source(cr, theme.accent, 1.0);
                        cr.set_line_width(2.0);
                        boxed(&f.bounds, 1.0);
                        let _ = cr.stroke();
                    }
                }
            }
            if let Some(m) = pane.filling.moving.get().filter(|m| m.page == page) {
                source(cr, theme.accent, 1.0);
                cr.set_line_width(1.5);
                boxed(&m.to, 0.0);
                let _ = cr.stroke();
            }
            let chosen = pane.marking.chosen.get().filter(|c| c.0 == page);
            if let Some(mark) = chosen.and_then(|(p, i)| doc.mark(p, i)) {
                let b = mark.bounds;
                source(cr, theme.accent, 1.0);
                cr.set_line_width(1.5);
                cr.set_dash(&[4.0, 3.0], 0.0);
                cr.rectangle(
                    x + f64::from(b.x0) * unit - 4.0,
                    y + f64::from(b.y0) * unit - 4.0,
                    f64::from(b.x1 - b.x0) * unit + 8.0,
                    f64::from(b.y1 - b.y0) * unit + 8.0,
                );
                let _ = cr.stroke();
                cr.set_dash(&[], 0.0);
                if matches!(mark.kind, Kind::TextBox | Kind::Signature) {
                    cr.rectangle(
                        x + f64::from(b.x1) * unit - HANDLE / 2.0,
                        y + f64::from(b.y1) * unit - HANDLE / 2.0,
                        HANDLE,
                        HANDLE,
                    );
                    let _ = cr.fill();
                }
            }
            if let Some((on, points)) = pane.marking.stroke.borrow().as_ref()
                && *on == page
            {
                source(cr, COLOURS[win.mark_colour()], 1.0);
                cr.set_line_width(2.0 * unit);
                cr.set_line_cap(cairo::LineCap::Round);
                cr.set_line_join(cairo::LineJoin::Round);
                for (i, &(px, py)) in points.iter().enumerate() {
                    let (px, py) = (x + f64::from(px) * unit, y + f64::from(py) * unit);
                    if i == 0 {
                        cr.move_to(px, py);
                    } else {
                        cr.line_to(px, py);
                    }
                }
                let _ = cr.stroke();
            }
        }
        self.draw_ghost(pane, cr);
    }

    /// The signature under the pointer, before it is placed.
    fn draw_ghost(&self, pane: &Pane, cr: &cairo::Context) {
        let Some((x, y)) = pane.filling.ghost.get() else {
            return;
        };
        let Some((page, _)) = self.page_point(x, y) else {
            return;
        };
        let Some((w, h)) = pane.signature_size(page) else {
            return;
        };
        let signature = pane.filling.signature.borrow();
        let Some(signature) = signature.as_ref() else {
            return;
        };
        let picture = &signature.picture;
        let unit = self.scale_of(page);
        let (w, h) = (f64::from(w) * unit, f64::from(h) * unit);
        let _ = cr.save();
        cr.translate(x - w / 2.0, y - h / 2.0);
        cr.scale(
            w / f64::from(picture.width()),
            h / f64::from(picture.height()),
        );
        if cr.set_source_surface(picture, 0.0, 0.0).is_ok() {
            let _ = cr.paint_with_alpha(0.6);
        }
        let _ = cr.restore();
    }
}

fn source(cr: &cairo::Context, c: Rgb, alpha: f64) {
    let f = |v: u8| f64::from(v) / 255.0;
    cr.set_source_rgba(f(c[0]), f(c[1]), f(c[2]), alpha);
}
