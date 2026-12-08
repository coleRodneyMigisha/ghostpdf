//! The style sheet, from the theme and the font settings.

use ghostpdf::config::Config;
use ghostpdf::theme::{Theme, hex};
use gtk4::gdk;

pub fn apply(config: &Config, t: &Theme) {
    if let Some(settings) = gtk4::Settings::default() {
        settings.set_gtk_application_prefer_dark_theme(t.dark);
    }
    let Some(display) = gdk::Display::default() else {
        return;
    };
    let css = format!(
        r#"
window.ghostpdf {{ background: {bg}; color: {fg}; }}
.panel, .statusline, .notice {{ font-family: "{font}", monospace; font-size: {size}pt; }}
.statusline {{ padding: 3px 12px; border-top: 1px solid {rule}; color: {muted}; }}
.statusline entry, .notice entry {{ min-height: 0; padding: 0 6px; border-radius: 0; }}
.pane .mode {{ color: {muted}; }}
.pane .unsaved {{ color: {warn}; font-weight: bold; }}
.pane.focused .mode {{ color: {accent}; font-weight: bold; }}
.notice {{ padding: 4px 12px; border-bottom: 1px solid {warn}; color: {warn}; }}
.panel {{ background: {bg}; border-right: 1px solid {rule}; }}
.panel button.tab {{ background: none; border: none; border-radius: 0; box-shadow: none; color: {muted}; padding: 4px; }}
.panel button.tab:checked {{ color: {head}; border-bottom: 2px solid {head}; font-weight: bold; }}
.panel list {{ background: transparent; }}
.panel list > row {{ padding: 3px 0; min-height: 0; color: {fg}; }}
.panel list > row:selected {{ background: transparent; color: {head}; box-shadow: inset 2px 0 {head}; font-weight: bold; }}
.panel .number {{ color: {muted}; padding: 0 4px; }}

.markbar {{ background: #1c1c1c; border: 1px solid {rule}; border-radius: 7px; padding: 3px; font-family: "{font}", monospace; }}
.markbar button {{ min-width: 22px; min-height: 22px; padding: 0 3px; background: #2e2e2e; color: #dad9c7; border: none; box-shadow: none; border-radius: 4px; font-weight: bold; }}
.markbar button:hover {{ background: #454545; }}
.markbar button.dot {{ border-radius: 11px; color: #000; border: 2px solid transparent; }}
.markbar button.dot.current {{ border-color: #fff; }}
.markbar button.c0 {{ background: #ffe14d; }}
.markbar button.c1 {{ background: #7ee787; }}
.markbar button.c2 {{ background: #ff8fc7; }}
.markbar button.c3 {{ background: #7cc7ff; }}
.editor {{ background: {bg}; border: 1px solid {warn}; border-radius: 8px; padding: 8px; font-family: "{font}", monospace; font-size: {size}pt; }}
.editor textview, .editor textview text {{ background: {bg}; color: {fg}; caret-color: {accent}; }}
.editor .hint {{ color: {muted}; }}
.editor button {{ background: none; border: none; box-shadow: none; color: {accent}; font-weight: bold; min-height: 0; padding: 0 4px; }}
entry.field, scrolledwindow.field textview, scrolledwindow.field textview text {{ background: #fff; color: #111; caret-color: #111; }}
entry.field, scrolledwindow.field {{ border: 2px solid {accent}; border-radius: 0; box-shadow: none; outline: none; min-height: 0; min-width: 0; padding: 0 3px; }}
textview.typed, textview.typed text {{ background: rgba(255,255,255,0.92); caret-color: #111; }}
textview.typed {{ border: 1px solid {accent}; padding: 1px 2px; }}
paned > separator {{ min-width: 1px; min-height: 1px; background-image: none; background-color: {rule}; background-clip: content-box; }}
"#,
        bg = hex(t.background),
        fg = hex(t.foreground),
        accent = hex(t.accent),
        head = hex(t.heading),
        muted = hex(t.muted),
        rule = hex(t.rule),
        warn = hex(t.warning),
        font = config.font_family,
        size = config.font_size,
    );
    let provider = gtk4::CssProvider::new();
    provider.load_from_string(&css);
    gtk4::style_context_add_provider_for_display(
        &display,
        &provider,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}
