//! The side panel: page thumbnails, the outline or the marks. It follows the
//! focused pane.

use super::pane::Pane;
use super::window::Win;
use ghostpdf::engine::Heading;
use ghostpdf::layout::Layout;
use ghostpdf::worker::Job;
use gtk4::prelude::*;
use gtk4::{cairo, gdk, glib, pango};
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::rc::{Rc, Weak};

const THUMB: f64 = 120.0;
/// Space under a thumbnail for its number and the gap to the next.
const UNDER: f64 = 26.0;
const TOP: f64 = 8.0;
const TABS: [&str; 3] = ["pages", "outline", "marks"];

pub struct Panel {
    pub root: gtk4::Box,
    stack: gtk4::Stack,
    tabs: [gtk4::ToggleButton; 3],
    marks: gtk4::ListBox,
    area: gtk4::DrawingArea,
    adj: gtk4::Adjustment,
    list: gtk4::ListBox,
    list_scroll: gtk4::ScrolledWindow,
    pane: RefCell<Weak<Pane>>,
    layout: RefCell<Option<Layout>>,
    sizes: RefCell<Rc<Vec<(f32, f32)>>>,
    outline: RefCell<Rc<Vec<Heading>>>,
    current: Cell<usize>,
    /// Pages chosen for editing.
    chosen: RefCell<BTreeSet<usize>>,
    /// Where a Shift selection starts, and where the keyboard is.
    anchor: Cell<usize>,
    cursor: Cell<usize>,
    /// Where dragged pages would land.
    drop_at: Cell<Option<usize>>,
}

impl Panel {
    pub fn new() -> Rc<Panel> {
        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        root.add_css_class("panel");
        let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        bar.set_homogeneous(true);
        let tabs = TABS.map(|name| {
            let b = gtk4::ToggleButton::with_label(name);
            b.add_css_class("tab");
            b.set_focus_on_click(false);
            bar.append(&b);
            b
        });
        tabs[1].set_group(Some(&tabs[0]));
        tabs[2].set_group(Some(&tabs[0]));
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

        let marks = gtk4::ListBox::new();
        let marks_scroll = gtk4::ScrolledWindow::new();
        marks_scroll.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
        marks_scroll.set_child(Some(&marks));

        let stack = gtk4::Stack::new();
        stack.set_vexpand(true);
        stack.add_named(&thumbs, Some("pages"));
        stack.add_named(&list_scroll, Some("outline"));
        stack.add_named(&marks_scroll, Some("marks"));
        root.append(&bar);
        root.append(&stack);

        let panel = Rc::new(Panel {
            root,
            stack,
            tabs,
            marks,
            area,
            adj,
            list,
            list_scroll,
            pane: RefCell::default(),
            layout: RefCell::default(),
            sizes: RefCell::default(),
            outline: RefCell::default(),
            current: Cell::default(),
            chosen: RefCell::default(),
            anchor: Cell::default(),
            cursor: Cell::default(),
            drop_at: Cell::default(),
        });
        panel.connect();
        panel
    }

    fn connect(self: &Rc<Self>) {
        for (i, tab) in self.tabs.iter().enumerate() {
            let weak = Rc::downgrade(self);
            tab.connect_toggled(move |t| {
                if let (true, Some(panel)) = (t.is_active(), weak.upgrade()) {
                    panel.stack.set_visible_child_name(TABS[i]);
                    panel.want();
                    panel.show_marks();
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
        // A press and release chooses a page; a drag moves the chosen ones.
        let drag = gtk4::GestureDrag::new();
        let weak = Rc::downgrade(self);
        drag.connect_drag_update(move |g, _, dy| {
            let (Some(panel), Some((_, y))) = (weak.upgrade(), g.start_point()) else {
                return;
            };
            if dy.abs() > 8.0 {
                if let Some(page) = panel.page_under(y)
                    && !panel.chosen.borrow().contains(&page)
                {
                    panel.choose(page, false, false);
                }
                panel.drop_at.set(panel.slot_at(y + dy));
                panel.area.queue_draw();
            }
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_end(move |g, _, _| {
            let (Some(panel), Some((_, y))) = (weak.upgrade(), g.start_point()) else {
                return;
            };
            panel.area.grab_focus();
            if let Some(before) = panel.drop_at.take() {
                panel.move_chosen(before);
            } else if let Some(page) = panel.page_under(y) {
                let mods = g.current_event_state();
                let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
                let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
                panel.choose(page, ctrl, shift);
                if !ctrl && !shift {
                    panel.jump(page);
                }
            }
            panel.area.queue_draw();
        });
        self.area.add_controller(drag);
        let weak = Rc::downgrade(self);
        self.marks.connect_row_activated(move |_, row| {
            let Some(panel) = weak.upgrade() else { return };
            let Some(pane) = panel.pane.borrow().upgrade() else {
                return;
            };
            let found = pane.doc().and_then(|d| {
                let all = d.all_marks.borrow();
                all.as_ref()?.get(row.index() as usize).cloned()
            });
            if let Some((page, mark)) = found {
                pane.view.remember_place();
                pane.view.reveal(page, mark.bounds);
                pane.marking.chosen.set(Some((page, mark.index)));
                pane.view.area.queue_draw();
            }
        });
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

    fn page_under(&self, y: f64) -> Option<usize> {
        let layout = self.layout.borrow();
        let layout = layout.as_ref()?;
        Some(layout.page_at((y + self.adj.value() - TOP).max(0.0)))
    }

    /// The gap between pages nearest to `y`, as the page it precedes.
    fn slot_at(&self, y: f64) -> Option<usize> {
        let page = self.page_under(y)?;
        let layout = self.layout.borrow();
        let layout = layout.as_ref()?;
        let middle = TOP + layout.top(page) + layout.height(page) / 2.0 - self.adj.value();
        Some(if y > middle { page + 1 } else { page })
    }

    /// Choose a page: alone, added or removed (Ctrl), or up to it (Shift).
    fn choose(&self, page: usize, toggle: bool, extend: bool) {
        let mut chosen = self.chosen.borrow_mut();
        if extend {
            let from = self.anchor.get();
            *chosen = (from.min(page)..=from.max(page)).collect();
        } else if toggle {
            if !chosen.remove(&page) {
                chosen.insert(page);
            }
            self.anchor.set(page);
        } else {
            *chosen = BTreeSet::from([page]);
            self.anchor.set(page);
        }
        self.cursor.set(page);
        self.area.queue_draw();
    }

    /// Arrow keys in the thumbnails.
    pub fn step(&self, by: isize, extend: bool) {
        let count = self.sizes.borrow().len();
        if count == 0 {
            return;
        }
        let from = if self.chosen.borrow().is_empty() {
            self.current.get()
        } else {
            self.cursor.get()
        };
        let page = from.saturating_add_signed(by).min(count - 1);
        self.choose(page, false, extend);
        self.jump(page);
    }

    pub fn choose_all(&self) {
        *self.chosen.borrow_mut() = (0..self.sizes.borrow().len()).collect();
        self.area.queue_draw();
    }

    pub fn clear_chosen(&self) -> bool {
        let had = !self.chosen.borrow().is_empty();
        self.chosen.borrow_mut().clear();
        self.area.queue_draw();
        had
    }

    pub fn chosen(&self) -> Vec<usize> {
        let shown = self.root.is_visible();
        let count = self.sizes.borrow().len();
        let chosen = self.chosen.borrow();
        chosen
            .iter()
            .copied()
            .filter(|&p| shown && p < count)
            .collect()
    }

    pub fn set_chosen(&self, pages: &[usize]) {
        *self.chosen.borrow_mut() = pages.iter().copied().collect();
    }

    fn move_chosen(&self, before: usize) {
        let Some(pane) = self.pane.borrow().upgrade() else {
            return;
        };
        let Some(win) = pane.win.upgrade() else {
            return;
        };
        win.move_pages(&pane, &self.chosen(), before);
    }

    /// True while the thumbnails have the keyboard.
    pub fn in_pages(&self) -> bool {
        self.area.has_focus()
    }

    fn jump(&self, page: usize) {
        if let Some(pane) = self.pane.borrow().upgrade() {
            pane.view.remember_place();
            pane.view.go_to((page, 0.0));
        }
    }

    /// Pages, outline, marks, and round again.
    pub fn toggle_tab(&self) {
        let now = self.tabs.iter().position(|t| t.is_active()).unwrap_or(0);
        let next = (now + 1) % self.tabs.len();
        self.tabs[next].set_active(true);
        let list = match next {
            1 => &self.list,
            2 => &self.marks,
            _ => {
                self.area.grab_focus();
                return;
            }
        };
        match list.selected_row().or_else(|| list.row_at_index(0)) {
            Some(row) => {
                row.grab_focus();
            }
            // An empty list keeps the keyboard in the panel for the next Tab.
            None => {
                self.tabs[next].grab_focus();
            }
        }
    }

    /// List the marks of the document, asking for them first if need be.
    pub fn show_marks(&self) {
        if !self.tabs[2].is_active() || !self.root.is_visible() {
            return;
        }
        let Some(doc) = self.pane.borrow().upgrade().and_then(|p| p.doc()) else {
            self.marks.remove_all();
            return;
        };
        let Some(all) = doc.all_marks.borrow().clone() else {
            doc.want_all_marks();
            return;
        };
        self.marks.remove_all();
        for (page, mark) in all.iter() {
            let row = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
            row.set_margin_start(10);
            row.set_margin_end(10);
            let head = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
            let swatch = gtk4::Label::new(None);
            let [r, g, b] = mark.colour;
            swatch.set_markup(&format!(
                "<span foreground=\"#{r:02x}{g:02x}{b:02x}\">■</span>"
            ));
            let kind = gtk4::Label::new(Some(mark.kind.name()));
            kind.set_xalign(0.0);
            kind.set_hexpand(true);
            let number = gtk4::Label::new(Some(&(page + 1).to_string()));
            number.add_css_class("number");
            head.append(&swatch);
            head.append(&kind);
            head.append(&number);
            row.append(&head);
            let words = if mark.text.is_empty() {
                &mark.excerpt
            } else {
                &mark.text
            };
            if !words.is_empty() {
                let words: String = words.chars().take(200).collect();
                let excerpt = gtk4::Label::new(Some(&words.replace('\n', " ")));
                excerpt.add_css_class("number");
                excerpt.set_xalign(0.0);
                excerpt.set_wrap(true);
                excerpt.set_wrap_mode(pango::WrapMode::WordChar);
                excerpt.set_lines(2);
                excerpt.set_ellipsize(pango::EllipsizeMode::End);
                excerpt.set_max_width_chars(20);
                row.append(&excerpt);
            }
            self.marks.append(&row);
        }
        if all.is_empty() {
            let none = gtk4::Label::new(Some("nothing marked yet"));
            none.add_css_class("number");
            self.marks.append(&none);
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
        }
        self.configure();
        self.show_marks();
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
            rev: pane.doc().map_or(0, |d| d.rev.get()),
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
            let thumbs = doc.thumbs.borrow();
            let picture = thumbs
                .find(|k| *k == job)
                .or_else(|| thumbs.find(|k| k.page == page && k.dark == job.dark));
            if let Some(surface) = picture {
                let _ = cr.save();
                cr.translate(x, y);
                let by = THUMB / f64::from(surface.width());
                cr.scale(by, by);
                if cr.set_source_surface(surface, 0.0, 0.0).is_ok() {
                    let _ = cr.paint();
                }
                let _ = cr.restore();
            }
            drop(thumbs);
            if self.chosen.borrow().contains(&page) {
                set(theme.accent);
                cr.set_line_width(3.0);
                cr.rectangle(x - 1.5, y - 1.5, THUMB + 3.0, h + 3.0);
                let _ = cr.stroke();
            }
            if self.drop_at.get() == Some(page) || self.drop_at.get() == Some(page + 1) {
                set(theme.mark);
                let above = self.drop_at.get() == Some(page);
                let line = if above { y - 6.0 } else { y + h + UNDER - 7.0 };
                cr.rectangle(x - 10.0, line, THUMB + 20.0, 3.0);
                let _ = cr.fill();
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
