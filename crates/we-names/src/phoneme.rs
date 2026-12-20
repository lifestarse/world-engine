//! Phonology core (s05 2.2): the phoneme inventory, feature descriptors and the fixed pools the
//! generator samples from. The order of every pool is part of the RNG contract.

use serde::{Deserialize, Serialize};
use smallvec::SmallVec;
use we_core::rng::{KeyHasher, KeyPart};

use crate::keytag;

/// The 25 phonemes of the Python generator: 5 vowels and 20 consonants (digraph phonemes sh zh ch ts and
/// the glide j). Serialized by their phoneme names ("a", "sh").
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phoneme {
    A,
    E,
    I,
    O,
    U,
    P,
    B,
    T,
    D,
    K,
    G,
    M,
    N,
    S,
    Z,
    F,
    V,
    H,
    L,
    R,
    Sh,
    Zh,
    Ch,
    Ts,
    J,
}

use Phoneme::*;

/// A morpheme or a whole word as a phoneme sequence.
pub type Morph = SmallVec<[Phoneme; 8]>;

/// Build a [Morph] from a slice.
pub fn morph(p: &[Phoneme]) -> Morph {
    Morph::from_slice(p)
}

/// Phoneme names joined without separator (the Python "src" form, for example "lulat").
pub fn morph_text(p: &[Phoneme]) -> String {
    p.iter().map(|x| x.name()).collect()
}

/// Number of vowel phonemes (= syllables).
pub fn vowel_count(p: &[Phoneme]) -> usize {
    p.iter().filter(|x| x.is_vowel()).count()
}

/// s05 2.2 `VOWELS`.
pub const VOWELS: [Phoneme; 5] = [A, E, I, O, U];
/// s05 2.2 `PROTO_CONS` (order matters for sampling).
pub const PROTO_CONS: [Phoneme; 16] = [P, B, T, D, K, G, M, N, S, Z, F, V, H, L, R, Sh];
/// s05 2.2 `CORE_CONS`: always present in a proto-language.
pub const CORE_CONS: [Phoneme; 5] = [T, K, N, M, S];
/// s05 2.2 `STOPS`: F counts as a "stop" for CC onsets.
pub const STOPS: [Phoneme; 7] = [P, B, T, D, K, G, F];
/// s05 2.2 `LIQUIDS`.
pub const LIQUIDS: [Phoneme; 2] = [R, L];
/// s05 2.2 `BAD_CLUSTERS`: onset clusters never formed.
pub const BAD_CLUSTERS: [(Phoneme, Phoneme); 2] = [(T, L), (D, L)];
/// s05 2.2 `CODA_POOL`.
pub const CODA_POOL: [Phoneme; 9] = [N, M, R, L, S, K, T, J, Sh];
/// Preferred linking consonants (s05 3.5 `link_options`, 3.2 step 7).
pub const LINK_PREF: [Phoneme; 5] = [N, R, L, V, S];

/// Place of articulation \[NEW\] (s05 8.2 feature-based phonemes).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    Bilabial,
    Labiodental,
    Alveolar,
    Postalveolar,
    Palatal,
    Velar,
    Glottal,
}

/// Manner of articulation \[NEW\].
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Manner {
    Stop,
    Affricate,
    Fricative,
    Nasal,
    Lateral,
    Rhotic,
    Glide,
}

/// Vowel height \[NEW\].
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Height {
    Close,
    Mid,
    Open,
}

/// Vowel backness \[NEW\].
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Backness {
    Front,
    Central,
    Back,
}

/// Distinctive features of a phoneme \[NEW\] (s05 8.2). Sound changes are expressed as feature rules
/// over these; the ten Python change kinds are presets (see `change`).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Features {
    Consonant {
        place: Place,
        manner: Manner,
        voiced: bool,
    },
    Vowel {
        height: Height,
        backness: Backness,
        rounded: bool,
    },
}

impl Phoneme {
    /// All phonemes in declaration order.
    pub const ALL: [Phoneme; 25] = [
        A, E, I, O, U, P, B, T, D, K, G, M, N, S, Z, F, V, H, L, R, Sh, Zh, Ch, Ts, J,
    ];

    pub fn is_vowel(self) -> bool {
        matches!(self, A | E | I | O | U)
    }
    pub fn is_consonant(self) -> bool {
        !self.is_vowel()
    }
    /// Stable index (declaration order).
    pub fn index(self) -> u8 {
        self as u8
    }
    /// Phoneme name as written in the "src" form.
    pub fn name(self) -> &'static str {
        match self {
            A => "a",
            E => "e",
            I => "i",
            O => "o",
            U => "u",
            P => "p",
            B => "b",
            T => "t",
            D => "d",
            K => "k",
            G => "g",
            M => "m",
            N => "n",
            S => "s",
            Z => "z",
            F => "f",
            V => "v",
            H => "h",
            L => "l",
            R => "r",
            Sh => "sh",
            Zh => "zh",
            Ch => "ch",
            Ts => "ts",
            J => "j",
        }
    }
    pub fn from_name(s: &str) -> Option<Phoneme> {
        Phoneme::ALL.iter().copied().find(|p| p.name() == s)
    }
    /// Feature descriptor \[NEW\]. The values follow standard phonetic descriptions of the Latin
    /// phoneme names (h is taken as the voiceless glottal fricative, j as the palatal glide).
    pub fn features(self) -> Features {
        use Backness::*;
        use Height::*;
        use Manner::*;
        use Place::*;
        let c = |place, manner, voiced| Features::Consonant {
            place,
            manner,
            voiced,
        };
        let v = |height, backness, rounded| Features::Vowel {
            height,
            backness,
            rounded,
        };
        match self {
            A => v(Open, Central, false),
            E => v(Mid, Front, false),
            I => v(Close, Front, false),
            O => v(Mid, Back, true),
            U => v(Close, Back, true),
            P => c(Bilabial, Stop, false),
            B => c(Bilabial, Stop, true),
            T => c(Alveolar, Stop, false),
            D => c(Alveolar, Stop, true),
            K => c(Velar, Stop, false),
            G => c(Velar, Stop, true),
            M => c(Bilabial, Nasal, true),
            N => c(Alveolar, Nasal, true),
            S => c(Alveolar, Fricative, false),
            Z => c(Alveolar, Fricative, true),
            F => c(Labiodental, Fricative, false),
            V => c(Labiodental, Fricative, true),
            H => c(Glottal, Fricative, false),
            L => c(Alveolar, Lateral, true),
            R => c(Alveolar, Rhotic, true),
            Sh => c(Postalveolar, Fricative, false),
            Zh => c(Postalveolar, Fricative, true),
            Ch => c(Postalveolar, Affricate, false),
            Ts => c(Alveolar, Affricate, false),
            J => c(Palatal, Glide, true),
        }
    }
    /// The phoneme with exactly these features, if the inventory has one.
    pub fn from_features(f: Features) -> Option<Phoneme> {
        Phoneme::ALL.iter().copied().find(|p| p.features() == f)
    }
    /// Voicing partner of an obstruent (stop, fricative, affricate) with the same place and manner, if the
    /// inventory has it: p/b t/d k/g s/z f/v sh/zh. Sonorants and h, ch, ts have none.
    pub fn voicing_partner(self) -> Option<Phoneme> {
        match self.features() {
            Features::Consonant {
                place,
                manner: m @ (Manner::Stop | Manner::Fricative | Manner::Affricate),
                voiced,
            } => Phoneme::from_features(Features::Consonant {
                place,
                manner: m,
                voiced: !voiced,
            }),
            _ => None,
        }
    }
    pub fn is_voiced(self) -> bool {
        match self.features() {
            Features::Consonant { voiced, .. } => voiced,
            Features::Vowel { .. } => true,
        }
    }
    pub fn is_obstruent(self) -> bool {
        matches!(
            self.features(),
            Features::Consonant {
                manner: Manner::Stop | Manner::Fricative | Manner::Affricate,
                ..
            }
        )
    }
    pub fn is_stop(self) -> bool {
        matches!(
            self.features(),
            Features::Consonant {
                manner: Manner::Stop,
                ..
            }
        )
    }
    pub fn is_front_vowel(self) -> bool {
        matches!(
            self.features(),
            Features::Vowel {
                backness: Backness::Front,
                ..
            }
        )
    }
}

impl KeyPart for Phoneme {
    fn absorb(&self, h: &mut KeyHasher) {
        h.tag(keytag::PHONEME);
        h.uint(u64::from(self.index()));
    }
}

/// Syllable templates (s05 2.2).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum SyllableTemplate {
    CV,
    V,
    VC,
    CCV,
    CCVC,
    CVC,
}

impl SyllableTemplate {
    pub fn as_str(self) -> &'static str {
        match self {
            SyllableTemplate::CV => "CV",
            SyllableTemplate::V => "V",
            SyllableTemplate::VC => "VC",
            SyllableTemplate::CCV => "CCV",
            SyllableTemplate::CCVC => "CCVC",
            SyllableTemplate::CVC => "CVC",
        }
    }
}

/// s05 2.2 `TEMPLATE_POOL` (CV is always first and not part of the pool).
pub const TEMPLATE_POOL: [SyllableTemplate; 5] = [
    SyllableTemplate::CVC,
    SyllableTemplate::V,
    SyllableTemplate::VC,
    SyllableTemplate::CCV,
    SyllableTemplate::CCVC,
];

/// Stress rules (s05 2.2 `STRESS_RULES` order).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StressRule {
    Initial,
    Penult,
    Final,
    Weight,
}

pub const STRESS_RULES: [StressRule; 4] = [
    StressRule::Initial,
    StressRule::Penult,
    StressRule::Final,
    StressRule::Weight,
];

/// 1-based stressed syllable (s05 3.5 `stress_of`), counted on phonemes. A final stressed vowel right
/// after another vowel moves the stress one syllable left (Python rule that keeps -a names declinable).
pub fn stress_of(rule: StressRule, tokens: &[Phoneme]) -> u8 {
    let n = vowel_count(tokens);
    if n <= 1 {
        return 1;
    }
    let last_is_vowel = tokens.last().is_some_and(|p| p.is_vowel());
    let mut s = match rule {
        StressRule::Initial => 1,
        StressRule::Penult => n - 1,
        StressRule::Final => n,
        StressRule::Weight => {
            if last_is_vowel {
                n - 1
            } else {
                n
            }
        }
    };
    let len = tokens.len();
    if s == n && len > 1 && tokens[len - 1].is_vowel() && tokens[len - 2].is_vowel() {
        s = n - 1;
    }
    u8::try_from(s).unwrap_or(u8::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip() {
        for p in Phoneme::ALL {
            assert_eq!(Phoneme::from_name(p.name()), Some(p));
        }
        assert_eq!(Phoneme::ALL.iter().filter(|p| p.is_vowel()).count(), 5);
    }

    #[test]
    fn features_are_unique() {
        for a in Phoneme::ALL {
            for b in Phoneme::ALL {
                if a != b {
                    assert_ne!(a.features(), b.features(), "{a:?} {b:?}");
                }
            }
        }
    }

    #[test]
    fn voicing_partners_match_python_voice_map() {
        // s05 3.3 Voice: p->b t->d k->g s->z f->v sh->zh
        let want = [(P, B), (T, D), (K, G), (S, Z), (F, V), (Sh, Zh)];
        for (a, b) in want {
            assert_eq!(a.voicing_partner(), Some(b));
            assert_eq!(b.voicing_partner(), Some(a));
        }
        let with_partner: Vec<_> = Phoneme::ALL
            .iter()
            .filter(|p| p.voicing_partner().is_some())
            .collect();
        assert_eq!(with_partner.len(), 12);
    }

    #[test]
    fn stress_rules() {
        let w = [K, A, L, I, M]; // 2 syllables, consonant final
        assert_eq!(stress_of(StressRule::Initial, &w), 1);
        assert_eq!(stress_of(StressRule::Penult, &w), 1);
        assert_eq!(stress_of(StressRule::Final, &w), 2);
        assert_eq!(stress_of(StressRule::Weight, &w), 2);
        let v = [K, A, L, I, A]; // final -ia: final stress pulled back
        assert_eq!(stress_of(StressRule::Final, &v), 2);
        assert_eq!(stress_of(StressRule::Initial, &[A]), 1);
    }
}
