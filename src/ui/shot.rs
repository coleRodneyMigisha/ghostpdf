//! Render the window to a PNG, since Wayland allows no outside screenshots.

use gtk4::prelude::*;
use gtk4::{gdk, graphene};
use std::path::Path;

pub fn save(widget: &gtk4::Widget, path: &Path) {
    let memory = std::fs::read_to_string("/proc/self/smaps_rollup").unwrap_or_default();
    for line in memory
        .lines()
        .filter(|l| l.starts_with("Pss:") || l.starts_with("Swap:"))
    {
        eprintln!("{line}");
    }
    let (w, h) = (widget.width(), widget.height());
    let paintable = gtk4::WidgetPaintable::new(Some(widget));
    let snapshot = gtk4::Snapshot::new();
    paintable.snapshot(
        snapshot.upcast_ref::<gdk::Snapshot>(),
        f64::from(w),
        f64::from(h),
    );
    let (Some(node), Some(renderer)) = (
        snapshot.to_node(),
        widget.native().and_then(|n| n.renderer()),
    ) else {
        eprintln!("shot: nothing to draw");
        return;
    };
    let area = graphene::Rect::new(0.0, 0.0, w as f32, h as f32);
    if let Err(e) = renderer
        .render_texture(&node, Some(&area))
        .save_to_png(path)
    {
        eprintln!("shot: {e}");
    }
}
