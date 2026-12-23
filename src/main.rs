mod ui;
mod web;

use gtk4::prelude::*;
use gtk4::{gio, glib};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

const HELP: &str = "ghostpdf [FILE...]      open PDF and EPUB; HTML opens in ghostweb
  --new-window          a separate window and process
  --version, --help
";

#[derive(Default)]
struct Cli {
    files: Vec<PathBuf>,
    new_window: bool,
}

fn parse(args: impl Iterator<Item = std::ffi::OsString>) -> Cli {
    let mut cli = Cli::default();
    let mut only_files = false;
    for arg in args {
        match arg.to_str() {
            Some("--") if !only_files => only_files = true,
            Some("--new-window") if !only_files => cli.new_window = true,
            Some(a) if !only_files && a.starts_with('-') => {}
            _ => cli.files.push(PathBuf::from(arg)),
        }
    }
    cli
}

unsafe extern "C" {
    fn mallopt(param: std::ffi::c_int, value: std::ffi::c_int) -> std::ffi::c_int;
}

/// Page bitmaps are tens of megabytes. By default glibc keeps freed blocks of
/// that size for reuse; have it hand them back to the system instead.
fn return_freed_memory() {
    const M_MMAP_THRESHOLD: std::ffi::c_int = -3;
    const M_ARENA_MAX: std::ffi::c_int = -8;
    // SAFETY: called before any other thread exists; both are plain tunables.
    unsafe {
        mallopt(M_MMAP_THRESHOLD, 1 << 20);
        mallopt(M_ARENA_MAX, 2);
    }
}

fn main() -> glib::ExitCode {
    return_freed_memory();
    // The software renderer uses far less memory and idle CPU than the GPU one
    // (measured for ghostmd on this machine). An explicit GSK_RENDERER wins.
    if std::env::var_os("GSK_RENDERER").is_none() {
        // SAFETY: nothing else is running yet.
        unsafe { std::env::set_var("GSK_RENDERER", "cairo") };
    }
    let args: Vec<_> = std::env::args_os().collect();
    if args.iter().any(|a| a == "--version") {
        println!("ghostpdf {}", env!("CARGO_PKG_VERSION"));
        return glib::ExitCode::SUCCESS;
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print!("{HELP}");
        return glib::ExitCode::SUCCESS;
    }
    // HTML files go to ghostweb; nothing to do here if that was all.
    let args = web::hand_over(args);
    let Some(args) = args else {
        return glib::ExitCode::SUCCESS;
    };
    // One running ghostpdf: a second launch hands its files to the first.
    let mut flags = gio::ApplicationFlags::HANDLES_COMMAND_LINE;
    if parse(args.iter().skip(1).cloned()).new_window || std::env::var_os("GHOSTPDF_SHOT").is_some()
    {
        flags |= gio::ApplicationFlags::NON_UNIQUE;
    }
    let gtk = gtk4::Application::builder()
        .application_id("dev.ghostpdf.app")
        .flags(flags)
        .build();
    let app: Rc<RefCell<Option<Rc<ui::App>>>> = Rc::default();
    gtk.connect_command_line(move |gtk, line| {
        let mut cli = parse(line.arguments().into_iter().skip(1));
        // Relative names belong to the folder of the launch that gave them.
        if let Some(cwd) = line.cwd() {
            cli.files = cli.files.iter().map(|f| cwd.join(f)).collect();
        }
        let running = app.borrow().clone();
        match running {
            Some(app) => app.open_files(&cli.files),
            None => {
                let new = ui::App::new(gtk);
                *app.borrow_mut() = Some(new.clone());
                new.new_window();
                new.open_files(&cli.files);
                new.shoot_if_asked();
            }
        }
        glib::ExitCode::SUCCESS
    });
    gtk.run_with_args_os(&args)
}

#[cfg(test)]
mod mime_default {
    use std::path::Path;
    use std::process::Command;

    fn run(home: &Path, action: &str) {
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/mime-default.sh");
        let status = Command::new("sh")
            .args([script, action])
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", home)
            .env("XDG_DATA_DIRS", home)
            .env("XDG_CONFIG_DIRS", home)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success(), "{action}: {status}");
    }

    #[test]
    fn unset_gives_back_what_was_there() {
        // Nothing to test where the script cannot run.
        if !Path::new("/usr/bin/xdg-mime").exists() {
            return;
        }
        let home = std::env::temp_dir().join(format!("ghostpdf-mime-{}", std::process::id()));
        std::fs::create_dir_all(home.join(".config")).unwrap();
        // A dotfile link, and a spaced entry holding a list of two apps.
        let real = home.join("dotfiles.list");
        std::fs::write(
            &real,
            "[Added Associations]\napplication/pdf=x.desktop;\n\
             [Default Applications]\napplication/pdf = a.desktop;b.desktop;\n\
             text/plain=firefox.desktop\n",
        )
        .unwrap();
        let conf = home.join(".config/mimeapps.list");
        std::os::unix::fs::symlink(&real, &conf).unwrap();

        run(&home, "set");
        run(&home, "set");
        // Only the undo is ours: xdg-mime picks its own mode when it writes.
        let private = std::os::unix::fs::PermissionsExt::from_mode(0o600);
        std::fs::set_permissions(&real, private).unwrap();
        run(&home, "unset");

        assert!(conf.is_symlink(), "the link was replaced");
        let mode = std::os::unix::fs::PermissionsExt::mode(&real.metadata().unwrap().permissions());
        assert_eq!(mode & 0o777, 0o600);
        let after = std::fs::read_to_string(&real).unwrap();
        assert!(!after.contains("ghostpdf"), "{after}");
        assert!(after.contains("text/plain=firefox.desktop"), "{after}");
        assert!(
            after.contains("application/pdf=a.desktop;b.desktop;"),
            "{after}"
        );
        assert!(after.contains("application/pdf=x.desktop;"), "{after}");

        // A choice made after the first "set" is the one that comes back.
        std::fs::write(&real, "").unwrap();
        run(&home, "set");
        std::fs::write(&real, "[Default Applications]\napplication/pdf=c.desktop\n").unwrap();
        run(&home, "set");
        run(&home, "unset");
        let after = std::fs::read_to_string(&real).unwrap();
        assert!(after.contains("application/pdf=c.desktop"), "{after}");

        // With no default before, ours is simply removed.
        std::fs::write(&real, "").unwrap();
        run(&home, "set");
        run(&home, "unset");
        let after = std::fs::read_to_string(&real).unwrap();
        assert!(!after.contains("ghostpdf"), "{after}");
        std::fs::remove_dir_all(&home).unwrap();
    }
}
