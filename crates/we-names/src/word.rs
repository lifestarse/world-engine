//! Word and name generation (s05 3.5).

use serde::{Deserialize, Serialize};
use we_core::rng::{SeqRng, Stream};

use crate::change::evolve;
use crate::domains;
use crate::error::NameError;
use crate::key::{Gender, NameKey, NameKind, Number, Sex, Slot};
use crate::language::Language;
use crate::meaning::{meanings, MeaningId, Terrain};
use crate::ortho::Filter;
use crate::phoneme::{morph_text, stress_of, vowel_count, Morph, Phoneme};
use crate::record::NameDraft;
use crate::rngx::{choice, randint, weighted};

/// s05 3.5 `ATTEMPTS`.
pub const ATTEMPTS: u16 = 64;
/// s05 3.5 `MAX_SYLLABLES`.
pub const MAX_SYLLABLES: u8 = 4;
/// s05 3.5 `MAX_LETTERS`, counted in phonemes (B6: core limits are phonemic).
pub const MAX_PHONEMES: u8 = 12;
/// Probability that a root of an animate name is a meaningless syllable string (s05 3.5 step 2).
pub const MEANINGLESS_ROOT_P: f64 = 0.6;
/// Syllable counts of a meaningless root, chosen uniformly (s05 3.5: `choice([1,1,2])`).
pub const MEANINGLESS_SYLLABLES: [usize; 3] = [1, 1, 2];
/// Probability of an extra 1-syllable stem in a person name (s05 3.5 step 3).
pub const PERSON_EXTRA_STEM_P: f64 = 0.3;
/// \[NEW\] Weight boost per matching terrain tag of a meaning (s05 8.7). // [unverified]
pub const TERRAIN_BOOST: f64 = 3.0;

/// Generator limits.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Limits {
    pub max_syllables: u8,
    pub max_phonemes: u8,
    pub attempts: u16,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_syllables: MAX_SYLLABLES,
            max_phonemes: MAX_PHONEMES,
            attempts: ATTEMPTS,
        }
    }
}

/// What to generate.
#[derive(Clone, Copy, Debug)]
pub struct WordSpec<'a> {
    pub lang: &'a Language,
    pub kind: NameKind,
    pub key: &'a NameKey,
    pub sex: Option<Sex>,
    /// \[NEW\] Uniqueness variant (s05 8.6); 0 = the plain name.
    pub variant: u16,
    /// \[NEW\] Neighbouring language and contact intensity in permille (s05 8.4 loanwords).
    pub contact: Option<(&'a Language, u16)>,
    /// \[NEW\] Terrain tags of the named location (s05 8.7).
    pub terrain: &'a [Terrain],
}

/// How a word was built (s05 4 `WordTrace`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WordTrace {
    pub attempt: u16,
    pub link: Phoneme,
    pub slot: Slot,
    pub morpheme: Morph,
    pub morpheme_gender: Gender,
    pub stems: Vec<Morph>,
    /// Meanings whose root was borrowed from the contact language.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub loans: Vec<MeaningId>,
    #[serde(default)]
    pub variant: u16,
}

struct Attempt {
    stems: Vec<Morph>,
    meanings: Vec<MeaningId>,
    loans: Vec<MeaningId>,
    morph: Morph,
}

/// Join pieces (s05 3.5 step 1): consonant+consonant inserts `link_vowel`, vowel+vowel inserts `link`.
/// Returns the tokens and whether `link` was used.
pub fn join(pieces: &[&[Phoneme]], link_vowel: Phoneme, link: Phoneme) -> (Morph, bool) {
    let mut out = Morph::new();
    let mut used = false;
    for piece in pieces {
        if let (Some(&last), Some(&first)) = (out.last(), piece.first()) {
            if last.is_consonant() && first.is_consonant() {
                out.push(link_vowel);
            } else if last.is_vowel() && first.is_vowel() {
                out.push(link);
                used = true;
            }
        }
        out.extend_from_slice(piece);
    }
    (out, used)
}

/// Gender a slot morpheme sets by itself (s05 3.5 `morpheme_gender`).
pub fn morpheme_gender(slot: Slot, morph: &[Phoneme], sex: Option<Sex>) -> Gender {
    let sex_g = sex.map(Sex::gender).unwrap_or(Gender::M);
    let generic = slot.generic().unwrap_or(sex_g);
    let Some(&last) = morph.last() else {
        return generic;
    };
    if last.is_vowel() && last != Phoneme::A {
        return generic;
    }
    if slot.is_personal() {
        return sex_g;
    }
    if last == Phoneme::A {
        Gender::F
    } else {
        Gender::M
    }
}

/// (gender, indeclinable hint) from the word ending (s05 3.5 `classify`, on phonemes): a final vowel other
/// than a gives the generic gender and indeclinable; a final a is feminine (persons: the sex) and declinable
/// unless stressed after a vowel; a final consonant is masculine (persons: the sex, feminine indeclinable).
pub fn classify(
    tokens: &[Phoneme],
    kind: NameKind,
    slot: Slot,
    sex: Option<Sex>,
    stress: u8,
) -> (Gender, bool) {
    let sex_g = sex.map(Sex::gender).unwrap_or(Gender::M);
    let person = kind == NameKind::Person;
    let generic = if person {
        sex_g
    } else {
        slot.generic().unwrap_or(sex_g)
    };
    let n = tokens.len();
    let Some(&last) = tokens.last() else {
        return (generic, true);
    };
    if last.is_vowel() && last != Phoneme::A {
        return (generic, true);
    }
    if last == Phoneme::A {
        let sav = usize::from(stress) == vowel_count(tokens) && n > 1 && tokens[n - 2].is_vowel();
        let g = if person { sex_g } else { Gender::F };
        return (if sav { generic } else { g }, sav);
    }
    if person {
        (sex_g, sex == Some(Sex::F))
    } else {
        (Gender::M, false)
    }
}

fn attempt(spec: &WordSpec<'_>, slot: Slot, pool: &[(MeaningId, f64)], a: u16) -> Attempt {
    let lang = spec.lang;
    let mut r: SeqRng = Stream::root(lang.id.world)
        .domain(domains::WORD)
        .sub((lang.id, spec.kind, spec.key, spec.sex, spec.variant, a))
        .seq();
    let (lo, hi) = spec.kind.roots();
    let n_roots = randint(&mut r, i64::from(lo), i64::from(hi));
    let animate = spec.kind.is_animate();
    let mut stems = Vec::new();
    let mut used: Vec<MeaningId> = Vec::new();
    let mut loans = Vec::new();
    for _ in 0..n_roots {
        if animate && r.unit() < MEANINGLESS_ROOT_P {
            let n = choice(&mut r, &MEANINGLESS_SYLLABLES).copied().unwrap_or(1);
            stems.push(evolve(&lang.changes, &lang.proto.syllables(&mut r, n)));
            continue;
        }
        let cands: Vec<(MeaningId, f64)> = pool
            .iter()
            .copied()
            .filter(|(m, _)| !used.contains(m))
            .collect();
        let mid = if spec.terrain.is_empty() {
            choice(&mut r, &cands).map(|x| x.0)
        } else {
            weighted(&mut r, &cands)
        };
        let Some(mid) = mid else { continue };
        let mut stem = lang.root(mid).cloned().unwrap_or_default();
        if let Some((nb, permille)) = spec.contact {
            if r.unit() < f64::from(permille) / 1000.0 {
                if let Some(loan) = nb.root(mid) {
                    stem = loan.clone();
                    loans.push(mid);
                }
            }
        }
        stems.push(stem);
        used.push(mid);
    }
    if spec.kind == NameKind::Person && r.unit() < PERSON_EXTRA_STEM_P {
        stems.push(evolve(&lang.changes, &lang.proto.syllables(&mut r, 1)));
    }
    let morph = choice(&mut r, lang.morphemes(slot))
        .cloned()
        .unwrap_or_default();
    Attempt {
        stems,
        meanings: used,
        loans,
        morph,
    }
}

/// Generate a word (s05 3.5). `extra_forbidden` adds substrings for this call only (Python `explain(stop=)`).
pub fn generate(
    spec: &WordSpec<'_>,
    limits: Limits,
    filter: &Filter,
    extra_forbidden: &[String],
) -> Result<(NameDraft, WordTrace), NameError> {
    let sex = match spec.kind {
        NameKind::Person => Some(spec.sex.ok_or(NameError::SexRequired)?),
        _ => None,
    };
    let spec = WordSpec { sex, ..*spec };
    let slot = Slot::of(spec.kind, spec.key, sex).ok_or(NameError::SexRequired)?;
    let animate = spec.kind.is_animate();
    let pool: Vec<(MeaningId, f64)> = meanings()
        .iter()
        .filter(|m| if animate { m.for_people } else { m.for_places })
        .map(|m| {
            let hits = m
                .terrain
                .iter()
                .filter(|t| spec.terrain.contains(t))
                .count();
            (m.id, 1.0 + TERRAIN_BOOST * hits as f64)
        })
        .collect();
    let lang = spec.lang;
    let links = lang.link_options();
    let orth = filter.orthography();
    let mut tries: Vec<Attempt> = Vec::new();
    for (li, &link) in links.iter().enumerate() {
        for a in 0..limits.attempts {
            if tries.len() <= usize::from(a) {
                tries.push(attempt(&spec, slot, &pool, a));
            }
            let t = &tries[usize::from(a)];
            let mut pieces: Vec<&[Phoneme]> = t.stems.iter().map(|s| s.as_slice()).collect();
            pieces.push(t.morph.as_slice());
            let (tokens, used_link) = join(&pieces, lang.proto.link_vowel, link);
            // B5: a later link only matters where a vowel-vowel junction exists.
            if li > 0 && !used_link {
                continue;
            }
            if vowel_count(&tokens) > usize::from(limits.max_syllables)
                || tokens.len() > usize::from(limits.max_phonemes)
            {
                continue;
            }
            if tokens.is_empty() {
                continue;
            }
            let display = orth.render(&tokens);
            if filter.text_hit_with(&display, extra_forbidden) || orth.is_common_word(&display) {
                continue;
            }
            let stress = stress_of(lang.stress, &tokens);
            let (gender, indeclinable) = classify(&tokens, spec.kind, slot, sex, stress);
            let draft = NameDraft {
                src: morph_text(&tokens),
                phonemes: Some(tokens),
                display,
                gender,
                animate,
                stress: Some(stress),
                indeclinable,
                meanings: t.meanings.clone(),
                number: Number::Sg,
                order: None,
                parts: Vec::new(),
                lexeme: None,
            };
            let trace = WordTrace {
                attempt: a,
                link,
                slot,
                morpheme: t.morph.clone(),
                morpheme_gender: morpheme_gender(slot, &t.morph, sex),
                stems: t.stems.clone(),
                loans: t.loans.clone(),
                variant: spec.variant,
            };
            return Ok((draft, trace));
        }
    }
    Err(NameError::Exhausted {
        lang: lang.id.text(),
        kind: spec.kind.as_str().to_string(),
        key: spec.key.canonical(),
        attempts: limits.attempts,
        links: links.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use Phoneme::*;

    #[test]
    fn join_rules() {
        let (t, used) = join(&[&[K, A, L], &[M, O]], E, N);
        assert_eq!(t.as_slice(), &[K, A, L, E, M, O]);
        assert!(!used);
        let (t, used) = join(&[&[K, A], &[O, R]], E, N);
        assert_eq!(t.as_slice(), &[K, A, N, O, R]);
        assert!(used);
        let (t, _) = join(&[&[], &[A]], E, N);
        assert_eq!(t.as_slice(), &[A]);
    }

    #[test]
    fn genders() {
        assert_eq!(morpheme_gender(Slot::City, &[A], None), Gender::F);
        assert_eq!(morpheme_gender(Slot::City, &[O], None), Gender::M);
        assert_eq!(morpheme_gender(Slot::River, &[I], None), Gender::F);
        assert_eq!(morpheme_gender(Slot::Workplace, &[O], None), Gender::N);
        assert_eq!(
            morpheme_gender(Slot::Female, &[A, K], Some(Sex::F)),
            Gender::F
        );
        assert_eq!(morpheme_gender(Slot::Family, &[A, K], None), Gender::M);
        assert_eq!(
            classify(&[K, A, L, A], NameKind::Place, Slot::City, None, 1),
            (Gender::F, false)
        );
        assert_eq!(
            classify(&[K, A, L, O], NameKind::Place, Slot::City, None, 1),
            (Gender::M, true)
        );
        assert_eq!(
            classify(&[K, A, L], NameKind::Person, Slot::Female, Some(Sex::F), 1),
            (Gender::F, true)
        );
        assert_eq!(
            classify(&[K, A, L], NameKind::Place, Slot::City, None, 1),
            (Gender::M, false)
        );
    }
}
