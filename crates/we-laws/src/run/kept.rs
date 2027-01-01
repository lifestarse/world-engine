//! Maps and lists that remember what they replaced, so that a change of the world can be taken back without a copy of the world.
//!
//! Every write goes through the methods here and is noted; reads go straight to the map or list ([`Deref`]; there is no way to write past the
//! notes). Whoever may fail calls [`Undo::mark`] first. If it fails, [`Undo::back`] brings everything to where it was at the mark, to the
//! bit; the outermost one ends with [`Undo::settle`], which forgets the notes. Marks may stand inside each other: a mark is the number of
//! notes at that moment. So the cost of a change hangs on what it touches, and on nothing else.
//!
//! The notes are no part of the value: two maps with the same entries are equal, and a clone starts without notes.
use std::collections::BTreeMap;
use std::ops::Deref;

/// Something whose changes can be taken back.
pub trait Undo {
    /// A moment to which one can go back.
    type Mark: Copy;
    fn mark(&self) -> Self::Mark;
    /// Takes back everything since the mark. Marks set after it mean nothing any more.
    fn back(&mut self, to: Self::Mark);
    /// Forgets the notes: what was done stays. Marks set before mean nothing any more.
    fn settle(&mut self);
    /// Has nothing been written since the last [`Undo::settle`]? What stands in an `Arc` is only made one's own to settle it if this is false.
    fn is_settled(&self) -> bool;
}

/// A map with notes.
#[derive(Debug)]
pub struct Kept<K, V> {
    now: BTreeMap<K, V>,
    /// What stood under a key before a write; None: nothing.
    old: Vec<(K, Option<V>)>,
}

impl<K: Ord + Clone, V> Kept<K, V> {
    pub fn insert(&mut self, key: K, value: V) {
        let was = self.now.insert(key.clone(), value);
        self.old.push((key, was));
    }

    /// Inserts only where nothing stands yet.
    pub fn insert_new(&mut self, key: K, value: V) {
        if !self.now.contains_key(&key) {
            self.insert(key, value);
        }
    }

    /// Writes every entry of another map into this one.
    pub fn take_over(&mut self, from: &Kept<K, V>)
    where
        V: Clone,
    {
        for (key, value) in from {
            self.insert(key.clone(), value.clone());
        }
    }

    /// Gives whether something stood there.
    pub fn remove(&mut self, key: &K) -> bool {
        match self.now.remove_entry(key) {
            Some((key, was)) => {
                self.old.push((key, Some(was)));
                true
            }
            None => false,
        }
    }

    /// Takes everything out.
    pub fn clear(&mut self) {
        while let Some((key, was)) = self.now.pop_first() {
            self.old.push((key, Some(was)));
        }
    }

    /// Changes what stands under a key and gives what `how` gives. None: nothing stands there.
    pub fn change<R>(&mut self, key: &K, how: impl FnOnce(&mut V) -> R) -> Option<R>
    where
        V: Clone,
    {
        let value = self.now.get_mut(key)?;
        self.old.push((key.clone(), Some(value.clone())));
        Some(how(value))
    }
}

impl<K: Ord + Clone, V> Undo for Kept<K, V> {
    type Mark = usize;
    fn mark(&self) -> usize {
        self.old.len()
    }
    fn back(&mut self, to: usize) {
        while self.old.len() > to {
            let Some((key, was)) = self.old.pop() else {
                break;
            };
            match was {
                Some(was) => self.now.insert(key, was),
                None => self.now.remove(&key),
            };
        }
    }
    fn settle(&mut self) {
        self.old.clear();
    }
    fn is_settled(&self) -> bool {
        self.old.is_empty()
    }
}

impl<K, V> Deref for Kept<K, V> {
    type Target = BTreeMap<K, V>;
    fn deref(&self) -> &BTreeMap<K, V> {
        &self.now
    }
}
impl<K, V> Default for Kept<K, V> {
    fn default() -> Self {
        BTreeMap::new().into()
    }
}
impl<K, V> From<BTreeMap<K, V>> for Kept<K, V> {
    fn from(now: BTreeMap<K, V>) -> Self {
        Kept {
            now,
            old: Vec::new(),
        }
    }
}
impl<K: Clone, V: Clone> Clone for Kept<K, V> {
    fn clone(&self) -> Self {
        self.now.clone().into()
    }
}
impl<K: PartialEq, V: PartialEq> PartialEq for Kept<K, V> {
    fn eq(&self, other: &Self) -> bool {
        self.now == other.now
    }
}
impl<'a, K, V> IntoIterator for &'a Kept<K, V> {
    type Item = (&'a K, &'a V);
    type IntoIter = std::collections::btree_map::Iter<'a, K, V>;
    fn into_iter(self) -> Self::IntoIter {
        self.now.iter()
    }
}

/// One write to a [`List`].
#[derive(Debug)]
enum Was<T> {
    /// This stood at this place.
    Set(usize, T),
    /// One was put in at this place; those behind it moved on by one.
    Added(usize),
}

/// A list with notes. It never grows shorter but by going back.
#[derive(Debug)]
pub struct List<T> {
    now: Vec<T>,
    old: Vec<Was<T>>,
}

impl<T> List<T> {
    pub fn push(&mut self, value: T) {
        self.old.push(Was::Added(self.now.len()));
        self.now.push(value);
    }

    /// Puts all of another list behind what is here; `how` is done to each on the way.
    pub fn take_over(&mut self, from: &List<T>, how: impl Fn(&mut T))
    where
        T: Clone,
    {
        for value in from.iter() {
            let mut value = value.clone();
            how(&mut value);
            self.push(value);
        }
    }

    /// Puts one in before the place `at`; behind the last one if there are not so many.
    pub fn insert(&mut self, at: usize, value: T) {
        let at = at.min(self.now.len());
        self.old.push(Was::Added(at));
        self.now.insert(at, value);
    }

    /// Gives whether there is such a place; if not, nothing was written.
    pub fn set(&mut self, at: usize, value: T) -> bool {
        let Some(there) = self.now.get_mut(at) else {
            return false;
        };
        let was = std::mem::replace(there, value);
        self.old.push(Was::Set(at, was));
        true
    }
}

impl<T> Undo for List<T> {
    type Mark = usize;
    fn mark(&self) -> usize {
        self.old.len()
    }
    fn back(&mut self, to: usize) {
        while self.old.len() > to {
            match self.old.pop() {
                Some(Was::Set(at, was)) => {
                    if let Some(there) = self.now.get_mut(at) {
                        *there = was;
                    }
                }
                // Each note was made at a place that was there, and later ones are taken back already.
                Some(Was::Added(at)) => drop(self.now.remove(at)),
                None => break,
            }
        }
    }
    fn settle(&mut self) {
        self.old.clear();
    }
    fn is_settled(&self) -> bool {
        self.old.is_empty()
    }
}

impl<T> Deref for List<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.now
    }
}
impl<T> Default for List<T> {
    fn default() -> Self {
        Vec::new().into()
    }
}
impl<T> From<Vec<T>> for List<T> {
    fn from(now: Vec<T>) -> Self {
        List {
            now,
            old: Vec::new(),
        }
    }
}
impl<T: Clone> Clone for List<T> {
    fn clone(&self) -> Self {
        self.now.clone().into()
    }
}
impl<T: PartialEq> PartialEq for List<T> {
    fn eq(&self, other: &Self) -> bool {
        self.now == other.now
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whole numbers that look random, always the same.
    struct Dice(u64);

    impl Dice {
        fn below(&mut self, n: u64) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            usize::try_from(self.0 % n).unwrap()
        }
    }

    fn stir(map: &mut Kept<usize, usize>, list: &mut List<usize>, dice: &mut Dice) {
        for _ in 0..dice.below(20) {
            let (key, x) = (dice.below(8), dice.below(1000));
            match dice.below(8) {
                0 => map.insert(key, x),
                1 => map.insert_new(key, x),
                2 => assert_eq!(map.contains_key(&key), map.remove(&key)),
                3 => assert_eq!(
                    map.get(&key).copied(),
                    map.change(&key, |v| std::mem::replace(v, x))
                ),
                4 => list.push(x),
                5 => list.insert(key, x),
                6 => map.clear(),
                _ => assert_eq!(list.set(key, x), key < list.len()),
            }
        }
    }

    #[test]
    fn going_back_brings_back_every_entry_also_from_marks_inside_marks() {
        let mut dice = Dice(5);
        let (mut map, mut list) = (Kept::default(), List::default());
        for _ in 0..200 {
            stir(&mut map, &mut list, &mut dice);
            map.settle();
            list.settle();
            assert!(map.is_settled() && list.is_settled());
            let first = (map.clone(), list.clone(), map.mark(), list.mark());
            stir(&mut map, &mut list, &mut dice);
            let second = (map.clone(), list.clone(), map.mark(), list.mark());
            stir(&mut map, &mut list, &mut dice);
            for (old_map, old_list, m, l) in [second, first] {
                map.back(m);
                list.back(l);
                assert!(map == old_map && list == old_list);
            }
            assert!(map.is_settled() && list.is_settled());
            stir(&mut map, &mut list, &mut dice);
        }
    }

    #[test]
    fn notes_are_no_part_of_the_value() {
        let mut map: Kept<&str, i32> = BTreeMap::from([("one", 1)]).into();
        let before = map.clone();
        map.insert("two", 2);
        assert!(map != before && !map.is_settled() && map.clone().is_settled());
        assert!(map.remove(&"two") && !map.remove(&"two"));
        assert!(map == before);
        assert_eq!(map.change(&"three", |x| *x), None);
        let mut list = List::from(vec![1, 2]);
        list.insert(9, 3);
        list.insert(0, 0);
        assert_eq!(&*list, [0, 1, 2, 3]);
        assert!(!list.set(4, 7));
        list.back(0);
        assert_eq!(&*list, [1, 2]);
    }
}
