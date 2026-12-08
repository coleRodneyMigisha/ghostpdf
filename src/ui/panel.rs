//! The side panel: page thumbnails, or the outline. It follows the focused pane.

use super::pane::Pane;
use super::window::Win;
use ghostpdf::engine::Heading;
use ghostpdf::layout::Layout;
use ghostpdf::worker::Job;
use gtk4::prelude::*;
use gtk4::{cairo, gdk, glib, pango};
use std::cell::RefCell;
use std::rc::{Rc, Weak};

const THUMB: f64 = 120.0;
/// Space under a thumbnail for its number and the gap to the next.
const UNDER: f64 = 26.0;
const TOP: f64 = 8.0;

pub struct Panel {
    pub root: gtk4::Box,
    stack: gtk4::Stack,
    tabs: [gtk4::ToggleButton; 2],
    area: gtk4::DrawingArea,
    adj: gtk4::Adjustment,
    list: gtk4::ListBox,
    list_scroll: gtk4::ScrolledWindow,
    pane: RefCell<Weak<Pane>>,
    layout: RefCell<Option<Layout>>,
    sizes: RefCell<Rc<Vec<(f32, f32)>>>,
    outline: RefCell<Rc<Vec<Heading>>>,
    current: std::cell::Cell<usize>,
}

impl Panel {
    pub fn new() -> Rc<Panel> {
        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        root.add_css_class("panel");
        let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        bar.set_homogeneous(true);
        let tabs = ["pages", "outline"].map(|name| {
            let b = gtk4::ToggleButton::with_label(name);
            b.add_css_class("tab");
            b.set_focus_on_click(false);
            bar.append(&b);
            b
        });
        tabs[1].set_group(Some(&tabs[0]));
        tabs[0].set_active(true);

        let area = gtk4::DrawingArea::new();
        area.set_hexpand(true);
        area.set_vexpand(true);
        area.set_focusable(true);
        let adj = gtk4::Adjustment::new(0.0, 0.0, 0.0, 40.0, 0.0, 0.0);
        let thumbs = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        thumbs.append(&area);
        thumbs.append(&gtk4::Scrollbar::new(
            gtk4::Orientation::Vertical,
            Some(&adj),
        ));

        let list = gtk4::ListBox::new();
        list.set_selection_mode(gtk4::SelectionMode::Browse);
        let list_scroll = gtk4::ScrolledWindow::new();
        list_scroll.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
        list_scroll.set_child(Some(&list));

        let stack = gtk4::Stack::new();
        stack.set_vexpand(true);
        stack.add_named(&thumbs, Some("pages"));
        stack.add_named(&list_scroll, Some("outline"));
        root.append(&bar);
        root.append(&stack);

        let panel = Rc::new(Panel {
            root,
            stack,
            tabs,
            area,
            adj,
            list,
            list_scroll,
            pane: RefCell::default(),
            layout: RefCell::default(),
            sizes: RefCell::default(),
            outline: RefCell::default(),
            current: Default::default(),
        });
        panel.connect();
        panel
    }

    fn connect(self: &Rc<Self>) {
        for (i, tab) in self.tabs.iter().enumerate() {
            let weak = Rc::downgrade(self);
            tab.connect_toggled(move |t| {
                if let (true, Some(panel)) = (t.is_active(), weak.upgrade()) {
                    panel.stack.set_visible_child_name(["pages", "outline"][i]);
                    panel.want();
                }
            });
        }
        let weak = Rc::downgrade(self);
        self.area.set_draw_func(move |_, cr, w, _| {
            if let Some(panel) = weak.upgrade() {
                panel.draw(cr, f64::from(w));
            }
        });
        let weak = Rc::downgrade(self);
        self.area.connect_resize(move |_, _, _| {
            if let Some(panel) = weak.upgrade() {
                glib::idle_add_local_once(move || panel.configure());
            }
        });
        let weak = Rc::downgrade(self);
        self.adj.connect_value_changed(move |_| {
            if let Some(panel) = weak.upgrade() {
                panel.area.queue_draw();
                panel.want();
            }
        });
        let scroll = gtk4::EventControllerScroll::new(gtk4::EventControllerScrollFlags::VERTICAL);
        let weak = Rc::downgrade(self);
        scroll.connect_scroll(move |ctl, _, dy| {
            if let Some(panel) = weak.upgrade() {
                let unit = if ctl.unit() == gdk::ScrollUnit::Surface {
                    1.0
                } else {
                    60.0
                };
                panel.adj.set_value(panel.adj.value() + dy * unit);
            }
            glib::Propagation::Stop
        });
        self.area.add_controller(scroll);
        let click = gtk4::GestureClick::new();
        let weak = Rc::downgrade(self);
        click.connect_released(move |_, _, _, y| {
            let Some(panel) = weak.upgrade() else { return };
            let page = {
                let layout = panel.layout.borrow();
                let Some(layout) = layout.as_ref() else {
                    return;
                };
                layout.page_at((y + panel.adj.value() - TOP).max(0.0))
            };
            panel.jump(page);
        });
        self.area.add_controller(click);
        let weak = Rc::downgrade(self);
        self.list.connect_row_activated(move |_, row| {
            let Some(panel) = weak.upgrade() else { return };
            let page = panel
                .outline
                .borrow()
                .get(row.index() as usize)
                .and_then(|h| h.page);
            if let Some(page) = page {
                panel.jump(page);
            }
        });
    }

    fn jump(&self, page: usize) {
        if let Some(pane) = self.pane.borrow().upgrade() {
            pane.view.remember_place();
            pane.view.go_to((page, 0.0));
        }
    }

    pub fn toggle_tab(&self) {
        let other = usize::from(self.tabs[0].is_active());
        self.tabs[other].set_active(true);
        if other == 1 {
            if let Some(row) = self
                .list
                .selected_row()
                .or_else(|| self.list.row_at_index(0))
            {
                row.grab_focus();
            }
        } else {
            self.area.grab_focus();
        }
    }

    pub fn has_focus(&self) -> bool {
        self.root.focus_child().is_some()
    }

    /// Show the document of `pane`.
    pub fn follow(&self, pane: &Rc<Pane>) {
        let old = self.pane.replace(Rc::downgrade(pane)).upgrade();
        if let Some(old) = old
            && !Rc::ptr_eq(&old, pane)
        {
            old.thumb_wants.borrow_mut().clear();
        }
        let (sizes, outline) = pane.doc().map_or_else(Default::default, |d| {
            (d.sizes.borrow().clone(), d.outline.borrow().clone())
        });
        if !Rc::ptr_eq(&self.outline.borrow(), &outline) {
            self.fill(&outline);
            *self.outline.borrow_mut() = outline;
        }
        if !Rc::ptr_eq(&self.sizes.borrow(), &sizes) {
            *self.layout.borrow_mut() =
                (!sizes.is_empty()).then(|| Layout::new(&sizes, THUMB, 1.0, UNDER));
            *self.sizes.borrow_mut() = sizes;
            self.adj.set_value(0.0);
        }
        self.configure();
        self.page_changed(pane.view.current_page());
    }

    fn fill(&self, outline: &[Heading]) {
        self.list.remove_all();
        for heading in outline {
            let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
            row.set_margin_start(10 + 14 * heading.depth.min(8) as i32);
            row.set_margin_end(10);
            let title = gtk4::Label::new(Some(&heading.title));
            title.set_xalign(0.0);
            title.set_hexpand(true);
            title.set_ellipsize(pango::EllipsizeMode::End);
            row.append(&title);
            if let Some(page) = heading.page {
                let number = gtk4::Label::new(Some(&(page + 1).to_string()));
                number.add_css_class("number");
                row.append(&number);
            }
            self.list.append(&row);
        }
        if outline.is_empty() {
            let none = gtk4::Label::new(Some("this file has no outline"));
            none.add_css_class("number");
            self.list.append(&none);
        }
    }

    fn configure(&self) {
        let h = f64::from(self.area.height());
        let total = self
            .layout
            .borrow()
            .as_ref()
            .map_or(0.0, |l| l.total_height() + TOP + UNDER);
        let value = self.adj.value().min((total - h).max(0.0));
        self.adj
            .configure(value, 0.0, total.max(h), 40.0, h * 0.9, h);
        self.area.queue_draw();
        self.want();
    }

    /// Mark the current page, and bring it into view when it changes.
    pub fn page_changed(&self, page: usize) {
        let moved = self.current.replace(page) != page;
        if let Some(layout) = self.layout.borrow().as_ref()
            && moved
        {
            let (top, bottom) = (
                TOP + layout.top(page),
                TOP + layout.top(page) + layout.height(page) + UNDER,
            );
            let (y, h) = (self.adj.value(), self.adj.page_size());
            if top < y {
                self.adj.set_value(top - TOP);
            } else if bottom > y + h {
                self.adj.set_value(bottom - h);
            }
        }
        // The outline entry that holds this page.
        let row = self
            .outline
            .borrow()
            .iter()
            .rposition(|h| h.page.is_some_and(|p| p <= page));
        if let Some(row) = row.and_then(|i| self.list.row_at_index(i as i32))
            && self.list.selected_row().as_ref() != Some(&row)
        {
            self.list.select_row(Some(&row));
            if let Some(point) = row.compute_point(&self.list, &gtk4::graphene::Point::zero()) {
                let top = f64::from(point.y());
                self.list_scroll
                    .vadjustment()
                    .clamp_page(top, top + f64::from(row.height()));
            }
        }
        self.area.queue_draw();
    }

    fn scale_factor(&self) -> f64 {
        f64::from(self.area.scale_factor())
    }

    fn job(&self, pane: &Pane, page: usize) -> Job {
        let dark = pane.win.upgrade().and_then(|w| w.dark_colours());
        Job {
            page,
            width: (THUMB * self.scale_factor()) as u32,
            dark,
        }
    }

    /// Ask for the thumbnails on screen.
    pub fn want(&self) {
        let Some(pane) = self.pane.borrow().upgrade() else {
            return;
        };
        let shown = self.root.is_visible() && self.tabs[0].is_active();
        let jobs = match self.layout.borrow().as_ref() {
            Some(layout) if shown => layout
                .visible((self.adj.value() - TOP).max(0.0), self.adj.page_size())
                .map(|p| self.job(&pane, p))
                .collect(),
            _ => Vec::new(),
        };
        *pane.thumb_wants.borrow_mut() = jobs;
        if let Some(doc) = pane.doc() {
            doc.refresh();
        }
    }

    pub fn redraw(&self) {
        self.area.queue_draw();
    }

    fn draw(&self, cr: &cairo::Context, width: f64) {
        let Some(pane) = self.pane.borrow().upgrade() else {
            return;
        };
        let (Some(doc), Some(win)) = (pane.doc(), pane.win.upgrade()) else {
            return;
        };
        let layout = self.layout.borrow();
        let Some(layout) = layout.as_ref() else {
            return;
        };
        let theme = win.theme();
        let set = |c: [u8; 3]| {
            let f = |v: u8| f64::from(v) / 255.0;
            cr.set_source_rgb(f(c[0]), f(c[1]), f(c[2]));
        };
        let x = ((width - THUMB) / 2.0).floor();
        let scroll = self.adj.value();
        cr.select_font_face(
            "monospace",
            cairo::FontSlant::Normal,
            cairo::FontWeight::Normal,
        );
        cr.set_font_size(11.0);
        for page in layout.visible(
            (scroll - TOP - UNDER).max(0.0),
            self.adj.page_size() + UNDER,
        ) {
            let y = (TOP + layout.top(page) - scroll).floor();
            let h = layout.height(page);
            let job = self.job(&pane, page);
            set(job.dark.map_or([255, 255, 255], |d| d.0));
            cr.rectangle(x, y, THUMB, h);
            let _ = cr.fill();
            if let Some(surface) = doc.thumbs.borrow().find(|k| *k == job) {
                let _ = cr.save();
                cr.translate(x, y);
                let by = THUMB / f64::from(surface.width());
                cr.scale(by, by);
                if cr.set_source_surface(surface, 0.0, 0.0).is_ok() {
                    let _ = cr.paint();
                }
                let _ = cr.restore();
            }
            let current = page == self.current.get();
            if current {
                set(theme.heading);
                cr.rectangle(x - 8.0, y, 2.0, h);
                let _ = cr.fill();
            }
            set(if current { theme.heading } else { theme.muted });
            let number = (page + 1).to_string();
            let wide = cr.text_extents(&number).map_or(0.0, |e| e.width());
            cr.move_to(x + (THUMB - wide) / 2.0, y + h + 14.0);
            let _ = cr.show_text(&number);
        }
    }
}

impl Win {
    pub fn rendered(&self, pane: &Pane) {
        if self.panel_follows(pane) {
            self.panel.redraw();
        }
    }
}
