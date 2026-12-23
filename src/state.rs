//! What ghostpdf remembers between runs: the view settings and where each file
//! was left. Kept in the state folder, never in the owner's config.

use crate::config::xdg_dir;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const KEEP: usize = 200;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Position {
    pub path: String,
    pub page: usize,
    /// How far down that page, 0 to 1.
    pub fraction: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub dark_pages: bool,
    pub panel_visible: bool,
    pub panel_width: i32,
    pub zoom: f64,
    /// Which of the four mark colours was used last.
    pub mark_colour: usize,
    /// Colour and size of new text boxes.
    pub text_colour: usize,
    pub text_size: f32,
    /// Most recently used last.
    pub positions: Vec<Position>,
}

impl Default for State {
    fn default() -> Self {
        State {
            dark_pages: false,
            panel_visible: false,
            panel_width: 280,
            zoom: 1.0,
            mark_colour: 0,
            text_colour: 0,
            text_size: 12.0,
            positions: Vec::new(),
        }
    }
}

impl State {
    fn clamp(mut self) -> State {
        self.panel_width = self.panel_width.clamp(160, 900);
        self.mark_colour = self.mark_colour.min(crate::marks::COLOURS.len() - 1);
        self.text_colour = self.text_colour.min(crate::marks::INKS.len() - 1);
        if !self.text_size.is_finite() {
            self.text_size = 12.0;
        }
        self.text_size = self.text_size.clamp(6.0, 48.0);
        if !self.zoom.is_finite() {
            self.zoom = 1.0;
        }
        self.zoom = self
            .zoom
            .clamp(crate::layout::MIN_ZOOM, crate::layout::MAX_ZOOM);
        for p in &mut self.positions {
            if !p.fraction.is_finite() {
                p.fraction = 0.0;
            }
        }
        self
    }

    pub fn position(&self, path: &Path) -> Option<(usize, f64)> {
        let path = path.to_string_lossy();
        let found = self.positions.iter().find(|p| p.path == path)?;
        Some((found.page, found.fraction))
    }

    pub fn remember(&mut self, path: &Path, (page, fraction): (usize, f64)) {
        let path = path.to_string_lossy().into_owned();
        self.positions.retain(|p| p.path != path);
        self.positions.push(Position {
            path,
            page,
            fraction,
        });
        let extra = self.positions.len().saturating_sub(KEEP);
        self.positions.drain(..extra);
    }

    pub fn parse(text: &str) -> State {
        toml::from_str::<State>(text).unwrap_or_default().clamp()
    }
}

fn file() -> Option<PathBuf> {
    Some(xdg_dir("XDG_STATE_HOME", ".local/state")?.join("ghostpdf/state.toml"))
}

pub fn load() -> State {
    file()
        .and_then(|f| crate::config::read_small(&f, 4 << 20).ok())
        .and_then(|b| String::from_utf8(b).ok())
        .map_or_else(State::default, |t| State::parse(&t))
}

/// Replace the file in one step. Losing a reading position is not worth an error.
pub fn save(state: &State) {
    let (Some(path), Ok(text)) = (file(), toml::to_string(state)) else {
        return;
    };
    let part = path.with_extension("part");
    let _ = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&part, text))
        .and_then(|()| std::fs::rename(&part, &path));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_and_forgets_the_oldest() {
        let mut s = State::default();
        for i in 0..KEEP + 5 {
            s.remember(Path::new(&format!("/f{i}")), (i, 0.5));
        }
        s.remember(Path::new("/f7"), (1, 0.0));
        assert_eq!(s.positions.len(), KEEP);
        assert_eq!(s.position(Path::new("/f7")), Some((1, 0.0)));
        assert_eq!(s.position(Path::new("/f0")), None);
        let again = State::parse(&toml::to_string(&s).unwrap());
        assert_eq!(again.positions, s.positions);
    }

    #[test]
    fn bad_values_are_clamped() {
        let s = State::parse("zoom = 900.0\npanel_width = 1\nunknown = 2");
        assert_eq!((s.zoom, s.panel_width), (crate::layout::MAX_ZOOM, 160));
        assert_eq!(State::parse("not toml [").zoom, 1.0);
        let lost = State::parse("[[positions]]\npath = \"/a\"\npage = 1\nfraction = nan");
        assert_eq!(lost.position(Path::new("/a")), Some((1, 0.0)));
    }
}
