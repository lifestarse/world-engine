//! Meaning list (s05 2.5): one proto root per meaning. Embedded; row order is part of the RNG contract.

use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use we_core::data::{self, DataError, Embedded};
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

/// The meaning table, parsed and validated once, at first use.
///
/// # Panics
/// If the embedded table is broken: a build defect, caught by `table_shape`.
pub fn meanings() -> &'static [Meaning] {
    static TABLE: OnceLock<Vec<Meaning>> = OnceLock::new();
    TABLE.get_or_init(|| match parse_meanings(&MEANINGS_TSV) {
        Ok(t) => t,
        Err(e) => panic!("we-names: embedded data/meanings.tsv is invalid: {e}"),
    })
}

fn parse_meanings(table: &'static Embedded) -> Result<Vec<Meaning>, DataError> {
    let rows = data::parse_tsv(table, &["key", "use", "terrain"])?;
    let mut out = Vec::with_capacity(rows.len());
    for (i, r) in rows.iter().enumerate() {
        let (key, usage, tags) = (r[0], r[1], r[2]);
        let bad = |reason: String| DataError::Parse {
            name: table.name.to_string(),
            line: line_of(table.text, key),
            reason: format!("meaning {key:?}: {reason}"),
        };
        let id = u16::try_from(i).map_err(|_| bad(format!("row index {i} does not fit u16")))?;
        let (for_places, for_people) = match usage {
            "p" => (true, false),
            "h" => (false, true),
            "ph" => (true, true),
            _ => return Err(bad(format!("use {usage:?} is not p, h or ph"))),
        };
        let terrain = if tags == "-" {
            Vec::new()
        } else {
            tags.split(',')
                .map(|t| Terrain::parse(t).ok_or_else(|| bad(format!("unknown terrain tag {t:?}"))))
                .collect::<Result<Vec<_>, _>>()?
        };
        out.push(Meaning {
            id: MeaningId(id),
            key,
            for_places,
            for_people,
            terrain,
        });
    }
    Ok(out)
}

/// 1-based line of `field`, which must be a slice of `text` (`parse_tsv` returns such slices, not line numbers).
fn line_of(text: &str, field: &str) -> usize {
    let at = field.as_ptr() as usize - text.as_ptr() as usize;
    1 + text.as_bytes()[..at]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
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

    /// Parses `rows` under a comment and the header, so the first row is on line 3.
    fn parse(rows: &str) -> Result<Vec<Meaning>, DataError> {
        let text = format!("# comment\nkey\tuse\tterrain\n{rows}");
        parse_meanings(Box::leak(Box::new(Embedded {
            name: "t.tsv",
            text: text.leak(),
        })))
    }

    fn parse_error(rows: &str) -> (usize, String) {
        match parse(rows) {
            Err(DataError::Parse { name, line, reason }) => {
                assert_eq!(name, "t.tsv");
                (line, reason)
            }
            other => panic!("expected a parse error for {rows:?}, got {other:?}"),
        }
    }

    #[test]
    fn good_rows_parse() {
        let m = parse("sea\tp\tcoast,river\n\nhope\th\t-\nsun\tph\twarm\n").unwrap();
        let flags: Vec<_> = m
            .iter()
            .map(|x| (x.id.0, x.for_places, x.for_people))
            .collect();
        assert_eq!(flags, [(0, true, false), (1, false, true), (2, true, true)]);
        assert_eq!(m[0].terrain, [Terrain::Coast, Terrain::River]);
        assert!(m[1].terrain.is_empty());
    }

    #[test]
    fn unknown_terrain_tag_is_an_error() {
        // The blank line counts: the bad row is on line 5 of the text.
        let (line, reason) = parse_error("sea\tp\tcoast\n\nmountain\tp\triver,montain\n");
        assert_eq!(line, 5);
        assert!(
            reason.contains("mountain") && reason.contains("\"montain\""),
            "{reason}"
        );
        for tags in ["", "river,", "river, lake", "river,-"] {
            parse_error(&format!("sea\tp\t{tags}\n"));
        }
    }

    #[test]
    fn unknown_use_is_an_error() {
        for usage in ["", "x", "px", "P", "-"] {
            let (line, reason) = parse_error(&format!("sea\t{usage}\tcoast\n"));
            assert_eq!(line, 3);
            assert!(reason.contains(&format!("use {usage:?}")), "{reason}");
        }
    }

    #[test]
    fn short_row_is_an_error() {
        assert_eq!(parse_error("sea\tp\tcoast\nlake\tp lake\n").0, 4);
    }

    #[test]
    fn row_index_past_u16_is_an_error() {
        let fits = usize::from(u16::MAX) + 1;
        let m = parse(&"a\tp\t-\n".repeat(fits)).unwrap();
        assert_eq!(m.last().map(|x| x.id), Some(MeaningId(u16::MAX)));
        assert_eq!(parse_error(&"a\tp\t-\n".repeat(fits + 1)).0, fits + 3);
    }
}
