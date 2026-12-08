//! Edits as data: which pages of which files, in what order, turned how far, and
//! what was marked on them. The file on disk is only written on save.

use crate::engine::Document;
use crate::marks::{Change, Mark};
use std::io;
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
    pub mark: Mark,
}

/// A change to mark number `index` that a source file already had.
#[derive(Debug, Clone, PartialEq)]
pub struct Altered {
    pub source: usize,
    pub page: usize,
    pub index: usize,
    pub change: Change,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Plan {
    /// Other files merged in, with their page counts.
    pub merged: Vec<(PathBuf, usize)>,
    pub pages: Vec<Item>,
    pub added: Vec<Added>,
    pub altered: Vec<Altered>,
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

    /// Mark shown page `at`. `shape` is in the shown page's own coordinates.
    pub fn add(&self, at: usize, mark: Mark, shown: (f32, f32)) -> Option<Plan> {
        let item = self.pages.get(at)?;
        let mut next = self.clone();
        next.added.push(Added {
            source: item.source,
            page: item.page,
            mark: Mark {
                shape: mark.shape.unturned(item.turn, shown),
                ..mark
            },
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

    /// Remove, recolour or reword the mark of that origin on page `at`.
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

/// Open `original` and apply `plan` to the copy in memory.
pub fn build(original: &Path, password: Option<&str>, plan: &Plan) -> Result<Document, String> {
    let doc = Document::open(original)?;
    if doc.needs_password() && !password.is_some_and(|p| doc.authenticate(p)) {
        return Err("the file needs its password".into());
    }
    // Where each source's pages start once all are appended to the original.
    let mut starts = vec![0];
    let mut total = doc.page_count()?;
    for (path, count) in &plan.merged {
        starts.push(total);
        let added = doc.append(path)?;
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
        doc.change_mark(starts[a.source] + a.page, a.index, &a.change)?;
    }
    for a in &plan.added {
        doc.add_mark(starts[a.source] + a.page, &a.mark)?;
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
    let meta = std::fs::metadata(path).ok()?;
    Some(Stamp {
        modified: meta.modified().ok(),
        length: meta.len(),
    })
}

/// Write the document beside `path` and then move it into place, so a failure
/// leaves the old file whole.
pub fn save(doc: &Document, path: &Path) -> Result<(), String> {
    let name = path.file_name().ok_or("not a file name")?.to_string_lossy();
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
        let p = p.add(1, mark(1), (100.0, 100.0)).unwrap();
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
            plan = plan.add(0, m, (200.0, 100.0)).unwrap();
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
    fn a_merged_file_keeps_its_marks() {
        use crate::marks::{COLOURS, Kind, Shape};
        let other = testpdf::write("edit-marked", &[(200.0, 100.0)]);
        let note = Mark {
            shape: Shape::Note(20.0, 20.0),
            colour: COLOURS[0],
            text: "from the other file".into(),
        };
        let marked = Plan::unchanged(1).add(0, note, (200.0, 100.0)).unwrap();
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
