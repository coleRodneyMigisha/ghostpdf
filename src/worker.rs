//! One thread per open document. MuPDF work never runs on the interface thread.
//! Renders are a replaceable wish list, so scrolling past a page drops it.

use crate::dark;
use crate::edit::{self, Plan, Stamp};
use crate::engine::{Bitmap, Document, Heading, Link, Rect, Selection};
use crate::marks::{Field, Seen};
use crate::theme::Rgb;
use std::path::PathBuf;
use std::sync::mpsc;

/// The most text listed for a whole document's marks or form fields.
const LISTED_TEXT: usize = 32 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Job {
    /// Rises when marks change, so old pictures of a page are replaced.
    pub rev: u32,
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
    Marks(usize),
    /// Every mark in the document.
    AllMarks,
    /// Every form field in the document.
    Fields,
    /// Show the file with this plan applied. Answered with `Opened`.
    Edit(Plan),
    /// Write the file with `plan` applied to `to`. With `expect`, only if the
    /// file there is still the one that was read.
    Save {
        plan: Plan,
        to: PathBuf,
        expect: Option<Stamp>,
    },
}

pub enum Reply {
    NeedPassword {
        wrong: bool,
    },
    Opened {
        sizes: Vec<(f32, f32)>,
        outline: Vec<Heading>,
        form: bool,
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
    Marks {
        page: usize,
        marks: Vec<Seen>,
    },
    AllMarks(Vec<(usize, Seen)>),
    Fields(Vec<(usize, Field)>),
    /// An edit could not be applied; the view is unchanged.
    EditFailed(String),
    Saved {
        to: PathBuf,
        pages: usize,
        result: Result<(), String>,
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
    let mut password = None;
    // Edits start from the file as it was opened, whatever happens to it since.
    let mut sources = edit::Sources::default();
    sources.hold(&path);
    let mut doc = match Document::open(&path) {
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
                Ok(Request::Password(p)) if doc.authenticate(&p) => {
                    password = Some(p);
                    break;
                }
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
    if !send(opened(&doc, count)) {
        return;
    }
    let mut count = count;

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
                Request::Marks(page) => send(Reply::Marks {
                    page,
                    marks: doc.marks(page),
                }),
                Request::Fields => {
                    let all =
                        (0..count).flat_map(|p| doc.fields(p).into_iter().map(move |f| (p, f)));
                    let mut spent = 0;
                    let all = all.take_while(|(_, f)| {
                        spent += f.value.len() + f.options.iter().map(String::len).sum::<usize>();
                        spent <= LISTED_TEXT
                    });
                    send(Reply::Fields(all.take(5000).collect()))
                }
                Request::AllMarks => {
                    let all = (0..count)
                        .filter(|&p| doc.has_marks(p))
                        .flat_map(|p| doc.marks(p).into_iter().map(move |m| (p, m)));
                    let mut spent = 0;
                    let all = all.take_while(|(_, m)| {
                        spent += m.text.len() + m.excerpt.len();
                        spent <= LISTED_TEXT
                    });
                    send(Reply::AllMarks(all.take(5000).collect()))
                }
                Request::Edit(plan) => {
                    match edit::build_from(&mut sources, &path, password.as_deref(), &plan) {
                        Ok(edited) => {
                            doc = edited;
                            count = plan.pages.len();
                            wanted.clear();
                            search = None;
                            send(opened(&doc, count))
                        }
                        Err(e) => send(Reply::EditFailed(e)),
                    }
                }
                Request::Save { plan, to, expect } => {
                    let result = if expect.is_some() && edit::stamp(&to) != expect {
                        Err("the file changed on disk; use Ctrl+Shift+S to save elsewhere".into())
                    } else {
                        edit::build_from(&mut sources, &path, password.as_deref(), &plan)
                            .and_then(|d| edit::save(&d, &to))
                    };
                    // The saved file is now what further edits start from.
                    if result.is_ok() && to == path {
                        sources = edit::Sources::default();
                        sources.hold(&path);
                    }
                    let pages = plan.pages.len();
                    send(Reply::Saved { to, pages, result })
                }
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

fn opened(doc: &Document, count: usize) -> Reply {
    // A damaged page keeps its place at A4 size and reports itself when drawn.
    let sizes = (0..count)
        .map(|i| doc.page_size(i).unwrap_or((595.0, 842.0)))
        .collect();
    Reply::Opened {
        sizes,
        outline: doc.outline(),
        form: doc.has_form(),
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
            rev: 0,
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
    fn edits_the_view_and_saves_only_an_unchanged_file() {
        let file = testpdf::write("worker-edit", &[(100.0, 100.0), (200.0, 100.0)]);
        let read = edit::stamp(&file.0);
        let (handle, rx) = spawn(file.0.clone());
        assert!(matches!(next(&rx), Reply::Opened { sizes, .. } if sizes.len() == 2));
        let plan = Plan::unchanged(2).remove(&[0]).unwrap();
        handle.send(Request::Edit(plan.clone()));
        assert!(matches!(next(&rx), Reply::Opened { sizes, .. } if sizes == [(200.0, 100.0)]));

        std::fs::write(&file.0, "someone else was here").unwrap();
        let to = file.0.clone();
        handle.send(Request::Save {
            plan,
            to,
            expect: read,
        });
        assert!(matches!(next(&rx), Reply::Saved { result: Err(_), .. }));
        assert_eq!(std::fs::read(&file.0).unwrap(), b"someone else was here");
    }

    #[test]
    fn saving_elsewhere_keeps_your_version_when_the_file_changes_or_goes() {
        let words = |p: &std::path::Path| {
            let d = Document::open(p).unwrap();
            (d.page_count().unwrap(), d.page_size(0).unwrap())
        };
        for case in ["replaced", "deleted"] {
            let name = format!("worker-{case}");
            let file = testpdf::write(&name, &[(100.0, 100.0), (200.0, 100.0)]);
            let (handle, rx) = spawn(file.0.clone());
            next(&rx);
            let plan = Plan::unchanged(2).remove(&[0]).unwrap();
            handle.send(Request::Edit(plan.clone()));
            next(&rx);
            std::fs::remove_file(&file.0).unwrap();
            let other = testpdf::write("worker-other", &[(10.0, 10.0), (30.0, 10.0), (9.0, 9.0)]);
            if case == "replaced" {
                std::fs::rename(&other.0, &file.0).unwrap();
            }
            let out = testpdf::temp(&format!("{name}-out"));
            handle.send(Request::Save {
                plan,
                to: out.0.clone(),
                expect: None,
            });
            match next(&rx) {
                Reply::Saved { result, .. } => assert_eq!(result, Ok(()), "{case}"),
                _ => panic!("expected a save"),
            }
            assert_eq!(words(&out.0), (1, (200.0, 100.0)), "{case}");
        }
    }

    #[test]
    fn a_bad_file_reports_why() {
        let (_handle, rx) = spawn("/nonexistent.pdf".into());
        assert!(matches!(next(&rx), Reply::Failed(m) if !m.is_empty()));
    }
}
