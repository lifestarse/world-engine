//! Rows with a name and a number that stays: the laws of a binding by key, its islands by their first node.
//!
//! Whoever steps finds a row by its number at once. **The number means nothing:** it hangs on what came and went before, and a world that was
//! opened again has others. So whoever goes over all rows, breaks a tie or saves something goes by name; only then does the past leave no trace.
//! In a table that was filled in the order of the names, and lost nothing, the numbers are 0, 1, 2 in that order.
use super::kept::{Kept, List, Undo};

#[derive(Clone, Debug, PartialEq)]
pub struct Table<T> {
    /// By number; None: free.
    rows: List<Option<T>>,
    numbers: Kept<String, usize>,
    free: Kept<usize, ()>,
}

impl<T> Table<T> {
    /// Puts a row under a name and gives its number. A name that is there keeps its number; a new one gets the least that is free.
    pub fn put(&mut self, name: &str, row: T) -> usize {
        let known = self.number(name);
        let free = self.free.keys().next().copied();
        let number = known.or(free).unwrap_or(self.rows.len());
        if number < self.rows.len() {
            self.rows.set(number, Some(row));
        } else {
            self.rows.push(Some(row));
        }
        if known.is_none() {
            self.free.remove(&number);
            self.numbers.insert(name.to_string(), number);
        }
        number
    }

    /// Takes the row of a name out. Its number is free then; gives which it was.
    pub fn remove(&mut self, name: &str) -> Option<usize> {
        let number = self.number(name)?;
        self.rows.set(number, None);
        self.numbers.remove(&name.to_string());
        self.free.insert(number, ());
        Some(number)
    }

    /// None: nothing has this number now.
    pub fn get(&self, number: usize) -> Option<&T> {
        self.rows.get(number)?.as_ref()
    }

    pub fn number(&self, name: &str) -> Option<usize> {
        self.numbers.get(name).copied()
    }

    pub fn named(&self, name: &str) -> Option<&T> {
        self.get(self.number(name)?)
    }

    /// Name, number and row of each, in the order of the names.
    pub fn numbered(&self) -> impl Iterator<Item = (&str, usize, &T)> + '_ {
        let all = self.numbers.iter();
        all.filter_map(move |(name, number)| Some((name.as_str(), *number, self.get(*number)?)))
    }

    /// All rows, in the order of the names.
    pub fn iter(&self) -> impl Iterator<Item = &T> + '_ {
        self.numbered().map(|(_, _, row)| row)
    }

    pub fn len(&self) -> usize {
        self.numbers.len()
    }
    pub fn is_empty(&self) -> bool {
        self.numbers.is_empty()
    }

    /// Every number is below this one: so long is a list with a place for each number.
    pub fn end(&self) -> usize {
        self.rows.len()
    }
}

impl<T> Default for Table<T> {
    fn default() -> Self {
        Table {
            rows: List::default(),
            numbers: Kept::default(),
            free: Kept::default(),
        }
    }
}

impl<T> Undo for Table<T> {
    type Mark = [usize; 3];
    fn mark(&self) -> [usize; 3] {
        [self.rows.mark(), self.numbers.mark(), self.free.mark()]
    }
    fn back(&mut self, [rows, numbers, free]: [usize; 3]) {
        self.rows.back(rows);
        self.numbers.back(numbers);
        self.free.back(free);
    }
    fn settle(&mut self) {
        self.rows.settle();
        self.numbers.settle();
        self.free.settle();
    }
    fn is_settled(&self) -> bool {
        self.rows.is_settled() && self.numbers.is_settled() && self.free.is_settled()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(t: &Table<char>) -> Vec<(&str, usize, char)> {
        t.numbered().map(|(name, n, row)| (name, n, *row)).collect()
    }

    #[test]
    fn a_number_stays_while_its_name_is_there_and_the_walk_goes_by_name() {
        let mut t = Table::default();
        assert!(t.is_empty() && t.named("b").is_none());
        for (name, row) in [("b", 'x'), ("c", 'y'), ("d", 'z')] {
            t.put(name, row);
        }
        assert_eq!(t.remove("b"), Some(0));
        assert_eq!((t.remove("b"), t.get(0), t.end()), (None, None, 3));
        assert_eq!(t.put("d", 'w'), 2);
        // The least free number, and then a new one.
        assert_eq!((t.put("e", 'u'), t.put("a", 'v')), (0, 3));
        let want = [("a", 3, 'v'), ("c", 1, 'y'), ("d", 2, 'w'), ("e", 0, 'u')];
        assert_eq!(all(&t), want);
        assert_eq!(t.iter().collect::<String>(), "vywu");
        assert_eq!(
            (t.len(), t.number("e"), t.named("e")),
            (4, Some(0), Some(&'u'))
        );
    }

    #[test]
    fn going_back_brings_back_names_numbers_and_what_was_free() {
        let mut t = Table::default();
        t.put("a", 'x');
        t.put("b", 'y');
        t.remove("a");
        t.settle();
        let mark = t.mark();
        t.put("c", 'z');
        t.put("d", 'w');
        t.remove("b");
        assert_eq!(all(&t), [("c", 0, 'z'), ("d", 2, 'w')]);
        t.back(mark);
        assert!(t.is_settled());
        assert_eq!(all(&t), [("b", 1, 'y')]);
        // Number 0 is free again, and 2 was never given.
        assert_eq!((t.put("e", 'v'), t.put("f", 'u')), (0, 2));
    }
}
