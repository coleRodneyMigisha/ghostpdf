//! HTML belongs to ghostweb, which runs scripts. Without it, ghostpdf shows the
//! page its own simple way.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn is_html(file: &OsStr) -> bool {
    Path::new(file).extension().is_some_and(|e| {
        ["html", "htm", "xhtml"]
            .iter()
            .any(|h| e.eq_ignore_ascii_case(h))
    })
}

/// ghostweb beside this program, or on the PATH.
fn ghostweb() -> Option<PathBuf> {
    let beside = std::env::current_exe()
        .ok()
        .and_then(|p| Some(p.parent()?.join("ghostweb")));
    let path = std::env::var_os("PATH").unwrap_or_default();
    beside
        .into_iter()
        .chain(std::env::split_paths(&path).map(|d| d.join("ghostweb")))
        .find(|p| p.is_file())
}

/// A name starting with "-" would be read as an option.
fn as_file(name: &OsString) -> OsString {
    if name.as_encoded_bytes().starts_with(b"-") {
        Path::new(".").join(name).into_os_string()
    } else {
        name.clone()
    }
}

/// Start ghostweb for the HTML files. Returns what is left for ghostpdf, or
/// `None` when the HTML files were all there was to do.
pub fn hand_over(args: Vec<OsString>) -> Option<Vec<OsString>> {
    let (html, rest): (Vec<_>, Vec<_>) = args.into_iter().partition(|a| is_html(a));
    if html.is_empty() {
        return Some(rest);
    }
    let started = ghostweb().is_some_and(|web| {
        let files = html.iter().map(as_file);
        Command::new(web).args(files).spawn().is_ok()
    });
    if !started {
        return Some(rest.into_iter().chain(html).collect());
    }
    // The first argument is this program's own name.
    (rest.len() > 1).then_some(rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_like_an_option_is_passed_as_a_file() {
        assert_eq!(as_file(&"--new-window.html".into()), "./--new-window.html");
        assert_eq!(as_file(&"/a/-b.html".into()), "/a/-b.html");
    }

    #[test]
    fn knows_html_by_its_name() {
        assert!(is_html(OsStr::new("a/b.HTML")));
        assert!(is_html(OsStr::new("x.htm")));
        assert!(!is_html(OsStr::new("html")));
        assert!(!is_html(OsStr::new("book.epub")));
    }
}
