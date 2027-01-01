//! Plain-data state containers (ARCHITECTURE.md 5.8): `Table` (sorted rows), `Dense` (struct-of-arrays
//! columns), `Lru` (bounded caches that never influence results).

use serde::de::{SeqAccess, Visitor};
use serde::ser::SerializeSeq;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;
use std::marker::PhantomData;

/// Sorted table of plain values: the unit of world state. Deterministic iteration (by key),
/// serde as a sequence of `[key, value]` pairs, O(log n) access.
#[derive(Clone, Debug, PartialEq)]
pub struct Table<K: Ord + Copy, V> {
    map: BTreeMap<K, V>,
}

impl<K: Ord + Copy, V> Default for Table<K, V> {
    fn default() -> Self {
        Table {
            map: BTreeMap::new(),
        }
    }
}

impl<K: Ord + Copy, V> Table<K, V> {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn len(&self) -> usize {
        self.map.len()
    }
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
    pub fn contains(&self, k: K) -> bool {
        self.map.contains_key(&k)
    }
    pub fn get(&self, k: K) -> Option<&V> {
        self.map.get(&k)
    }
    pub fn get_mut(&mut self, k: K) -> Option<&mut V> {
        self.map.get_mut(&k)
    }
    pub fn insert(&mut self, k: K, v: V) -> Option<V> {
        self.map.insert(k, v)
    }
    pub fn remove(&mut self, k: K) -> Option<V> {
        self.map.remove(&k)
    }
    pub fn get_or_insert_with(&mut self, k: K, f: impl FnOnce() -> V) -> &mut V {
        self.map.entry(k).or_insert_with(f)
    }
    /// Two distinct rows mutably at once (attacker and target, giver and taker), in argument order.
    /// None if a == b or either is missing.
    pub fn pair_mut(&mut self, a: K, b: K) -> Option<(&mut V, &mut V)> {
        if a == b {
            return None;
        }
        let (lo, hi) = if a < b { (a, b) } else { (b, a) };
        let mut it = self.map.range_mut(lo..=hi);
        let (k1, v1) = it.next()?;
        let (k2, v2) = it.next_back()?;
        if *k1 != lo || *k2 != hi {
            return None;
        }
        if a < b {
            Some((v1, v2))
        } else {
            Some((v2, v1))
        }
    }
    pub fn keys(&self) -> impl Iterator<Item = K> + '_ {
        self.map.keys().copied()
    }
    pub fn values(&self) -> impl Iterator<Item = &V> {
        self.map.values()
    }
    pub fn iter(&self) -> impl Iterator<Item = (K, &V)> {
        self.map.iter().map(|(k, v)| (*k, v))
    }
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (K, &mut V)> {
        self.map.iter_mut().map(|(k, v)| (*k, v))
    }
    pub fn range(&self, r: impl core::ops::RangeBounds<K>) -> impl Iterator<Item = (K, &V)> {
        self.map.range(r).map(|(k, v)| (*k, v))
    }
    pub fn retain(&mut self, mut f: impl FnMut(K, &mut V) -> bool) {
        self.map.retain(|k, v| f(*k, v))
    }
    pub fn first(&self) -> Option<(K, &V)> {
        self.map.first_key_value().map(|(k, v)| (*k, v))
    }
    pub fn last(&self) -> Option<(K, &V)> {
        self.map.last_key_value().map(|(k, v)| (*k, v))
    }
}

impl<K: Ord + Copy, V> FromIterator<(K, V)> for Table<K, V> {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(it: I) -> Self {
        Table {
            map: it.into_iter().collect(),
        }
    }
}
impl<K: Ord + Copy, V> Extend<(K, V)> for Table<K, V> {
    fn extend<I: IntoIterator<Item = (K, V)>>(&mut self, it: I) {
        self.map.extend(it)
    }
}
impl<K: Ord + Copy, V> IntoIterator for Table<K, V> {
    type Item = (K, V);
    type IntoIter = std::collections::btree_map::IntoIter<K, V>;
    fn into_iter(self) -> Self::IntoIter {
        self.map.into_iter()
    }
}

impl<K: Ord + Copy + Serialize, V: Serialize> Serialize for Table<K, V> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut seq = s.serialize_seq(Some(self.map.len()))?;
        for (k, v) in &self.map {
            seq.serialize_element(&(k, v))?;
        }
        seq.end()
    }
}

struct TableVisitor<K, V>(PhantomData<(K, V)>);

impl<'de, K: Ord + Copy + Deserialize<'de>, V: Deserialize<'de>> Visitor<'de>
    for TableVisitor<K, V>
{
    type Value = Table<K, V>;
    fn expecting(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        f.write_str("a sequence of [key, value] pairs with distinct keys")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Table<K, V>, A::Error> {
        let mut map = BTreeMap::new();
        while let Some((k, v)) = a.next_element::<(K, V)>()? {
            if map.insert(k, v).is_some() {
                return Err(serde::de::Error::custom("duplicate key in table"));
            }
        }
        Ok(Table { map })
    }
}

impl<'de, K: Ord + Copy + Deserialize<'de>, V: Deserialize<'de>> Deserialize<'de> for Table<K, V> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_seq(TableVisitor(PhantomData))
    }
}

/// Dense u32 index (cells, provinces, polities).
pub trait DenseId: Copy + Ord {
    fn index(self) -> usize;
    fn from_index(i: usize) -> Self;
}

/// One column of a struct-of-arrays store. Serialized as a plain array.
#[derive(Clone, Debug, PartialEq)]
pub struct Dense<I: DenseId, T> {
    v: Vec<T>,
    _i: PhantomData<I>,
}

impl<I: DenseId, T> Default for Dense<I, T> {
    fn default() -> Self {
        Dense {
            v: Vec::new(),
            _i: PhantomData,
        }
    }
}

impl<I: DenseId, T> Dense<I, T> {
    pub fn filled(n: usize, v: T) -> Self
    where
        T: Clone,
    {
        Dense {
            v: vec![v; n],
            _i: PhantomData,
        }
    }
    pub fn from_vec(v: Vec<T>) -> Self {
        Dense { v, _i: PhantomData }
    }
    pub fn len(&self) -> usize {
        self.v.len()
    }
    pub fn is_empty(&self) -> bool {
        self.v.is_empty()
    }
    pub fn ids(&self) -> impl Iterator<Item = I> {
        (0..self.v.len()).map(I::from_index)
    }
    pub fn iter(&self) -> impl Iterator<Item = (I, &T)> {
        self.v
            .iter()
            .enumerate()
            .map(|(i, t)| (I::from_index(i), t))
    }
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (I, &mut T)> {
        self.v
            .iter_mut()
            .enumerate()
            .map(|(i, t)| (I::from_index(i), t))
    }
    pub fn get(&self, i: I) -> Option<&T> {
        self.v.get(i.index())
    }
    pub fn get_mut(&mut self, i: I) -> Option<&mut T> {
        self.v.get_mut(i.index())
    }
    pub fn as_slice(&self) -> &[T] {
        &self.v
    }
    pub fn as_mut_slice(&mut self) -> &mut [T] {
        &mut self.v
    }
    pub fn push(&mut self, v: T) -> I {
        self.v.push(v);
        I::from_index(self.v.len() - 1)
    }
    pub fn into_vec(self) -> Vec<T> {
        self.v
    }
}

impl<I: DenseId, T> core::ops::Index<I> for Dense<I, T> {
    type Output = T;
    fn index(&self, i: I) -> &T {
        &self.v[i.index()]
    }
}
impl<I: DenseId, T> core::ops::IndexMut<I> for Dense<I, T> {
    fn index_mut(&mut self, i: I) -> &mut T {
        &mut self.v[i.index()]
    }
}
impl<I: DenseId, T: Serialize> Serialize for Dense<I, T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.v.serialize(s)
    }
}
impl<'de, I: DenseId, T: Deserialize<'de>> Deserialize<'de> for Dense<I, T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Vec::<T>::deserialize(d).map(Dense::from_vec)
    }
}

/// Bounded cache with least-recently-used eviction. Never serialized. Results must not depend on it.
#[derive(Clone, Debug)]
pub struct Lru<K: Ord + Clone, V> {
    map: BTreeMap<K, (u64, V)>,
    order: BTreeMap<u64, K>,
    tick: u64,
    limit: usize,
}

impl<K: Ord + Clone, V> Lru<K, V> {
    /// A limit of 0 is treated as 1.
    pub fn new(limit: usize) -> Self {
        Lru {
            map: BTreeMap::new(),
            order: BTreeMap::new(),
            tick: 0,
            limit: limit.max(1),
        }
    }
    fn touch(&mut self, k: &K) {
        if let Some((t, _)) = self.map.get_mut(k) {
            // The key goes back as it came out: no copy of it.
            if let Some(own) = self.order.remove(t) {
                self.tick += 1;
                *t = self.tick;
                self.order.insert(self.tick, own);
            }
        }
    }
    pub fn get(&mut self, k: &K) -> Option<&V> {
        self.touch(k);
        self.map.get(k).map(|(_, v)| v)
    }
    pub fn contains(&self, k: &K) -> bool {
        self.map.contains_key(k)
    }
    pub fn insert(&mut self, k: K, v: V) {
        if let Some((t, _)) = self.map.remove(&k) {
            self.order.remove(&t);
        }
        self.tick += 1;
        self.order.insert(self.tick, k.clone());
        self.map.insert(k, (self.tick, v));
        while self.map.len() > self.limit {
            let Some((&t, _)) = self.order.iter().next() else {
                break;
            };
            if let Some(old) = self.order.remove(&t) {
                self.map.remove(&old);
            }
        }
    }
    pub fn get_or_try_insert_with<E>(
        &mut self,
        k: K,
        f: impl FnOnce() -> Result<V, E>,
    ) -> Result<&V, E> {
        if self.map.contains_key(&k) {
            self.touch(&k);
        } else {
            let v = f()?;
            self.insert(k.clone(), v);
        }
        match self.map.get(&k) {
            Some((_, v)) => Ok(v),
            None => unreachable!("entry inserted above and the limit is at least 1"),
        }
    }
    pub fn len(&self) -> usize {
        self.map.len()
    }
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
    pub fn limit(&self) -> usize {
        self.limit
    }
    pub fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::{CellId, PersonId};

    #[test]
    fn table_basics_and_serde() {
        let mut t: Table<PersonId, u32> = Table::new();
        t.insert(PersonId(3), 30);
        t.insert(PersonId(1), 10);
        t.insert(PersonId(2), 20);
        assert_eq!(
            t.keys().collect::<Vec<_>>(),
            vec![PersonId(1), PersonId(2), PersonId(3)]
        );
        *t.get_or_insert_with(PersonId(4), || 0) += 5;
        assert_eq!(t.get(PersonId(4)), Some(&5));
        let j = serde_json::to_string(&t).unwrap();
        assert_eq!(j, "[[1,10],[2,20],[3,30],[4,5]]");
        let back: Table<PersonId, u32> = serde_json::from_str(&j).unwrap();
        assert_eq!(back, t);
        assert!(serde_json::from_str::<Table<PersonId, u32>>("[[1,1],[1,2]]").is_err());
        let back2: Table<PersonId, u32> = serde_json::from_str("[[3,30],[1,10]]").unwrap();
        assert_eq!(
            back2.keys().collect::<Vec<_>>(),
            vec![PersonId(1), PersonId(3)]
        );
        t.retain(|k, _| k.0 % 2 == 0);
        assert_eq!(t.len(), 2);
        assert_eq!(t.range(PersonId(3)..).count(), 1);
    }

    #[test]
    fn table_pair_mut() {
        let mut t: Table<u32, i32> = [(1, 10), (5, 50), (9, 90)].into_iter().collect();
        {
            let (a, b) = t.pair_mut(9, 1).unwrap();
            assert_eq!((*a, *b), (90, 10));
            *a -= 1;
            *b += 1;
        }
        assert_eq!(t.get(9), Some(&89));
        assert_eq!(t.get(1), Some(&11));
        assert!(t.pair_mut(1, 1).is_none());
        assert!(t.pair_mut(1, 2).is_none());
        assert!(t.pair_mut(0, 5).is_none());
        let (a, b) = t.pair_mut(1, 5).unwrap();
        assert_eq!((*a, *b), (11, 50));
    }

    #[test]
    fn dense_columns() {
        let mut d: Dense<CellId, f64> = Dense::filled(3, 0.0);
        d[CellId(1)] = 2.5;
        let id = d.push(7.0);
        assert_eq!(id, CellId(3));
        assert_eq!(
            d.ids().collect::<Vec<_>>(),
            vec![CellId(0), CellId(1), CellId(2), CellId(3)]
        );
        assert_eq!(serde_json::to_string(&d).unwrap(), "[0.0,2.5,0.0,7.0]");
        let back: Dense<CellId, f64> = serde_json::from_str("[1,2]").unwrap();
        assert_eq!(back.as_slice(), &[1.0, 2.0]);
        assert!(d.get(CellId(9)).is_none());
    }

    #[test]
    fn lru_bounded_and_transparent() {
        let mut c: Lru<u32, String> = Lru::new(2);
        let mut calls = 0;
        for k in [1u32, 2, 1, 3, 1, 2] {
            let v = c
                .get_or_try_insert_with(k, || {
                    calls += 1;
                    Ok::<_, ()>(format!("v{k}"))
                })
                .unwrap();
            assert_eq!(v, &format!("v{k}"));
            assert!(c.len() <= 2);
        }
        // 1, 2 miss; 1 hit; 3 miss (evicts 2); 1 hit; 2 miss (evicts 3)
        assert_eq!(calls, 4);
        assert!(c.contains(&1) && c.contains(&2) && !c.contains(&3));
        assert_eq!(c.get(&5), None);
        c.clear();
        assert!(c.is_empty());
        assert_eq!(Lru::<u8, u8>::new(0).limit(), 1);
    }

    /// Asking makes an entry the last to go and copies no key; what goes is what was asked for longest ago.
    #[test]
    fn lru_asks_without_copying_the_key() {
        use core::cell::Cell;
        use std::rc::Rc;
        #[derive(Debug)]
        struct Key(u32, Rc<Cell<u32>>);
        impl Clone for Key {
            fn clone(&self) -> Self {
                self.1.set(self.1.get() + 1);
                Key(self.0, self.1.clone())
            }
        }
        impl PartialEq for Key {
            fn eq(&self, o: &Self) -> bool {
                self.0 == o.0
            }
        }
        impl Eq for Key {}
        impl PartialOrd for Key {
            fn partial_cmp(&self, o: &Self) -> Option<core::cmp::Ordering> {
                Some(self.cmp(o))
            }
        }
        impl Ord for Key {
            fn cmp(&self, o: &Self) -> core::cmp::Ordering {
                self.0.cmp(&o.0)
            }
        }
        let copies = Rc::new(Cell::new(0));
        let key = |n: u32| Key(n, copies.clone());
        let mut c: Lru<Key, u32> = Lru::new(4);
        // The keys by the time they were last asked for, the longest ago first.
        let mut model: Vec<u32> = Vec::new();
        let mut x = 7u32;
        for _ in 0..2000 {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let n = (x >> 16) % 7;
            let before = copies.get();
            let hit = c.get(&key(n)).copied();
            assert_eq!(copies.get(), before, "asking copied a key");
            assert_eq!(hit, model.contains(&n).then_some(n));
            model.retain(|k| *k != n);
            model.push(n);
            if hit.is_none() {
                c.insert(key(n), n);
                if model.len() > 4 {
                    model.remove(0);
                }
            }
            assert_eq!((c.map.len(), c.order.len()), (model.len(), model.len()));
            let order: Vec<u32> = c.order.values().map(|k| k.0).collect();
            assert_eq!(order, model);
        }
    }
}
