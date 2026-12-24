//! Edits as data: which pages of which files, in what order, turned how far, and
//! what was marked on them. The file on disk is only written on save.

use crate::engine::Document;
use crate::marks::{Change, Fill, Mark, Shape};
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Item {
    /// 0 is the file being edited, `n` is `Plan::merged[n - 1]`.
    pub source: usize,
    pub page: usize,
    /// Quarter turns clockwise, 0 to 3.
    pub turn: u8,
}

/// A new mark on page `page` of source `source`, so it follows that page.
#[derive(Debug, Clone, PartialEq)]
pub struct Added {
    pub source: usize,
    pub page: usize,
    /// How the page was turned when the mark was placed.
    pub turn: u8,
    pub mark: Mark,
}

/// A change to mark number `index` that a source file already had.
#[derive(Debug, Clone, PartialEq)]
pub struct Altered {
    pub source: usize,
    pub page: usize,
    pub index: usize,
    pub turn: u8,
    pub change: Change,
}

/// A change to form field number `index` of a source page.
#[derive(Debug, Clone, PartialEq)]
pub struct Filled {
    pub source: usize,
    pub page: usize,
    pub index: usize,
    pub fill: Fill,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Plan {
    /// Other files merged in, with their page counts.
    pub merged: Vec<(PathBuf, usize)>,
    pub pages: Vec<Item>,
    pub added: Vec<Added>,
    pub altered: Vec<Altered>,
    pub filled: Vec<Filled>,
}

/// Where a mark shown on a page came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// `Plan::added[n]`.
    Added(usize),
    /// Number `n` among the marks the source file had on that page.
    File(usize),
}

impl Plan {
    /// The file as it is.
    pub fn unchanged(count: usize) -> Plan {
        let pages = (0..count)
            .map(|page| Item {
                source: 0,
                page,
                turn: 0,
            })
            .collect();
        Plan {
            pages,
            ..Plan::default()
        }
    }

    /// Are the pages just the file's own, in order and unturned?
    fn same_pages(&self, count: usize) -> bool {
        self.pages == Plan::unchanged(count).pages
    }

    /// Put a new mark on shown page `at`.
    pub fn add(&self, at: usize, mark: Mark) -> Option<Plan> {
        let item = self.pages.get(at)?;
        let mut next = self.clone();
        next.added.push(Added {
            source: item.source,
            page: item.page,
            turn: item.turn,
            mark,
        });
        Some(next)
    }

    /// Type into, choose or press field number `index` of shown page `at`.
    pub fn fill(&self, at: usize, index: usize, fill: Fill) -> Option<Plan> {
        let item = self.pages.get(at)?;
        let mut next = self.clone();
        // A newer value replaces the older; presses add up.
        if matches!(fill, Fill::Value(_)) {
            next.filled.retain(|f| {
                !(f.source == item.source
                    && f.page == item.page
                    && f.index == index
                    && matches!(f.fill, Fill::Value(_)))
            });
        }
        next.filled.push(Filled {
            source: item.source,
            page: item.page,
            index,
            fill,
        });
        Some(next)
    }

    /// The `n`th mark shown on page `at`, which shows `count` marks: those the
    /// file had and still has, then the added ones.
    pub fn origin(&self, at: usize, n: usize, count: usize) -> Option<Origin> {
        let item = self.pages.get(at)?;
        let here = |source, page| source == item.source && page == item.page;
        let added: Vec<usize> = (0..self.added.len())
            .filter(|&i| here(self.added[i].source, self.added[i].page))
            .collect();
        let kept = count.checked_sub(added.len())?;
        if n >= kept {
            return added.get(n - kept).map(|&i| Origin::Added(i));
        }
        let removed: Vec<usize> = self
            .altered
            .iter()
            .filter(|a| here(a.source, a.page) && a.change == Change::Remove)
            .map(|a| a.index)
            .collect();
        (0..)
            .filter(|i| !removed.contains(i))
            .nth(n)
            .map(Origin::File)
    }

    /// Remove or change the mark of that origin on page `at`.
    pub fn alter(&self, at: usize, origin: Origin, change: Change) -> Option<Plan> {
        let item = self.pages.get(at)?;
        let mut next = self.clone();
        match origin {
            Origin::Added(i) => match change {
                Change::Remove => {
                    (i < next.added.len()).then(|| next.added.remove(i))?;
                }
                Change::Colour(c) => next.added.get_mut(i)?.mark.colour = c,
                Change::Text(t) => next.added.get_mut(i)?.mark.text = t,
                Change::Bounds(to) => {
                    let added = next.added.get_mut(i)?;
                    match &mut added.mark.shape {
                        Shape::Typed { bounds, .. } | Shape::Picture { bounds, .. } => *bounds = to,
                        _ => return None,
                    }
                    added.turn = item.turn;
                }
                Change::Size(to) => match &mut next.added.get_mut(i)?.mark.shape {
                    Shape::Typed { size, .. } => *size = to,
                    _ => return None,
                },
            },
            Origin::File(index) => {
                // A later change of the same sort replaces the earlier one.
                next.altered.retain(|a| {
                    !(a.source == item.source
                        && a.page == item.page
                        && a.index == index
                        && std::mem::discriminant(&a.change) == std::mem::discriminant(&change))
                });
                next.altered.push(Altered {
                    source: item.source,
                    page: item.page,
                    index,
                    turn: item.turn,
                    change,
                });
            }
        }
        Some(next)
    }

    /// `None` if that would leave no page, or removes nothing.
    pub fn remove(&self, chosen: &[usize]) -> Option<Plan> {
        let mut next = self.clone();
        let mut at = 0;
        next.pages.retain(|_| {
            at += 1;
            !chosen.contains(&(at - 1))
        });
        (!next.pages.is_empty() && next.pages.len() < self.pages.len()).then_some(next)
    }

    pub fn rotate(&self, chosen: &[usize]) -> Plan {
        let mut next = self.clone();
        for (i, item) in next.pages.iter_mut().enumerate() {
            if chosen.contains(&i) {
                item.turn = (item.turn + 1) % 4;
            }
        }
        next
    }

    /// Only the chosen pages, in their present order.
    pub fn only(&self, chosen: &[usize]) -> Plan {
        let mut next = self.clone();
        let mut at = 0;
        next.pages.retain(|_| {
            at += 1;
            chosen.contains(&(at - 1))
        });
        next
    }

    /// Move the chosen pages so they sit before what is now page `before`
    /// (`pages.len()` for the end). Returns the plan and where they landed.
    pub fn move_to(&self, chosen: &[usize], before: usize) -> (Plan, Vec<usize>) {
        let mut moved = Vec::new();
        let mut rest = Vec::new();
        let mut at = 0;
        for (i, &item) in self.pages.iter().enumerate() {
            if chosen.contains(&i) {
                moved.push(item);
            } else {
                rest.push(item);
                if i < before {
                    at += 1;
                }
            }
        }
        let landed = (at..at + moved.len()).collect();
        rest.splice(at..at, moved);
        let next = Plan {
            pages: rest,
            ..self.clone()
        };
        (next, landed)
    }

    /// Insert every page of another file before page `at`.
    pub fn merge(&self, at: usize, path: PathBuf, count: usize) -> Plan {
        let mut next = self.clone();
        next.merged.push((path, count));
        let source = next.merged.len();
        let at = at.min(next.pages.len());
        let new = (0..count).map(|page| Item {
            source,
            page,
            turn: 0,
        });
        next.pages.splice(at..at, new);
        next
    }
}

/// The plans so far, for undo and redo.
#[derive(Debug, Default)]
pub struct History {
    done: Vec<Plan>,
    undone: Vec<Plan>,
}

impl History {
    /// Start again from a file of `count` pages.
    pub fn reset(&mut self, count: usize) {
        self.done = vec![Plan::unchanged(count)];
        self.undone.clear();
    }

    pub fn clear(&mut self) {
        self.done.clear();
        self.undone.clear();
    }

    pub fn current(&self) -> Option<&Plan> {
        self.done.last()
    }

    pub fn dirty(&self) -> bool {
        self.done.last() != self.done.first()
    }

    pub fn push(&mut self, plan: Plan) {
        if self.current() != Some(&plan) {
            self.done.push(plan);
            self.undone.clear();
        }
    }

    pub fn undo(&mut self) -> Option<&Plan> {
        if self.done.len() < 2 {
            return None;
        }
        self.undone.extend(self.done.pop());
        self.current()
    }

    pub fn redo(&mut self) -> Option<&Plan> {
        let plan = self.undone.pop()?;
        self.done.push(plan);
        self.current()
    }
}

/// Above this a file is not copied into memory, but read again for each edit.
const KEEP_LIMIT: u64 = 512 << 20;

/// The files the edits start from, as they were when first taken. Another
/// program replacing, rewriting or deleting one afterwards cannot change what
/// the plan's page numbers point at, or stop the edited copy being saved.
#[derive(Default)]
pub struct Sources(HashMap<PathBuf, Source>);

struct Source {
    file: File,
    stamp: Stamp,
    bytes: Option<Vec<u8>>,
}

impl Sources {
    /// Keep hold of the file that is at `path` now. Nothing is read yet.
    pub fn hold(&mut self, path: &Path) {
        // Opening a pipe would wait for a writer.
        if self.0.contains_key(path) || !std::fs::metadata(path).is_ok_and(|m| m.is_file()) {
            return;
        }
        if let (Ok(file), Some(stamp)) = (File::open(path), stamp(path)) {
            let source = Source {
                file,
                stamp,
                bytes: None,
            };
            self.0.insert(path.to_path_buf(), source);
        }
    }

    /// The held file's contents, or `None` if it is to be read from `path`.
    fn bytes(&mut self, path: &Path) -> Result<Option<&[u8]>, String> {
        self.hold(path);
        let Some(source) = self.0.get_mut(path) else {
            return Ok(None);
        };
        if source.bytes.is_none() {
            let changed = || format!("{} changed on disk", path.display());
            if source.stamp.length > KEEP_LIMIT {
                return match stamp(path) == Some(source.stamp) {
                    true => Ok(None),
                    false => Err(changed()),
                };
            }
            let mut bytes = Vec::new();
            let file = &mut source.file;
            file.rewind()
                .and_then(|()| file.take(KEEP_LIMIT).read_to_end(&mut bytes))
                .map_err(|e| e.to_string())?;
            // Rewritten where it lies, rather than replaced.
            let meta = source.file.metadata().map_err(|e| e.to_string())?;
            if stamp_of(&meta) != source.stamp {
                return Err(changed());
            }
            source.bytes = Some(bytes);
        }
        Ok(source.bytes.as_deref())
    }
}

/// Open `original` and apply `plan` to the copy in memory.
pub fn build(original: &Path, password: Option<&str>, plan: &Plan) -> Result<Document, String> {
    build_from(&mut Sources::default(), original, password, plan)
}

/// `build`, starting from the files as `sources` first saw them.
pub fn build_from(
    sources: &mut Sources,
    original: &Path,
    password: Option<&str>,
    plan: &Plan,
) -> Result<Document, String> {
    let doc = Document::open_from(original, sources.bytes(original)?)?;
    if doc.needs_password() && !password.is_some_and(|p| doc.authenticate(p)) {
        return Err("the file needs its password".into());
    }
    doc.ready()?;
    // Where each source's pages start once all are appended to the original.
    let mut starts = vec![0];
    let mut total = doc.page_count()?;
    for (path, count) in &plan.merged {
        starts.push(total);
        let added = doc.append_from(path, sources.bytes(path)?)?;
        if added != *count {
            return Err(format!("{} changed since it was merged", path.display()));
        }
        total += added;
    }
    // Marks first, while pages are still numbered as in their files. Changes
    // before removals, and removals from the last, keep the numbers right.
    let mut altered: Vec<&Altered> = plan.altered.iter().collect();
    altered.sort_by_key(|a| (a.change == Change::Remove, std::cmp::Reverse(a.index)));
    for a in altered {
        let page = starts[a.source] + a.page;
        doc.turned(page, a.turn, || doc.change_mark(page, a.index, &a.change))?;
    }
    for a in &plan.added {
        let page = starts[a.source] + a.page;
        doc.turned(page, a.turn, || doc.add_mark(page, &a.mark))?;
    }
    for f in &plan.filled {
        doc.fill(starts[f.source] + f.page, f.index, &f.fill)?;
    }
    // Rearranging drops the file's structure tags, so only when pages changed.
    if plan.merged.is_empty() && plan.same_pages(total) {
        return Ok(doc);
    }
    let order: Vec<(usize, u8)> = plan
        .pages
        .iter()
        .map(|i| (starts[i.source] + i.page, i.turn))
        .collect();
    doc.arrange(&order)?;
    Ok(doc)
}

/// What tells us a file was changed by someone else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    modified: Option<SystemTime>,
    length: u64,
}

pub fn stamp(path: &Path) -> Option<Stamp> {
    Some(stamp_of(&std::fs::metadata(path).ok()?))
}

fn stamp_of(meta: &std::fs::Metadata) -> Stamp {
    Stamp {
        modified: meta.modified().ok(),
        length: meta.len(),
    }
}

/// Write the document beside `path` and then move it into place, so a failure
/// leaves the old file whole.
pub fn save(doc: &Document, path: &Path) -> Result<(), String> {
    let name = path.file_name().ok_or("not a file name")?.to_string_lossy();
    // A name may be 255 bytes at most, this one too.
    let mut keep = name.len().min(200);
    while !name.is_char_boundary(keep) {
        keep -= 1;
    }
    let name = &name[..keep];
    let part = path.with_file_name(format!(".{name}.ghostpdf-{}", std::process::id()));
    let io = |e: io::Error| e.to_string();
    let result = doc.save(&part).and_then(|()| {
        if let Ok(meta) = std::fs::metadata(path) {
            std::fs::set_permissions(&part, meta.permissions()).map_err(io)?;
        }
        std::fs::File::open(&part)
            .and_then(|f| f.sync_all())
            .map_err(io)?;
        std::fs::rename(&part, path).map_err(io)
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testpdf;

    fn pages(plan: &Plan) -> Vec<(usize, usize)> {
        plan.pages.iter().map(|i| (i.source, i.page)).collect()
    }

    #[test]
    fn removes_moves_rotates_and_merges() {
        let p = Plan::unchanged(4);
        assert_eq!(pages(&p.remove(&[0, 2]).unwrap()), [(0, 1), (0, 3)]);
        assert!(p.remove(&[0, 1, 2, 3]).is_none());
        assert!(p.remove(&[9]).is_none());
        let (moved, landed) = p.move_to(&[0, 1], 4);
        assert_eq!(pages(&moved), [(0, 2), (0, 3), (0, 0), (0, 1)]);
        assert_eq!(landed, [2, 3]);
        let (moved, landed) = p.move_to(&[3], 1);
        assert_eq!(pages(&moved), [(0, 0), (0, 3), (0, 1), (0, 2)]);
        assert_eq!(landed, [1]);
        let turned = (0..4).fold(p.clone(), |p, _| p.rotate(&[1]));
        assert_eq!(turned, p);
        let merged = p.merge(1, "b.pdf".into(), 2);
        assert_eq!(pages(&merged)[..4], [(0, 0), (1, 0), (1, 1), (0, 1)]);
        assert_eq!(pages(&merged.only(&[0, 2])), [(0, 0), (1, 1)]);
    }

    #[test]
    fn finds_where_a_shown_mark_came_from() {
        let mark = |c| Mark {
            shape: crate::marks::Shape::Note(1.0, 1.0),
            colour: [c, 0, 0],
            text: String::new(),
        };
        // The file had three marks on page 1; remove the first and add one.
        let p = Plan::unchanged(2);
        let p = p.alter(1, Origin::File(0), Change::Remove).unwrap();
        let p = p.add(1, mark(1)).unwrap();
        assert_eq!(p.origin(1, 0, 3), Some(Origin::File(1)));
        assert_eq!(p.origin(1, 1, 3), Some(Origin::File(2)));
        assert_eq!(p.origin(1, 2, 3), Some(Origin::Added(0)));
        assert_eq!(p.origin(0, 0, 1), Some(Origin::File(0)));
        let p = p
            .alter(1, Origin::Added(0), Change::Colour([9, 9, 9]))
            .unwrap();
        assert_eq!(p.added[0].mark.colour, [9, 9, 9]);
        let p = p.alter(1, Origin::Added(0), Change::Remove).unwrap();
        assert!(p.added.is_empty());
        let p = p
            .alter(1, Origin::File(1), Change::Text("a".into()))
            .unwrap();
        let p = p
            .alter(1, Origin::File(1), Change::Text("b".into()))
            .unwrap();
        assert_eq!(p.altered.len(), 2);
    }

    #[test]
    fn marks_are_saved_and_follow_their_page() {
        use crate::marks::{COLOURS, Kind, Shape};
        let file = testpdf::write_rich("edit-marks");
        let doc = Document::open(&file.0).unwrap();
        let word = doc.search(0, "ghost");
        assert!(doc.marks(0).is_empty());
        let highlight = Mark {
            shape: Shape::Text(Kind::Highlight, word.clone()),
            colour: COLOURS[1],
            text: "why".into(),
        };
        let note = Mark {
            shape: Shape::Note(150.0, 20.0),
            colour: COLOURS[0],
            text: "remember é".into(),
        };
        let ink = Mark {
            shape: Shape::Stroke(vec![(10.0, 10.0), (40.0, 30.0), (60.0, 10.0)]),
            colour: COLOURS[2],
            text: String::new(),
        };
        let mut plan = Plan::unchanged(2);
        for m in [highlight, note, ink] {
            plan = plan.add(0, m).unwrap();
        }
        // Then swap the pages: the marks go with theirs.
        let (plan, _) = plan.move_to(&[1], 0);
        let out = testpdf::temp("edit-marks-out");
        save(&build(&file.0, None, &plan).unwrap(), &out.0).unwrap();

        let saved = Document::open(&out.0).unwrap();
        assert!(saved.marks(0).is_empty());
        let seen = saved.marks(1);
        let kinds: Vec<Kind> = seen.iter().map(|s| s.kind).collect();
        assert_eq!(kinds, [Kind::Highlight, Kind::Note, Kind::Drawing]);
        assert_eq!(seen[0].colour, COLOURS[1]);
        assert_eq!(seen[0].excerpt, "Ghost");
        assert_eq!(seen[0].text, "why");
        assert_eq!(seen[1].text, "remember é");
        assert!((seen[0].boxes[0].x0 - word[0].x0).abs() < 1.0);
        assert!(seen[1].bounds.contains(151.0, 21.0), "{:?}", seen[1].bounds);

        // Change and remove marks that are now the file's own.
        let plan = Plan::unchanged(2)
            .alter(1, Origin::File(0), Change::Remove)
            .unwrap()
            .alter(1, Origin::File(2), Change::Colour(COLOURS[3]))
            .unwrap()
            .alter(1, Origin::File(1), Change::Text("new".into()))
            .unwrap();
        let after = build(&out.0, None, &plan).unwrap().marks(1);
        assert_eq!(after.len(), 2);
        assert_eq!((after[0].kind, after[0].text.as_str()), (Kind::Note, "new"));
        assert_eq!(
            (after[1].kind, after[1].colour),
            (Kind::Drawing, COLOURS[3])
        );
    }

    #[test]
    fn undo_and_redo() {
        let mut h = History::default();
        h.reset(3);
        assert!(!h.dirty() && h.undo().is_none() && h.redo().is_none());
        let less = h.current().unwrap().remove(&[0]).unwrap();
        h.push(less.clone());
        assert!(h.dirty());
        assert_eq!(h.undo(), Some(&Plan::unchanged(3)));
        assert!(!h.dirty());
        assert_eq!(h.redo(), Some(&less));
    }

    #[test]
    fn builds_and_saves_a_merged_and_trimmed_file() {
        let first = testpdf::write("edit-a", &[(100.0, 200.0), (110.0, 200.0), (120.0, 200.0)]);
        let second = testpdf::write_rich("edit-b");
        // Drop page 1, merge the other file at the front, turn the last page.
        let plan = Plan::unchanged(3)
            .remove(&[0])
            .unwrap()
            .merge(0, second.0.clone(), 2)
            .rotate(&[3]);
        let doc = build(&first.0, None, &plan).unwrap();
        let out = testpdf::temp("edit-out");
        std::fs::write(&out.0, "old contents").unwrap();
        let before = stamp(&out.0);
        save(&doc, &out.0).unwrap();
        assert_ne!(stamp(&out.0), before);

        let saved = Document::open(&out.0).unwrap();
        assert_eq!(saved.page_count().unwrap(), 4);
        let sizes: Vec<_> = (0..4).map(|i| saved.page_size(i).unwrap()).collect();
        assert_eq!(
            sizes,
            [
                (200.0, 100.0),
                (200.0, 100.0),
                (110.0, 200.0),
                (200.0, 120.0)
            ]
        );
        assert_eq!(saved.search(0, "ghost").len(), 1);
        // The originals are untouched.
        assert_eq!(Document::open(&first.0).unwrap().page_count().unwrap(), 3);
    }

    #[test]
    fn fills_a_form_and_keeps_the_values() {
        use crate::marks::FieldKind;
        let file = testpdf::write_form("edit-form");
        let doc = Document::open(&file.0).unwrap();
        assert!(doc.has_form());
        let fields = doc.fields(0);
        let kinds: Vec<_> = fields.iter().map(|f| f.kind).collect();
        assert_eq!(
            kinds,
            [FieldKind::Text, FieldKind::Toggle, FieldKind::Choice]
        );
        assert_eq!(fields[2].options, ["Gulu", "Kampala"]);
        let plan = Plan::unchanged(1)
            .fill(0, 0, Fill::Value("typo".into()))
            .and_then(|p| p.fill(0, 0, Fill::Value("Amina é".into())))
            .and_then(|p| p.fill(0, 1, Fill::Press))
            .and_then(|p| p.fill(0, 2, Fill::Value("Kampala".into())))
            .unwrap();
        assert_eq!(plan.filled.len(), 3);
        let out = testpdf::temp("edit-form-out");
        save(&build(&file.0, None, &plan).unwrap(), &out.0).unwrap();
        let after = Document::open(&out.0).unwrap().fields(0);
        assert_eq!(after[0].value, "Amina é");
        assert_ne!(after[1].value, "Off");
        assert_eq!(after[2].value, "Kampala");
    }

    /// The share of dark pixels in a region given in points.
    fn ink(doc: &Document, area: (f32, f32, f32, f32)) -> f32 {
        let bitmap = doc.render(0, 1.0).unwrap();
        let (mut dark, mut all) = (0, 0);
        for y in area.1 as u32..area.3 as u32 {
            for x in area.0 as u32..area.2 as u32 {
                let at = ((y * bitmap.width + x) * 4) as usize;
                all += 1;
                dark += i32::from(bitmap.pixels[at + 1] < 100);
            }
        }
        dark as f32 / all.max(1) as f32
    }

    #[test]
    fn a_signature_is_upright_on_a_turned_page_and_survives_a_move() {
        use crate::engine::Rect;
        use crate::marks::Kind;
        // A picture whose left half is black and right half clear.
        let png = testpdf::half_black_png();
        let file = testpdf::write("edit-sign", &[(200.0, 300.0)]);
        // Turn the page on its side, then sign it.
        let turned = Plan::unchanged(1).rotate(&[0]);
        let bounds = Rect {
            x0: 100.0,
            y0: 50.0,
            x1: 180.0,
            y1: 90.0,
        };
        let mark = Mark {
            shape: Shape::Picture {
                bounds,
                png: png.into(),
            },
            colour: [0; 3],
            text: String::new(),
        };
        let plan = turned.add(0, mark).unwrap();
        let out = testpdf::temp("edit-sign-out");
        save(&build(&file.0, None, &plan).unwrap(), &out.0).unwrap();
        let saved = Document::open(&out.0).unwrap();
        assert_eq!(saved.page_size(0).unwrap(), (300.0, 200.0));
        assert!(
            ink(&saved, (104.0, 55.0, 135.0, 85.0)) > 0.9,
            "left half is black"
        );
        assert!(
            ink(&saved, (145.0, 55.0, 176.0, 85.0)) < 0.1,
            "right half is clear"
        );
        let seen = saved.marks(0);
        assert_eq!(seen[0].kind, Kind::Signature);

        // Moving the saved signature keeps the picture.
        let to = Rect {
            x0: 20.0,
            y0: 120.0,
            x1: 100.0,
            y1: 160.0,
        };
        let plan = Plan::unchanged(1)
            .alter(0, Origin::File(0), Change::Bounds(to))
            .unwrap();
        let moved = build(&out.0, None, &plan).unwrap();
        assert!(ink(&moved, (24.0, 125.0, 55.0, 155.0)) > 0.9);
        assert!(ink(&moved, (65.0, 125.0, 96.0, 155.0)) < 0.1);
        assert!(
            ink(&moved, (104.0, 55.0, 135.0, 85.0)) < 0.1,
            "gone from the old place"
        );
    }

    #[test]
    fn a_text_box_shows_its_words() {
        use crate::engine::Rect;
        use crate::marks::{INKS, Kind};
        let file = testpdf::write("edit-box", &[(300.0, 200.0)]);
        let mark = Mark {
            shape: Shape::Typed {
                bounds: Rect {
                    x0: 40.0,
                    y0: 40.0,
                    x1: 200.0,
                    y1: 70.0,
                },
                size: 18.0,
            },
            colour: INKS[0],
            text: "Signed in Gulu".into(),
        };
        let plan = Plan::unchanged(1).add(0, mark).unwrap();
        let out = testpdf::temp("edit-box-out");
        save(&build(&file.0, None, &plan).unwrap(), &out.0).unwrap();
        let saved = Document::open(&out.0).unwrap();
        assert!(ink(&saved, (40.0, 40.0, 200.0, 70.0)) > 0.03);
        let seen = saved.marks(0);
        assert_eq!((seen[0].kind, seen[0].size), (Kind::TextBox, 18.0));
        assert_eq!(seen[0].text, "Signed in Gulu");
        let plan = Plan::unchanged(1)
            .alter(0, Origin::File(0), Change::Size(30.0))
            .unwrap();
        assert_eq!(build(&out.0, None, &plan).unwrap().marks(0)[0].size, 30.0);
    }

    #[test]
    fn a_text_box_reads_across_a_turned_page() {
        use crate::engine::Rect;
        use crate::marks::INKS;
        let file = testpdf::write("edit-box-turned", &[(200.0, 300.0)]);
        let mark = Mark {
            shape: Shape::Typed {
                bounds: Rect {
                    x0: 40.0,
                    y0: 40.0,
                    x1: 240.0,
                    y1: 70.0,
                },
                size: 18.0,
            },
            colour: INKS[0],
            text: "MMMMMMMMMMMM".into(),
        };
        let plan = Plan::unchanged(1).rotate(&[0]).add(0, mark).unwrap();
        let out = testpdf::temp("edit-box-turned-out");
        save(&build(&file.0, None, &plan).unwrap(), &out.0).unwrap();
        let saved = Document::open(&out.0).unwrap();
        // Upright, the letters run the length of the box, not down one end.
        for third in [(45.0, 42.0, 90.0, 66.0), (150.0, 42.0, 200.0, 66.0)] {
            assert!(ink(&saved, third) > 0.1, "{third:?}");
        }
    }

    #[test]
    fn a_merged_file_keeps_its_marks() {
        use crate::marks::{COLOURS, Kind, Shape};
        let other = testpdf::write("edit-marked", &[(200.0, 100.0)]);
        let note = Mark {
            shape: Shape::Note(20.0, 20.0),
            colour: COLOURS[0],
            text: "from the other file".into(),
        };
        let marked = Plan::unchanged(1).add(0, note).unwrap();
        let source = testpdf::temp("edit-marked-saved");
        save(&build(&other.0, None, &marked).unwrap(), &source.0).unwrap();

        let base = testpdf::write("edit-base", &[(100.0, 100.0)]);
        let plan = Plan::unchanged(1).merge(1, source.0.clone(), 1);
        let out = testpdf::temp("edit-merged-marks");
        save(&build(&base.0, None, &plan).unwrap(), &out.0).unwrap();
        let seen = Document::open(&out.0).unwrap().marks(1);
        assert_eq!(seen.len(), 1);
        assert_eq!(
            (seen[0].kind, seen[0].text.as_str()),
            (Kind::Note, "from the other file")
        );
        // And the copied mark can be changed before saving.
        let removed = plan.alter(1, Origin::File(0), Change::Remove).unwrap();
        assert!(build(&base.0, None, &removed).unwrap().marks(1).is_empty());
    }

    #[test]
    fn the_outline_follows_a_moved_page() {
        let file = testpdf::write_rich("edit-outline");
        let (swapped, _) = Plan::unchanged(2).move_to(&[1], 0);
        let doc = build(&file.0, None, &swapped).unwrap();
        assert_eq!(doc.outline()[0].page, Some(0));
    }

    #[test]
    fn a_file_with_a_very_long_name_can_be_saved() {
        let file = testpdf::write("edit-long", &[(10.0, 10.0)]);
        // 251 bytes of two-byte letters.
        let long = testpdf::Temp(file.0.with_file_name(format!("{}.pdf", "é".repeat(123))));
        std::fs::copy(&file.0, &long.0).unwrap();
        save(&Document::open(&long.0).unwrap(), &long.0).unwrap();
        assert!(Document::open(&long.0).is_ok());
    }

    #[test]
    fn damaged_forms_and_rotations_are_survived() {
        // A field that is its own child, and a turn at the end of the integers.
        let file = testpdf::write_damaged_form("edit-cycle");
        let less = Plan::unchanged(2).remove(&[1]).unwrap();
        let why = build(&file.0, None, &less).err();
        assert_eq!(why.as_deref(), Some("the file's form is damaged"));
        let filled = Plan::unchanged(2)
            .fill(0, 0, Fill::Value("x".into()))
            .unwrap();
        let why = build(&file.0, None, &filled).err();
        assert_eq!(why.as_deref(), Some("the file's form is damaged"));
        let both = Plan::unchanged(1).rotate(&[0]);
        // Parents that go round, on a widget the form does not even list.
        let round = testpdf::write_looped_parents("edit-parents");
        let why = build(&round.0, None, &less).err();
        assert_eq!(why.as_deref(), Some("the file's form is damaged"));
        let plain = testpdf::write_turned("edit-turned", i32::MAX);
        let doc = build(&plain.0, None, &both).unwrap();
        assert!(doc.arrange(&[(0, 1)]).is_ok());
    }

    #[test]
    fn page_edits_keep_the_form_labels_and_attachments() {
        let file = testpdf::write_catalogued("edit-catalogue");
        // Page 3 to the front, page 2 removed.
        let (plan, _) = Plan::unchanged(3).remove(&[1]).unwrap().move_to(&[1], 0);
        let out = testpdf::temp("edit-catalogue-out");
        save(&build(&file.0, None, &plan).unwrap(), &out.0).unwrap();
        let saved = Document::open(&out.0).unwrap();
        assert!(saved.has_form());
        assert_eq!(saved.fields(1)[0].value, "stays");
        // The objects of a saved file are compressed: read the catalogue back.
        let has = |what| saved.has_entry(what);
        assert!(has("Root/Lang"));
        assert!(has("Root/Names/EmbeddedFiles"));
        assert_eq!(saved.page_label(0), "1");
        assert_eq!(saved.page_label(1), "i");
        // The removed page's field and value are not kept alive by the form.
        assert_eq!(saved.entry_len("Root/AcroForm/Fields"), 1);
    }

    #[test]
    fn a_removed_note_is_gone_from_the_file() {
        let file = testpdf::write_note_thread("edit-thread");
        let less = Plan::unchanged(1)
            .alter(0, Origin::File(0), Change::Remove)
            .unwrap();
        let out = testpdf::temp("edit-thread-out");
        save(&build(&file.0, None, &less).unwrap(), &out.0).unwrap();
        let saved = Document::open(&out.0).unwrap();
        let seen = saved.marks(0);
        assert_eq!((seen.len(), seen[0].text.as_str()), (1, "reply"));
        // Object 4 was the note: nothing is left to keep it.
        let bytes = std::fs::read(&out.0).unwrap();
        assert!(!bytes.windows(9).any(|w| w == b"(private)"));
    }

    #[test]
    fn a_removed_page_leaves_nothing_behind() {
        let file = testpdf::write_pointing_back("edit-back");
        let less = Plan::unchanged(2).remove(&[1]).unwrap();
        let out = testpdf::temp("edit-back-out");
        build(&file.0, None, &less)
            .unwrap()
            .save_readable(&out.0)
            .unwrap();
        let bytes = std::fs::read(&out.0).unwrap();
        let has = |what: &[u8]| bytes.windows(what.len()).any(|w| w == what);
        assert!(has(b"(reply)"));
        assert!(!has(b"(private)"), "the removed page's note");
        assert!(!has(b"SECONDPAGE"), "the removed page's words");
    }

    #[test]
    fn edits_to_a_slightly_damaged_file_are_saved() {
        // Two pages, and an object that cannot be read, which nothing looks at
        // before the save does.
        let file = testpdf::write_one_bad_object("edit-bad-object");
        let mark = Mark {
            shape: Shape::Note(5.0, 5.0),
            colour: crate::marks::COLOURS[0],
            text: "kept".into(),
        };
        let plan = Plan::unchanged(2).remove(&[0]).unwrap();
        let plan = plan.add(0, mark).unwrap();
        let out = testpdf::temp("edit-bad-object-out");
        save(&build(&file.0, None, &plan).unwrap(), &out.0).unwrap();
        let saved = Document::open(&out.0).unwrap();
        assert_eq!(saved.page_count(), Ok(1));
        assert_eq!(saved.marks(0).len(), 1);
    }

    #[test]
    fn a_failed_save_leaves_the_old_file() {
        let file = testpdf::write("edit-keep", &[(10.0, 10.0)]);
        let doc = Document::open(&file.0).unwrap();
        assert!(save(&doc, Path::new("/nonexistent/x.pdf")).is_err());
        assert!(
            build(
                &file.0,
                None,
                &Plan::unchanged(1).merge(0, "/nope.pdf".into(), 1)
            )
            .is_err()
        );
    }
}
