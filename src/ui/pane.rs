//! One pane: a notice bar, the pages and a status line.

use super::doc::{Doc, Status};
use super::filling::Filling;
use super::marking::{Marking, Tool};
use super::view::View;
use super::window::Win;
use ghostpdf::edit::Plan;
use ghostpdf::engine::{Rect, Selection};
use ghostpdf::worker::{Job, Request};
use gtk4::prelude::*;
use gtk4::{gdk, glib, pango};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::{Rc, Weak};
use std::time::Duration;

/// The renders a pane needs, most urgent group first.
#[derive(Default)]
pub struct Wants {
    pub visible: Vec<Job>,
    pub ahead: Vec<Job>,
    pub thumbs: Vec<Job>,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Notice {
    #[default]
    Hidden,
    Message,
    Password,
    Find,
}

#[derive(Default)]
struct Find {
    id: u64,
    needle: String,
    hits: BTreeMap<usize, Vec<Rect>>,
    current: Option<(usize, usize)>,
    searching: bool,
}

pub struct Pane {
    pub root: gtk4::Box,
    pub view: View,
    pub marking: Marking,
    pub filling: Filling,
    pub win: Weak<Win>,
    pub doc: RefCell<Option<Rc<Doc>>>,
    pub thumb_wants: RefCell<Vec<Job>>,
    notice_bar: gtk4::Box,
    notice_label: gtk4::Label,
    notice_entry: gtk4::Entry,
    notice: Cell<Notice>,
    path_label: gtk4::Label,
    dark_label: gtk4::Label,
    unsaved_label: gtk4::Label,
    tool_label: gtk4::Label,
    zoom_label: gtk4::Label,
    page_label: gtk4::Label,
    page_entry: gtk4::Entry,
    find: RefCell<Find>,
    next_id: Cell<u64>,
}

impl Pane {
    pub fn new(win: &Rc<Win>) -> Rc<Pane> {
        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        root.add_css_class("pane");
        root.set_hexpand(true);
        root.set_vexpand(true);

        let notice_bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        notice_bar.add_css_class("notice");
        notice_bar.set_visible(false);
        let notice_label = gtk4::Label::new(None);
        notice_label.set_xalign(0.0);
        notice_label.set_ellipsize(pango::EllipsizeMode::End);
        notice_label.set_hexpand(true);
        let notice_entry = gtk4::Entry::new();
        notice_entry.set_width_chars(28);
        notice_bar.append(&notice_label);
        notice_bar.append(&notice_entry);

        let view = View::new();
        let marking = Marking::new(&view.overlay);
        let filling = Filling::new(&view.overlay);

        let status = gtk4::Box::new(gtk4::Orientation::Horizontal, 16);
        status.add_css_class("statusline");
        let path_label = gtk4::Label::new(None);
        path_label.set_xalign(0.0);
        path_label.set_ellipsize(pango::EllipsizeMode::Start);
        path_label.set_hexpand(true);
        let dark_label = gtk4::Label::new(Some("dark"));
        dark_label.add_css_class("mode");
        let unsaved_label = gtk4::Label::new(Some("unsaved"));
        unsaved_label.add_css_class("unsaved");
        let tool_label = gtk4::Label::new(None);
        tool_label.add_css_class("mode");
        let zoom_label = gtk4::Label::new(None);
        let page_label = gtk4::Label::new(None);
        page_label.add_css_class("mode");
        let page_entry = gtk4::Entry::new();
        page_entry.set_width_chars(6);
        page_entry.set_input_purpose(gtk4::InputPurpose::Digits);
        page_entry.set_visible(false);
        for w in [
            &path_label,
            &tool_label,
            &unsaved_label,
            &dark_label,
            &zoom_label,
        ] {
            status.append(w);
        }
        status.append(&page_entry);
        status.append(&page_label);

        root.append(&notice_bar);
        root.append(&view.root);
        root.append(&status);

        let pane = Rc::new(Pane {
            root,
            view,
            marking,
            filling,
            win: Rc::downgrade(win),
            doc: RefCell::default(),
            thumb_wants: RefCell::default(),
            notice_bar,
            notice_label,
            notice_entry,
            notice: Cell::default(),
            path_label,
            dark_label,
            unsaved_label,
            tool_label,
            zoom_label,
            page_label,
            page_entry,
            find: RefCell::default(),
            next_id: Cell::new(1),
        });
        View::connect(&pane);
        Marking::connect(&pane);
        Filling::connect(&pane);
        pane.connect_entries();
        pane.update_status();
        pane
    }

    fn connect_entries(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.notice_entry.connect_activate(move |entry| {
            let Some(pane) = weak.upgrade() else { return };
            let text = entry.text().to_string();
            match pane.notice.get() {
                Notice::Password => {
                    if let Some(doc) = pane.doc() {
                        doc.send(Request::Password(text));
                    }
                    entry.set_text("");
                }
                Notice::Find => pane.find_text(&text),
                _ => {}
            }
        });
        let weak = Rc::downgrade(self);
        self.page_entry.connect_activate(move |entry| {
            let Some(pane) = weak.upgrade() else { return };
            if let Ok(n) = entry.text().trim().parse::<usize>() {
                pane.view.remember_place();
                pane.view.go_to((n.saturating_sub(1), 0.0));
            }
            pane.escape();
        });
        for entry in [&self.notice_entry, &self.page_entry] {
            let keys = gtk4::EventControllerKey::new();
            keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
            let weak = Rc::downgrade(self);
            keys.connect_key_pressed(move |_, key, _, mods| {
                let Some(pane) = weak.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                match key {
                    gdk::Key::Escape => pane.escape(),
                    gdk::Key::Return | gdk::Key::KP_Enter
                        if mods.contains(gdk::ModifierType::SHIFT_MASK) =>
                    {
                        pane.step_hit(false);
                    }
                    _ => return glib::Propagation::Proceed,
                }
                glib::Propagation::Stop
            });
            entry.add_controller(keys);
        }
    }

    pub fn doc(&self) -> Option<Rc<Doc>> {
        self.doc.borrow().clone()
    }

    /// The document and its edits so far, if it can be edited.
    pub fn editable(self: &Rc<Self>) -> Option<(Rc<Doc>, Plan)> {
        let doc = self.doc()?;
        let pdf = doc
            .path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
        if !pdf {
            self.message("editing works on PDF files only");
            return None;
        }
        let plan = doc.plan()?;
        Some((doc, plan))
    }

    pub fn marks_listed(&self) {
        if let Some(win) = self.win.upgrade()
            && win.panel_follows(self)
        {
            win.panel.show_marks();
        }
    }

    pub fn show_doc(self: &Rc<Self>, doc: Rc<Doc>, place: Option<(usize, f64)>) {
        if let Some(old) = self.doc.borrow_mut().take() {
            old.detach(self);
        }
        doc.attach(self);
        *self.doc.borrow_mut() = Some(doc);
        *self.find.borrow_mut() = Find::default();
        self.show_notice(Notice::Hidden, "");
        self.view.reset(place);
        self.filling.focus.set(None);
        self.status_changed();
    }

    pub fn close(&self) {
        self.remember();
        if let Some(doc) = self.doc.borrow_mut().take() {
            doc.detach(self);
        }
    }

    /// Save where this pane is in its file.
    pub fn remember(&self) {
        let (Some(doc), Some(win), Some(place)) =
            (self.doc(), self.win.upgrade(), self.view.place())
        else {
            return;
        };
        win.remember(&doc.path, place);
    }

    pub fn before_reload(&self, pages_move: bool) {
        if pages_move {
            self.view.keep_place();
        } else {
            self.view.clear_selection();
        }
        self.reset_marking();
        *self.find.borrow_mut() = Find::default();
    }

    pub fn status_changed(self: &Rc<Self>) {
        let Some(doc) = self.doc() else { return };
        let status = doc.status.borrow().clone();
        match status {
            Status::Loading => {}
            Status::Password { wrong } => {
                let text = if wrong {
                    "wrong password, try again"
                } else {
                    "this file needs a password"
                };
                self.show_notice(Notice::Password, text);
            }
            Status::Failed(why) => {
                self.show_notice(Notice::Message, &format!("cannot open: {why}"))
            }
            Status::Ready => {
                if self.notice.get() == Notice::Password {
                    self.show_notice(Notice::Hidden, "");
                    self.view.area.grab_focus();
                }
                self.view.set_pages(doc.sizes.borrow().clone());
            }
        }
        self.update_status();
        if let Some(win) = self.win.upgrade() {
            win.pane_changed(self);
        }
    }

    pub fn wants(&self) -> Wants {
        let (visible, ahead) = self.view.jobs(self);
        Wants {
            visible,
            ahead,
            thumbs: self.thumb_wants.borrow().clone(),
        }
    }

    pub fn rendered(&self) {
        self.view.area.queue_draw();
        if let Some(win) = self.win.upgrade() {
            win.rendered(self);
        }
    }

    pub fn update_status(&self) {
        let path = self.doc().map(|d| {
            let full = d.path.to_string_lossy().into_owned();
            match std::env::var("HOME") {
                Ok(home) if full.starts_with(&format!("{home}/")) => {
                    format!("~{}", &full[home.len()..])
                }
                _ => full,
            }
        });
        self.path_label
            .set_text(path.as_deref().unwrap_or("Ctrl+O to open a file"));
        let dark = self.win.upgrade().is_some_and(|w| w.dark_pages());
        self.dark_label.set_visible(dark);
        let tool = match self.marking.tool.get() {
            Tool::None => "",
            Tool::Note => "note: click the page",
            Tool::Draw => "draw",
            Tool::Text => "text: click the page",
            Tool::Sign => "sign: click to place",
        };
        self.tool_label.set_text(tool);
        self.tool_label.set_visible(!tool.is_empty());
        self.unsaved_label
            .set_visible(self.doc().is_some_and(|d| d.dirty()));
        let count = self.view.page_count();
        self.zoom_label
            .set_text(&format!("{:.0}%", self.view.zoom() * 100.0));
        self.zoom_label.set_visible(count > 0);
        let page = self.view.current_page();
        self.page_label.set_text(&if count > 0 {
            format!("{} / {count}", page + 1)
        } else {
            String::new()
        });
    }

    pub fn ask_page(&self) {
        if self.view.page_count() == 0 {
            return;
        }
        self.page_entry.set_text("");
        self.page_entry.set_visible(true);
        self.page_entry.grab_focus();
    }

    fn show_notice(&self, notice: Notice, text: &str) {
        self.notice.set(notice);
        self.notice_bar.set_visible(notice != Notice::Hidden);
        self.notice_label.set_text(text);
        let entry = matches!(notice, Notice::Password | Notice::Find);
        self.notice_entry.set_visible(entry);
        self.notice_entry.set_visibility(notice != Notice::Password);
        if entry {
            self.notice_entry.grab_focus();
        }
    }

    /// A message that goes away by itself. It never covers a prompt.
    pub fn message(self: &Rc<Self>, text: &str) {
        if matches!(self.notice.get(), Notice::Password | Notice::Find) {
            return;
        }
        self.show_notice(Notice::Message, text);
        let weak = Rc::downgrade(self);
        let text = text.to_string();
        glib::timeout_add_local_once(Duration::from_secs(6), move || {
            if let Some(pane) = weak.upgrade()
                && pane.notice.get() == Notice::Message
                && pane.notice_label.text() == text
            {
                pane.show_notice(Notice::Hidden, "");
            }
        });
    }

    pub fn escape(&self) {
        self.page_entry.set_visible(false);
        match self.notice.get() {
            Notice::Find => {
                *self.find.borrow_mut() = Find::default();
                if let Some(doc) = self.doc() {
                    doc.send(Request::Search {
                        id: 0,
                        needle: String::new(),
                        from: 0,
                    });
                }
                self.show_notice(Notice::Hidden, "");
            }
            Notice::Message => self.show_notice(Notice::Hidden, ""),
            _ => {}
        }
        self.view.clear_selection();
        self.place_bar();
        self.view.area.grab_focus();
        self.view.area.queue_draw();
    }

    pub fn open_find(&self) {
        if self.view.page_count() == 0 {
            return;
        }
        self.show_notice(
            Notice::Find,
            "find · Enter next, Shift+Enter previous, Esc closes",
        );
        self.notice_entry.select_region(0, -1);
    }

    /// Enter in the find box: a new search, or the next match of the same one.
    fn find_text(&self, needle: &str) {
        let same = self.find.borrow().needle == needle;
        if same {
            self.step_hit(true);
            return;
        }
        let id = self.next_id.replace(self.next_id.get() + 1);
        *self.find.borrow_mut() = Find {
            id,
            needle: needle.to_string(),
            searching: !needle.is_empty(),
            ..Find::default()
        };
        if let Some(doc) = self.doc() {
            doc.send(Request::Search {
                id,
                needle: needle.to_string(),
                from: self.view.current_page(),
            });
        }
        self.find_label();
        self.view.area.queue_draw();
    }

    pub fn found(&self, id: u64, page: usize, rects: &[Rect], left: usize) {
        let first = {
            let mut find = self.find.borrow_mut();
            if find.id != id || id == 0 {
                return;
            }
            find.searching = left > 0;
            if !rects.is_empty() {
                find.hits.insert(page, rects.to_vec());
            }
            // Searching starts at the page in view, so the first hit is the nearest.
            let first = find.current.is_none() && !rects.is_empty();
            if first {
                find.current = Some((page, 0));
            }
            first
        };
        if first {
            self.show_hit();
        }
        self.find_label();
        self.view.area.queue_draw();
    }

    pub fn step_hit(&self, forward: bool) {
        {
            let mut find = self.find.borrow_mut();
            let all: Vec<(usize, usize)> = find
                .hits
                .iter()
                .flat_map(|(&page, r)| (0..r.len()).map(move |i| (page, i)))
                .collect();
            if all.is_empty() {
                return;
            }
            let at = find
                .current
                .and_then(|c| all.iter().position(|&h| h == c))
                .unwrap_or(0);
            let next = if forward { at + 1 } else { at + all.len() - 1 } % all.len();
            find.current = Some(all[next]);
        }
        self.show_hit();
        self.find_label();
        self.view.area.queue_draw();
    }

    fn show_hit(&self) {
        let find = self.find.borrow();
        let Some((page, i)) = find.current else {
            return;
        };
        let Some(rect) = find.hits.get(&page).and_then(|r| r.get(i)).copied() else {
            return;
        };
        drop(find);
        self.view.reveal(page, rect);
    }

    fn find_label(&self) {
        if self.notice.get() != Notice::Find {
            return;
        }
        let find = self.find.borrow();
        let total: usize = find.hits.values().map(Vec::len).sum();
        let at = find.current.map_or(0, |(page, i)| {
            find.hits.range(..page).map(|(_, r)| r.len()).sum::<usize>() + i + 1
        });
        let text = match (find.needle.is_empty(), total, find.searching) {
            (true, ..) => "find".to_string(),
            (false, 0, true) => "searching…".to_string(),
            (false, 0, false) => "no matches".to_string(),
            (false, _, true) => format!("{at} of {total}…"),
            (false, _, false) => format!("{at} of {total}"),
        };
        self.notice_label.set_text(&text);
    }

    /// Find matches on a page, and which of them is the current one.
    pub fn hits(&self, page: usize) -> (Vec<Rect>, Option<usize>) {
        let find = self.find.borrow();
        let rects = find.hits.get(&page).cloned().unwrap_or_default();
        let current = find.current.filter(|c| c.0 == page).map(|c| c.1);
        (rects, current)
    }

    pub fn selected(&self, id: u64, page: usize, selection: &Selection) {
        self.view.selected(self, id, page, selection);
    }
}
