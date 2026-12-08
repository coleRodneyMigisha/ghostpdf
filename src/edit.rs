//! Page edits as data: which pages of which files, in what order, turned how
//! far. The file on disk is only written when the owner saves.

use crate::engine::Document;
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

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Plan {
    /// Other files merged in, with their page counts.
    pub merged: Vec<(PathBuf, usize)>,
    pub pages: Vec<Item>,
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
            merged: Vec::new(),
            pages,
        }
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
            merged: self.merged.clone(),
            pages: rest,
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
