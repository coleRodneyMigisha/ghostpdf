//! Highlights, notes and drawings in a pane: the bar over a selection, the note
//! editor, the pen, and the mark that is chosen.

use super::pane::Pane;
use ghostpdf::marks::{COLOURS, Change, INKS, Kind, Mark, Shape};
use gtk4::prelude::*;
use gtk4::{gdk, glib};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Tool {
    #[default]
    None,
    Note,
    Draw,
    Text,
    Sign,
}

/// A stroke being drawn: its page and points.
type Stroke = Option<(usize, Vec<(f32, f32)>)>;

/// What the open note editor will change.
#[derive(Debug, Clone)]
enum Writing {
    New { page: usize, shape: Shape },
    Old { page: usize, index: usize },
}

const EDITOR: (i32, i32) = (260, 150);
const BAR_HEIGHT: f64 = 32.0;

pub struct Marking {
    pub bar: gtk4::Box,
    colours: Vec<gtk4::Button>,
    editor: gtk4::Box,
    text: gtk4::TextView,
    keep: gtk4::Button,
    writing: RefCell<Option<Writing>>,
    pub tool: Cell<Tool>,
    /// The chosen mark: page and place among that page's marks.
    pub chosen: Cell<Option<(usize, usize)>>,
    /// The stroke being drawn, in page points.
    pub stroke: RefCell<Stroke>,
}

impl Marking {
    pub fn new(overlay: &gtk4::Overlay) -> Marking {
        let button = |label: &str, tip: &str| {
            let b = gtk4::Button::with_label(label);
            b.set_focus_on_click(false);
            b.set_focusable(false);
            b.set_tooltip_text(Some(tip));
            b
        };
        let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        bar.add_css_class("markbar");
        for (label, tip) in [
            ("M", "Highlight"),
            ("U", "Underline"),
            ("X", "Strike through"),
        ] {
            bar.append(&button(label, tip));
        }
        let colours: Vec<_> = (0..COLOURS.len())
            .map(|i| {
                let b = button(&(i + 1).to_string(), "Colour");
                b.add_css_class("dot");
                b.add_css_class(&format!("c{i}"));
                bar.append(&b);
                b
            })
            .collect();
        bar.append(&button("A", "Add a note"));

        let editor = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
        editor.add_css_class("editor");
        editor.set_size_request(EDITOR.0, EDITOR.1);
        let text = gtk4::TextView::new();
        text.set_wrap_mode(gtk4::WrapMode::WordChar);
        let scroll = gtk4::ScrolledWindow::new();
        scroll.set_child(Some(&text));
        scroll.set_vexpand(true);
        let foot = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let hint = gtk4::Label::new(Some("Ctrl+Enter keeps"));
        hint.add_css_class("hint");
        hint.set_hexpand(true);
        hint.set_xalign(0.0);
        let keep = button("keep", "Keep the note");
        foot.append(&hint);
        foot.append(&keep);
        editor.append(&scroll);
        editor.append(&foot);

        for w in [&bar, &editor] {
            w.set_halign(gtk4::Align::Start);
            w.set_valign(gtk4::Align::Start);
            w.set_visible(false);
            overlay.add_overlay(w);
        }
        Marking {
            bar,
            colours,
            editor,
            text,
            keep,
            writing: RefCell::default(),
            tool: Cell::default(),
            chosen: Cell::default(),
            stroke: RefCell::default(),
        }
    }

    pub fn connect(pane: &Rc<Pane>) {
        let marking = &pane.marking;
        let mut child = marking.bar.first_child();
        let mut place = 0;
        while let Some(widget) = child {
            child = widget.next_sibling();
            if let Some(b) = widget.downcast_ref::<gtk4::Button>() {
                let weak = Rc::downgrade(pane);
                let at = place;
                b.connect_clicked(move |_| {
                    let Some(pane) = weak.upgrade() else { return };
                    match at {
                        0 => pane.mark_selection(Kind::Highlight),
                        1 => pane.mark_selection(Kind::Underline),
                        2 => pane.mark_selection(Kind::Strike),
                        3..=6 => pane.set_colour(at - 3),
                        _ => pane.note(),
                    }
                });
            }
            place += 1;
        }
        let weak = Rc::downgrade(pane);
        marking.keep.connect_clicked(move |_| {
            if let Some(pane) = weak.upgrade() {
                pane.keep_note();
            }
        });
        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let weak = Rc::downgrade(pane);
        keys.connect_key_pressed(move |_, key, _, mods| {
            let Some(pane) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
            match key {
                gdk::Key::Return | gdk::Key::KP_Enter if ctrl => pane.keep_note(),
                gdk::Key::Escape => pane.drop_note(),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        marking.editor.add_controller(keys);
    }
}

fn place(widget: &gtk4::Box, x: f64, y: f64) {
    widget.set_margin_start(x.max(0.0) as i32);
    widget.set_margin_top(y.max(0.0) as i32);
}

impl Pane {
    fn colour(&self) -> usize {
        self.win.upgrade().map_or(0, |w| w.mark_colour())
    }

    /// Show the bar above the first line of the selection, or hide it.
    pub fn place_bar(&self) {
        let selection = self.view.selection();
        let at = selection.and_then(|(page, s)| {
            let first = *s.rects.first()?;
            self.view.to_area(page, first.x0, first.y0)
        });
        let writing = self.marking.writing.borrow().is_some();
        match at {
            Some((x, y)) if !writing => {
                for (i, dot) in self.marking.colours.iter().enumerate() {
                    if i == self.colour() {
                        dot.add_css_class("current");
                    } else {
                        dot.remove_css_class("current");
                    }
                }
                let wide = f64::from(self.view.area.width());
                let own = f64::from(self.marking.bar.width().max(256));
                let y = if y > BAR_HEIGHT + 6.0 {
                    y - BAR_HEIGHT - 6.0
                } else {
                    y + 24.0
                };
                place(&self.marking.bar, x.min(wide - own - 4.0), y);
                self.marking.bar.set_visible(true);
            }
            _ => self.marking.bar.set_visible(false),
        }
    }

    pub fn set_tool(&self, tool: Tool) {
        self.marking.tool.set(tool);
        self.marking.stroke.borrow_mut().take();
        self.filling.ghost.set(None);
        self.view.area.set_cursor_from_name(Some(match tool {
            Tool::None => "default",
            _ => "crosshair",
        }));
        self.update_status();
    }

    pub fn set_colour(self: &Rc<Self>, colour: usize) {
        let Some(win) = self.win.upgrade() else {
            return;
        };
        // On text boxes 1 to 4 are inks.
        let boxed = self
            .chosen_seen()
            .is_some_and(|(_, m)| m.kind == Kind::TextBox);
        if boxed || self.marking.tool.get() == Tool::Text {
            win.set_text_colour(colour);
            if boxed {
                self.alter_chosen(Change::Colour(INKS[colour]));
            }
            return;
        }
        win.set_mark_colour(colour);
        if self.marking.chosen.get().is_some() {
            self.alter_chosen(Change::Colour(COLOURS[colour]));
        }
        self.place_bar();
    }

    fn add(self: &Rc<Self>, page: usize, shape: Shape, text: String) {
        let mark = Mark {
            shape,
            colour: COLOURS[self.colour()],
            text,
        };
        self.add_mark(page, mark);
    }

    pub fn add_mark(self: &Rc<Self>, page: usize, mark: Mark) {
        let Some((doc, plan)) = self.editable() else {
            return;
        };
        if let Some(next) = plan.add(page, mark) {
            self.view.clear_selection();
            doc.apply(next);
            self.update_status();
        }
    }

    pub fn mark_selection(self: &Rc<Self>, kind: Kind) {
        match self.view.selection() {
            Some((page, s)) if !s.rects.is_empty() => {
                self.add(page, Shape::Text(kind, s.rects), String::new());
            }
            _ => self.message("select some text first"),
        }
    }

    /// A note: on the selected words if there are some, else where clicked next.
    pub fn note(self: &Rc<Self>) {
        match self.view.selection() {
            Some((page, s)) if !s.rects.is_empty() => {
                let first = s.rects[0];
                let shape = Shape::Text(Kind::Highlight, s.rects);
                let writing = Writing::New { page, shape };
                self.open_editor(writing, page, (first.x0, first.y1), "");
            }
            _ => self.set_tool(Tool::Note),
        }
    }

    pub fn note_at(self: &Rc<Self>, page: usize, x: f32, y: f32) {
        let writing = Writing::New {
            page,
            shape: Shape::Note(x, y),
        };
        self.open_editor(writing, page, (x, y), "");
    }

    /// Edit the text of the chosen mark.
    pub fn edit_chosen(self: &Rc<Self>) {
        let Some((page, index)) = self.marking.chosen.get() else {
            return;
        };
        let Some(seen) = self.doc().and_then(|d| d.mark(page, index)) else {
            return;
        };
        if seen.kind == Kind::TextBox {
            self.retype(page, &seen);
            return;
        }
        if seen.kind == Kind::Signature {
            return;
        }
        let writing = Writing::Old { page, index };
        self.open_editor(writing, page, (seen.bounds.x0, seen.bounds.y1), &seen.text);
    }

    fn open_editor(self: &Rc<Self>, writing: Writing, page: usize, at: (f32, f32), text: &str) {
        if self.editable().is_none() {
            return;
        }
        let Some((x, y)) = self.view.to_area(page, at.0, at.1) else {
            return;
        };
        let (w, h) = (
            f64::from(self.view.area.width()),
            f64::from(self.view.area.height()),
        );
        let x = x.min(w - f64::from(EDITOR.0) - 8.0);
        let y = (y + 8.0).min(h - f64::from(EDITOR.1) - 8.0);
        place(&self.marking.editor, x, y);
        self.marking.text.buffer().set_text(text);
        *self.marking.writing.borrow_mut() = Some(writing);
        self.marking.bar.set_visible(false);
        self.marking.editor.set_visible(true);
        self.marking.text.grab_focus();
    }

    /// Close the editor and discard what was typed (Esc).
    pub fn drop_note(&self) {
        if self.marking.writing.borrow_mut().take().is_some() {
            self.marking.editor.set_visible(false);
            self.view.area.grab_focus();
        }
    }

    pub fn keep_note(self: &Rc<Self>) {
        let Some(writing) = self.marking.writing.borrow().clone() else {
            return;
        };
        let buffer = self.marking.text.buffer();
        let (start, end) = buffer.bounds();
        let text = buffer.text(&start, &end, false).trim().to_string();
        self.drop_note();
        match writing {
            Writing::New { page, shape } => {
                // An empty note on bare paper is nothing.
                if !(text.is_empty() && matches!(shape, Shape::Note(..))) {
                    self.add(page, shape, text);
                }
                self.set_tool(Tool::None);
            }
            Writing::Old { page, index } => self.alter(page, index, vec![Change::Text(text)]),
        }
    }

    /// Make one or more changes to a mark, as one step for undo.
    pub fn alter(self: &Rc<Self>, page: usize, index: usize, changes: Vec<Change>) {
        let Some((doc, mut plan)) = self.editable() else {
            return;
        };
        let count = doc.marks_on(page).map_or(0, |m| m.len());
        let Some(origin) = plan.origin(page, index, count) else {
            return;
        };
        for change in changes {
            match plan.alter(page, origin, change) {
                Some(next) => plan = next,
                None => return,
            }
        }
        self.marking.chosen.set(None);
        doc.apply(plan);
        self.update_status();
    }

    pub fn alter_chosen(self: &Rc<Self>, change: Change) {
        if let Some((page, index)) = self.marking.chosen.get() {
            self.alter(page, index, vec![change]);
        }
    }

    /// The pen touched, moved over or left the page.
    pub fn pen(self: &Rc<Self>, x: f64, y: f64, down: bool) {
        let Some((page, point)) = self.view.page_point(x, y) else {
            return;
        };
        let mut stroke = self.marking.stroke.borrow_mut();
        if down {
            *stroke = Some((page, vec![point]));
        } else if let Some((on, points)) = stroke.as_mut()
            && *on == page
            && points.len() < 20_000
        {
            points.push(point);
        }
        drop(stroke);
        self.view.area.queue_draw();
    }

    pub fn pen_up(self: &Rc<Self>) {
        let stroke = self.marking.stroke.borrow_mut().take();
        if let Some((page, points)) = stroke
            && points.len() > 1
        {
            self.add(page, Shape::Stroke(points), String::new());
        }
    }

    /// Choose the mark under a point of the view, if there is one.
    pub fn choose_mark_at(&self, x: f64, y: f64) -> bool {
        let found = self.view.page_point(x, y).and_then(|(page, (px, py))| {
            let marks = self.doc()?.marks_on(page)?;
            let hit = marks.iter().rev().find(|m| {
                if m.boxes.is_empty() {
                    m.bounds.contains(px, py)
                } else {
                    m.boxes.iter().any(|b| b.contains(px, py))
                }
            })?;
            Some((page, hit.index))
        });
        self.marking.chosen.set(found);
        self.view.area.queue_draw();
        found.is_some()
    }

    /// Esc: the innermost thing first. False if there was nothing to leave.
    pub fn leave_marking(&self) -> bool {
        if self.has_open_panel() {
            self.close_pad();
            self.close_field();
        } else if self.filling.focus.take().is_some() {
            self.close_field();
            self.view.area.queue_draw();
        } else if self.marking.writing.borrow().is_some() {
            self.drop_note();
        } else if self.marking.tool.get() != Tool::None {
            self.set_tool(Tool::None);
        } else if self.marking.chosen.take().is_some() {
            self.view.area.queue_draw();
        } else {
            return false;
        }
        true
    }

    /// Forget everything tied to pages that are about to change.
    pub fn reset_marking(&self) {
        self.close_field();
        self.drop_typed();
        self.close_pad();
        self.filling.moving.set(None);
        self.drop_note();
        self.marking.chosen.set(None);
        self.marking.stroke.borrow_mut().take();
        self.marking.bar.set_visible(false);
    }
}
