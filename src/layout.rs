//! Continuous scroll: where each page sits in one tall column fitted to the
//! viewport width. Pure arithmetic, in logical pixels.

use std::ops::Range;

pub const MIN_ZOOM: f64 = 0.25;
pub const MAX_ZOOM: f64 = 5.0;

pub struct Layout {
    tops: Vec<f64>,
    heights: Vec<f64>,
    scales: Vec<f64>,
}

impl Layout {
    /// `sizes` are in PDF points. Every page is fitted to `width`, times `zoom`.
    pub fn new(sizes: &[(f32, f32)], width: f64, zoom: f64, gap: f64) -> Layout {
        let mut layout = Layout {
            tops: Vec::with_capacity(sizes.len()),
            heights: Vec::with_capacity(sizes.len()),
            scales: Vec::with_capacity(sizes.len()),
        };
        let mut top = 0.0;
        for &(w, h) in sizes {
            let scale = width * zoom / f64::from(w.max(1.0));
            let height = f64::from(h.max(1.0)) * scale;
            layout.tops.push(top);
            layout.heights.push(height);
            layout.scales.push(scale);
            top += height + gap;
        }
        layout
    }

    pub fn len(&self) -> usize {
        self.tops.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tops.is_empty()
    }

    pub fn total_height(&self) -> f64 {
        match (self.tops.last(), self.heights.last()) {
            (Some(top), Some(height)) => top + height,
            _ => 0.0,
        }
    }

    pub fn top(&self, page: usize) -> f64 {
        self.tops.get(page).copied().unwrap_or(0.0)
    }

    pub fn height(&self, page: usize) -> f64 {
        self.heights.get(page).copied().unwrap_or(0.0)
    }

    /// Logical pixels per point.
    pub fn scale(&self, page: usize) -> f64 {
        self.scales.get(page).copied().unwrap_or(1.0)
    }

    /// The page at height `y`; a gap belongs to the page above it.
    pub fn page_at(&self, y: f64) -> usize {
        self.tops.partition_point(|&top| top <= y).saturating_sub(1)
    }

    /// Pages that intersect the viewport.
    pub fn visible(&self, scroll: f64, viewport: f64) -> Range<usize> {
        if self.tops.is_empty() {
            return 0..0;
        }
        let mut first = self.page_at(scroll);
        if self.top(first) + self.height(first) <= scroll {
            first += 1;
        }
        let end = self.tops.partition_point(|&top| top < scroll + viewport);
        first.min(end)..end
    }

    /// A scroll position as (page, fraction down it), stable across resizes and
    /// zooms, so a file reopens where it was left.
    pub fn anchor(&self, scroll: f64) -> (usize, f64) {
        let page = self.page_at(scroll);
        let height = self.height(page);
        let fraction = if height > 0.0 {
            (scroll - self.top(page)) / height
        } else {
            0.0
        };
        (page, fraction.clamp(0.0, 1.0))
    }

    pub fn scroll_for(&self, (page, fraction): (usize, f64)) -> f64 {
        let page = page.min(self.tops.len().saturating_sub(1));
        self.top(page) + self.height(page) * fraction.clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn three() -> Layout {
        Layout::new(
            &[(100.0, 200.0), (200.0, 200.0), (100.0, 100.0)],
            100.0,
            1.0,
            10.0,
        )
    }

    #[test]
    fn fits_each_page_to_the_width() {
        let l = three();
        assert_eq!(
            (l.height(0), l.height(1), l.height(2)),
            (200.0, 100.0, 100.0)
        );
        assert_eq!(
            (l.top(1), l.top(2), l.total_height()),
            (210.0, 320.0, 420.0)
        );
        assert_eq!(l.scale(1), 0.5);
    }

    #[test]
    fn finds_the_visible_pages() {
        let l = three();
        assert_eq!(l.visible(0.0, 100.0), 0..1);
        assert_eq!(l.visible(150.0, 100.0), 0..2);
        assert_eq!(l.visible(205.0, 4.0), 1..1);
        assert_eq!(l.visible(205.0, 200.0), 1..3);
        assert_eq!(Layout::new(&[], 100.0, 1.0, 10.0).visible(0.0, 100.0), 0..0);
    }

    #[test]
    fn anchor_survives_a_zoom() {
        let sizes = [(100.0, 200.0), (100.0, 200.0)];
        let small = Layout::new(&sizes, 100.0, 1.0, 10.0);
        let big = Layout::new(&sizes, 100.0, 2.0, 10.0);
        let anchor = small.anchor(260.0);
        assert_eq!(anchor, (1, 0.25));
        assert_eq!(big.scroll_for(anchor), 510.0);
        assert_eq!(big.scroll_for((9, 0.0)), 410.0);
    }
}
