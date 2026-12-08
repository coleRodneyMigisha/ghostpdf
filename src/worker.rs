//! One thread per open document. MuPDF work never runs on the interface thread.
//! Renders are a replaceable wish list, so scrolling past a page drops it.

use crate::dark;
use crate::engine::{Bitmap, Document, Heading, Link, Rect, Selection, pixel_size};
use crate::theme::Rgb;
use std::path::PathBuf;
use std::sync::mpsc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Job {
    pub page: usize,
    /// Width of the bitmap in device pixels.
    pub width: u32,
    /// Paper and ink for a darkened page.
    pub dark: Option<(Rgb, Rgb)>,
}

impl Job {
    /// Pixels per point for a page `page_width` points wide.
    fn scale(&self, page_width: f32) -> f32 {
        self.width as f32 / page_width.max(1.0)
    }

    /// The memory its bitmap will take, for a page of this size in points.
    pub fn bytes(&self, (w, h): (f32, f32)) -> usize {
        let (width, height, _) = pixel_size(w, h, self.scale(w));
        width as usize * height as usize * 4
    }
}

pub enum Request {
    Password(String),
    /// Most wanted first. Replaces the previous list.
    Render(Vec<Job>),
    /// Search every page, starting at `from`. An empty needle stops a search.
    Search {
        id: u64,
        needle: String,
        from: usize,
    },
    Select {
        id: u64,
        page: usize,
        a: (f32, f32),
        b: (f32, f32),
    },
    Links(usize),
}

pub enum Reply {
    NeedPassword {
        wrong: bool,
    },
    Opened {
        sizes: Vec<(f32, f32)>,
        outline: Vec<Heading>,
    },
    Failed(String),
    Rendered {
        job: Job,
        bitmap: Result<Bitmap, String>,
    },
    Found {
        id: u64,
        page: usize,
        rects: Vec<Rect>,
        left: usize,
    },
    Selected {
        id: u64,
        page: usize,
        selection: Selection,
    },
    Links {
        page: usize,
        links: Vec<Link>,
    },
}

pub struct Handle {
    tx: mpsc::Sender<Request>,
}

impl Handle {
    pub fn send(&self, request: Request) {
        // The thread only ends early after reporting why.
        let _ = self.tx.send(request);
    }
}

/// Open `path` on a new thread. The thread ends when the handle is dropped.
pub fn spawn(path: PathBuf) -> (Handle, async_channel::Receiver<Reply>) {
    let (tx, requests) = mpsc::channel();
    let (replies, rx) = async_channel::unbounded();
    let failed = replies.clone();
    let started = std::thread::Builder::new()
        .name("ghostpdf-render".into())
        .spawn(move || run(path, &requests, &replies));
    if let Err(e) = started {
        let _ = failed.send_blocking(Reply::Failed(e.to_string()));
    }
    (Handle { tx }, rx)
}

struct Search {
    id: u64,
    needle: String,
    next: usize,
    left: usize,
}

fn run(path: PathBuf, requests: &mpsc::Receiver<Request>, replies: &async_channel::Sender<Reply>) {
    let send = |r| replies.send_blocking(r).is_ok();
    let doc = match Document::open(&path) {
        Ok(doc) => doc,
        Err(e) => {
            send(Reply::Failed(e));
            return;
        }
    };
    if doc.needs_password() {
        send(Reply::NeedPassword { wrong: false });
        loop {
            match requests.recv() {
                Ok(Request::Password(p)) if doc.authenticate(&p) => break,
                Ok(Request::Password(_)) => {
                    send(Reply::NeedPassword { wrong: true });
                }
                Ok(_) => {}
                Err(_) => return,
            }
        }
    }
    let count = match doc.page_count() {
        Ok(n) if n > 0 => n,
        Ok(_) => {
            send(Reply::Failed("the file has no pages".into()));
            return;
        }
        Err(e) => {
            send(Reply::Failed(e));
            return;
        }
    };
    // A damaged page keeps its place at A4 size and reports itself when drawn.
    let sizes = (0..count)
        .map(|i| doc.page_size(i).unwrap_or((595.0, 842.0)))
        .collect();
    if !send(Reply::Opened {
        sizes,
        outline: doc.outline(),
    }) {
        return;
    }

    let mut wanted: Vec<Job> = Vec::new();
    let mut search: Option<Search> = None;
    loop {
        let idle = wanted.is_empty() && search.is_none();
        let mut next = if idle {
            match requests.recv() {
                Ok(r) => Some(r),
                Err(_) => return,
            }
        } else {
            None
        };
        loop {
            let request = match next.take() {
                Some(r) => r,
                None => match requests.try_recv() {
                    Ok(r) => r,
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => return,
                },
            };
            let alive = match request {
                Request::Password(_) => true,
                Request::Render(jobs) => {
                    wanted = jobs;
                    true
                }
                Request::Search { id, needle, from } => {
                    search = (!needle.is_empty()).then(|| Search {
                        id,
                        needle,
                        next: from.min(count - 1),
                        left: count,
                    });
                    true
                }
                Request::Select { id, page, a, b } => send(Reply::Selected {
                    id,
                    page,
                    selection: doc.select(page, a, b),
                }),
                Request::Links(page) => send(Reply::Links {
                    page,
                    links: doc.links(page),
                }),
            };
            if !alive {
                return;
            }
        }
        // One piece of slow work, then look at the requests again.
        if !wanted.is_empty() {
            let job = wanted.remove(0);
            if !send(Reply::Rendered {
                job,
                bitmap: render(&doc, job),
            }) {
                return;
            }
        } else if let Some(s) = &mut search {
            let page = s.next;
            let rects = doc.search(page, &s.needle);
            s.next = (page + 1) % count;
            s.left -= 1;
            let (id, left) = (s.id, s.left);
            if left == 0 {
                search = None;
            }
            // Say something on hits, at the end, and now and then for progress.
            if (!rects.is_empty() || left % 50 == 0)
                && !send(Reply::Found {
                    id,
                    page,
                    rects,
                    left,
                })
            {
                return;
            }
        }
    }
}

fn render(doc: &Document, job: Job) -> Result<Bitmap, String> {
    let (width, _) = doc.page_size(job.page)?;
    let mut bitmap = doc.render(job.page, job.scale(width))?;
    if let Some((paper, ink)) = job.dark {
        dark::darken(&mut bitmap.pixels, paper, ink);
    }
    Ok(bitmap)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testpdf;

    fn next(rx: &async_channel::Receiver<Reply>) -> Reply {
        rx.recv_blocking().expect("reply")
    }

    #[test]
    fn opens_renders_and_searches() {
        let file = testpdf::write_rich("worker");
        let (handle, rx) = spawn(file.0.clone());
        assert!(matches!(next(&rx), Reply::Opened { sizes, .. } if sizes.len() == 2));
        let job = Job {
            page: 0,
            width: 400,
            dark: Some(([0, 0, 0], [255, 255, 255])),
        };
        handle.send(Request::Render(vec![job]));
        match next(&rx) {
            Reply::Rendered { job: got, bitmap } => {
                let bitmap = bitmap.unwrap();
                assert_eq!((got, bitmap.width, bitmap.height), (job, 400, 200));
                assert_eq!(&bitmap.pixels[..4], [0, 0, 0, 255]);
            }
            _ => panic!("expected a bitmap"),
        }
        handle.send(Request::Search {
            id: 7,
            needle: "ghost".into(),
            from: 1,
        });
        let mut hits = Vec::new();
        loop {
            if let Reply::Found {
                id: 7,
                page,
                rects,
                left,
            } = next(&rx)
            {
                if !rects.is_empty() {
                    hits.push(page);
                }
                if left == 0 {
                    break;
                }
            }
        }
        assert_eq!(hits, [0]);
    }

    #[test]
    fn predicts_the_size_of_a_bitmap_exactly() {
        // A short estimate once made the page cache render the same pages for ever.
        let file = testpdf::write("bytes", &[(504.0, 661.464)]);
        let doc = Document::open(&file.0).unwrap();
        let size = doc.page_size(0).unwrap();
        for width in [120, 1593, 2124, 20_000] {
            let job = Job {
                page: 0,
                width,
                dark: None,
            };
            assert_eq!(
                job.bytes(size),
                render(&doc, job).unwrap().pixels.len(),
                "{width}"
            );
        }
    }

    #[test]
    fn a_bad_file_reports_why() {
        let (_handle, rx) = spawn("/nonexistent.pdf".into());
        assert!(matches!(next(&rx), Reply::Failed(m) if !m.is_empty()));
    }
}
