//! Meaning list (s05 2.5): one proto root per meaning. Embedded; row order is part of the RNG contract.

use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use we_core::data::{self, Embedded};
use we_core::rng::{KeyHasher, KeyPart};

use crate::keytag;

/// Embedded meaning table (`data/meanings.tsv`).
pub const MEANINGS_TSV: Embedded = Embedded {
    name: "names/meanings.tsv",
    text: include_str!("../data/meanings.tsv"),
};

/// Index into the meaning table.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MeaningId(pub u16);

impl KeyPart for MeaningId {
    fn absorb(&self, h: &mut KeyHasher) {
        h.tag(keytag::MEANING);
        h.uint(u64::from(self.0));
    }
}

/// Terrain tags of the location being named \[NEW\] (s05 8.7 geography-aware toponyms).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Terrain {
    Coast,
    Mountain,
    River,
    Lake,
    Forest,
    Plain,
    Cold,
    Warm,
}

impl Terrain {
    pub const ALL: [Terrain; 8] = [
        Terrain::Coast,
        Terrain::Mountain,
        Terrain::River,
        Terrain::Lake,
        Terrain::Forest,
        Terrain::Plain,
        Terrain::Cold,
        Terrain::Warm,
    ];
    pub fn as_str(self) -> &'static str {
        match self {
            Terrain::Coast => "coast",
            Terrain::Mountain => "mountain",
            Terrain::River => "river",
            Terrain::Lake => "lake",
            Terrain::Forest => "forest",
            Terrain::Plain => "plain",
            Terrain::Cold => "cold",
            Terrain::Warm => "warm",
        }
    }
    pub fn parse(s: &str) -> Option<Terrain> {
        Terrain::ALL.iter().copied().find(|t| t.as_str() == s)
    }
}

/// One meaning: key and usage flags (the Russian gloss moved to localisation plugins).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Meaning {
    pub id: MeaningId,
    pub key: &'static str,
    /// "p": places and things.
    pub for_places: bool,
    /// "h": humans.
    pub for_people: bool,
    /// \[NEW\] terrain affinity.
    pub terrain: Vec<Terrain>,
}

/// The meaning table, parsed once.
pub fn meanings() -> &'static [Meaning] {
    static TABLE: OnceLock<Vec<Meaning>> = OnceLock::new();
    TABLE.get_or_init(|| parse_meanings().unwrap_or_default())
}

fn parse_meanings() -> Result<Vec<Meaning>, data::DataError> {
    let rows = data::parse_tsv(&MEANINGS_TSV, &["key", "use", "terrain"])?;
    let mut out = Vec::with_capacity(rows.len());
    for (i, r) in rows.iter().enumerate() {
        let terrain = if r[2] == "-" {
            Vec::new()
        } else {
            r[2].split(',').filter_map(Terrain::parse).collect()
        };
        out.push(Meaning {
            id: MeaningId(u16::try_from(i).unwrap_or(u16::MAX)),
            key: r[0],
            for_places: r[1].contains('p'),
            for_people: r[1].contains('h'),
            terrain,
        });
    }
    Ok(out)
}

/// Meaning by key.
pub fn meaning_by_key(key: &str) -> Option<&'static Meaning> {
    meanings().iter().find(|m| m.key == key)
}

/// Meaning by id.
pub fn meaning(id: MeaningId) -> Option<&'static Meaning> {
    meanings().get(usize::from(id.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_shape() {
        let m = meanings();
        // DECISIONS 17: 64 rows (s05 1 and 2.5); the Python file has 65 lines because of its header.
        assert_eq!(m.len(), 64);
        assert_eq!(m[0].key, "water");
        assert!(m[0].for_places && m[0].for_people);
        assert_eq!(m[63].key, "hope");
        assert!(!m[63].for_places && m[63].for_people);
        assert_eq!(
            meaning_by_key("sea").map(|x| x.terrain.clone()),
            Some(vec![Terrain::Coast])
        );
        let keys: std::collections::BTreeSet<_> = m.iter().map(|x| x.key).collect();
        assert_eq!(keys.len(), 64);
        assert!(m.iter().all(|x| x.for_places || x.for_people));
        assert_eq!(m.iter().filter(|x| x.for_people).count(), 35);
    }
}
