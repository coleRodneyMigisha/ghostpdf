//! Highlights, notes and drawings: what they are, and how a change to them is
//! recorded. Standard PDF annotations, so other readers see them.

use crate::engine::Rect;

pub type Rgb = [u8; 3];

/// The four colours of the mark bar: yellow, green, pink, blue.
pub const COLOURS: [Rgb; 4] = [
    [0xff, 0xe1, 0x4d],
    [0x7e, 0xe7, 0x87],
    [0xff, 0x8f, 0xc7],
    [0x7c, 0xc7, 0xff],
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Highlight,
    Underline,
    Strike,
    Note,
    Drawing,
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
            Kind::Other => "Other",
        }
    }
}

/// Where a new mark goes, in points from the page's top-left corner.
#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    /// One box per line of marked text.
    Text(Kind, Vec<Rect>),
    Note(f32, f32),
    /// One stroke of the pen.
    Stroke(Vec<(f32, f32)>),
}

impl Shape {
    pub fn kind(&self) -> Kind {
        match self {
            Shape::Text(kind, _) => *kind,
            Shape::Note(..) => Kind::Note,
            Shape::Stroke(_) => Kind::Drawing,
        }
    }

    fn map(&self, f: impl Fn(f32, f32) -> (f32, f32)) -> Shape {
        match self {
            Shape::Text(kind, boxes) => {
                let boxes = boxes.iter().map(|r| {
                    let (a, b) = (f(r.x0, r.y0), f(r.x1, r.y1));
                    Rect {
                        x0: a.0.min(b.0),
                        y0: a.1.min(b.1),
                        x1: a.0.max(b.0),
                        y1: a.1.max(b.1),
                    }
                });
                Shape::Text(*kind, boxes.collect())
            }
            Shape::Note(x, y) => {
                let (x, y) = f(*x, *y);
                Shape::Note(x, y)
            }
            Shape::Stroke(points) => Shape::Stroke(points.iter().map(|&(x, y)| f(x, y)).collect()),
        }
    }

    /// From a page shown turned by `turn` quarters (and `shown` points big)
    /// back to the page as its file has it, which is where marks are stored.
    pub fn unturned(&self, turn: u8, shown: (f32, f32)) -> Shape {
        let (w, h) = shown;
        match turn % 4 {
            1 => self.map(|x, y| (y, w - x)),
            2 => self.map(|x, y| (w - x, h - y)),
            3 => self.map(|x, y| (h - y, x)),
            _ => self.clone(),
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
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turns_a_point_back() {
        // A 100 x 200 page. A point 10 right and 20 down, after each turn,
        // as shown, comes back to where it was.
        let cases = [
            (0, (100.0, 200.0), (10.0, 20.0)),
            (1, (200.0, 100.0), (180.0, 10.0)),
            (2, (100.0, 200.0), (90.0, 180.0)),
            (3, (200.0, 100.0), (20.0, 90.0)),
        ];
        for (turn, shown, at) in cases {
            let back = Shape::Note(at.0, at.1).unturned(turn, shown);
            assert_eq!(back, Shape::Note(10.0, 20.0), "turn {turn}");
        }
        let boxed = Shape::Text(
            Kind::Highlight,
            vec![Rect {
                x0: 90.0,
                y0: 180.0,
                x1: 95.0,
                y1: 190.0,
            }],
        );
        let Shape::Text(_, back) = boxed.unturned(2, (100.0, 200.0)) else {
            panic!("kind changed")
        };
        assert_eq!(
            back[0],
            Rect {
                x0: 5.0,
                y0: 10.0,
                x1: 10.0,
                y1: 20.0
            }
        );
    }
}
