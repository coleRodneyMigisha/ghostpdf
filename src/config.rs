//! `~/.config/ghostpdf/config.toml`: written with comments on first run, never
//! changed afterwards. A mistake falls back to the defaults and is reported.

use crate::theme::{self, Theme};
use serde::Deserialize;
use std::path::{Path, PathBuf};

pub const DEFAULT_TOML: &str = r#"# ghostpdf settings. Delete a line to get the default back.

# Font of the status line and side panel.
font_family = "JetBrains Mono"
font_size = 11.0

# "dark" or "light".
theme = "dark"

# Take the dark colours from a Ghostty theme: a theme name, or "none" for the
# built-in Synthwave colours. Unset: the theme named in your Ghostty config.
# ghostty_theme = "Synthwave"

# Memory for rendered pages, in MB (16 to 1024). The pages on screen are kept
# even when they need more.
cache_mb = 32
"#;

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub font_family: String,
    pub font_size: f64,
    pub theme: String,
    pub ghostty_theme: Option<String>,
    pub cache_mb: usize,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            font_family: "JetBrains Mono".into(),
            font_size: 11.0,
            theme: "dark".into(),
            ghostty_theme: None,
            cache_mb: 32,
        }
    }
}

impl Config {
    pub fn parse(text: &str) -> Result<Config, String> {
        let cfg: Config =
            toml::from_str(text).map_err(|e| e.to_string().trim().replace('\n', " | "))?;
        if cfg.font_family.trim().is_empty() || cfg.font_family.contains(['"', ';', '{', '}', '\\'])
        {
            return Err("font_family must be a plain font name".into());
        }
        if !(6.0..=48.0).contains(&cfg.font_size) {
            return Err("font_size must be 6 to 48".into());
        }
        if !matches!(cfg.theme.as_str(), "dark" | "light") {
            return Err("theme must be \"dark\" or \"light\"".into());
        }
        if !(16..=1024).contains(&cfg.cache_mb) {
            return Err("cache_mb must be 16 to 1024".into());
        }
        Ok(cfg)
    }

    pub fn colours(&self) -> Theme {
        if self.theme == "light" {
            return Theme::light();
        }
        match xdg_dir("XDG_CONFIG_HOME", ".config") {
            Some(dir) => theme::from_ghostty_dirs(
                &dir.join("ghostty"),
                Path::new("/usr/share/ghostty/themes"),
                self.ghostty_theme.as_deref(),
            ),
            None => Theme::synthwave(),
        }
    }
}

/// `$VAR`, or `$HOME/fallback`.
pub fn xdg_dir(var: &str, fallback: &str) -> Option<PathBuf> {
    let set = |k| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    set(var).or_else(|| set("HOME").map(|h| h.join(fallback)))
}

/// The bytes of a settings or data file. Refuses a pipe or device, which would
/// wait for ever or never end, and anything over `limit`.
pub fn read_small(path: &Path, limit: u64) -> std::io::Result<Vec<u8>> {
    use std::io::{Error, ErrorKind, Read};
    let meta = std::fs::metadata(path)?;
    if !meta.is_file() {
        return Err(Error::new(ErrorKind::InvalidInput, "not an ordinary file"));
    }
    if meta.len() > limit {
        return Err(Error::new(ErrorKind::InvalidInput, "the file is too large"));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(limit)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// The settings, and what was wrong with the file if anything was.
pub fn load() -> (Config, Option<String>) {
    let Some(path) = xdg_dir("XDG_CONFIG_HOME", ".config").map(|d| d.join("ghostpdf/config.toml"))
    else {
        return (Config::default(), None);
    };
    let text = read_small(&path, 256 << 10)
        .and_then(|b| String::from_utf8(b).map_err(std::io::Error::other));
    match text {
        Ok(text) => match Config::parse(&text) {
            Ok(cfg) => (cfg, None),
            Err(e) => (
                Config::default(),
                Some(format!("config error: {e} (using defaults)")),
            ),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // Failing to write the example file is not worth a message.
            if let Some(dir) = path.parent() {
                let _ =
                    std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&path, DEFAULT_TOML));
            }
            (Config::default(), None)
        }
        Err(e) => (Config::default(), Some(format!("cannot read config: {e}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_file_matches_the_defaults() {
        let c = Config::parse(DEFAULT_TOML).unwrap();
        let d = Config::default();
        assert_eq!(
            (
                c.font_family,
                c.font_size,
                c.theme,
                c.ghostty_theme,
                c.cache_mb
            ),
            (
                d.font_family,
                d.font_size,
                d.theme,
                d.ghostty_theme,
                d.cache_mb
            )
        );
    }

    #[test]
    fn a_pipe_a_device_or_a_huge_file_is_not_read() {
        let pipe = std::env::temp_dir().join(format!("ghostpdf-pipe-{}", std::process::id()));
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.is_ok_and(|s| s.success()));
        assert!(read_small(&pipe, 100).is_err());
        std::fs::remove_file(&pipe).unwrap();
        assert!(read_small(Path::new("/dev/zero"), 100).is_err());
        std::fs::write(&pipe, [0; 101]).unwrap();
        assert!(read_small(&pipe, 100).is_err());
        assert_eq!(read_small(&pipe, 101).unwrap().len(), 101);
        std::fs::remove_file(&pipe).unwrap();
    }

    #[test]
    fn mistakes_are_errors() {
        for bad in [
            "theme = \"blue\"",
            "cache_mb = 2",
            "font_size = 99",
            "typo = 1",
            "font_family = \"a;b\"",
        ] {
            assert!(Config::parse(bad).is_err(), "{bad}");
        }
    }
}
