//! The owner's signature: one PNG kept in the data folder, on this machine only.

use crate::config::xdg_dir;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::PathBuf;

/// Larger than any sensible signature picture.
const LIMIT: u64 = 8 << 20;

fn file() -> Option<PathBuf> {
    Some(xdg_dir("XDG_DATA_HOME", ".local/share")?.join("ghostpdf/signature.png"))
}

pub fn load() -> Option<Vec<u8>> {
    let path = file()?;
    let small = std::fs::metadata(&path).ok()?.len() <= LIMIT;
    small.then(|| std::fs::read(path).ok()).flatten()
}

/// Readable by its owner only.
pub fn save(png: &[u8]) -> Result<(), String> {
    if png.len() as u64 > LIMIT || !png.starts_with(b"\x89PNG") {
        return Err("the signature must be a PNG under 8 MB".into());
    }
    let path = file().ok_or("no home folder")?;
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
