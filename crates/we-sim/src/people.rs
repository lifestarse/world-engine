//! \[NEW\] The table of all people who ever were, with a list of those who may still live: the dead of a thousand years are
//! not looked through on every day.
use crate::state::Person;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeSet;
use std::ops::{Deref, DerefMut};
use we_core::id::PersonId;
use we_core::store::Table;

/// Reads and writes like the `Table` it holds, and is saved as it. Nobody comes back from the dead and people enter by
/// `insert` alone, so whoever lives is in the list; somebody dead may still stand in it until `bury`.
#[derive(Clone, Debug, Default)]
pub struct People {
    all: Table<PersonId, Person>,
    quick: BTreeSet<PersonId>,
}

impl People {
    pub fn insert(&mut self, id: PersonId, p: Person) -> Option<Person> {
        self.quick.insert(id);
        self.all.insert(id, p)
    }
    /// Those who live, in id order.
    pub fn living(&self) -> impl Iterator<Item = (PersonId, &Person)> {
        self.quick
            .iter()
            .filter_map(|id| Some((*id, self.all.get(*id)?)))
            .filter(|(_, p)| p.core.alive)
    }
    /// Who has died leaves the list of the living.
    pub(crate) fn bury(&mut self, id: PersonId) {
        if self.all.get(id).is_some_and(|p| !p.core.alive) {
            self.quick.remove(&id);
        }
    }
}

impl Deref for People {
    type Target = Table<PersonId, Person>;
    fn deref(&self) -> &Self::Target {
        &self.all
    }
}
impl DerefMut for People {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.all
    }
}

impl Serialize for People {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.all.serialize(s)
    }
}
impl<'de> Deserialize<'de> for People {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let all = Table::<PersonId, Person>::deserialize(d)?;
        let lives = all.iter().filter(|(_, p)| p.core.alive);
        let quick = lives.map(|(id, _)| id).collect();
        Ok(People { all, quick })
    }
}
