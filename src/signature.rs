//! The owner's signature: one PNG kept in the data folder, on this machine only.

use crate::config::{read_small, xdg_dir};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// Larger than any sensible signature picture.
const LIMIT: u64 = 8 << 20;
const MOST_PIXELS: u64 = 16_000_000;

fn file() -> Option<PathBuf> {
    Some(xdg_dir("XDG_DATA_HOME", ".local/share")?.join("ghostpdf/signature.png"))
}

pub fn load() -> Option<Vec<u8>> {
    read_small(&file()?, LIMIT).ok()
}

/// A picture chosen to be the signature.
pub fn read(path: &Path) -> Result<Vec<u8>, String> {
    read_small(path, LIMIT).map_err(|e| e.to_string())
}

/// Look at the picture's size before anything decodes it: a few kilobytes can
/// stand for billions of pixels.
pub fn check(png: &[u8]) -> Result<(), String> {
    let size = |at: usize| png.get(at..at + 4)?.try_into().ok().map(u32::from_be_bytes);
    if !png.starts_with(b"\x89PNG\r\n\x1a\n") || png.get(12..16) != Some(b"IHDR") {
        return Err("the signature must be a PNG".into());
    }
    let (Some(w), Some(h)) = (size(16), size(20)) else {
        return Err("the signature must be a PNG".into());
    };
    if u64::from(w) * u64::from(h) > MOST_PIXELS {
        return Err("the picture is too large".into());
    }
    Ok(())
}

/// Readable by its owner only.
pub fn save(png: &[u8]) -> Result<(), String> {
    if png.len() as u64 > LIMIT || !png.starts_with(b"\x89PNG") {
        return Err("the signature must be a PNG under 8 MB".into());
    }
    let path = file().ok_or("no home folder")?;
    if std::fs::metadata(&path).is_ok_and(|m| !m.is_file()) {
        return Err("the signature file is not an ordinary file".into());
    }
    let write = || {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut out = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)?;
        out.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        out.write_all(png)
    };
    write().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testpdf;

    #[test]
    fn the_size_is_checked_before_decoding() {
        let mut png = testpdf::half_black_png();
        assert!(check(&png).is_ok());
        // 30000 by 30000: 3.6 GB once decoded.
        png[16..20].copy_from_slice(&30_000u32.to_be_bytes());
        png[20..24].copy_from_slice(&30_000u32.to_be_bytes());
        assert_eq!(check(&png), Err("the picture is too large".into()));
        assert!(check(b"\xff\xd8 a jpeg").is_err());
        assert!(check(&png[..10]).is_err());
    }
}
