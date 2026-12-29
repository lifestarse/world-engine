//! \[NEW\] What is said of whole classes in data: the words that mean another class, and the classes whose result nothing in
//! the world holds.

use serde::Deserialize;
use std::sync::OnceLock;

const SYNONYMS_JSON: &str = include_str!("../data/synonyms.json");
const NO_OWNER_JSON: &str = include_str!("../data/no_owner.json");

/// What an act has to be about for a word to mean this class.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AboutKind {
    /// Its patient is a food.
    Food,
    /// It names water.
    Water,
}

#[derive(Debug, Deserialize)]
struct Synonym {
    said: String,
    #[serde(default)]
    about: Option<AboutKind>,
    #[serde(rename = "as")]
    class: String,
}

fn synonyms() -> &'static [Synonym] {
    static ROWS: OnceLock<Vec<Synonym>> = OnceLock::new();
    ROWS.get_or_init(|| serde_json::from_str(SYNONYMS_JSON).unwrap_or_default())
}

/// The class that does the deed `said` names. There is one class for one deed; the other words for it are rows of the
/// table, the first that fits counts. None = it is a class of its own.
pub fn synonym(said: &str, about: &[AboutKind]) -> Option<&'static str> {
    synonyms()
        .iter()
        .find(|s| s.said == said && s.about.is_none_or(|a| about.contains(&a)))
        .map(|s| s.class.as_str())
}

/// The classes of the social families whose result no store or law of the world holds yet: they are refused.
pub fn no_owner() -> &'static [String] {
    static ROWS: OnceLock<Vec<String>> = OnceLock::new();
    ROWS.get_or_init(|| serde_json::from_str(NO_OWNER_JSON).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tables_parse() {
        assert!(!synonyms().is_empty() && !no_owner().is_empty());
        assert_eq!(synonym("heat", &[]), None);
        assert_eq!(synonym("heat", &[AboutKind::Food]), Some("food.cook"));
        assert_eq!(synonym("dig", &[AboutKind::Water]), Some("el.dig_ditch"));
        assert_eq!(synonym("dig", &[]), Some("el.dig_pit"));
    }
}
