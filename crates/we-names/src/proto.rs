//! Proto-languages (s05 3.2): one per (world, family), shared by its daughters.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use we_core::rng::{SeqRng, Stream};

use crate::domains;
use crate::key::{FamilyId, Slot};
use crate::meaning::{meanings, MeaningId};
use crate::phoneme::{
    Morph, Phoneme, SyllableTemplate, BAD_CLUSTERS, CODA_POOL, CORE_CONS, LINK_PREF, LIQUIDS,
    PROTO_CONS, STOPS, TEMPLATE_POOL,
};
use crate::rngx::{choice, randint, sample, weighted, zipf};

/// Probability that a proto root has one syllable (s05 3.2 step 8: `random() < 0.55`).
pub const ONE_SYLLABLE_ROOT_P: f64 = 0.55;
/// Probability that e and o each join the vowel inventory (s05 3.2 step 3).
pub const EXTRA_VOWEL_P: f64 = 0.7;
/// Proto-morpheme candidates per slot.
pub const MORPHEMES_PER_SLOT: usize = 3;
/// Spare proto-morphemes searched when cleaning rough morphemes (s05 3.4: i = 3..259).
pub const SPARE_MORPHEMES: u32 = 256;

/// A proto-language: sounds, templates, proto roots and proto morphemes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProtoLanguage {
    pub family: FamilyId,
    /// Onset consonants with Zipf-like weights (10..=15 entries).
    pub consonants: Vec<(Phoneme, f64)>,
    /// Vowels with weights (3..=5).
    pub vowels: Vec<(Phoneme, f64)>,
    /// Coda consonants (2..=4).
    pub codas: Vec<Phoneme>,
    /// Syllable templates (2..=4), the first is CV.
    pub templates: Vec<SyllableTemplate>,
    pub link_vowel: Phoneme,
    pub link_cons: Phoneme,
    /// One root per meaning, indexed by `MeaningId`.
    pub roots: Vec<Morph>,
    /// Three candidate morphemes per slot.
    pub morphemes: BTreeMap<Slot, Vec<Morph>>,
}

fn fam_stream(fam: FamilyId, d: we_core::rng::Domain) -> Stream {
    Stream::root(fam.world).domain(d).sub(fam.index)
}

impl ProtoLanguage {
    /// Generate the proto-language of a family (s05 3.2, draw order as listed there).
    pub fn generate(fam: FamilyId) -> ProtoLanguage {
        let mut r = fam_stream(fam, domains::PROTO).seq();
        // 1. consonants
        let extra: Vec<Phoneme> = PROTO_CONS
            .iter()
            .copied()
            .filter(|c| !CORE_CONS.contains(c))
            .collect();
        let n_extra = randint(&mut r, 5, 9) as usize;
        let mut cons: Vec<Phoneme> = CORE_CONS.to_vec();
        cons.extend(sample(&mut r, &extra, n_extra));
        // 2. a liquid is guaranteed
        if !cons.iter().any(|c| LIQUIDS.contains(c)) {
            if let Some(&l) = choice(&mut r, &LIQUIDS) {
                cons.push(l);
            }
        }
        // 3. vowels
        let mut vowels = vec![Phoneme::A, Phoneme::I, Phoneme::U];
        for v in [Phoneme::E, Phoneme::O] {
            if r.unit() < EXTRA_VOWEL_P {
                vowels.push(v);
            }
        }
        // 4. codas (j is always coda-eligible)
        let coda_ok: Vec<Phoneme> = CODA_POOL
            .iter()
            .copied()
            .filter(|c| cons.contains(c) || *c == Phoneme::J)
            .collect();
        let n_codas = randint(&mut r, 2, 4) as usize;
        let codas = sample(&mut r, &coda_ok, n_codas.min(coda_ok.len()));
        // 5. templates
        let n_t = randint(&mut r, 1, 3) as usize;
        let mut templates = vec![SyllableTemplate::CV];
        templates.extend(sample(&mut r, &TEMPLATE_POOL, n_t));
        // Guard kept from Python (B4: dead in practice since stops and liquids are always present).
        if !cons.iter().any(|c| STOPS.contains(c)) || !cons.iter().any(|c| LIQUIDS.contains(c)) {
            templates.retain(|t| !matches!(t, SyllableTemplate::CCV | SyllableTemplate::CCVC));
            if templates.is_empty() {
                templates = vec![SyllableTemplate::CV, SyllableTemplate::CVC];
            }
        }
        if templates.len() < 2 {
            templates.push(SyllableTemplate::CVC);
        }
        // 6. weights
        let consonants = zipf(&mut r, &cons);
        let vowel_w = zipf(&mut r, &vowels);
        // 7. linking sounds
        let link_vowel = choice(&mut r, &vowels).copied().unwrap_or(Phoneme::A);
        let pref: Vec<Phoneme> = cons
            .iter()
            .copied()
            .filter(|c| LINK_PREF.contains(c))
            .collect();
        let link_pool = if pref.is_empty() { cons.clone() } else { pref };
        let link_cons = choice(&mut r, &link_pool).copied().unwrap_or(Phoneme::N);
        let mut p = ProtoLanguage {
            family: fam,
            consonants,
            vowels: vowel_w,
            codas,
            templates,
            link_vowel,
            link_cons,
            roots: Vec::new(),
            morphemes: BTreeMap::new(),
        };
        // 8. roots, per meaning in table order (independent streams)
        let mut roots = Vec::with_capacity(meanings().len());
        for m in meanings() {
            let one = Stream::root(fam.world)
                .domain(domains::RLEN)
                .sub((fam.index, m.key))
                .unit_at(0)
                < ONE_SYLLABLE_ROOT_P;
            let mut rr = Stream::root(fam.world)
                .domain(domains::ROOT)
                .sub((fam.index, m.key))
                .seq();
            roots.push(p.syllables(&mut rr, if one { 1 } else { 2 }));
        }
        p.roots = roots;
        // 9. proto-morphemes
        let mut morphemes = BTreeMap::new();
        for slot in Slot::ALL {
            let v: Vec<Morph> = (0..MORPHEMES_PER_SLOT as u32)
                .map(|i| p.spare_morpheme(slot, i))
                .collect();
            morphemes.insert(slot, v);
        }
        p.morphemes = morphemes;
        p
    }

    /// Onset consonants (j excluded) with weights.
    pub fn onsets(&self) -> Vec<(Phoneme, f64)> {
        self.consonants
            .iter()
            .copied()
            .filter(|(c, _)| *c != Phoneme::J)
            .collect()
    }

    /// Proto-morpheme i of a slot from its own streams (shape stream, fill stream). For i < 3 this is the
    /// stored candidate; higher i are the spares of s05 3.4.
    pub fn spare_morpheme(&self, slot: Slot, i: u32) -> Morph {
        let mut rs = Stream::root(self.family.world)
            .domain(domains::SHAPE)
            .sub((self.family.index, slot, i))
            .seq();
        let shape = weighted(&mut rs, slot.shapes()).unwrap_or("a");
        let mut rm = Stream::root(self.family.world)
            .domain(domains::MORPH)
            .sub((self.family.index, slot, i))
            .seq();
        self.shape_fill(&mut rm, shape)
    }

    /// Proto root of a meaning.
    pub fn root(&self, m: MeaningId) -> Option<&Morph> {
        self.roots.get(usize::from(m.0))
    }

    /// `n` syllables from the family templates (s05 3.2 `syllables`).
    pub fn syllables(&self, r: &mut SeqRng, n: usize) -> Morph {
        let onsets = self.onsets();
        let stops: Vec<(Phoneme, f64)> = onsets
            .iter()
            .copied()
            .filter(|(c, _)| STOPS.contains(c))
            .collect();
        let liquids: Vec<(Phoneme, f64)> = onsets
            .iter()
            .copied()
            .filter(|(c, _)| LIQUIDS.contains(c))
            .collect();
        let mut out = Morph::new();
        for i in 0..n {
            let t = choice(r, &self.templates)
                .copied()
                .unwrap_or(SyllableTemplate::CV);
            let mut s: String = t.as_str().to_string();
            if s.starts_with('V') && (i > 0 || r.unit() < 0.5) {
                s.insert(0, 'C');
            }
            let rest: &str = if let Some(after) = s.strip_prefix("CC") {
                let first = weighted(r, &stops);
                let liq: Vec<(Phoneme, f64)> = liquids
                    .iter()
                    .copied()
                    .filter(|(c, _)| first.is_none_or(|f| !BAD_CLUSTERS.contains(&(f, *c))))
                    .collect();
                match first {
                    Some(f) if !liq.is_empty() => {
                        out.push(f);
                        if let Some(l) = weighted(r, &liq) {
                            out.push(l);
                        }
                    }
                    _ => {
                        if let Some(c) = weighted(r, &onsets) {
                            out.push(c);
                        }
                    }
                }
                after
            } else if let Some(after) = s.strip_prefix('C') {
                if let Some(c) = weighted(r, &onsets) {
                    out.push(c);
                }
                after
            } else {
                &s[..]
            };
            if let Some(v) = weighted(r, &self.vowels) {
                out.push(v);
            }
            if rest.ends_with('C') && rest.len() > 1 {
                if let Some(&c) = choice(r, &self.codas) {
                    out.push(c);
                }
            }
        }
        out
    }

    /// Fill a morpheme shape (s05 3.2 `shape_fill`).
    pub fn shape_fill(&self, r: &mut SeqRng, shape: &str) -> Morph {
        let onsets = self.onsets();
        let mut out = Morph::new();
        for ch in shape.chars() {
            let p = match ch {
                'C' => weighted(r, &onsets),
                'K' => choice(r, &self.codas).copied(),
                'V' => weighted(r, &self.vowels),
                'a' => Some(Phoneme::A),
                'e' => Some(Phoneme::E),
                'i' => Some(Phoneme::I),
                'o' => Some(Phoneme::O),
                'u' => Some(Phoneme::U),
                _ => None,
            };
            if let Some(p) = p {
                out.push(p);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::WorldSeed;

    #[test]
    fn proto_ranges() {
        for w in [42u64, 7, 100, 5, 2026] {
            for f in 0..3 {
                let p = ProtoLanguage::generate(FamilyId {
                    world: WorldSeed(w),
                    index: f,
                });
                assert!(
                    (10..=15).contains(&p.consonants.len()),
                    "{}",
                    p.consonants.len()
                );
                assert!((3..=5).contains(&p.vowels.len()));
                assert!((2..=4).contains(&p.codas.len()));
                assert!((2..=4).contains(&p.templates.len()));
                assert_eq!(p.templates[0], SyllableTemplate::CV);
                assert!(p.consonants.iter().all(|(_, w)| *w > 0.0));
                assert!(p.vowels.iter().all(|(v, w)| v.is_vowel() && *w > 0.0));
                assert!(p.consonants.iter().any(|(c, _)| LIQUIDS.contains(c)));
                for c in CORE_CONS {
                    assert!(p.consonants.iter().any(|(x, _)| *x == c));
                }
                assert_eq!(p.roots.len(), meanings().len());
                assert!(p
                    .roots
                    .iter()
                    .all(|r| !r.is_empty() && r.iter().any(|x| x.is_vowel())));
                assert_eq!(p.morphemes.len(), Slot::ALL.len());
                assert!(p
                    .morphemes
                    .values()
                    .all(|v| v.len() == 3 && v.iter().all(|m| !m.is_empty())));
            }
        }
    }

    #[test]
    fn proto_is_deterministic_and_family_specific() {
        let a = ProtoLanguage::generate(FamilyId {
            world: WorldSeed(42),
            index: 0,
        });
        let b = ProtoLanguage::generate(FamilyId {
            world: WorldSeed(42),
            index: 0,
        });
        let c = ProtoLanguage::generate(FamilyId {
            world: WorldSeed(42),
            index: 1,
        });
        let d = ProtoLanguage::generate(FamilyId {
            world: WorldSeed(43),
            index: 0,
        });
        assert_eq!(a, b);
        assert_ne!(a.roots, c.roots);
        assert_ne!(a.roots, d.roots);
        assert_eq!(a.spare_morpheme(Slot::City, 1), a.morphemes[&Slot::City][1]);
    }
}
