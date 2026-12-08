//! Highlights, notes, drawings, text boxes, signatures and form fields: what
//! they are, and how a change to them is recorded. All standard PDF, so other
//! readers see them.

use crate::engine::Rect;
use std::sync::Arc;

pub type Rgb = [u8; 3];

/// The four colours of the mark bar: yellow, green, pink, blue.
pub const COLOURS: [Rgb; 4] = [
    [0xff, 0xe1, 0x4d],
    [0x7e, 0xe7, 0x87],
    [0xff, 0x8f, 0xc7],
    [0x7c, 0xc7, 0xff],
];

/// Text box colours: black, blue, red, green.
pub const INKS: [Rgb; 4] = [
    [0x11, 0x11, 0x11],
    [0x1a, 0x4f, 0xd6],
    [0xc4, 0x16, 0x2a],
    [0x12, 0x7a, 0x2e],
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Highlight,
    Underline,
    Strike,
    Note,
    Drawing,
    TextBox,
    Signature,
    /// Something another program added: shown, and removable.
    Other,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Highlight => "Highlight",
            Kind::Underline => "Underline",
            Kind::Strike => "Strike",
            Kind::Note => "Note",
            Kind::Drawing => "Drawing",
            Kind::TextBox => "Text box",
            Kind::Signature => "Signature",
            Kind::Other => "Other",
        }
    }
}

/// Where a new mark goes, in points from the top-left corner of the page as it
/// is shown when the mark is made.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    /// One box per line of marked text.
    Text(Kind, Vec<Rect>),
    Note(f32, f32),
    /// One stroke of the pen.
    Stroke(Vec<(f32, f32)>),
    /// Typed text of `size` points inside `bounds`.
    Typed {
        bounds: Rect,
        size: f32,
    },
    /// A picture, as the bytes of a PNG.
    Picture {
        bounds: Rect,
        png: Arc<Vec<u8>>,
    },
}

impl Shape {
    pub fn kind(&self) -> Kind {
        match self {
            Shape::Text(kind, _) => *kind,
            Shape::Note(..) => Kind::Note,
            Shape::Stroke(_) => Kind::Drawing,
            Shape::Typed { .. } => Kind::TextBox,
            Shape::Picture { .. } => Kind::Signature,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Mark {
    pub shape: Shape,
    pub colour: Rgb,
    pub text: String,
}

/// A change to a mark the file already had.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    Remove,
    Colour(Rgb),
    Text(String),
    /// Move or resize a text box or signature.
    Bounds(Rect),
    /// Type size of a text box, in points.
    Size(f32),
}

/// A mark as it appears on a page now.
#[derive(Debug, Clone, PartialEq)]
pub struct Seen {
    /// Its place among the page's marks.
    pub index: usize,
    pub kind: Kind,
    pub bounds: Rect,
    /// The boxes of marked text; empty for other kinds.
    pub boxes: Vec<Rect>,
    pub colour: Rgb,
    pub text: String,
    /// The words under a text mark.
    pub excerpt: String,
    /// Type size of a text box, else 0.
    pub size: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKind {
    Text,
    Multiline,
    /// A box to tick, or one of a set of round buttons.
    Toggle,
    Choice,
    /// A button or certificate signature field: shown, not filled.
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    /// Its place among the page's fields.
    pub index: usize,
    pub kind: FieldKind,
    pub bounds: Rect,
    pub value: String,
    pub options: Vec<String>,
    pub locked: bool,
}

/// What was done to a form field.
#[derive(Debug, Clone, PartialEq)]
pub enum Fill {
    /// Typed or chosen from the list.
    Value(String),
    /// A tick box or round button was pressed.
    Press,
}
