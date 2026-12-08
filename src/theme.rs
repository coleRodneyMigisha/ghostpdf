//! Colour roles, taken from the owner's Ghostty theme when there is one, and
//! Synthwave otherwise (as in ghostmd).

use std::path::{Path, PathBuf};

pub type Rgb = [u8; 3];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    pub dark: bool,
    pub background: Rgb,
    pub foreground: Rgb,
    /// Focus, actions.
    pub accent: Rgb,
    /// Current page, active tab.
    pub heading: Rgb,
    /// Status text.
    pub muted: Rgb,
    pub rule: Rgb,
    pub warning: Rgb,
    /// Find matches.
    pub mark: Rgb,
    pub selection: Rgb,
    /// Paper of a darkened page, just off the background so its edges show.
    pub dark_paper: Rgb,
}

pub fn parse_hex(s: &str) -> Option<Rgb> {
    let h = s.trim().strip_prefix('#')?;
    if h.len() != 6 || !h.is_ascii() {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    Some([byte(0)?, byte(2)?, byte(4)?])
}

pub fn hex(c: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    std::array::from_fn(|i| {
        (f32::from(a[i]) + (f32::from(b[i]) - f32::from(a[i])) * t).round() as u8
    })
}

#[derive(Default)]
struct Palette {
    background: Option<Rgb>,
    foreground: Option<Rgb>,
    cursor: Option<Rgb>,
    selection: Option<Rgb>,
    ansi: [Option<Rgb>; 16],
}

fn pairs(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim(), v.trim().trim_matches('"')))
}

fn parse_palette(text: &str) -> Palette {
    let mut p = Palette::default();
    for (key, value) in pairs(text) {
        match key {
            "background" => p.background = parse_hex(value),
            "foreground" => p.foreground = parse_hex(value),
            "cursor-color" => p.cursor = parse_hex(value),
            "selection-background" => p.selection = parse_hex(value),
            "palette" => {
                if let Some((n, c)) = value.split_once('=')
                    && let Ok(n) = n.trim().parse::<usize>()
                    && n < 16
                {
                    p.ansi[n] = parse_hex(c.trim());
                }
            }
            _ => {}
        }
    }
    p
}

impl Theme {
    pub fn synthwave() -> Theme {
        let c = |s| parse_hex(s).unwrap_or_default();
        Theme {
            dark: true,
            background: c("#000000"),
            foreground: c("#dad9c7"),
            accent: c("#19cde6"),
            heading: c("#f841a0"),
            muted: c("#7f7094"),
            rule: c("#2186ec"),
            warning: c("#fdf834"),
            mark: c("#f97137"),
            selection: c("#19cde6"),
            dark_paper: c("#0f0f0d"),
        }
    }

    pub fn light() -> Theme {
        let c = |s| parse_hex(s).unwrap_or_default();
        Theme {
            dark: false,
            background: c("#e9e9e5"),
            foreground: c("#24272e"),
            accent: c("#2a6f8f"),
            heading: c("#1f5f80"),
            muted: c("#5b616b"),
            rule: c("#c5c8cd"),
            warning: c("#8a5a00"),
            mark: c("#e07000"),
            selection: c("#3584e4"),
            dark_paper: c("#16181c"),
        }
    }

    /// A dark Ghostty theme mapped to the roles; `None` for a light or empty one.
    pub fn from_ghostty(text: &str) -> Option<Theme> {
        let p = parse_palette(text);
        let (bg, fg) = (p.background?, p.foreground?);
        let luma = u32::from(bg[0]) * 3 + u32::from(bg[1]) * 6 + u32::from(bg[2]);
        if luma > 1280 {
            return None;
        }
        let base = Theme::synthwave();
        let ansi = |i: usize, or: Rgb| p.ansi[i].unwrap_or(or);
        Some(Theme {
            dark: true,
            background: bg,
            foreground: fg,
            accent: p.cursor.unwrap_or_else(|| ansi(14, base.accent)),
            heading: ansi(9, base.heading),
            muted: ansi(8, base.muted),
            rule: ansi(4, base.rule),
            warning: ansi(3, base.warning),
            mark: ansi(13, base.mark),
            selection: p.selection.unwrap_or_else(|| ansi(14, base.selection)),
            dark_paper: mix(bg, fg, 0.07),
        })
    }
}

fn read_small(path: &Path) -> Option<String> {
    let small = std::fs::metadata(path).ok()?.len() <= 256 * 1024;
    small.then(|| std::fs::read_to_string(path).ok()).flatten()
}

/// The theme named by `wanted`, or by Ghostty's own config in `ghostty_dir`.
pub fn from_ghostty_dirs(ghostty_dir: &Path, system: &Path, wanted: Option<&str>) -> Theme {
    let named = wanted.map(str::to_string).or_else(|| {
        let main = ["config.ghostty", "config"]
            .iter()
            .find_map(|n| read_small(&ghostty_dir.join(n)))?;
        let theme = pairs(&main).filter(|(k, _)| *k == "theme").last()?.1;
        // `light:A,dark:B` uses the dark one.
        let dark = theme
            .split(',')
            .find_map(|p| p.trim().strip_prefix("dark:"));
        Some(dark.unwrap_or(theme).trim().to_string())
    });
    let file = named
        .filter(|n| !n.is_empty() && !n.contains('/') && !n.starts_with('.'))
        .and_then(|n| {
            let places: [PathBuf; 2] = [ghostty_dir.join("themes").join(&n), system.join(&n)];
            places.iter().find_map(|p| read_small(p))
        });
    file.and_then(|t| Theme::from_ghostty(&t))
        .unwrap_or_else(Theme::synthwave)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_a_dark_theme_and_rejects_a_light_one() {
        let t = Theme::from_ghostty(
            "background = #101010\nforeground = #eeeeee\npalette = 9=#ff0000\npalette = 99=#000000\n",
        )
        .unwrap();
        assert_eq!(t.background, [16, 16, 16]);
        assert_eq!(t.heading, [255, 0, 0]);
        assert_eq!(t.muted, Theme::synthwave().muted);
        assert!(Theme::from_ghostty("background = #ffffff\nforeground = #000000").is_none());
        assert!(Theme::from_ghostty("nonsense").is_none());
        assert_eq!(parse_hex("#é1234"), None);
    }

    #[test]
    fn follows_the_ghostty_config() {
        let dir = std::env::temp_dir().join(format!("ghostpdf-theme-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("themes")).unwrap();
        std::fs::write(dir.join("config"), "theme = light:Nope,dark:Mine\n").unwrap();
        std::fs::write(
            dir.join("themes/Mine"),
            "background=#010203\nforeground=#ffffff",
        )
        .unwrap();
        let none = Path::new("/nonexistent");
        assert_eq!(from_ghostty_dirs(&dir, none, None).background, [1, 2, 3]);
        assert_eq!(
            from_ghostty_dirs(&dir, none, Some("none")),
            Theme::synthwave()
        );
        assert_eq!(
            from_ghostty_dirs(&dir, none, Some("../config")),
            Theme::synthwave()
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
