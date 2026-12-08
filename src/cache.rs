//! Rendered pages, limited by bytes: the least recently used go first.

use std::collections::VecDeque;

pub struct Cache<K, V> {
    /// Least recently used first. A handful of pages, so a scan is enough.
    entries: VecDeque<(K, V, usize)>,
    bytes: usize,
    budget: usize,
}

impl<K: PartialEq, V> Cache<K, V> {
    pub fn new(budget: usize) -> Self {
        Cache {
            entries: VecDeque::new(),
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

    /// The newest entry is always kept, even when it alone exceeds the budget.
    pub fn insert(&mut self, key: K, value: V, size: usize) {
        if let Some(at) = self.entries.iter().position(|e| e.0 == key)
            && let Some(old) = self.entries.remove(at)
        {
            self.bytes -= old.2;
        }
        self.entries.push_back((key, value, size));
        self.bytes += size;
        while self.bytes > self.budget && self.entries.len() > 1 {
            if let Some(old) = self.entries.pop_front() {
                self.bytes -= old.2;
            }
        }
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

    /// Takes effect at the next insert.
    pub fn set_budget(&mut self, budget: usize) {
        self.budget = budget;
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
