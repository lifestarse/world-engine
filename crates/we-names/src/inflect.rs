//! Inflection plugins (s05 3.11). The core is language-agnostic; `NullInflector` (one case, no change) is
//! the default. A Russian declension plugin would implement `Inflector` (not built in v1, decision 7).

use crate::bank::CultureCode;
use crate::key::{FormSource, Gender, NameKind, Number};
use crate::record::{InflectedForms, NameDraft};

/// Plural category of a count (CLDR-style names).
#[derive(
    Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum PluralCategory {
    Zero,
    One,
    Two,
    Few,
    Many,
    Other,
}

/// Record -> case/number forms.
pub trait Inflector: Send + Sync {
    /// Stable identifier.
    fn id(&self) -> &'static str;
    /// Case names; `["nom"]` for analytic languages.
    fn cases(&self) -> &'static [&'static str];
    /// Forms of a draft, including per-part forms of a compound.
    fn inflect(
        &self,
        d: &NameDraft,
        kind: NameKind,
        culture: Option<&CultureCode>,
        num: Number,
    ) -> InflectedForms;
    /// Plural category of a count.
    fn plural_category(&self, n: u64) -> PluralCategory;
    /// Plugin-specific guess of the gender of an outside name; None uses the core rule
    /// (`guess_gender`).
    fn guess_gender(&self, _text: &str, _kind: NameKind) -> Option<(Gender, Vec<Gender>)> {
        None
    }
}

/// Analytic default: one case (nominative), forms equal the display; plural forms only for kinds with
/// plurals (Currency), equal to the display as well.
#[derive(Copy, Clone, Debug, Default)]
pub struct NullInflector;

impl NullInflector {
    fn plain(d: &NameDraft, kind: NameKind) -> InflectedForms {
        InflectedForms {
            sg: vec![d.display.clone()],
            pl: kind.has_plural().then(|| vec![d.display.clone()]),
            indeclinable: true,
            source: FormSource::Data,
            parts: Vec::new(),
        }
    }
}

impl Inflector for NullInflector {
    fn id(&self) -> &'static str {
        "null"
    }
    fn cases(&self) -> &'static [&'static str] {
        &["nom"]
    }
    fn inflect(
        &self,
        d: &NameDraft,
        kind: NameKind,
        _culture: Option<&CultureCode>,
        _num: Number,
    ) -> InflectedForms {
        let mut f = NullInflector::plain(d, kind);
        f.parts = d
            .parts
            .iter()
            .map(|p| NullInflector::plain(&p.draft, p.role.kind()))
            .collect();
        f
    }
    fn plural_category(&self, n: u64) -> PluralCategory {
        if n == 1 {
            PluralCategory::One
        } else {
            PluralCategory::Other
        }
    }
}

/// Core gender guess for a name from outside the generator (s05 3.8), script-neutral: the last letter of
/// the last word decides (Latin and Cyrillic vowel letters). Returns (gender, alternatives); alternatives
/// are empty when the guess is certain.
pub fn guess_gender(text: &str, kind: NameKind) -> (Gender, Vec<Gender>) {
    let last = text
        .split_whitespace()
        .last()
        .and_then(|w| w.chars().last())
        .map(|c| c.to_lowercase().collect::<String>());
    let last = last.unwrap_or_default();
    let is = |set: &[&str]| set.contains(&last.as_str());
    let fem = ["a", "а", "я"];
    if kind.is_animate() {
        let g = if is(&fem) { Gender::F } else { Gender::M };
        return (g, vec![Gender::M, Gender::F]);
    }
    if is(&fem) {
        (Gender::F, Vec::new())
    } else if is(&["e", "o", "е", "о"]) {
        (Gender::N, Vec::new())
    } else if is(&["ь"]) {
        (Gender::F, vec![Gender::M, Gender::F])
    } else {
        (Gender::M, Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::{NamePart, PartRole};

    #[test]
    fn null_inflector() {
        let d = NameDraft::simple("dor", "Dor", Gender::M);
        let f = NullInflector.inflect(&d, NameKind::Currency, None, Number::Sg);
        assert!(f.validate(1, "Dor"));
        assert_eq!(f.pl, Some(vec!["Dor".to_string()]));
        let g = NullInflector.inflect(&d, NameKind::Place, None, Number::Sg);
        assert_eq!(g.pl, None);
        let c = NameDraft::compound(
            vec![
                NamePart {
                    role: PartRole::Given,
                    draft: d.clone(),
                },
                NamePart {
                    role: PartRole::Family,
                    draft: d,
                },
            ],
            Gender::M,
            true,
            None,
            " ",
        );
        let cf = NullInflector.inflect(&c, NameKind::Person, None, Number::Sg);
        assert_eq!(cf.parts.len(), 2);
        assert_eq!(cf.sg, vec!["Dor Dor".to_string()]);
        assert_eq!(NullInflector.plural_category(1), PluralCategory::One);
        assert_eq!(NullInflector.plural_category(5), PluralCategory::Other);
    }

    #[test]
    fn gender_guess() {
        assert_eq!(guess_gender("Anna", NameKind::Person).0, Gender::F);
        assert_eq!(guess_gender("Анна", NameKind::Person).0, Gender::F);
        assert_eq!(guess_gender("Zhenya Schulz", NameKind::Person).0, Gender::M);
        assert_eq!(
            guess_gender("Обь", NameKind::Place),
            (Gender::F, vec![Gender::M, Gender::F])
        );
        assert_eq!(guess_gender("Ivanovo", NameKind::Place).0, Gender::N);
        assert_eq!(
            guess_gender("Tavrisk", NameKind::Street),
            (Gender::M, vec![])
        );
    }
}
