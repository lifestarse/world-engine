//! Embedded data tables (ARCHITECTURE.md 10.1): small tables are `include_str!`-ed and parsed once;
//! large optional packs live in a directory with an `index.json` of file hashes.

use crate::canon::{hash128, Hash128};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// A table embedded with `include_str!`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Embedded {
    pub name: &'static str,
    pub text: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum DataError {
    #[error("{name}:{line}: {reason}")]
    Parse { name: String, line: usize, reason: String },
    #[error("missing column {0}")]
    MissingColumn(String),
    #[error("io: {0}")]
    Io(String),
    #[error("hash mismatch in {0}")]
    HashMismatch(String),
    #[error("not found: {0}")]
    NotFound(String),
}

pub fn parse_json<T: serde::de::DeserializeOwned>(e: &Embedded) -> Result<T, DataError> {
    serde_json::from_str(e.text).map_err(|err| DataError::Parse {
        name: e.name.to_string(),
        line: err.line(),
        reason: err.to_string(),
    })
}

/// Tab-separated text with a header row; `#` starts a comment line; blank lines are skipped.
/// Returns, for every data row, the fields of `columns` in the order asked.
pub fn parse_tsv<'a>(e: &'a Embedded, columns: &[&str]) -> Result<Vec<Vec<&'a str>>, DataError> {
    let mut lines = e
        .text
        .lines()
        .enumerate()
        .map(|(i, l)| (i + 1, l.strip_suffix('\r').unwrap_or(l)))
        .filter(|(_, l)| !l.trim().is_empty() && !l.trim_start().starts_with('#'));
    let Some((_, header)) = lines.next() else {
        return Err(DataError::Parse { name: e.name.to_string(), line: 0, reason: "no header row".into() });
    };
    let head: Vec<&str> = header.split('\t').map(str::trim).collect();
    let mut idx = Vec::with_capacity(columns.len());
    for c in columns {
        let i = head.iter().position(|h| h == c).ok_or_else(|| DataError::MissingColumn((*c).to_string()))?;
        idx.push(i);
    }
    let mut rows = Vec::new();
    for (n, l) in lines {
        let fields: Vec<&str> = l.split('\t').collect();
        if fields.len() != head.len() {
            return Err(DataError::Parse {
                name: e.name.to_string(),
                line: n,
                reason: format!("{} fields, header has {}", fields.len(), head.len()),
            });
        }
        rows.push(idx.iter().map(|&i| fields[i].trim()).collect());
    }
    Ok(rows)
}

/// Hash of a set of data texts in name order; meant for `canon::Versions::data` (not used there yet,
/// ARCHITECTURE.md 10.1).
/// Each part contributes `u32 LE len(name) | name | u64 LE len(text) | text`.
pub fn data_hash(parts: &[&Embedded]) -> Hash128 {
    let mut sorted: Vec<&Embedded> = parts.to_vec();
    sorted.sort_by_key(|e| e.name);
    let mut buf = Vec::new();
    for e in sorted {
        buf.extend_from_slice(&(e.name.len() as u32).to_le_bytes());
        buf.extend_from_slice(e.name.as_bytes());
        buf.extend_from_slice(&(e.text.len() as u64).to_le_bytes());
        buf.extend_from_slice(e.text.as_bytes());
    }
    hash128(&buf)
}

/// Optional runtime pack: a directory with an `index.json` = `{"files": {"<name>": "<hash hex>"}}`.
#[derive(Clone, Debug, PartialEq)]
pub struct DataPack {
    dir: PathBuf,
    files: BTreeMap<String, Hash128>,
    hash: Hash128,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PackIndex {
    files: BTreeMap<String, Hash128>,
}

impl DataPack {
    pub fn open(dir: &Path) -> Result<DataPack, DataError> {
        let text = std::fs::read_to_string(dir.join("index.json")).map_err(|e| DataError::Io(e.to_string()))?;
        let idx: PackIndex = serde_json::from_str(&text).map_err(|e| DataError::Parse {
            name: "index.json".into(),
            line: e.line(),
            reason: e.to_string(),
        })?;
        for name in idx.files.keys() {
            if name.contains("..") || name.starts_with('/') || name.contains('\\') {
                return Err(DataError::Parse { name: "index.json".into(), line: 0, reason: format!("bad file name {name:?}") });
            }
        }
        let canon = crate::canon::to_canon_bytes(&idx).map_err(|e| DataError::Io(e.to_string()))?;
        Ok(DataPack { dir: dir.to_path_buf(), hash: hash128(&canon), files: idx.files })
    }
    /// Read a listed file, verifying its hash.
    pub fn read(&self, name: &str) -> Result<String, DataError> {
        let want = self.files.get(name).ok_or_else(|| DataError::NotFound(name.to_string()))?;
        let bytes = std::fs::read(self.dir.join(name)).map_err(|e| DataError::Io(e.to_string()))?;
        if hash128(&bytes) != *want {
            return Err(DataError::HashMismatch(name.to_string()));
        }
        String::from_utf8(bytes).map_err(|e| DataError::Parse { name: name.to_string(), line: 0, reason: e.to_string() })
    }
    /// Hash of the canonical index (names and file hashes).
    pub fn hash(&self) -> Hash128 {
        self.hash
    }
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.files.keys().map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: Embedded = Embedded { name: "t.tsv", text: "# comment\nname\tage\tx\nann\t30\t1\n\nbob\t 4 \t2\r\n" };

    #[test]
    fn tsv() {
        let rows = parse_tsv(&T, &["age", "name"]).unwrap();
        assert_eq!(rows, vec![vec!["30", "ann"], vec!["4", "bob"]]);
        assert_eq!(parse_tsv(&T, &["zzz"]), Err(DataError::MissingColumn("zzz".into())));
        let bad = Embedded { name: "b", text: "a\tb\n1\n" };
        assert!(matches!(parse_tsv(&bad, &["a"]), Err(DataError::Parse { line: 2, .. })));
    }

    #[test]
    fn json_and_hash() {
        let j = Embedded { name: "j.json", text: "{\"a\": [1, 2]}" };
        let v: BTreeMap<String, Vec<u8>> = parse_json(&j).unwrap();
        assert_eq!(v["a"], vec![1, 2]);
        let bad = Embedded { name: "j.json", text: "{\n\"a\": }" };
        assert!(matches!(parse_json::<serde_json::Value>(&bad), Err(DataError::Parse { line: 2, .. })));
        assert_eq!(data_hash(&[&T, &j]), data_hash(&[&j, &T]));
        assert_ne!(data_hash(&[&T]), data_hash(&[&j]));
    }
}
