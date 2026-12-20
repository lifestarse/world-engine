//! A small deterministic LRU cache (p5 7.9: no thrash on a full clear).

use std::collections::BTreeMap;

/// Least-recently-used map with a fixed capacity. Iteration order never reaches outputs.
#[derive(Debug)]
pub struct Lru<K: Ord + Clone, V: Clone> {
    cap: usize,
    tick: u64,
    map: BTreeMap<K, (V, u64)>,
    age: BTreeMap<u64, K>,
}

impl<K: Ord + Clone, V: Clone> Lru<K, V> {
    pub fn new(cap: usize) -> Lru<K, V> {
        Lru { cap: cap.max(1), tick: 0, map: BTreeMap::new(), age: BTreeMap::new() }
    }
    pub fn get(&mut self, k: &K) -> Option<V> {
        let (v, old) = self.map.get(k).cloned()?;
        self.age.remove(&old);
        self.tick += 1;
        self.age.insert(self.tick, k.clone());
        if let Some(e) = self.map.get_mut(k) {
            e.1 = self.tick;
        }
        Some(v)
    }
    pub fn put(&mut self, k: K, v: V) {
        if let Some((_, old)) = self.map.remove(&k) {
            self.age.remove(&old);
        }
        self.tick += 1;
        self.age.insert(self.tick, k.clone());
        self.map.insert(k, (v, self.tick));
        while self.map.len() > self.cap {
            let Some((&a, _)) = self.age.iter().next() else { break };
            if let Some(key) = self.age.remove(&a) {
                self.map.remove(&key);
            }
        }
    }
    pub fn len(&self) -> usize {
        self.map.len()
    }
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_oldest() {
        let mut l = Lru::new(2);
        l.put(1, "a");
        l.put(2, "b");
        assert_eq!(l.get(&1), Some("a"));
        l.put(3, "c");
        assert_eq!(l.get(&2), None);
        assert_eq!(l.get(&1), Some("a"));
        assert_eq!(l.len(), 2);
    }
}
