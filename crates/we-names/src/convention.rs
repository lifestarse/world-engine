//! \[NEW\] Naming conventions as data (s05 8.5) for procedural languages: part order, patronymic from the real
//! parent (fixes B3), surname inheritance through the kin graph, marriage rule, given-name reuse (namesakes)
//! and earned epithets. Each language draws its convention from its own stream; split daughters inherit it.

use serde::{Deserialize, Serialize};
use we_core::rng::Stream;

use crate::bank::CultureCode;
use crate::domains;
use crate::key::{Gender, LanguageId, NameKey, NameOrder, Number, Sex, Slot};
use crate::language::Language;
use crate::meaning::MeaningId;
use crate::ortho::Filter;
use crate::phoneme::{morph_text, stress_of, Morph, Phoneme};
use crate::record::NameDraft;
use crate::rngx::{randint, weighted};
use crate::word::{classify, join, Limits};

/// Which line a surname follows.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SurnameRule {
    Patrilineal,
    Matrilineal,
    /// The household / house name.
    House,
    /// No family names.
    None,
}

/// Which parent a patronymic (matronymic) names.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParentName {
    None,
    Father,
    Mother,
}

/// What a married person's family name becomes.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarriageRule {
    Keep,
    Take,
    Double,
}

/// Naming convention of a procedural language.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Convention {
    pub order: NameOrder,
    pub surname: SurnameRule,
    pub patronymic: ParentName,
    pub marriage: MarriageRule,
    /// Chance (permille) that a child is named after one of the namesakes offered (grandparents).
    pub namesake_permille: u16,
    /// Renown (permille) from which an earned epithet is part of the name.
    pub epithet_permille: u16,
}

/// Share of languages with given-family order. // [unverified]
pub const GIVEN_FAMILY_P: f64 = 0.7;
/// Surname rule weights. // [unverified]
pub const SURNAME_WEIGHTS: [(SurnameRule, f64); 4] = [
    (SurnameRule::Patrilineal, 55.0),
    (SurnameRule::Matrilineal, 10.0),
    (SurnameRule::House, 15.0),
    (SurnameRule::None, 20.0),
];
/// Patronymic weights. // [unverified]
pub const PATRONYMIC_WEIGHTS: [(ParentName, f64); 3] = [
    (ParentName::None, 60.0),
    (ParentName::Father, 30.0),
    (ParentName::Mother, 10.0),
];
/// Marriage rule weights. // [unverified]
pub const MARRIAGE_WEIGHTS: [(MarriageRule, f64); 3] = [
    (MarriageRule::Keep, 40.0),
    (MarriageRule::Take, 45.0),
    (MarriageRule::Double, 15.0),
];
/// Namesake chance range (permille). // [unverified]
pub const NAMESAKE_PERMILLE: (i64, i64) = (0, 300);
/// Epithet threshold range (permille of renown). // [unverified]
pub const EPITHET_PERMILLE: (i64, i64) = (700, 950);

impl Convention {
    /// Draw the convention of a language (keyed on its base language).
    pub fn draw(id: LanguageId) -> Convention {
        let mut r = Stream::root(id.world)
            .domain(domains::CONVENTION)
            .sub(id.base_of())
            .seq();
        let order = if r.unit() < GIVEN_FAMILY_P {
            NameOrder::GivenFamily
        } else {
            NameOrder::FamilyGiven
        };
        let surname = weighted(&mut r, &SURNAME_WEIGHTS).unwrap_or(SurnameRule::Patrilineal);
        let patronymic = weighted(&mut r, &PATRONYMIC_WEIGHTS).unwrap_or(ParentName::None);
        let marriage = weighted(&mut r, &MARRIAGE_WEIGHTS).unwrap_or(MarriageRule::Keep);
        let namesake_permille = randint(&mut r, NAMESAKE_PERMILLE.0, NAMESAKE_PERMILLE.1) as u16;
        let epithet_permille = randint(&mut r, EPITHET_PERMILLE.0, EPITHET_PERMILLE.1) as u16;
        Convention {
            order,
            surname,
            patronymic,
            marriage,
            namesake_permille,
            epithet_permille,
        }
    }
}

/// A full person name request (s05 8.5). The kin graph lives in society; the caller passes what it knows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersonNameRequest {
    pub lang: LanguageId,
    pub key: NameKey,
    pub sex: Sex,
    /// Uniqueness variant of the given name.
    #[serde(default)]
    pub variant: u16,
    /// Lineage keys (family names are words of kind Family for these keys, so a line keeps its name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub father_line: Option<NameKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mother_line: Option<NameKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub house: Option<NameKey>,
    /// Given names of the parents (for patronymics).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub father_given: Option<NameDraft>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mother_given: Option<NameDraft>,
    /// Given names a child may be named after (grandparents, in kin order).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub namesakes: Vec<NameDraft>,
    /// Spouse's family-name draft and whether the person is married.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spouse_family: Option<NameDraft>,
    #[serde(default)]
    pub married: bool,
    /// Trait meaning (brave, wise...) and renown in permille.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renown: Option<(MeaningId, u16)>,
    /// Real-name bank culture (Earth-like worlds only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub culture: Option<CultureCode>,
}

impl PersonNameRequest {
    /// A request with no kin information.
    pub fn new(lang: LanguageId, key: NameKey, sex: Sex) -> PersonNameRequest {
        PersonNameRequest {
            lang,
            key,
            sex,
            variant: 0,
            father_line: None,
            mother_line: None,
            house: None,
            father_given: None,
            mother_given: None,
            namesakes: Vec::new(),
            spouse_family: None,
            married: false,
            renown: None,
            culture: None,
        }
    }
}

fn try_links(
    lang: &Language,
    pieces: &[&[Phoneme]],
    filter: &Filter,
    limits: Limits,
) -> Option<Morph> {
    for link in lang.link_options() {
        let (tokens, _) = join(pieces, lang.proto.link_vowel, link);
        if tokens.len() > usize::from(limits.max_phonemes) + 4 {
            continue;
        }
        let display = filter.orthography().render(&tokens);
        if !filter.text_hit(&display) && !filter.orthography().is_common_word(&display) {
            return Some(tokens);
        }
    }
    None
}

fn draft_of(lang: &Language, tokens: Morph, slot: Slot, sex: Sex, filter: &Filter) -> NameDraft {
    let stress = stress_of(lang.stress, &tokens);
    let (gender, indeclinable) = classify(
        &tokens,
        crate::key::NameKind::Person,
        slot,
        Some(sex),
        stress,
    );
    NameDraft {
        src: morph_text(&tokens),
        display: filter.orthography().render(&tokens),
        phonemes: Some(tokens),
        gender,
        animate: true,
        stress: Some(stress),
        indeclinable,
        meanings: Vec::new(),
        number: Number::Sg,
        order: None,
        parts: Vec::new(),
        lexeme: None,
    }
}

/// Patronymic from a parent's given name: the parent's stem (final vowel dropped) + the language's
/// patronymic morpheme for the bearer's sex. A stem in a consonant and a morpheme in a vowel have one written form;
/// when it is forbidden, the language's link vowel and a link consonant part them. None if the parent's name has no phonemes (a bank name) or
/// every link is forbidden.
pub fn patronymic(
    lang: &Language,
    parent_given: &NameDraft,
    sex: Sex,
    filter: &Filter,
    limits: Limits,
) -> Option<NameDraft> {
    let ph = parent_given.phonemes.as_ref()?;
    let mut stem: Morph = ph.clone();
    if stem.len() > 1 && stem.last().is_some_and(|p| p.is_vowel()) {
        stem.pop();
    }
    let ms = lang.morphemes(Slot::Patronymic);
    let idx = match sex {
        Sex::M => 0,
        Sex::F => 1,
    };
    let m = ms.get(idx).or_else(|| ms.first())?;
    let glue = [lang.proto.link_vowel];
    let tokens = try_links(lang, &[&stem, m], filter, limits)
        .or_else(|| try_links(lang, &[&stem, &glue, m], filter, limits))?;
    let mut d = draft_of(lang, tokens, Slot::Patronymic, sex, filter);
    d.gender = sex.gender();
    Some(d)
}

/// Earned epithet: root of the trait meaning + the language's epithet morpheme.
pub fn epithet(
    lang: &Language,
    meaning: MeaningId,
    sex: Sex,
    filter: &Filter,
    limits: Limits,
) -> Option<NameDraft> {
    let root = lang.root(meaning)?;
    let m = lang.morphemes(Slot::Epithet).first()?;
    let tokens = try_links(lang, &[root, m], filter, limits)?;
    let mut d = draft_of(lang, tokens, Slot::Epithet, sex, filter);
    d.meanings = vec![meaning];
    d.gender = sex.gender();
    Some(d)
}

/// Pick a namesake given name (one draw in the person stream), or None.
pub fn namesake(
    lang: &Language,
    key: &NameKey,
    conv: &Convention,
    offered: &[NameDraft],
) -> Option<NameDraft> {
    if offered.is_empty() {
        return None;
    }
    let s = Stream::root(lang.id.world)
        .domain(domains::PERSON)
        .sub((lang.id, key, "namesake"));
    if !s.chance(0u64, f64::from(conv.namesake_permille) / 1000.0) {
        return None;
    }
    s.pick(1u64, offered).cloned()
}

/// Gender helper for family parts: family names of procedural languages are not gendered.
pub fn family_part_gender(_sex: Sex) -> Gender {
    Gender::M
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::WorldSeed;

    #[test]
    fn conventions_vary_and_are_deterministic() {
        let mut orders = std::collections::BTreeSet::new();
        let mut surnames = std::collections::BTreeSet::new();
        for k in 0..40 {
            let id = LanguageId::base(WorldSeed(42), k);
            let c = Convention::draw(id);
            assert_eq!(c, Convention::draw(id));
            assert!(c.namesake_permille <= 300);
            assert!((700..=950).contains(&c.epithet_permille));
            orders.insert(c.order);
            surnames.insert(c.surname);
        }
        assert_eq!(orders.len(), 2);
        assert!(surnames.len() >= 3);
    }
}
