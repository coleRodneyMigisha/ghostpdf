//! Rendered pages, limited by bytes: the least recently used go first, but a
//! pinned one (on screen or about to be) is never evicted, whatever its size.

use std::collections::VecDeque;

pub struct Cache<K, V> {
    /// Least recently used first. A handful of pages, so a scan is enough.
    entries: VecDeque<(K, V, usize)>,
    pinned: Vec<K>,
    bytes: usize,
    budget: usize,
}

impl<K: PartialEq, V> Cache<K, V> {
    pub fn new(budget: usize) -> Self {
        Cache {
            entries: VecDeque::new(),
            pinned: Vec::new(),
            bytes: 0,
            budget,
        }
    }

    pub fn get(&mut self, key: &K) -> Option<&V> {
        let at = self.entries.iter().position(|e| &e.0 == key)?;
        let entry = self.entries.remove(at)?;
        self.entries.push_back(entry);
        self.entries.back().map(|e| &e.1)
    }

    /// The newest entry and the pinned ones stay, even over the budget.
    pub fn insert(&mut self, key: K, value: V, size: usize) {
        if let Some(at) = self.entries.iter().position(|e| e.0 == key)
            && let Some(old) = self.entries.remove(at)
        {
            self.bytes -= old.2;
        }
        self.entries.push_back((key, value, size));
        self.bytes += size;
        self.trim();
    }

    /// The newest value whose key matches, without marking it used.
    pub fn find(&self, matches: impl Fn(&K) -> bool) -> Option<&V> {
        self.entries
            .iter()
            .rev()
            .find(|e| matches(&e.0))
            .map(|e| &e.1)
    }

    pub fn contains(&self, key: &K) -> bool {
        self.entries.iter().any(|e| &e.0 == key)
    }

    /// Replace the set of entries that must not be evicted.
    pub fn pin(&mut self, keys: Vec<K>) {
        self.pinned = keys;
        self.trim();
    }

    fn trim(&mut self) {
        let mut at = 0;
        while self.bytes > self.budget && at + 1 < self.entries.len() {
            if self.pinned.contains(&self.entries[at].0) {
                at += 1;
            } else if let Some(old) = self.entries.remove(at) {
                self.bytes -= old.2;
            }
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_the_least_recently_used() {
        let mut c = Cache::new(100);
        c.insert(1, 'a', 40);
        c.insert(2, 'b', 40);
        assert_eq!(c.get(&1), Some(&'a'));
        c.insert(3, 'c', 40);
        assert_eq!(c.get(&2), None);
        assert_eq!(c.get(&1), Some(&'a'));
        assert_eq!(c.bytes(), 80);
    }

    #[test]
    fn never_evicts_what_is_pinned() {
        // Evicting a page that is wanted makes it render again, for ever.
        let mut c = Cache::new(100);
        c.pin(vec![1, 2, 3]);
        for (key, size) in [(1, 60), (2, 60), (3, 60)] {
            c.insert(key, (), size);
        }
        assert_eq!(c.bytes(), 180);
        c.pin(vec![3]);
        assert!(!c.contains(&1) && !c.contains(&2) && c.contains(&3));
        assert_eq!(c.bytes(), 60);
    }

    #[test]
    fn replaces_and_keeps_an_oversized_newest() {
        let mut c = Cache::new(100);
        c.insert(1, 'a', 40);
        c.insert(1, 'b', 60);
        assert_eq!(c.bytes(), 60);
        c.insert(2, 'c', 500);
        assert_eq!(c.get(&1), None);
        assert_eq!(c.get(&2), Some(&'c'));
        assert_eq!(c.bytes(), 500);
        c.clear();
        assert_eq!(c.bytes(), 0);
    }
}
