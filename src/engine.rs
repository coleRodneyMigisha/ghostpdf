//! Safe wrapper around the C shim. A `Document` stays on the thread that opened
//! it (MuPDF contexts are not shareable), which the raw pointer enforces.

use std::ffi::{CString, c_char, c_float, c_int, c_uchar};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::NonNull;

/// MuPDF's cache of decoded images and fonts. Above 8 to 16 MiB, rendering the
/// test files was no faster and used more memory.
const STORE_BYTES: usize = 16 << 20;
/// Longest side of a rendered page, to bound memory at extreme zoom.
const MAX_SIDE: u32 = 8192;

#[repr(C)]
struct RawDoc {
    _private: [u8; 0],
}

unsafe extern "C" {
    fn gp_open(path: *const c_char, store: usize, err: *mut c_char, errlen: usize) -> *mut RawDoc;
    fn gp_close(d: *mut RawDoc);
    fn gp_needs_password(d: *mut RawDoc) -> c_int;
    fn gp_authenticate(d: *mut RawDoc, password: *const c_char) -> c_int;
    fn gp_page_count(d: *mut RawDoc, err: *mut c_char, errlen: usize) -> c_int;
    fn gp_page_size(
        d: *mut RawDoc,
        number: c_int,
        w: *mut c_float,
        h: *mut c_float,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn gp_render(
        d: *mut RawDoc,
        number: c_int,
        scale: c_float,
        samples: *mut c_uchar,
        width: c_int,
        height: c_int,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
}

struct ErrBuf([u8; 256]);

impl ErrBuf {
    fn new() -> Self {
        ErrBuf([0; 256])
    }
    fn ptr(&mut self) -> *mut c_char {
        self.0.as_mut_ptr().cast()
    }
    fn len(&self) -> usize {
        self.0.len()
    }
    fn message(&self) -> String {
        let end = self.0.iter().position(|&b| b == 0).unwrap_or(self.0.len());
        String::from_utf8_lossy(&self.0[..end]).into_owned()
    }
}

/// A rendered page: premultiplied BGRA rows with no padding.
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

pub struct Document {
    raw: NonNull<RawDoc>,
}

impl Document {
    pub fn open(path: &Path) -> Result<Document, String> {
        let path = CString::new(path.as_os_str().as_bytes()).map_err(|_| "bad path".to_string())?;
        let mut err = ErrBuf::new();
        // SAFETY: both pointers are valid for the call; the shim returns null on failure.
        let raw = unsafe { gp_open(path.as_ptr(), STORE_BYTES, err.ptr(), err.len()) };
        NonNull::new(raw)
            .map(|raw| Document { raw })
            .ok_or_else(|| err.message())
    }

    pub fn needs_password(&self) -> bool {
        // SAFETY: `raw` is open until drop.
        unsafe { gp_needs_password(self.raw.as_ptr()) != 0 }
    }

    pub fn authenticate(&self, password: &str) -> bool {
        let Ok(password) = CString::new(password) else {
            return false;
        };
        // SAFETY: `raw` is open and the string is NUL-terminated.
        unsafe { gp_authenticate(self.raw.as_ptr(), password.as_ptr()) != 0 }
    }

    pub fn page_count(&self) -> Result<usize, String> {
        let mut err = ErrBuf::new();
        // SAFETY: `raw` is open and the buffer length is passed with it.
        let n = unsafe { gp_page_count(self.raw.as_ptr(), err.ptr(), err.len()) };
        usize::try_from(n).map_err(|_| err.message())
    }

    /// Width and height in PDF points.
    pub fn page_size(&self, page: usize) -> Result<(f32, f32), String> {
        let number = c_int::try_from(page).map_err(|_| "no such page".to_string())?;
        let (mut w, mut h) = (0.0, 0.0);
        let mut err = ErrBuf::new();
        // SAFETY: out-pointers are valid locals.
        let ok = unsafe {
            gp_page_size(
                self.raw.as_ptr(),
                number,
                &mut w,
                &mut h,
                err.ptr(),
                err.len(),
            )
        };
        if ok != 0 {
            Ok((w, h))
        } else {
            Err(err.message())
        }
    }

    /// Render a page at `scale` pixels per point.
    pub fn render(&self, page: usize, scale: f32) -> Result<Bitmap, String> {
        if !(scale.is_finite() && scale > 0.0) {
            return Err("bad scale".into());
        }
        let (w, h) = self.page_size(page)?;
        let scale = scale.min(MAX_SIDE as f32 / w.max(h).max(1.0));
        let width = ((w * scale).round() as u32).clamp(1, MAX_SIDE);
        let height = ((h * scale).round() as u32).clamp(1, MAX_SIDE);
        let mut pixels = vec![0u8; width as usize * height as usize * 4];
        let mut err = ErrBuf::new();
        // SAFETY: the buffer holds exactly width * height * 4 bytes, and `page`
        // fit in a c_int when `page_size` succeeded.
        let ok = unsafe {
            gp_render(
                self.raw.as_ptr(),
                page as c_int,
                scale,
                pixels.as_mut_ptr(),
                width as c_int,
                height as c_int,
                err.ptr(),
                err.len(),
            )
        };
        if ok != 0 {
            Ok(Bitmap {
                width,
                height,
                pixels,
            })
        } else {
            Err(err.message())
        }
    }
}

impl Drop for Document {
    fn drop(&mut self) {
        // SAFETY: `raw` came from gp_open and is closed once.
        unsafe { gp_close(self.raw.as_ptr()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testpdf;

    #[test]
    fn opens_counts_and_measures() {
        let file = testpdf::write("measure", &[(200.0, 100.0), (300.0, 400.0)]);
        let doc = Document::open(&file.0).unwrap();
        assert!(!doc.needs_password());
        assert_eq!(doc.page_count().unwrap(), 2);
        assert_eq!(doc.page_size(1).unwrap(), (300.0, 400.0));
        assert!(doc.page_size(2).is_err());
    }

    #[test]
    fn renders_the_page_in_bgra_on_white() {
        let file = testpdf::write("render", &[(200.0, 100.0)]);
        let doc = Document::open(&file.0).unwrap();
        let bmp = doc.render(0, 2.0).unwrap();
        assert_eq!((bmp.width, bmp.height), (400, 200));
        let at = |x: usize, y: usize| bmp.pixels[(y * 400 + x) * 4..][..4].to_vec();
        // The fixture fills a red square in the bottom-left corner.
        assert_eq!(at(10, 190), [0, 0, 255, 255]);
        assert_eq!(at(390, 10), [255, 255, 255, 255]);
    }

    #[test]
    fn bad_input_is_an_error_not_a_crash() {
        assert!(Document::open(Path::new("/nonexistent.pdf")).is_err());
        let junk = testpdf::temp("junk");
        std::fs::write(&junk.0, b"this is not a pdf").unwrap();
        assert!(Document::open(&junk.0).is_err());
        let file = testpdf::write("scale", &[(10.0, 10.0)]);
        let doc = Document::open(&file.0).unwrap();
        assert!(doc.render(0, 0.0).is_err());
        assert!(doc.render(0, f32::NAN).is_err());
        assert!(doc.render(usize::MAX, 1.0).is_err());
        assert_eq!(doc.render(0, 1e9).unwrap().width, MAX_SIDE);
    }
}
