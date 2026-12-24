//! Safe wrapper around the C shim. A `Document` stays on the thread that opened
//! it (MuPDF contexts are not shareable), which the raw pointer enforces.

use crate::marks::{Change, Field, FieldKind, Fill, Kind, Mark, Seen, Shape};
use std::ffi::{CStr, CString, c_char, c_float, c_int, c_uchar, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::NonNull;

/// MuPDF's cache of decoded images and fonts. Above 8 to 16 MiB, rendering the
/// test files was no faster and used more memory.
const STORE_BYTES: usize = 16 << 20;
/// The most MuPDF may hold for one document. Far above what real files need,
/// and low enough that a damaged one cannot take the whole machine.
const MEMORY_LIMIT: usize = 1 << 30;
/// Text copied out of one page or outline; further text is left out.
const TEXT_BUDGET: usize = 8 << 20;
const TITLE_CHARS: usize = 1000;
const MAX_LINKS: usize = 10_000;
/// Longest side of a rendered page, to bound memory at extreme zoom.
const MAX_SIDE: u32 = 8192;

#[repr(C)]
struct RawDoc {
    _private: [u8; 0],
}

unsafe extern "C" {
    fn gp_open(
        path: *const c_char,
        data: *const c_uchar,
        len: usize,
        store: usize,
        limit: usize,
        err: *mut c_char,
        errlen: usize,
    ) -> *mut RawDoc;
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
    fn gp_append(
        d: *mut RawDoc,
        path: *const c_char,
        data: *const c_uchar,
        len: usize,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn gp_ready(d: *mut RawDoc, err: *mut c_char, errlen: usize) -> c_int;
    fn gp_arrange(
        d: *mut RawDoc,
        pages: *const c_int,
        turns: *const c_uchar,
        n: c_int,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn gp_save(d: *mut RawDoc, path: *const c_char, err: *mut c_char, errlen: usize) -> c_int;
    fn gp_has_marks(d: *mut RawDoc, number: c_int) -> c_int;
    fn gp_marks(d: *mut RawDoc, number: c_int, mark: MarkCb, rect: RectCb, user: *mut c_void);
    fn gp_add_mark(
        d: *mut RawDoc,
        number: c_int,
        kind: c_int,
        rgb: *const c_float,
        data: *const c_float,
        n: c_int,
        text: *const c_char,
        image: *const c_uchar,
        image_len: usize,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn gp_turn_page(d: *mut RawDoc, number: c_int, turn: c_int) -> c_int;
    fn gp_set_rotation(d: *mut RawDoc, number: c_int, degrees: c_int);
    fn gp_has_form(d: *mut RawDoc) -> c_int;
    #[cfg(test)]
    fn gp_save_readable(d: *mut RawDoc, path: *const c_char) -> c_int;
    #[cfg(test)]
    fn gp_entry(d: *mut RawDoc, path: *const c_char) -> c_int;
    #[cfg(test)]
    fn gp_page_label(d: *mut RawDoc, number: c_int, text: TextCb, user: *mut c_void);
    fn gp_fields(d: *mut RawDoc, number: c_int, field: FieldCb, option: TextCb, user: *mut c_void);
    fn gp_fill(
        d: *mut RawDoc,
        number: c_int,
        index: c_int,
        value: *const c_char,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn gp_change_mark(
        d: *mut RawDoc,
        number: c_int,
        index: c_int,
        what: c_int,
        rgb: *const c_float,
        data: *const c_float,
        text: *const c_char,
        err: *mut c_char,
        errlen: usize,
    ) -> c_int;
    fn gp_outline(d: *mut RawDoc, cb: OutlineCb, user: *mut c_void);
    fn gp_links(d: *mut RawDoc, number: c_int, cb: LinkCb, user: *mut c_void);
    fn gp_search(
        d: *mut RawDoc,
        number: c_int,
        needle: *const c_char,
        cb: RectCb,
        user: *mut c_void,
    );
    fn gp_select(
        d: *mut RawDoc,
        number: c_int,
        ax: c_float,
        ay: c_float,
        bx: c_float,
        by: c_float,
        rect: RectCb,
        text: TextCb,
        user: *mut c_void,
    );
}

type RectCb = unsafe extern "C" fn(*mut c_void, c_float, c_float, c_float, c_float);
type TextCb = unsafe extern "C" fn(*mut c_void, *const c_char);
type MarkCb = unsafe extern "C" fn(
    *mut c_void,
    c_int,
    c_float,
    c_float,
    c_float,
    c_float,
    *const c_float,
    *const c_char,
    *const c_char,
    c_float,
);
type FieldCb = unsafe extern "C" fn(
    *mut c_void,
    c_int,
    c_float,
    c_float,
    c_float,
    c_float,
    *const c_char,
    c_int,
);
type OutlineCb = unsafe extern "C" fn(*mut c_void, c_int, *const c_char, c_int);
type LinkCb =
    unsafe extern "C" fn(*mut c_void, c_float, c_float, c_float, c_float, c_int, *const c_char);

/// A rectangle in points from the page's top-left corner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl Rect {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x0 && x <= self.x1 && y >= self.y0 && y <= self.y1
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Heading {
    pub depth: usize,
    pub title: String,
    pub page: Option<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    Page(usize),
    Uri(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    pub rect: Rect,
    pub target: Target,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Selection {
    pub rects: Vec<Rect>,
    pub text: String,
}

/// `owned`, but no more than `most` bytes of it.
///
/// # Safety
/// As for `owned`.
unsafe fn capped(text: *const c_char, most: usize) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: guaranteed by the caller.
    let bytes = unsafe { CStr::from_ptr(text) }.to_bytes();
    let mut text = String::from_utf8_lossy(&bytes[..bytes.len().min(most)]).into_owned();
    // A letter cut in half at the end.
    if bytes.len() > most && text.ends_with(char::REPLACEMENT_CHARACTER) {
        text.pop();
    }
    text
}

/// # Safety
/// `text` is null or a NUL-terminated string that lives through the call.
unsafe fn owned(text: *const c_char) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: guaranteed by the caller.
    unsafe { CStr::from_ptr(text) }
        .to_string_lossy()
        .into_owned()
}

// In each callback `user` is the pointer passed to the shim function that is
// running, which points at a live local of the named type.

unsafe extern "C" fn push_heading(
    user: *mut c_void,
    depth: c_int,
    title: *const c_char,
    page: c_int,
) {
    // SAFETY: see above.
    let (out, title) = unsafe { (&mut *user.cast::<Vec<Heading>>(), capped(title, 4096)) };
    let title = title.chars().take(TITLE_CHARS).collect();
    out.push(Heading {
        depth: depth.max(0) as usize,
        title,
        page: usize::try_from(page).ok(),
    });
}

unsafe extern "C" fn push_link(
    user: *mut c_void,
    x0: c_float,
    y0: c_float,
    x1: c_float,
    y1: c_float,
    page: c_int,
    uri: *const c_char,
) {
    // SAFETY: see above.
    let (out, uri) = unsafe { (&mut *user.cast::<Vec<Link>>(), capped(uri, 65537)) };
    // Cut short, an address would lead somewhere else: leave the link out.
    if uri.len() > 65536 || out.len() >= MAX_LINKS {
        return;
    }
    let target = usize::try_from(page).map_or(Target::Uri(uri), Target::Page);
    out.push(Link {
        rect: Rect { x0, y0, x1, y1 },
        target,
    });
}

unsafe extern "C" fn push_rect(
    user: *mut c_void,
    x0: c_float,
    y0: c_float,
    x1: c_float,
    y1: c_float,
) {
    // SAFETY: see above.
    unsafe { &mut *user.cast::<Selection>() }
        .rects
        .push(Rect { x0, y0, x1, y1 });
}

unsafe extern "C" fn set_text(user: *mut c_void, text: *const c_char) {
    // SAFETY: see above.
    unsafe { (&mut *user.cast::<Selection>()).text = owned(text) };
}

/// The order is the shim's numbering of kinds.
const KINDS: [Kind; 8] = [
    Kind::Highlight,
    Kind::Underline,
    Kind::Strike,
    Kind::Note,
    Kind::Drawing,
    Kind::Other,
    Kind::TextBox,
    Kind::Signature,
];

unsafe extern "C" fn push_mark(
    user: *mut c_void,
    kind: c_int,
    x0: c_float,
    y0: c_float,
    x1: c_float,
    y1: c_float,
    rgb: *const c_float,
    text: *const c_char,
    excerpt: *const c_char,
    size: c_float,
) {
    // SAFETY: see above; `rgb` holds three values.
    let (list, rgb) = unsafe {
        (
            &mut *user.cast::<Listed<Seen>>(),
            std::slice::from_raw_parts(rgb, 3),
        )
    };
    // SAFETY: see above.
    let (text, excerpt) = unsafe { (list.take(text), list.take(excerpt)) };
    let out = &mut list.items;
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    out.push(Seen {
        index: out.len(),
        kind: usize::try_from(kind)
            .ok()
            .and_then(|k| KINDS.get(k))
            .copied()
            .unwrap_or(Kind::Other),
        bounds: Rect { x0, y0, x1, y1 },
        boxes: Vec::new(),
        colour: [byte(rgb[0]), byte(rgb[1]), byte(rgb[2])],
        text,
        excerpt,
        size,
    });
}

const FIELD_KINDS: [FieldKind; 5] = [
    FieldKind::Text,
    FieldKind::Multiline,
    FieldKind::Toggle,
    FieldKind::Choice,
    FieldKind::Other,
];

unsafe extern "C" fn push_field(
    user: *mut c_void,
    kind: c_int,
    x0: c_float,
    y0: c_float,
    x1: c_float,
    y1: c_float,
    value: *const c_char,
    locked: c_int,
) {
    // SAFETY: see above.
    let list = unsafe { &mut *user.cast::<Listed<Field>>() };
    // SAFETY: see above.
    let value = unsafe { list.take(value) };
    let out = &mut list.items;
    out.push(Field {
        index: out.len(),
        kind: usize::try_from(kind)
            .ok()
            .and_then(|k| FIELD_KINDS.get(k))
            .copied()
            .unwrap_or(FieldKind::Other),
        bounds: Rect { x0, y0, x1, y1 },
        value,
        options: Vec::new(),
        locked: locked != 0,
    });
}

unsafe extern "C" fn push_option(user: *mut c_void, option: *const c_char) {
    // SAFETY: see above.
    let list = unsafe { &mut *user.cast::<Listed<Field>>() };
    if list.spent >= TEXT_BUDGET {
        return;
    }
    // SAFETY: see above.
    let option = unsafe { list.take(option) };
    if let Some(field) = list.items.last_mut() {
        field.options.push(option);
    }
}

unsafe extern "C" fn push_mark_box(
    user: *mut c_void,
    x0: c_float,
    y0: c_float,
    x1: c_float,
    y1: c_float,
) {
    // SAFETY: see above.
    if let Some(mark) = unsafe { &mut *user.cast::<Listed<Seen>>() }
        .items
        .last_mut()
    {
        mark.boxes.push(Rect { x0, y0, x1, y1 });
    }
}

/// A list being filled from the shim, and the bytes of text copied for it.
struct Listed<T> {
    items: Vec<T>,
    spent: usize,
}

impl<T> Listed<T> {
    fn new() -> Self {
        Listed {
            items: Vec::new(),
            spent: 0,
        }
    }

    /// # Safety
    /// As for `owned`.
    unsafe fn take(&mut self, text: *const c_char) -> String {
        // SAFETY: guaranteed by the caller.
        let text = unsafe { capped(text, TEXT_BUDGET.saturating_sub(self.spent)) };
        // Counted even when empty, so that endless entries also run out.
        self.spent += text.len() + 64;
        text
    }
}

fn floats(colour: [u8; 3]) -> [f32; 3] {
    colour.map(|v| f32::from(v) / 255.0)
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

/// The size of the bitmap `render` makes for a page of `w` by `h` points, and
/// the scale it really uses.
fn pixel_size(w: f32, h: f32, scale: f32) -> (u32, u32, f32) {
    let scale = scale.min(MAX_SIDE as f32 / w.max(h).max(1.0));
    let width = ((w * scale).round() as u32).clamp(1, MAX_SIDE);
    let height = ((h * scale).round() as u32).clamp(1, MAX_SIDE);
    (width, height, scale)
}

pub struct Document {
    raw: NonNull<RawDoc>,
}

impl Document {
    pub fn open(path: &Path) -> Result<Document, String> {
        Document::open_from(path, None)
    }

    /// Open the PDF held in `bytes`, if given, in place of the one at `path`.
    pub fn open_from(path: &Path, bytes: Option<&[u8]>) -> Result<Document, String> {
        Document::open_within(path, bytes, MEMORY_LIMIT)
    }

    fn open_within(path: &Path, bytes: Option<&[u8]>, limit: usize) -> Result<Document, String> {
        let path = c_path(path)?;
        let (data, len) = bytes.map_or((std::ptr::null(), 0), |b| (b.as_ptr(), b.len()));
        let mut err = ErrBuf::new();
        // SAFETY: the pointers are valid for the call, `data` is null or `len`
        // bytes long; the shim returns null on failure.
        let raw = unsafe {
            gp_open(
                path.as_ptr(),
                data,
                len,
                STORE_BYTES,
                limit,
                err.ptr(),
                err.len(),
            )
        };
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
        let (width, height, scale) = pixel_size(w, h, scale);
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

impl Document {
    pub fn outline(&self) -> Vec<Heading> {
        let mut out: Vec<Heading> = Vec::new();
        // SAFETY: `out` outlives the call and matches the callback's type.
        unsafe { gp_outline(self.raw.as_ptr(), push_heading, (&raw mut out).cast()) };
        out
    }

    pub fn links(&self, page: usize) -> Vec<Link> {
        let mut out: Vec<Link> = Vec::new();
        if let Ok(number) = c_int::try_from(page) {
            // SAFETY: as above.
            unsafe { gp_links(self.raw.as_ptr(), number, push_link, (&raw mut out).cast()) };
        }
        out
    }

    /// Where `needle` occurs on a page, ignoring case.
    pub fn search(&self, page: usize, needle: &str) -> Vec<Rect> {
        let mut out = Selection::default();
        if let (Ok(number), Ok(needle)) = (c_int::try_from(page), CString::new(needle)) {
            // SAFETY: as above; `needle` is NUL-terminated.
            unsafe {
                gp_search(
                    self.raw.as_ptr(),
                    number,
                    needle.as_ptr(),
                    push_rect,
                    (&raw mut out).cast(),
                )
            };
        }
        out.rects
    }

    /// The text from point `a` to point `b` of a page.
    pub fn select(&self, page: usize, a: (f32, f32), b: (f32, f32)) -> Selection {
        let mut out = Selection::default();
        if let Ok(number) = c_int::try_from(page) {
            // SAFETY: as above.
            unsafe {
                gp_select(
                    self.raw.as_ptr(),
                    number,
                    a.0,
                    a.1,
                    b.0,
                    b.1,
                    push_rect,
                    set_text,
                    (&raw mut out).cast(),
                )
            };
        }
        out
    }
}

/// Marks are PDF annotations. Reading them works on the copy in memory too.
impl Document {
    /// A quick check, without loading the page.
    pub fn has_marks(&self, page: usize) -> bool {
        // SAFETY: `raw` is open until drop.
        c_int::try_from(page).is_ok_and(|n| unsafe { gp_has_marks(self.raw.as_ptr(), n) != 0 })
    }

    pub fn marks(&self, page: usize) -> Vec<Seen> {
        let mut out: Listed<Seen> = Listed::new();
        if let Ok(number) = c_int::try_from(page) {
            // SAFETY: `out` outlives the call and matches both callbacks' type.
            unsafe {
                gp_marks(
                    self.raw.as_ptr(),
                    number,
                    push_mark,
                    push_mark_box,
                    (&raw mut out).cast(),
                )
            };
        }
        out.items
    }

    pub fn add_mark(&self, page: usize, mark: &Mark) -> Result<(), String> {
        let number = c_int::try_from(page).map_err(|_| "no such page".to_string())?;
        let corners = |r: &Rect| vec![r.x0, r.y0, r.x1, r.y1];
        let mut image: &[u8] = &[];
        let (data, n): (Vec<f32>, usize) = match &mark.shape {
            Shape::Text(_, boxes) => (boxes.iter().flat_map(corners).collect(), boxes.len()),
            Shape::Note(x, y) => (vec![*x, *y], 1),
            Shape::Stroke(points) => (
                points.iter().flat_map(|&(x, y)| [x, y]).collect(),
                points.len(),
            ),
            Shape::Typed { bounds, size } => {
                (corners(bounds).into_iter().chain([*size]).collect(), 1)
            }
            Shape::Picture { bounds, png } => {
                image = png;
                (corners(bounds), 1)
            }
        };
        let kind = KINDS
            .iter()
            .position(|&k| k == mark.shape.kind())
            .unwrap_or(5);
        let n = c_int::try_from(n).map_err(|_| "mark too large".to_string())?;
        let text = CString::new(mark.text.replace('\0', "")).map_err(|e| e.to_string())?;
        let rgb = floats(mark.colour);
        let mut err = ErrBuf::new();
        // SAFETY: `data` holds the numbers the shim reads for this kind and `n`,
        // and `image` is passed with its length.
        let ok = unsafe {
            gp_add_mark(
                self.raw.as_ptr(),
                number,
                kind as c_int,
                rgb.as_ptr(),
                data.as_ptr(),
                n,
                text.as_ptr(),
                image.as_ptr(),
                image.len(),
                err.ptr(),
                err.len(),
            )
        };
        if ok != 0 { Ok(()) } else { Err(err.message()) }
    }

    pub fn change_mark(&self, page: usize, index: usize, change: &Change) -> Result<(), String> {
        let number = c_int::try_from(page).map_err(|_| "no such page".to_string())?;
        let index = c_int::try_from(index).map_err(|_| "no such mark".to_string())?;
        let (what, colour, data, text) = match change {
            Change::Remove => (0, [0; 3], [0.0; 4], ""),
            Change::Colour(c) => (1, *c, [0.0; 4], ""),
            Change::Text(t) => (2, [0; 3], [0.0; 4], t.as_str()),
            Change::Bounds(r) => (3, [0; 3], [r.x0, r.y0, r.x1, r.y1], ""),
            Change::Size(s) => (4, [0; 3], [*s, 0.0, 0.0, 0.0], ""),
        };
        let text = CString::new(text.replace('\0', "")).map_err(|e| e.to_string())?;
        let rgb = floats(colour);
        let mut err = ErrBuf::new();
        // SAFETY: valid pointers for the call; `data` holds four numbers.
        let ok = unsafe {
            gp_change_mark(
                self.raw.as_ptr(),
                number,
                index,
                what,
                rgb.as_ptr(),
                data.as_ptr(),
                text.as_ptr(),
                err.ptr(),
                err.len(),
            )
        };
        if ok != 0 { Ok(()) } else { Err(err.message()) }
    }

    /// Run `work` with the page turned a further `turn` quarters, so that places
    /// given as the owner saw the page land where they were meant.
    pub fn turned(
        &self,
        page: usize,
        turn: u8,
        work: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        if turn.is_multiple_of(4) {
            return work();
        }
        let number = c_int::try_from(page).map_err(|_| "no such page".to_string())?;
        // SAFETY: `raw` is open until drop.
        let was = unsafe { gp_turn_page(self.raw.as_ptr(), number, c_int::from(turn % 4)) };
        if was < 0 {
            return Err("no such page".into());
        }
        let result = work();
        // SAFETY: as above.
        unsafe { gp_set_rotation(self.raw.as_ptr(), number, was) };
        result
    }

    pub fn has_form(&self) -> bool {
        // SAFETY: `raw` is open until drop.
        unsafe { gp_has_form(self.raw.as_ptr()) != 0 }
    }

    pub fn fields(&self, page: usize) -> Vec<Field> {
        let mut out: Listed<Field> = Listed::new();
        if let Ok(number) = c_int::try_from(page) {
            // SAFETY: `out` outlives the call and matches both callbacks' type.
            unsafe {
                gp_fields(
                    self.raw.as_ptr(),
                    number,
                    push_field,
                    push_option,
                    (&raw mut out).cast(),
                )
            };
        }
        out.items
    }

    pub fn fill(&self, page: usize, index: usize, fill: &Fill) -> Result<(), String> {
        let number = c_int::try_from(page).map_err(|_| "no such page".to_string())?;
        let index = c_int::try_from(index).map_err(|_| "no such field".to_string())?;
        let value = match fill {
            Fill::Value(v) => Some(CString::new(v.replace('\0', "")).map_err(|e| e.to_string())?),
            Fill::Press => None,
        };
        let value = value.as_ref().map_or(std::ptr::null(), |v| v.as_ptr());
        let mut err = ErrBuf::new();
        // SAFETY: `value` is null or NUL-terminated and lives through the call.
        let ok = unsafe {
            gp_fill(
                self.raw.as_ptr(),
                number,
                index,
                value,
                err.ptr(),
                err.len(),
            )
        };
        if ok != 0 { Ok(()) } else { Err(err.message()) }
    }
}

/// What the tests look at and the window does not.
#[cfg(test)]
impl Document {
    pub fn save_readable(&self, path: &Path) -> Result<(), String> {
        let path = c_path(path)?;
        // SAFETY: `raw` is open and the string is NUL-terminated.
        let ok = unsafe { gp_save_readable(self.raw.as_ptr(), path.as_ptr()) };
        if ok != 0 {
            Ok(())
        } else {
            Err("not saved".into())
        }
    }

    pub fn entry_len(&self, path: &str) -> usize {
        let path = CString::new(path).expect("path");
        // SAFETY: `raw` is open and the string is NUL-terminated.
        unsafe { gp_entry(self.raw.as_ptr(), path.as_ptr()) as usize }
    }

    pub fn has_entry(&self, path: &str) -> bool {
        self.entry_len(path) > 0
    }

    pub fn page_label(&self, page: usize) -> String {
        let mut out = Selection::default();
        // SAFETY: `out` outlives the call and matches the callback's type.
        unsafe {
            gp_page_label(
                self.raw.as_ptr(),
                page as c_int,
                set_text,
                (&raw mut out).cast(),
            )
        };
        out.text
    }
}

fn c_path(path: &Path) -> Result<CString, String> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| "bad path".to_string())
}

/// Page edits change the copy in memory; `save` writes it out.
impl Document {
    /// Add every page of another PDF to the end. Returns how many.
    pub fn append(&self, path: &Path) -> Result<usize, String> {
        self.append_from(path, None)
    }

    /// `append`, reading `bytes` in place of the file if given.
    pub fn append_from(&self, path: &Path, bytes: Option<&[u8]>) -> Result<usize, String> {
        let path = c_path(path)?;
        let (data, len) = bytes.map_or((std::ptr::null(), 0), |b| (b.as_ptr(), b.len()));
        let mut err = ErrBuf::new();
        // SAFETY: valid NUL-terminated path and error buffer; `data` is null or
        // `len` bytes long.
        let n = unsafe {
            gp_append(
                self.raw.as_ptr(),
                path.as_ptr(),
                data,
                len,
                err.ptr(),
                err.len(),
            )
        };
        usize::try_from(n).map_err(|_| err.message())
    }

    /// Find and repair any damage before the first edit: done later, it would
    /// undo the edits.
    pub fn ready(&self) -> Result<(), String> {
        let mut err = ErrBuf::new();
        // SAFETY: `raw` is open and the error buffer is valid.
        let ok = unsafe { gp_ready(self.raw.as_ptr(), err.ptr(), err.len()) };
        if ok != 0 { Ok(()) } else { Err(err.message()) }
    }

    /// Keep the listed pages, in that order, each with its quarter turns.
    pub fn arrange(&self, order: &[(usize, u8)]) -> Result<(), String> {
        let count = self.page_count()?;
        if order.is_empty() || order.iter().any(|&(page, _)| page >= count) {
            return Err("no such page".into());
        }
        let pages: Vec<c_int> = order.iter().map(|&(page, _)| page as c_int).collect();
        let turns: Vec<u8> = order.iter().map(|&(_, turn)| turn % 4).collect();
        let mut err = ErrBuf::new();
        // SAFETY: both arrays hold `pages.len()` entries.
        let ok = unsafe {
            gp_arrange(
                self.raw.as_ptr(),
                pages.as_ptr(),
                turns.as_ptr(),
                pages.len() as c_int,
                err.ptr(),
                err.len(),
            )
        };
        if ok != 0 { Ok(()) } else { Err(err.message()) }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let path = c_path(path)?;
        let mut err = ErrBuf::new();
        // SAFETY: valid NUL-terminated path and error buffer.
        let ok = unsafe { gp_save(self.raw.as_ptr(), path.as_ptr(), err.ptr(), err.len()) };
        if ok != 0 { Ok(()) } else { Err(err.message()) }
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
    fn finds_selects_and_links_text() {
        let file = testpdf::write_rich("rich");
        let doc = Document::open(&file.0).unwrap();
        let hits = doc.search(0, "ghost");
        assert_eq!(hits.len(), 1);
        let hit = hits[0];
        let middle = (hit.y0 + hit.y1) / 2.0;
        let chosen = doc.select(0, (hit.x0, middle), (hit.x1, middle));
        assert_eq!(chosen.text, "Ghost");
        assert!(!chosen.rects.is_empty());
        assert!(doc.search(1, "ghost").is_empty());
        let links = doc.links(0);
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].target, Target::Page(1));
        assert_eq!(links[1].target, Target::Uri("https://example.org/".into()));
        assert!(links[0].rect.contains(15.0, 85.0), "{:?}", links[0].rect);
        let outline = doc.outline();
        assert_eq!(
            outline,
            vec![Heading {
                depth: 0,
                title: "Second".into(),
                page: Some(1)
            }]
        );
    }

    #[test]
    fn html_is_laid_out_on_a4() {
        let file = testpdf::Temp(
            std::env::temp_dir().join(format!("ghostpdf-html-{}.html", std::process::id())),
        );
        std::fs::write(&file.0, "<html><body><h1>Plain page</h1></body></html>").unwrap();
        let doc = Document::open(&file.0).unwrap();
        assert_eq!(doc.page_size(0).unwrap(), (595.0, 842.0));
        assert_eq!(doc.search(0, "plain").len(), 1);
    }

    #[test]
    fn a_file_that_multiplies_its_text_is_held_in_bounds() {
        let file = testpdf::write_shared_text("shared", 300);
        // 300 headings sharing 1 MB: more than this document is allowed.
        let small = Document::open_within(&file.0, None, 64 << 20).unwrap();
        assert!(small.outline().is_empty());
        assert_eq!(small.page_count().unwrap(), 1);
        small.render(0, 1.0).unwrap();
        let doc = Document::open(&file.0).unwrap();
        let outline = doc.outline();
        assert_eq!(outline.len(), 300);
        assert_eq!(outline[0].title.len(), TITLE_CHARS);
        let marks = doc.marks(0);
        assert_eq!(marks.len(), 300);
        assert_eq!(marks[0].text.len(), 1 << 20);
        let copied: usize = marks.iter().map(|m| m.text.len()).sum();
        assert!(copied <= TEXT_BUDGET, "{copied}");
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
