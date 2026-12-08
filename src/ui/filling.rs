//! Filling forms, signing and typing on the page, in a pane.

use super::marking::Tool;
use super::pane::Pane;
use ghostpdf::engine::Rect;
use ghostpdf::marks::{Change, Field, FieldKind, Fill, INKS, Kind, Mark, Seen, Shape};
use gtk4::prelude::*;
use gtk4::{cairo, gdk, gio, glib, pango};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

/// Width of a newly placed signature, in logical pixels.
const SIGN_WIDTH: f64 = 180.0;
const PAD: (i32, i32) = (276, 130);
/// Side of the resize handle.
pub const HANDLE: f64 = 9.0;

/// Pen strokes on the signature pad.
type Strokes = Rc<RefCell<Vec<Vec<(f64, f64)>>>>;

/// A text box being typed: new, or the `old`th mark of the page.
#[derive(Debug, Clone, Copy)]
struct Typing {
    page: usize,
    at: Rect,
    old: Option<usize>,
}

/// A text box or signature being moved or resized.
#[derive(Debug, Clone, Copy)]
pub struct Moving {
    pub page: usize,
    index: usize,
    from: Rect,
    pub to: Rect,
    resize: bool,
    keep_shape: bool,
}

#[derive(Clone)]
pub struct Signature {
    png: Arc<Vec<u8>>,
    pub picture: cairo::ImageSurface,
}

pub struct Filling {
    entry: gtk4::Entry,
    lines: gtk4::TextView,
    lines_box: gtk4::ScrolledWindow,
    choices: gtk4::ListBox,
    choices_box: gtk4::ScrolledWindow,
    /// The field with the keyboard, as (page, index).
    pub focus: Cell<Option<(usize, usize)>>,
    open: Cell<bool>,
    typed: gtk4::TextView,
    typing: RefCell<Option<Typing>>,
    pub moving: Cell<Option<Moving>>,
    pad: gtk4::Box,
    pad_area: gtk4::DrawingArea,
    strokes: Strokes,
    pub signature: RefCell<Option<Signature>>,
    /// Where the pointer is while placing a signature.
    pub ghost: Cell<Option<(f64, f64)>>,
}

fn picture(png: &[u8]) -> Result<cairo::ImageSurface, String> {
    let texture = gdk::Texture::from_bytes(&glib::Bytes::from(png)).map_err(|e| e.to_string())?;
    let (w, h) = (texture.width(), texture.height());
    if i64::from(w) * i64::from(h) > 16_000_000 {
        return Err("the picture is too large".into());
    }
    let mut data = vec![0u8; w as usize * h as usize * 4];
    texture.download(&mut data, w as usize * 4);
    cairo::ImageSurface::create_for_data(data, cairo::Format::ARgb32, w, h, w * 4)
        .map_err(|e| e.to_string())
}

fn draw_strokes(cr: &cairo::Context, strokes: &[Vec<(f64, f64)>], width: f64) {
    cr.set_source_rgb(0.06, 0.07, 0.11);
    cr.set_line_width(width);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_join(cairo::LineJoin::Round);
    for stroke in strokes {
        for (i, &(x, y)) in stroke.iter().enumerate() {
            if i == 0 {
                cr.move_to(x, y);
                cr.line_to(x, y);
            } else {
                cr.line_to(x, y);
            }
        }
        let _ = cr.stroke();
    }
}

/// The strokes as a PNG with nothing behind them, cut to their size.
fn strokes_png(strokes: &[Vec<(f64, f64)>]) -> Result<Vec<u8>, String> {
    const SHARPEN: f64 = 4.0;
    let points = strokes.iter().flatten();
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for &(x, y) in points {
        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
    }
    if x1 - x0 < 10.0 && y1 - y0 < 10.0 {
        return Err("draw your signature first".into());
    }
    let margin = 3.0;
    let w = ((x1 - x0 + 2.0 * margin) * SHARPEN).ceil() as i32;
    let h = ((y1 - y0 + 2.0 * margin) * SHARPEN).ceil() as i32;
    let mut surface =
        cairo::ImageSurface::create(cairo::Format::ARgb32, w, h).map_err(|e| e.to_string())?;
    {
        let cr = cairo::Context::new(&surface).map_err(|e| e.to_string())?;
        cr.scale(SHARPEN, SHARPEN);
        cr.translate(margin - x0, margin - y0);
        draw_strokes(&cr, strokes, 2.2);
    }
    let stride = surface.stride() as usize;
    let data = surface.data().map_err(|e| e.to_string())?.to_vec();
    let texture = gdk::MemoryTexture::new(
        w,
        h,
        gdk::MemoryFormat::B8g8r8a8Premultiplied,
        &glib::Bytes::from_owned(data),
        stride,
    );
    Ok(texture.save_to_png_bytes().to_vec())
}

/// The size of a text box holding `text` in type of `size` points.
fn text_extent(widget: &impl IsA<gtk4::Widget>, text: &str, size: f32) -> (f32, f32) {
    let layout = widget.create_pango_layout(Some(text));
    let mut font = pango::FontDescription::from_string("Helvetica");
    font.set_absolute_size(f64::from(size) * f64::from(pango::SCALE));
    layout.set_font_description(Some(&font));
    let (w, _) = layout.pixel_size();
    let lines = text.split('\n').count() as f32;
    (w as f32 * 1.08 + size, lines * size * 1.2 + size * 0.4)
}

fn place(widget: &impl IsA<gtk4::Widget>, x: f64, y: f64) {
    widget.set_margin_start(x.max(0.0) as i32);
    widget.set_margin_top(y.max(0.0) as i32);
}

impl Filling {
    pub fn new(overlay: &gtk4::Overlay) -> Filling {
        let entry = gtk4::Entry::new();
        entry.add_css_class("field");
        let lines = gtk4::TextView::new();
        let lines_box = gtk4::ScrolledWindow::new();
        lines_box.add_css_class("field");
        lines_box.set_child(Some(&lines));
        let choices = gtk4::ListBox::new();
        let choices_box = gtk4::ScrolledWindow::new();
        choices_box.add_css_class("editor");
        choices_box.set_propagate_natural_height(true);
        choices_box.set_max_content_height(220);
        choices_box.set_child(Some(&choices));
        let typed = gtk4::TextView::new();
        typed.add_css_class("typed");

        let pad = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        pad.add_css_class("editor");
        let pad_area = gtk4::DrawingArea::new();
        pad_area.set_content_width(PAD.0);
        pad_area.set_content_height(PAD.1);
        pad_area.set_cursor_from_name(Some("crosshair"));
        let foot = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        for label in ["clear", "use a PNG…", "keep"] {
            let b = gtk4::Button::with_label(label);
            if label == "keep" {
                b.set_hexpand(true);
                b.set_halign(gtk4::Align::End);
            }
            foot.append(&b);
        }
        pad.append(&pad_area);
        pad.append(&foot);

        let floating: [&gtk4::Widget; 4] = [
            entry.upcast_ref(),
            lines_box.upcast_ref(),
            choices_box.upcast_ref(),
            typed.upcast_ref(),
        ];
        for w in floating {
            w.set_halign(gtk4::Align::Start);
            w.set_valign(gtk4::Align::Start);
            w.set_visible(false);
            overlay.add_overlay(w);
        }
        pad.set_halign(gtk4::Align::Center);
        pad.set_valign(gtk4::Align::Center);
        pad.set_visible(false);
        overlay.add_overlay(&pad);

        Filling {
            entry,
            lines,
            lines_box,
            choices,
            choices_box,
            focus: Cell::default(),
            open: Cell::new(false),
            typed,
            typing: RefCell::default(),
            moving: Cell::default(),
            pad,
            pad_area,
            strokes: Rc::default(),
            signature: RefCell::default(),
            ghost: Cell::default(),
        }
    }

    pub fn connect(pane: &Rc<Pane>) {
        let filling = &pane.filling;

        // Field editors: Enter keeps, Tab moves on, Esc leaves.
        for widget in [
            filling.entry.upcast_ref::<gtk4::Widget>(),
            filling.lines_box.upcast_ref(),
            filling.choices_box.upcast_ref(),
        ] {
            let keys = gtk4::EventControllerKey::new();
            keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
            let weak = Rc::downgrade(pane);
            keys.connect_key_pressed(move |_, key, _, mods| {
                let Some(pane) = weak.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
                let multiline = pane.filling.lines_box.is_visible();
                match key {
                    gdk::Key::Escape => pane.close_field(),
                    gdk::Key::Tab => pane.next_field(true),
                    gdk::Key::ISO_Left_Tab => pane.next_field(false),
                    gdk::Key::Return | gdk::Key::KP_Enter
                        if (ctrl || !multiline) && !pane.filling.choices_box.is_visible() =>
                    {
                        pane.keep_field();
                    }
                    _ => return glib::Propagation::Proceed,
                }
                glib::Propagation::Stop
            });
            widget.add_controller(keys);
        }
        let weak = Rc::downgrade(pane);
        filling.choices.connect_row_activated(move |_, row| {
            let Some(pane) = weak.upgrade() else { return };
            let Some((page, field)) = pane.focused_field() else {
                return;
            };
            if let Some(value) = field.options.get(row.index() as usize) {
                pane.close_field();
                pane.fill(page, field.index, Fill::Value(value.clone()));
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
                gdk::Key::Return | gdk::Key::KP_Enter if ctrl => pane.keep_typed(),
                gdk::Key::Escape => pane.drop_typed(),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        filling.typed.add_controller(keys);

        Filling::connect_pad(pane);
    }

    fn connect_pad(pane: &Rc<Pane>) {
        let filling = &pane.filling;
        let strokes = filling.strokes.clone();
        filling.pad_area.set_draw_func(move |_, cr, w, h| {
            cr.set_source_rgb(1.0, 1.0, 1.0);
            let _ = cr.paint();
            cr.set_source_rgb(0.7, 0.7, 0.7);
            cr.rectangle(20.0, f64::from(h) * 0.75, f64::from(w) - 40.0, 1.0);
            let _ = cr.fill();
            draw_strokes(cr, &strokes.borrow(), 2.2);
        });
        let drag = gtk4::GestureDrag::new();
        let strokes = filling.strokes.clone();
        drag.connect_drag_begin(move |g, x, y| {
            strokes.borrow_mut().push(vec![(x, y)]);
            if let Some(area) = g.widget() {
                area.queue_draw();
            }
        });
        let strokes = filling.strokes.clone();
        drag.connect_drag_update(move |g, dx, dy| {
            if let (Some((x, y)), Some(stroke)) = (g.start_point(), strokes.borrow_mut().last_mut())
                && stroke.len() < 20_000
            {
                let at = (
                    (x + dx).clamp(0.0, f64::from(PAD.0)),
                    (y + dy).clamp(0.0, f64::from(PAD.1)),
                );
                stroke.push(at);
            }
            if let Some(area) = g.widget() {
                area.queue_draw();
            }
        });
        filling.pad_area.add_controller(drag);

        let foot = filling.pad.last_child();
        let mut button = foot.and_then(|f| f.first_child());
        let mut place = 0;
        while let Some(widget) = button {
            button = widget.next_sibling();
            if let Some(b) = widget.downcast_ref::<gtk4::Button>() {
                let weak = Rc::downgrade(pane);
                let which = place;
                b.connect_clicked(move |_| {
                    let Some(pane) = weak.upgrade() else { return };
                    match which {
                        0 => {
                            pane.filling.strokes.borrow_mut().clear();
                            pane.filling.pad_area.queue_draw();
                        }
                        1 => pane.import_signature(),
                        _ => match strokes_png(&pane.filling.strokes.borrow()) {
                            Ok(png) => pane.keep_signature(png),
                            Err(why) => pane.message(&why),
                        },
                    }
                });
            }
            place += 1;
        }
        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let weak = Rc::downgrade(pane);
        keys.connect_key_pressed(move |_, key, _, _| match weak.upgrade() {
            Some(pane) if key == gdk::Key::Escape => {
                pane.close_pad();
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        });
        filling.pad.add_controller(keys);
    }
}

impl Pane {
    /// The drop-down list or the signature pad is open: plain keys are theirs.
    pub fn has_open_panel(&self) -> bool {
        self.filling.pad.is_visible() || self.filling.choices_box.is_visible()
    }

    // ---- forms ----

    fn field(&self, page: usize, index: usize) -> Option<Field> {
        let fields = self.doc()?.fields.borrow().clone()?;
        let found = fields.iter().find(|(p, f)| *p == page && f.index == index);
        found.map(|(_, f)| f.clone())
    }

    fn focused_field(&self) -> Option<(usize, Field)> {
        let (page, index) = self.filling.focus.get()?;
        Some((page, self.field(page, index)?))
    }

    /// The field under a point of the view.
    pub fn field_at(&self, x: f64, y: f64) -> Option<(usize, Field)> {
        let (page, (px, py)) = self.view.page_point(x, y)?;
        let fields = self.doc()?.fields.borrow().clone()?;
        let found = fields.iter().find(|(p, f)| {
            *p == page && f.kind != FieldKind::Other && !f.locked && f.bounds.contains(px, py)
        });
        found.map(|(p, f)| (*p, f.clone()))
    }

    /// Give a field the keyboard: open its editor, or just mark it to be ticked.
    pub fn enter_field(self: &Rc<Self>, page: usize, field: &Field) {
        self.close_field();
        self.filling.focus.set(Some((page, field.index)));
        self.view.reveal(page, field.bounds);
        let b = field.bounds;
        let Some((x, y)) = self.view.to_area(page, b.x0, b.y0) else {
            return;
        };
        let scale = self.view.scale_of(page);
        let size = (
            (f64::from(b.x1 - b.x0) * scale) as i32,
            (f64::from(b.y1 - b.y0) * scale) as i32,
        );
        let f = &self.filling;
        match field.kind {
            FieldKind::Text => {
                place(&f.entry, x, y);
                f.entry.set_size_request(size.0, size.1);
                f.entry.set_text(&field.value);
                f.entry.set_visible(true);
                f.entry.grab_focus();
                f.open.set(true);
            }
            FieldKind::Multiline => {
                place(&f.lines_box, x, y);
                f.lines_box.set_size_request(size.0, size.1);
                f.lines.buffer().set_text(&field.value);
                f.lines_box.set_visible(true);
                f.lines.grab_focus();
                f.open.set(true);
            }
            FieldKind::Choice => {
                f.choices.remove_all();
                for option in &field.options {
                    let label = gtk4::Label::new(Some(option));
                    label.set_xalign(0.0);
                    f.choices.append(&label);
                }
                place(&f.choices_box, x, y + f64::from(size.1));
                f.choices_box.set_size_request(size.0.max(120), -1);
                f.choices_box.set_visible(true);
                let current = field.options.iter().position(|o| *o == field.value);
                if let Some(row) = f.choices.row_at_index(current.unwrap_or(0) as i32) {
                    f.choices.select_row(Some(&row));
                    row.grab_focus();
                }
            }
            FieldKind::Toggle | FieldKind::Other => {
                self.view.area.grab_focus();
            }
        }
        self.view.area.queue_draw();
    }

    /// Hide the field editors without keeping anything.
    pub fn close_field(&self) {
        let f = &self.filling;
        f.open.set(false);
        let shown = gtk4::prelude::WidgetExt::is_visible(&f.entry)
            || f.lines_box.is_visible()
            || f.choices_box.is_visible();
        f.entry.set_visible(false);
        f.lines_box.set_visible(false);
        f.choices_box.set_visible(false);
        if shown {
            self.view.area.grab_focus();
        }
    }

    /// Put what was typed into the field.
    pub fn keep_field(self: &Rc<Self>) {
        if !self.filling.open.get() {
            return;
        }
        let Some((page, field)) = self.focused_field() else {
            return;
        };
        let value = if field.kind == FieldKind::Multiline {
            let buffer = self.filling.lines.buffer();
            let (start, end) = buffer.bounds();
            buffer.text(&start, &end, false).to_string()
        } else {
            self.filling.entry.text().to_string()
        };
        self.close_field();
        if value != field.value {
            self.fill(page, field.index, Fill::Value(value));
        }
    }

    fn fill(self: &Rc<Self>, page: usize, index: usize, fill: Fill) {
        let Some((doc, plan)) = self.editable() else {
            return;
        };
        if let Some(next) = plan.fill(page, index, fill) {
            doc.apply(next);
            self.update_status();
        }
    }

    /// Space or a click on a tick box or round button.
    pub fn press_field(self: &Rc<Self>) -> bool {
        match self.focused_field() {
            Some((page, field)) if field.kind == FieldKind::Toggle => {
                self.fill(page, field.index, Fill::Press);
                true
            }
            Some((page, field)) if field.kind != FieldKind::Other => {
                self.enter_field(page, &field);
                true
            }
            _ => false,
        }
    }

    /// Tab and Shift+Tab: keep this field and go to the one beside it.
    pub fn next_field(self: &Rc<Self>, forward: bool) {
        let Some(fields) = self.doc().and_then(|d| d.fields.borrow().clone()) else {
            return;
        };
        let usable: Vec<&(usize, Field)> = fields
            .iter()
            .filter(|(_, f)| f.kind != FieldKind::Other && !f.locked)
            .collect();
        if usable.is_empty() {
            return;
        }
        let now = self.filling.focus.get();
        let at = now.and_then(|(p, i)| usable.iter().position(|(q, f)| *q == p && f.index == i));
        let next = match at {
            Some(at) if forward => (at + 1) % usable.len(),
            Some(at) => (at + usable.len() - 1) % usable.len(),
            None => {
                // Start from the page in view.
                let page = self.view.current_page();
                usable.iter().position(|(p, _)| *p >= page).unwrap_or(0)
            }
        };
        self.keep_field();
        let (page, field) = usable[next];
        self.enter_field(*page, field);
    }

    // ---- text boxes ----

    fn text_style(&self) -> (usize, f32) {
        self.win.upgrade().map_or((0, 12.0), |w| w.text_style())
    }

    /// Start typing a new box at a point of a page.
    pub fn type_at(self: &Rc<Self>, page: usize, x: f32, y: f32) {
        let size = self.text_style().1;
        let at = Rect {
            x0: x,
            y0: y - size * 0.7,
            x1: x + size * 6.0,
            y1: y + size,
        };
        self.open_typed(
            Typing {
                page,
                at,
                old: None,
            },
            "",
            size,
            self.text_style().0,
        );
    }

    pub fn retype(self: &Rc<Self>, page: usize, mark: &Seen) {
        let colour = INKS.iter().position(|c| *c == mark.colour).unwrap_or(0);
        let typing = Typing {
            page,
            at: mark.bounds,
            old: Some(mark.index),
        };
        self.open_typed(typing, &mark.text, mark.size.max(6.0), colour);
    }

    fn open_typed(self: &Rc<Self>, typing: Typing, text: &str, size: f32, colour: usize) {
        if self.editable().is_none() {
            return;
        }
        let Some((x, y)) = self.view.to_area(typing.page, typing.at.x0, typing.at.y0) else {
            return;
        };
        // Closing replaces the buffer, so each box starts with a clean one.
        self.drop_typed();
        let typed = &self.filling.typed;
        let buffer = typed.buffer();
        *self.filling.typing.borrow_mut() = Some(typing);
        buffer.set_text(text);
        let [r, g, b] = INKS[colour];
        let tag = gtk4::TextTag::new(None);
        tag.set_size_points(f64::from(size) * self.view.scale_of(typing.page) * 0.75);
        tag.set_foreground(Some(&format!("#{r:02x}{g:02x}{b:02x}")));
        tag.set_family(Some("Helvetica"));
        // Keep one style however the buffer changes.
        buffer.tag_table().add(&tag);
        let style = move |buffer: &gtk4::TextBuffer| {
            let (start, end) = buffer.bounds();
            buffer.apply_tag(&tag, &start, &end);
        };
        style(&buffer);
        let weak = Rc::downgrade(self);
        buffer.connect_changed(move |buffer| {
            style(buffer);
            if let Some(pane) = weak.upgrade() {
                pane.size_typed();
            }
        });
        place(typed, x, y);
        typed.set_visible(true);
        self.size_typed();
        typed.grab_focus();
    }

    /// The box grows with its words.
    pub fn size_typed(&self) {
        let Some(typing) = *self.filling.typing.borrow() else {
            return;
        };
        let size = self.typed_size(typing);
        let scale = self.view.scale_of(typing.page);
        let buffer = self.filling.typed.buffer();
        let (start, end) = buffer.bounds();
        let (w, h) = text_extent(&self.filling.typed, &buffer.text(&start, &end, false), size);
        self.filling.typed.set_size_request(
            (f64::from(w.max(size * 6.0)) * scale) as i32,
            (f64::from(h) * scale) as i32,
        );
    }

    fn typed_size(&self, typing: Typing) -> f32 {
        typing
            .old
            .and_then(|i| self.doc()?.mark(typing.page, i))
            .map_or(self.text_style().1, |m| m.size.max(6.0))
    }

    pub fn drop_typed(&self) {
        if self.filling.typing.borrow_mut().take().is_some() {
            self.filling.typed.set_visible(false);
            // A fresh buffer, so the old style does not linger.
            self.filling
                .typed
                .set_buffer(Some(&gtk4::TextBuffer::new(None::<&gtk4::TextTagTable>)));
            self.view.area.grab_focus();
        }
    }

    pub fn keep_typed(self: &Rc<Self>) {
        let Some(typing) = *self.filling.typing.borrow() else {
            return;
        };
        let size = self.typed_size(typing);
        let buffer = self.filling.typed.buffer();
        let (start, end) = buffer.bounds();
        let text = buffer.text(&start, &end, false).trim_end().to_string();
        let (w, h) = text_extent(&self.filling.typed, &text, size);
        let (page, at) = (typing.page, typing.at);
        let bounds = Rect {
            x0: at.x0,
            y0: at.y0,
            x1: at.x0 + w,
            y1: at.y0 + h,
        };
        self.drop_typed();
        self.set_tool(Tool::None);
        match typing.old {
            Some(index) if text.is_empty() => self.alter(page, index, vec![Change::Remove]),
            Some(index) => {
                self.alter(
                    page,
                    index,
                    vec![Change::Text(text), Change::Bounds(bounds)],
                );
            }
            None if text.is_empty() => {}
            None => {
                let mark = Mark {
                    shape: Shape::Typed { bounds, size },
                    colour: INKS[self.text_style().0],
                    text,
                };
                self.add_mark(page, mark);
            }
        }
    }

    /// `[` and `]`: smaller or bigger type.
    pub fn resize_type(self: &Rc<Self>, by: f32) {
        let Some(win) = self.win.upgrade() else {
            return;
        };
        let chosen = self.chosen_seen().filter(|(_, m)| m.kind == Kind::TextBox);
        let from = chosen.as_ref().map_or(self.text_style().1, |(_, m)| m.size);
        let size = (from + by).clamp(6.0, 48.0);
        win.set_text_size(size);
        if let Some((page, m)) = chosen {
            let ratio = size / m.size.max(1.0);
            let b = m.bounds;
            let bounds = Rect {
                x1: b.x0 + (b.x1 - b.x0) * ratio,
                y1: b.y0 + (b.y1 - b.y0) * ratio,
                ..b
            };
            self.alter(
                page,
                m.index,
                vec![Change::Size(size), Change::Bounds(bounds)],
            );
        } else {
            self.message(&format!("type size {size:.0} pt"));
        }
    }

    pub fn chosen_seen(&self) -> Option<(usize, Seen)> {
        let (page, index) = self.marking.chosen.get()?;
        Some((page, self.doc()?.mark(page, index)?))
    }

    // ---- moving and resizing ----

    /// Does a drag from here move or resize a text box or signature?
    pub fn start_move(&self, x: f64, y: f64) -> bool {
        let movable = |m: &Seen| matches!(m.kind, Kind::TextBox | Kind::Signature);
        let on_handle = self.chosen_seen().filter(|(page, m)| {
            movable(m)
                && self
                    .view
                    .to_area(*page, m.bounds.x1, m.bounds.y1)
                    .is_some_and(|(hx, hy)| (x - hx).abs() <= HANDLE && (y - hy).abs() <= HANDLE)
        });
        let resize = on_handle.is_some();
        let found = on_handle.or_else(|| {
            let (page, (px, py)) = self.view.page_point(x, y)?;
            let marks = self.doc()?.marks_on(page)?;
            let hit = marks
                .iter()
                .rev()
                .find(|m| movable(m) && m.bounds.contains(px, py))?;
            Some((page, hit.clone()))
        });
        let Some((page, mark)) = found else {
            return false;
        };
        self.marking.chosen.set(Some((page, mark.index)));
        self.filling.moving.set(Some(Moving {
            page,
            index: mark.index,
            from: mark.bounds,
            to: mark.bounds,
            resize,
            keep_shape: mark.kind == Kind::Signature,
        }));
        self.view.area.queue_draw();
        true
    }

    pub fn drag_move(&self, dx: f64, dy: f64) {
        let Some(mut m) = self.filling.moving.get() else {
            return;
        };
        let scale = self.view.scale_of(m.page);
        let (dx, dy) = ((dx / scale) as f32, (dy / scale) as f32);
        let f = m.from;
        m.to = if m.resize {
            let (w, h) = (f.x1 - f.x0, f.y1 - f.y0);
            let wide = (w + dx).max(16.0);
            let high = if m.keep_shape {
                wide * h / w.max(1.0)
            } else {
                (h + dy).max(10.0)
            };
            Rect {
                x1: f.x0 + wide,
                y1: f.y0 + high,
                ..f
            }
        } else {
            Rect {
                x0: f.x0 + dx,
                y0: f.y0 + dy,
                x1: f.x1 + dx,
                y1: f.y1 + dy,
            }
        };
        self.filling.moving.set(Some(m));
        self.view.area.queue_draw();
    }

    pub fn end_move(self: &Rc<Self>) {
        let Some(m) = self.filling.moving.take() else {
            return;
        };
        let moved = (m.to.x0 - m.from.x0).abs()
            + (m.to.y0 - m.from.y0).abs()
            + (m.to.x1 - m.from.x1).abs()
            + (m.to.y1 - m.from.y1).abs();
        if moved > 1.0 {
            self.alter(m.page, m.index, vec![Change::Bounds(m.to)]);
        }
        self.view.area.queue_draw();
    }

    // ---- signing ----

    /// S: place the signature, making one first if there is none.
    pub fn sign(self: &Rc<Self>, make_new: bool) {
        if self.view.page_count() == 0 {
            return;
        }
        let saved = ghostpdf::signature::load();
        let loaded = saved.and_then(|png| {
            let picture = picture(&png).ok()?;
            Some(Signature {
                png: Arc::new(png),
                picture,
            })
        });
        match loaded {
            Some(signature) if !make_new => {
                *self.filling.signature.borrow_mut() = Some(signature);
                self.set_tool(Tool::Sign);
            }
            _ => {
                self.filling.strokes.borrow_mut().clear();
                self.filling.pad.set_visible(true);
                self.filling.pad_area.grab_focus();
                self.filling
                    .pad
                    .child_focus(gtk4::DirectionType::TabForward);
            }
        }
    }

    pub fn close_pad(&self) {
        if self.filling.pad.is_visible() {
            self.filling.pad.set_visible(false);
            self.view.area.grab_focus();
        }
    }

    fn keep_signature(self: &Rc<Self>, png: Vec<u8>) {
        let kept = picture(&png).and_then(|_| ghostpdf::signature::save(&png));
        match kept {
            Ok(()) => {
                self.close_pad();
                self.sign(false);
            }
            Err(why) => self.message(&why),
        }
    }

    fn import_signature(self: &Rc<Self>) {
        let filter = gtk4::FileFilter::new();
        filter.set_name(Some("PNG pictures"));
        filter.add_suffix("png");
        let filters = gio::ListStore::new::<gtk4::FileFilter>();
        filters.append(&filter);
        let dialog = gtk4::FileDialog::builder()
            .title("Use a picture of your signature")
            .filters(&filters)
            .build();
        let window = self.root.root().and_downcast::<gtk4::Window>();
        let weak = Rc::downgrade(self);
        dialog.open(window.as_ref(), gio::Cancellable::NONE, move |result| {
            let (Some(pane), Some(path)) = (weak.upgrade(), result.ok().and_then(|f| f.path()))
            else {
                return;
            };
            match std::fs::read(&path) {
                Ok(png) => pane.keep_signature(png),
                Err(e) => pane.message(&e.to_string()),
            }
        });
    }

    /// The size in points the signature would have on a page.
    pub fn signature_size(&self, page: usize) -> Option<(f32, f32)> {
        let signature = self.filling.signature.borrow();
        let picture = &signature.as_ref()?.picture;
        let wide = (SIGN_WIDTH / self.view.scale_of(page)) as f32;
        let high = wide * picture.height() as f32 / picture.width().max(1) as f32;
        Some((wide, high))
    }

    /// Place the signature centred on a point of a page.
    pub fn place_signature(self: &Rc<Self>, page: usize, x: f32, y: f32) {
        let Some((w, h)) = self.signature_size(page) else {
            return;
        };
        let Some(png) = self
            .filling
            .signature
            .borrow()
            .as_ref()
            .map(|s| s.png.clone())
        else {
            return;
        };
        let bounds = Rect {
            x0: x - w / 2.0,
            y0: y - h / 2.0,
            x1: x + w / 2.0,
            y1: y + h / 2.0,
        };
        self.set_tool(Tool::None);
        self.add_mark(
            page,
            Mark {
                shape: Shape::Picture { bounds, png },
                colour: [0; 3],
                text: String::new(),
            },
        );
    }
}
