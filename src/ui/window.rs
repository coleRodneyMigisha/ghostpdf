//! Windows, split panes, keys, and the one running application.

use super::doc::Doc;
use super::marking::Tool;
use super::pane::Pane;
use super::panel::Panel;
use ghostpdf::config::Config;
use ghostpdf::edit::Plan;
use ghostpdf::engine::Document;
use ghostpdf::marks::{Change, Kind};
use ghostpdf::state::{self, State};
use ghostpdf::theme::{Rgb, Theme};
use gtk4::prelude::*;
use gtk4::{gdk, gio, glib};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::Duration;

const MAX_PANES: usize = 9;

pub struct App {
    pub gtk: gtk4::Application,
    config: Config,
    theme: Theme,
    config_error: Option<String>,
    state: RefCell<State>,
    save_due: Cell<bool>,
    docs: RefCell<Vec<Weak<Doc>>>,
    windows: RefCell<Vec<Rc<Win>>>,
}

impl App {
    pub fn new(gtk: &gtk4::Application) -> Rc<App> {
        let (config, config_error) = ghostpdf::config::load();
        let theme = config.colours();
        super::style::apply(&config, &theme);
        Rc::new(App {
            gtk: gtk.clone(),
            config,
            theme,
            config_error,
            state: RefCell::new(state::load()),
            save_due: Cell::new(false),
            docs: RefCell::default(),
            windows: RefCell::default(),
        })
    }

    /// The document for a path, shared if some pane already shows it.
    fn doc(&self, path: &Path) -> Rc<Doc> {
        let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let mut docs = self.docs.borrow_mut();
        docs.retain(|d| d.strong_count() > 0);
        if let Some(doc) = docs
            .iter()
            .filter_map(Weak::upgrade)
            .find(|d| d.path == path)
        {
            return doc;
        }
        let doc = Doc::open(path, self.config.cache_mb);
        docs.push(Rc::downgrade(&doc));
        doc
    }

    fn change_state(self: &Rc<Self>, change: impl FnOnce(&mut State)) {
        change(&mut self.state.borrow_mut());
        if !self.save_due.replace(true) {
            let app = Rc::downgrade(self);
            glib::timeout_add_local_once(Duration::from_secs(2), move || {
                if let Some(app) = app.upgrade() {
                    app.save();
                }
            });
        }
    }

    fn save(&self) {
        self.save_due.set(false);
        state::save(&self.state.borrow());
    }

    /// Debug aid: with `GHOSTPDF_SHOT=file.png`, save a picture of the window
    /// after a moment, print this process's memory and quit.
    pub fn shoot_if_asked(self: &Rc<Self>) {
        let Some(path) = std::env::var_os("GHOSTPDF_SHOT") else {
            return;
        };
        let app = Rc::downgrade(self);
        let wait = std::env::var("GHOSTPDF_SHOT_MS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(4000);
        glib::timeout_add_local_once(Duration::from_millis(wait), move || {
            let Some(app) = app.upgrade() else { return };
            if let Some(win) = app.windows.borrow().last() {
                super::shot::save(win.window.upcast_ref(), Path::new(&path));
            }
            app.gtk.quit();
        });
    }

    pub fn present_last(&self) {
        if let Some(win) = self.windows.borrow().last() {
            win.window.present();
        }
    }

    /// Open files in the newest window, each in a pane to the right.
    pub fn open_files(self: &Rc<Self>, files: &[PathBuf]) {
        for file in files {
            let last = self.windows.borrow().last().cloned();
            let win = match last {
                Some(w) if w.panes.borrow().len() < MAX_PANES => w,
                _ => self.new_window(),
            };
            win.open_beside(file);
            win.window.present();
        }
        if files.is_empty() {
            self.present_last();
        }
    }

    pub fn new_window(self: &Rc<Self>) -> Rc<Win> {
        let window = gtk4::ApplicationWindow::new(&self.gtk);
        window.add_css_class("ghostpdf");
        window.set_default_size(1100, 800);
        window.set_title(Some("ghostpdf"));

        let header = gtk4::HeaderBar::new();
        let menu = gio::Menu::new();
        for (label, action) in [
            ("Split right", "win.split-right"),
            ("Split down", "win.split-down"),
            ("Close pane", "win.close-pane"),
        ] {
            menu.append(Some(label), Some(action));
        }
        let split = gtk4::MenuButton::new();
        split.set_icon_name("view-dual-symbolic");
        split.set_menu_model(Some(&menu));
        split.set_focus_on_click(false);
        header.pack_end(&split);
        window.set_titlebar(Some(&header));

        let panel = Panel::new();
        let holder = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        holder.set_hexpand(true);
        let paned = gtk4::Paned::new(gtk4::Orientation::Horizontal);
        paned.set_start_child(Some(&panel.root));
        paned.set_end_child(Some(&holder));
        paned.set_resize_start_child(false);
        paned.set_shrink_start_child(false);
        paned.set_shrink_end_child(false);
        paned.set_position(self.state.borrow().panel_width);
        panel.root.set_size_request(160, -1);
        panel.root.set_visible(self.state.borrow().panel_visible);
        window.set_child(Some(&paned));

        let win = Rc::new(Win {
            app: Rc::downgrade(self),
            window,
            panel,
            holder,
            panes: RefCell::default(),
            focus: RefCell::default(),
            closing_anyway: Cell::new(false),
        });
        let first = Pane::new(&win);
        first.view.start_zoom(self.state.borrow().zoom);
        win.holder.append(&first.root);
        win.panes.borrow_mut().push(first.clone());
        *win.focus.borrow_mut() = Rc::downgrade(&first);
        if let Some(error) = &self.config_error {
            first.message(error);
        }

        let app = Rc::downgrade(self);
        paned.connect_position_notify(move |p| {
            if let Some(app) = app.upgrade()
                && p.start_child().is_some_and(|c| c.is_visible())
            {
                let width = p.position();
                app.change_state(|s| s.panel_width = width);
            }
        });
        win.connect();
        self.windows.borrow_mut().push(win.clone());
        win.window.present();
        first.view.area.grab_focus();
        win
    }
}

pub struct Win {
    app: Weak<App>,
    pub window: gtk4::ApplicationWindow,
    pub panel: Rc<Panel>,
    holder: gtk4::Box,
    pub panes: RefCell<Vec<Rc<Pane>>>,
    focus: RefCell<Weak<Pane>>,
    closing_anyway: Cell<bool>,
}

impl Win {
    fn connect(self: &Rc<Self>) {
        for (name, orientation) in [
            ("split-right", Some(gtk4::Orientation::Horizontal)),
            ("split-down", Some(gtk4::Orientation::Vertical)),
            ("close-pane", None),
        ] {
            let action = gio::SimpleAction::new(name, None);
            let win = Rc::downgrade(self);
            action.connect_activate(move |_, _| {
                let Some(win) = win.upgrade() else { return };
                match orientation {
                    Some(o) => {
                        win.split(o);
                    }
                    None => win.close_pane(),
                }
            });
            self.window.add_action(&action);
        }
        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let win = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, mods| match win.upgrade() {
            Some(win) if win.key(key, mods) => glib::Propagation::Stop,
            _ => glib::Propagation::Proceed,
        });
        self.window.add_controller(keys);
        let win = Rc::downgrade(self);
        self.window.connect_close_request(move |_| {
            let Some(win) = win.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let panes = win.panes.borrow().clone();
            for pane in &panes {
                pane.keep_note();
                pane.keep_typed();
                pane.keep_field();
            }
            let unsaved = win.unsaved();
            if !win.closing_anyway.get() && !unsaved.is_empty() {
                let again = Rc::downgrade(&win);
                win.ask_to_save(unsaved, move || {
                    if let Some(win) = again.upgrade() {
                        win.closing_anyway.set(true);
                        win.window.close();
                    }
                });
                return glib::Propagation::Stop;
            }
            win.closing();
            glib::Propagation::Proceed
        });
    }

    fn closing(self: &Rc<Self>) {
        for pane in self.panes.borrow().iter() {
            pane.close();
        }
        self.panes.borrow_mut().clear();
        if let Some(app) = self.app.upgrade() {
            app.windows.borrow_mut().retain(|w| !Rc::ptr_eq(w, self));
            app.save();
        }
    }

    /// Documents with edits that closing this window would lose.
    fn unsaved(&self) -> Vec<Rc<Doc>> {
        let mut docs: Vec<Rc<Doc>> = Vec::new();
        for doc in self.panes.borrow().iter().filter_map(|p| p.doc()) {
            if doc.dirty()
                && !self.shown_elsewhere(&doc)
                && !docs.iter().any(|d| Rc::ptr_eq(d, &doc))
            {
                docs.push(doc);
            }
        }
        docs
    }

    fn shown_elsewhere(&self, doc: &Rc<Doc>) -> bool {
        let Some(app) = self.app.upgrade() else {
            return false;
        };
        let windows = app.windows.borrow();
        let mut others = windows
            .iter()
            .filter(|w| !std::ptr::eq(Rc::as_ptr(w), self));
        others.any(|w| {
            let panes = w.panes.borrow();
            panes
                .iter()
                .any(|p| p.doc().is_some_and(|d| Rc::ptr_eq(&d, doc)))
        })
    }

    /// Save, discard or stay. `then` runs once nothing is left to lose.
    fn ask_to_save(self: &Rc<Self>, mut docs: Vec<Rc<Doc>>, then: impl FnOnce() + 'static) {
        let Some(doc) = docs.pop() else {
            then();
            return;
        };
        let name = doc
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned());
        let dialog = gtk4::AlertDialog::builder()
            .message(format!("Save page edits to {}?", name.unwrap_or_default()))
            .buttons(["Cancel", "Discard", "Save"])
            .cancel_button(0)
            .default_button(2)
            .modal(true)
            .build();
        let win = Rc::downgrade(self);
        dialog.choose(Some(&self.window), gio::Cancellable::NONE, move |answer| {
            let Some(win) = win.upgrade() else { return };
            match answer {
                Ok(1) => win.ask_to_save(docs, then),
                Ok(2) => {
                    let win = Rc::downgrade(&win);
                    doc.save(move || {
                        if let Some(win) = win.upgrade() {
                            win.ask_to_save(docs, then);
                        }
                    });
                }
                _ => {}
            }
        });
    }

    /// Run `then` now, or after asking, if replacing this pane's file would lose edits.
    fn leaving(self: &Rc<Self>, pane: &Rc<Pane>, then: impl FnOnce() + 'static) {
        // Anything still being typed is kept first, as when the window closes.
        pane.keep_note();
        pane.keep_typed();
        pane.keep_field();
        let only = pane.doc().filter(|doc| {
            let here = self.panes.borrow();
            let again = here
                .iter()
                .any(|p| !Rc::ptr_eq(p, pane) && p.doc().is_some_and(|d| Rc::ptr_eq(&d, doc)));
            doc.dirty() && !again && !self.shown_elsewhere(doc)
        });
        self.ask_to_save(only.into_iter().collect(), then);
    }

    /// Pages deliberately selected: the thumbnails have the keyboard, or there
    /// are several. One merely clicked to jump to does not count.
    fn selection(&self, pane: &Pane) -> Vec<usize> {
        if !self.panel_follows(pane) {
            return Vec::new();
        }
        let chosen = self.panel.chosen();
        if self.panel.in_pages() || chosen.len() > 1 {
            chosen
        } else {
            Vec::new()
        }
    }

    /// The pages an edit applies to: the selection, or the one in view.
    fn targets(&self, pane: &Pane) -> Vec<usize> {
        let chosen = self.selection(pane);
        if chosen.is_empty() {
            vec![pane.view.current_page()]
        } else {
            chosen
        }
    }

    fn change(&self, pane: &Rc<Pane>, doc: &Doc, plan: Plan, chosen: &[usize]) {
        self.panel.set_chosen(chosen);
        doc.apply(plan);
        pane.update_status();
    }

    fn remove_pages(&self, pane: &Rc<Pane>) {
        let Some((doc, plan)) = pane.editable() else {
            return;
        };
        let targets = self.targets(pane);
        match plan.remove(&targets) {
            Some(less) => {
                self.change(pane, &doc, less, &[]);
                pane.message(&format!(
                    "removed {} · Ctrl+Z undoes, Ctrl+S saves",
                    count(targets.len())
                ));
            }
            None => pane.message("a PDF needs at least one page"),
        }
    }

    fn rotate_pages(&self, pane: &Rc<Pane>) {
        if let Some((doc, plan)) = pane.editable() {
            let targets = self.targets(pane);
            let keep = self.selection(pane);
            self.change(pane, &doc, plan.rotate(&targets), &keep);
        }
    }

    pub fn move_pages(&self, pane: &Rc<Pane>, pages: &[usize], before: usize) {
        if let Some((doc, plan)) = pane.editable() {
            let (moved, landed) = plan.move_to(pages, before);
            if moved != plan {
                self.change(pane, &doc, moved, &landed);
            }
        }
    }

    /// Choose PDFs and insert them after the chosen pages.
    fn merge(self: &Rc<Self>, pane: &Rc<Pane>) {
        if pane.editable().is_none() {
            return;
        }
        let after = self.targets(pane).last().map_or(0, |p| p + 1);
        let dialog = self.file_dialog("Merge after the selected page", &["pdf"], pane);
        let (win, pane) = (Rc::downgrade(self), Rc::downgrade(pane));
        dialog.open_multiple(Some(&self.window), gio::Cancellable::NONE, move |result| {
            let (Some(win), Some(pane), Ok(files)) = (win.upgrade(), pane.upgrade(), result) else {
                return;
            };
            let paths = files
                .iter::<gio::File>()
                .filter_map(|f| f.ok().and_then(|f| f.path()));
            win.merge_files(&pane, after, paths.collect());
        });
    }

    fn merge_files(&self, pane: &Rc<Pane>, after: usize, paths: Vec<PathBuf>) {
        let Some((doc, mut plan)) = pane.editable() else {
            return;
        };
        let mut at = after.min(plan.pages.len());
        let first = at;
        for path in paths {
            let pages = Document::open(&path).and_then(|d| {
                if d.needs_password() {
                    Err("it is password-protected".into())
                } else {
                    d.page_count()
                }
            });
            match pages {
                Ok(n) => {
                    plan = plan.merge(at, path, n);
                    at += n;
                }
                Err(why) => pane.message(&format!("cannot merge {}: {why}", path.display())),
            }
        }
        if at > first {
            let added: Vec<usize> = (first..at).collect();
            self.change(pane, &doc, plan, &added);
            pane.message(&format!(
                "added {} · Ctrl+Z undoes, Ctrl+S saves",
                count(added.len())
            ));
        }
    }

    fn save(&self, pane: &Rc<Pane>) {
        // Anything still being typed is part of what is saved.
        pane.keep_note();
        pane.keep_typed();
        pane.keep_field();
        if let Some(doc) = pane.doc() {
            if doc.dirty() {
                doc.save(|| ());
            } else {
                pane.message("nothing to save");
            }
        }
    }

    /// The chosen pages, or the whole edited file, into a new file.
    fn save_as(self: &Rc<Self>, pane: &Rc<Pane>) {
        let Some((doc, plan)) = pane.editable() else {
            return;
        };
        let chosen = self.selection(pane);
        let (plan, title, tag) = if chosen.is_empty() {
            (plan, "Save a copy".to_string(), "copy")
        } else {
            let title = format!("Save {} as", count(chosen.len()));
            (plan.only(&chosen), title, "pages")
        };
        let dialog = self.file_dialog(&title, &["pdf"], pane);
        let stem = doc
            .path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned());
        dialog.set_initial_name(Some(&format!("{}-{tag}.pdf", stem.unwrap_or_default())));
        dialog.save(Some(&self.window), gio::Cancellable::NONE, move |result| {
            if let Some(to) = result.ok().and_then(|f| f.path()) {
                doc.save_as(plan, to);
            }
        });
    }

    fn file_dialog(&self, title: &str, suffixes: &[&str], pane: &Pane) -> gtk4::FileDialog {
        let filter = gtk4::FileFilter::new();
        filter.set_name(Some("Documents"));
        for suffix in suffixes {
            filter.add_suffix(suffix);
        }
        let filters = gio::ListStore::new::<gtk4::FileFilter>();
        filters.append(&filter);
        let dialog = gtk4::FileDialog::builder()
            .title(title)
            .filters(&filters)
            .build();
        if let Some(dir) = pane
            .doc()
            .and_then(|d| d.path.parent().map(Path::to_path_buf))
        {
            dialog.set_initial_folder(Some(&gio::File::for_path(dir)));
        }
        dialog
    }

    pub fn theme(&self) -> Theme {
        self.app
            .upgrade()
            .map_or_else(Theme::synthwave, |a| a.theme)
    }

    pub fn mark_colour(&self) -> usize {
        self.app
            .upgrade()
            .map_or(0, |a| a.state.borrow().mark_colour)
    }

    pub fn set_mark_colour(&self, colour: usize) {
        if let Some(app) = self.app.upgrade() {
            app.change_state(|s| s.mark_colour = colour);
        }
    }

    /// Colour and size for new text boxes.
    pub fn text_style(&self) -> (usize, f32) {
        self.app.upgrade().map_or((0, 12.0), |a| {
            let s = a.state.borrow();
            (s.text_colour, s.text_size)
        })
    }

    pub fn set_text_colour(&self, colour: usize) {
        if let Some(app) = self.app.upgrade() {
            app.change_state(|s| s.text_colour = colour);
        }
    }

    pub fn set_text_size(&self, size: f32) {
        if let Some(app) = self.app.upgrade() {
            app.change_state(|s| s.text_size = size);
        }
    }

    pub fn dark_pages(&self) -> bool {
        self.app
            .upgrade()
            .is_some_and(|a| a.state.borrow().dark_pages)
    }

    /// Paper and ink for darkened pages, when they are on.
    pub fn dark_colours(&self) -> Option<(Rgb, Rgb)> {
        let theme = self.theme();
        let ink = if theme.dark {
            theme.foreground
        } else {
            Theme::synthwave().foreground
        };
        self.dark_pages().then_some((theme.dark_paper, ink))
    }

    pub fn remember(&self, path: &Path, place: (usize, f64)) {
        if let Some(app) = self.app.upgrade() {
            let zoom = self.focused_pane().map(|p| p.view.zoom());
            app.change_state(|s| {
                s.remember(path, place);
                s.zoom = zoom.unwrap_or(s.zoom);
            });
        }
    }

    pub fn focused_pane(&self) -> Option<Rc<Pane>> {
        self.focus.borrow().upgrade()
    }

    pub fn focused(&self, pane: &Rc<Pane>) {
        *self.focus.borrow_mut() = Rc::downgrade(pane);
        for p in self.panes.borrow().iter() {
            if Rc::ptr_eq(p, pane) {
                p.root.add_css_class("focused");
            } else {
                p.root.remove_css_class("focused");
            }
        }
        self.pane_changed(pane);
    }

    pub fn panel_follows(&self, pane: &Pane) -> bool {
        self.focused_pane()
            .is_some_and(|p| std::ptr::eq(Rc::as_ptr(&p), pane))
    }

    /// A pane's document or focus changed: update the title and the panel.
    pub fn pane_changed(&self, pane: &Rc<Pane>) {
        if !self.panel_follows(pane) {
            return;
        }
        let name = pane
            .doc()
            .and_then(|d| d.path.file_name().map(|n| n.to_string_lossy().into_owned()));
        self.window
            .set_title(Some(name.as_deref().unwrap_or("ghostpdf")));
        self.panel.follow(pane);
    }

    pub fn scrolled(&self, pane: &Pane) {
        pane.remember();
        if self.panel_follows(pane) {
            self.panel.page_changed(pane.view.current_page());
        }
    }

    fn load(&self, pane: &Rc<Pane>, path: &Path) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        let doc = app.doc(path);
        let place = app.state.borrow().position(&doc.path);
        pane.remember();
        pane.show_doc(doc, place);
    }

    /// Open a file in the focused pane.
    pub fn open(self: &Rc<Self>, path: &Path) {
        let args = vec!["ghostpdf".into(), path.as_os_str().to_owned()];
        if crate::web::is_html(path.as_os_str()) && crate::web::hand_over(args).is_none() {
            return;
        }
        if let Some(pane) = self.focused_pane() {
            let (win, path) = (Rc::downgrade(self), path.to_path_buf());
            let target = pane.clone();
            self.leaving(&pane, move || {
                if let Some(win) = win.upgrade() {
                    win.load(&target, &path);
                }
            });
        }
    }

    /// Open a file in a new pane to the right, or in an empty pane. A file that
    /// is already shown here just gets the focus.
    fn open_beside(self: &Rc<Self>, path: &Path) {
        let full = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let shown = self
            .panes
            .borrow()
            .iter()
            .find(|p| p.doc().is_some_and(|d| d.path == full))
            .cloned();
        if let Some(pane) = shown {
            pane.view.area.grab_focus();
            return;
        }
        let empty = self.focused_pane().filter(|p| p.doc().is_none());
        let pane = empty.or_else(|| self.split(gtk4::Orientation::Horizontal));
        if let Some(pane) = pane {
            self.load(&pane, path);
        }
    }

    pub fn split(self: &Rc<Self>, orientation: gtk4::Orientation) -> Option<Rc<Pane>> {
        if self.panes.borrow().len() >= MAX_PANES {
            return None;
        }
        let old = self.focused_pane()?;
        let new = Pane::new(self);
        new.view.start_zoom(old.view.zoom());
        let size = if orientation == gtk4::Orientation::Horizontal {
            old.root.width()
        } else {
            old.root.height()
        };
        let paned = gtk4::Paned::new(orientation);
        paned.set_shrink_start_child(false);
        paned.set_shrink_end_child(false);
        paned.set_hexpand(true);
        paned.set_vexpand(true);
        replace(&old.root, paned.upcast_ref());
        paned.set_start_child(Some(&old.root));
        paned.set_end_child(Some(&new.root));
        if size > 0 {
            paned.set_position(size / 2);
        }
        self.panes.borrow_mut().push(new.clone());
        if let Some(doc) = old.doc() {
            new.show_doc(doc, old.view.place());
        }
        new.view.area.grab_focus();
        self.focused(&new);
        Some(new)
    }

    pub fn close_pane(self: &Rc<Self>) {
        let Some(pane) = self.focused_pane() else {
            return;
        };
        if self.panes.borrow().len() == 1 {
            self.window.close();
            return;
        }
        let (win, target) = (Rc::downgrade(self), pane.clone());
        self.leaving(&pane, move || {
            if let Some(win) = win.upgrade() {
                win.remove_pane(&target);
            }
        });
    }

    fn remove_pane(self: &Rc<Self>, pane: &Rc<Pane>) {
        let Some(paned) = pane.root.parent().and_downcast::<gtk4::Paned>() else {
            return;
        };
        let sibling = if paned.start_child().as_ref() == Some(pane.root.upcast_ref()) {
            paned.end_child()
        } else {
            paned.start_child()
        };
        let Some(sibling) = sibling else { return };
        pane.close();
        paned.set_start_child(gtk4::Widget::NONE);
        paned.set_end_child(gtk4::Widget::NONE);
        replace(&paned, &sibling);
        self.panes.borrow_mut().retain(|p| !Rc::ptr_eq(p, pane));
        let next = self.panes.borrow().last().cloned();
        if let Some(next) = next {
            next.view.area.grab_focus();
            self.focused(&next);
        }
    }

    /// Move the focus to the nearest pane in a direction.
    fn move_focus(&self, dx: f64, dy: f64) {
        let Some(from) = self.focused_pane() else {
            return;
        };
        let centre = |p: &Pane| {
            let b = p.root.compute_bounds(&self.holder)?;
            Some((
                f64::from(b.x() + b.width() / 2.0),
                f64::from(b.y() + b.height() / 2.0),
            ))
        };
        let Some((x, y)) = centre(&from) else { return };
        let next = self
            .panes
            .borrow()
            .iter()
            .filter_map(|p| {
                let (px, py) = centre(p)?;
                let along = (px - x) * dx + (py - y) * dy;
                let across = ((px - x) * dy).abs() + ((py - y) * dx).abs();
                (along > 1.0).then(|| (along + 2.0 * across, p.clone()))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, pane)) = next {
            pane.view.area.grab_focus();
        }
    }

    fn toggle_dark(self: &Rc<Self>) {
        let Some(app) = self.app.upgrade() else {
            return;
        };
        app.change_state(|s| s.dark_pages = !s.dark_pages);
        for win in app.windows.borrow().iter() {
            for pane in win.panes.borrow().iter() {
                pane.update_status();
                pane.view.area.queue_draw();
                if let Some(doc) = pane.doc() {
                    doc.refresh();
                }
            }
            win.panel.want();
            win.panel.redraw();
        }
    }

    fn toggle_panel(&self) {
        let shown = !self.panel.root.is_visible();
        self.panel.root.set_visible(shown);
        if let Some(app) = self.app.upgrade() {
            app.change_state(|s| s.panel_visible = shown);
        }
        if let Some(pane) = self.focused_pane() {
            if shown {
                self.panel.follow(&pane);
            } else {
                self.panel.want();
                pane.view.area.grab_focus();
            }
        }
    }

    fn choose_file(self: &Rc<Self>) {
        let Some(pane) = self.focused_pane() else {
            return;
        };
        let dialog = self.file_dialog("Open", &["pdf", "html", "htm", "xhtml", "epub"], &pane);
        let win = Rc::downgrade(self);
        dialog.open(Some(&self.window), gio::Cancellable::NONE, move |result| {
            if let (Some(win), Ok(file)) = (win.upgrade(), result)
                && let Some(path) = file.path()
            {
                win.open(&path);
            }
        });
    }

    /// True when the key was used here.
    fn key(self: &Rc<Self>, key: gdk::Key, mods: gdk::ModifierType) -> bool {
        use gdk::Key as K;
        let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
        let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
        let alt = mods.contains(gdk::ModifierType::ALT_MASK);
        let Some(pane) = self.focused_pane() else {
            return false;
        };
        let view = &pane.view;
        // Typing in a box: leave everything but the window-wide shortcuts to it.
        let typing = gtk4::prelude::RootExt::focus(&self.window)
            .is_some_and(|f| f.is::<gtk4::Text>() || f.is::<gtk4::TextView>());
        if ctrl && alt {
            match key {
                K::Left => self.move_focus(-1.0, 0.0),
                K::Right => self.move_focus(1.0, 0.0),
                K::Up => self.move_focus(0.0, -1.0),
                K::Down => self.move_focus(0.0, 1.0),
                _ => return false,
            }
            return true;
        }
        if ctrl {
            match key.to_lower() {
                K::o if shift => {
                    self.split(gtk4::Orientation::Horizontal);
                }
                K::e if shift => {
                    self.split(gtk4::Orientation::Vertical);
                }
                K::w if shift => self.close_pane(),
                K::o => self.choose_file(),
                K::q => self.window.close(),
                K::b => self.toggle_panel(),
                K::f => pane.open_find(),
                K::g => pane.ask_page(),
                K::i => self.toggle_dark(),
                K::c if !typing => return view.copy(),
                K::s if shift => self.save_as(&pane),
                K::s => self.save(&pane),
                K::m => self.merge(&pane),
                K::r => self.rotate_pages(&pane),
                K::z if !typing => {
                    if let Some(doc) = pane.doc() {
                        self.panel.clear_chosen();
                        if shift {
                            doc.redo()
                        } else {
                            doc.undo()
                        }
                        pane.update_status();
                    }
                }
                K::y if !typing => {
                    if let Some(doc) = pane.doc() {
                        self.panel.clear_chosen();
                        doc.redo();
                        pane.update_status();
                    }
                }
                K::a if self.panel.in_pages() => self.panel.choose_all(),
                K::plus | K::equal | K::KP_Add => view.set_zoom(&pane, view.zoom() * 1.15),
                K::minus | K::KP_Subtract => view.set_zoom(&pane, view.zoom() / 1.15),
                K::_0 | K::KP_0 => view.set_zoom(&pane, 1.0),
                _ => return false,
            }
            return true;
        }
        if alt {
            if key == K::Left {
                view.back();
                return true;
            }
            return false;
        }
        if typing {
            return false;
        }
        if pane.has_open_panel() && !matches!(key, K::Escape | K::Tab | K::ISO_Left_Tab) {
            return false;
        }
        if self.panel.in_pages() {
            match key {
                K::Up => self.panel.step(-1, shift),
                K::Down => self.panel.step(1, shift),
                K::Delete | K::KP_Delete | K::BackSpace => self.remove_pages(&pane),
                K::Escape if self.panel.clear_chosen() => {}
                K::Escape => {
                    view.area.grab_focus();
                }
                K::Tab => self.panel.toggle_tab(),
                _ => return false,
            }
            return true;
        }
        if self.panel.has_focus() {
            return match key {
                K::Tab => {
                    self.panel.toggle_tab();
                    true
                }
                K::Escape => {
                    view.area.grab_focus();
                    true
                }
                _ => false,
            };
        }
        match key {
            K::Down | K::j => view.scroll_by(0.0, 60.0),
            K::Up | K::k => view.scroll_by(0.0, -60.0),
            K::Left | K::h => view.scroll_by(-60.0, 0.0),
            K::Right | K::l => view.scroll_by(60.0, 0.0),
            K::space if pane.filling.focus.get().is_some() && pane.press_field() => {}
            K::space if shift => view.screen(-1.0),
            K::space | K::Page_Down => view.screen(1.0),
            K::Page_Up => view.screen(-1.0),
            K::Home => view.to_end(false),
            K::End => view.to_end(true),
            K::n => pane.step_hit(true),
            K::N => pane.step_hit(false),
            K::Escape if pane.leave_marking() => {}
            K::s => pane.sign(false),
            K::S => pane.sign(true),
            K::t => pane.set_tool(Tool::Text),
            K::bracketleft => pane.resize_type(-1.0),
            K::bracketright => pane.resize_type(1.0),
            K::Return | K::KP_Enter if pane.filling.focus.get().is_some() => {
                pane.press_field();
            }
            K::ISO_Left_Tab => pane.next_field(false),
            K::Tab
                if !self.panel.root.is_visible()
                    || pane.doc().is_some_and(|d| d.fields.borrow().is_some()) =>
            {
                pane.next_field(true);
            }
            K::Escape => pane.escape(),
            K::m => pane.mark_selection(Kind::Highlight),
            K::u => pane.mark_selection(Kind::Underline),
            K::x => pane.mark_selection(Kind::Strike),
            K::a => pane.note(),
            K::d => pane.set_tool(if pane.marking.tool.get() == Tool::Draw {
                Tool::None
            } else {
                Tool::Draw
            }),
            K::_1 => pane.set_colour(0),
            K::_2 => pane.set_colour(1),
            K::_3 => pane.set_colour(2),
            K::_4 => pane.set_colour(3),
            K::Delete | K::KP_Delete => pane.alter_chosen(Change::Remove),
            K::Return | K::KP_Enter if pane.marking.chosen.get().is_some() => pane.edit_chosen(),
            K::Tab if self.panel.root.is_visible() => self.panel.toggle_tab(),
            _ => return false,
        }
        true
    }
}

fn count(pages: usize) -> String {
    if pages == 1 {
        "1 page".into()
    } else {
        format!("{pages} pages")
    }
}

/// Put `new` where `old` is: in the window's holder or on one side of a split.
fn replace(old: &impl IsA<gtk4::Widget>, new: &gtk4::Widget) {
    let old = old.as_ref();
    let Some(parent) = old.parent() else { return };
    if let Some(paned) = parent.downcast_ref::<gtk4::Paned>() {
        let position = paned.position();
        if paned.start_child().as_ref() == Some(old) {
            paned.set_start_child(Some(new));
        } else {
            paned.set_end_child(Some(new));
        }
        paned.set_position(position);
    } else if let Some(holder) = parent.downcast_ref::<gtk4::Box>() {
        holder.remove(old);
        holder.append(new);
    }
}
