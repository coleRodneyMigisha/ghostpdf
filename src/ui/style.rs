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
