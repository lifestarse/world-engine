//! Regular sound changes (s05 3.3). Applied simultaneously over a sequence (neighbours are read from the
//! input), in chain order. Expressed through phoneme features (s05 8.2 \[NEW\]); the ten Python change kinds
//! are the presets, `Lenition` is an extra \[NEW\] kind used only by history splits, and `Rule` carries a
//! data-driven \[NEW\] feature rule (`crate::rule`). `SoundChange::as_rules` gives every preset as
//! feature rules; the tests check that both forms agree on every short sequence.

use serde::{Deserialize, Serialize};
use we_core::rng::SeqRng;

use crate::phoneme::{Morph, Phoneme};
use crate::rngx;
use crate::rule::{apply_rules, Ctx, FeatureMatch, FeatureRule};
use Phoneme::*;

/// Kinds of sound change (Python `CHANGE_POOL` order, then the \[NEW\] ones).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoundChangeKind {
    /// Voiceless obstruent with a voiced partner becomes voiced between vowels.
    Voice,
    /// Final voiced obstruent with a partner becomes voiceless.
    Devoice,
    /// k, g before a front vowel: k > ch, g > zh.
    PalatK,
    /// t, d before i: t > ts, d > z.
    PalatT,
    /// s before i > sh.
    PalatS,
    /// One stop becomes a fricative everywhere (parameterised).
    Spirant,
    /// One vowel shifts (never the final vowel).
    #[serde(rename = "vshift")]
    VShift,
    /// r > l or l > r.
    Liquid,
    /// n > m before a labial stop.
    Nasal,
    /// One fricative hardens to a stop (parameterised).
    Fortition,
    /// \[NEW\] voiced stop between vowels becomes a fricative: b > v, d > z, g > h.
    Lenition,
    /// \[NEW\] a data-driven feature rule (`SoundChange::rule`).
    Rule,
}

/// s05 3.3 `CHANGE_POOL` (base daughter languages sample from it).
pub const CHANGE_POOL: [SoundChangeKind; 10] = [
    SoundChangeKind::Voice,
    SoundChangeKind::Devoice,
    SoundChangeKind::PalatK,
    SoundChangeKind::PalatT,
    SoundChangeKind::PalatS,
    SoundChangeKind::Spirant,
    SoundChangeKind::VShift,
    SoundChangeKind::Liquid,
    SoundChangeKind::Nasal,
    SoundChangeKind::Fortition,
];

/// \[NEW\] Pool for changes added by history splits (s05 8.3).
pub const SPLIT_POOL: [SoundChangeKind; 11] = [
    SoundChangeKind::Voice,
    SoundChangeKind::Devoice,
    SoundChangeKind::PalatK,
    SoundChangeKind::PalatT,
    SoundChangeKind::PalatS,
    SoundChangeKind::Spirant,
    SoundChangeKind::VShift,
    SoundChangeKind::Liquid,
    SoundChangeKind::Nasal,
    SoundChangeKind::Fortition,
    SoundChangeKind::Lenition,
];

/// Spirant parameter pairs (s05 3.3).
pub const SPIRANT_PAIRS: [(Phoneme, Phoneme); 4] = [(P, F), (B, V), (K, H), (G, H)];
/// VShift parameter pairs.
pub const VSHIFT_PAIRS: [(Phoneme, Phoneme); 5] = [(A, O), (O, U), (E, I), (U, O), (I, E)];
/// Liquid parameter pairs.
pub const LIQUID_PAIRS: [(Phoneme, Phoneme); 2] = [(R, L), (L, R)];
/// Fortition parameter pairs.
pub const FORTITION_PAIRS: [(Phoneme, Phoneme); 4] = [(V, B), (H, K), (Z, D), (F, P)];

/// One regular sound change.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoundChange {
    pub kind: SoundChangeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a: Option<Phoneme>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub b: Option<Phoneme>,
    /// The rule of a `Rule` change (None for the presets).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<FeatureRule>,
}

impl SoundChange {
    pub fn plain(kind: SoundChangeKind) -> SoundChange {
        SoundChange {
            kind,
            a: None,
            b: None,
            rule: None,
        }
    }
    pub fn pair(kind: SoundChangeKind, a: Phoneme, b: Phoneme) -> SoundChange {
        SoundChange {
            kind,
            a: Some(a),
            b: Some(b),
            rule: None,
        }
    }
    /// \[NEW\] A change carrying a feature rule.
    pub fn from_rule(rule: FeatureRule) -> SoundChange {
        SoundChange {
            kind: SoundChangeKind::Rule,
            a: None,
            b: None,
            rule: Some(rule),
        }
    }
    /// True when the change keeps length, C/V class and the final vowel (s05 3.3); every preset does.
    pub fn keeps_shape(&self) -> bool {
        self.as_rules().iter().all(FeatureRule::keeps_shape)
    }
    /// \[NEW\] This change as feature rules (s05 8.2: the Python kinds are presets of the rule language).
    /// Applied as one simultaneous set, they give the same output as `apply`.
    pub fn as_rules(&self) -> Vec<FeatureRule> {
        use crate::rule::{Class, Effect, FeatureEdit};
        let ph = FeatureMatch::phoneme;
        let v = Ctx::Seg(FeatureMatch::class(Class::Vowel));
        let to = |a: Phoneme, b: Phoneme| FeatureRule::new(ph(a), Effect::To(b));
        let before =
            |a: Phoneme, b: Phoneme, m: FeatureMatch| to(a, b).between(Ctx::Any, Ctx::Seg(m));
        let front = FeatureMatch {
            backness: Some(crate::phoneme::Backness::Front),
            ..FeatureMatch::ANY
        };
        let obstruent = |voiced: bool| FeatureMatch {
            obstruent: Some(true),
            voiced: Some(voiced),
            ..FeatureMatch::ANY
        };
        let voice = |v: bool| {
            Effect::Set(FeatureEdit {
                voiced: Some(v),
                ..FeatureEdit::default()
            })
        };
        match self.kind {
            SoundChangeKind::Voice => {
                vec![FeatureRule::new(obstruent(false), voice(true)).between(v, v)]
            }
            SoundChangeKind::Devoice => {
                vec![FeatureRule::new(obstruent(true), voice(false)).between(Ctx::Any, Ctx::Edge)]
            }
            SoundChangeKind::PalatK => vec![before(K, Ch, front), before(G, Zh, front)],
            SoundChangeKind::PalatT => vec![before(T, Ts, ph(I)), before(D, Z, ph(I))],
            SoundChangeKind::PalatS => vec![before(S, Sh, ph(I))],
            SoundChangeKind::Nasal => {
                let labial_stop = FeatureMatch {
                    place: Some(crate::phoneme::Place::Bilabial),
                    manner: Some(crate::phoneme::Manner::Stop),
                    ..FeatureMatch::ANY
                };
                vec![before(N, M, labial_stop)]
            }
            SoundChangeKind::VShift => match (self.a, self.b) {
                (Some(a), Some(b)) if a != b => vec![before(a, b, FeatureMatch::ANY)],
                _ => Vec::new(),
            },
            SoundChangeKind::Spirant | SoundChangeKind::Liquid | SoundChangeKind::Fortition => {
                match (self.a, self.b) {
                    (Some(a), Some(b)) if a != b => vec![to(a, b)],
                    _ => Vec::new(),
                }
            }
            SoundChangeKind::Lenition => [(B, V), (D, Z), (G, H)]
                .into_iter()
                .map(|(a, b)| to(a, b).between(v, v))
                .collect(),
            SoundChangeKind::Rule => self.rule.into_iter().collect(),
        }
    }
    /// Draw the parameters of a kind (Python `_pick_change`): one draw for parameterised kinds, none else.
    pub fn draw(r: &mut SeqRng, kind: SoundChangeKind) -> SoundChange {
        let pairs: &[(Phoneme, Phoneme)] = match kind {
            SoundChangeKind::Spirant => &SPIRANT_PAIRS,
            SoundChangeKind::VShift => &VSHIFT_PAIRS,
            SoundChangeKind::Liquid => &LIQUID_PAIRS,
            SoundChangeKind::Fortition => &FORTITION_PAIRS,
            _ => return SoundChange::plain(kind),
        };
        match rngx::choice(r, pairs) {
            Some(&(a, b)) => SoundChange::pair(kind, a, b),
            None => SoundChange::plain(kind),
        }
    }
    /// Human-readable form ("vshift i>e").
    pub fn describe(&self) -> String {
        let k = serde_json::to_value(self.kind)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default();
        match (self.a, self.b, self.rule) {
            (_, _, Some(r)) => format!("{k} {r}"),
            (Some(a), Some(b), None) => format!("{k} {}>{}", a.name(), b.name()),
            _ => k,
        }
    }
    /// The output of this change for the phoneme at position i of `t` (reading neighbours from `t`).
    fn at(&self, t: &[Phoneme], i: usize) -> Phoneme {
        let x = t[i];
        let n = t.len();
        let prev = if i > 0 { Some(t[i - 1]) } else { None };
        let next = t.get(i + 1).copied();
        let is_v = |p: Option<Phoneme>| p.is_some_and(Phoneme::is_vowel);
        match self.kind {
            SoundChangeKind::Voice => {
                if !x.is_voiced() && x.is_obstruent() && is_v(prev) && is_v(next) {
                    if let Some(p) = x.voicing_partner() {
                        return p;
                    }
                }
                x
            }
            SoundChangeKind::Devoice => {
                if x.is_voiced() && x.is_obstruent() && i == n - 1 {
                    if let Some(p) = x.voicing_partner() {
                        return p;
                    }
                }
                x
            }
            SoundChangeKind::PalatK => match (x, next) {
                (K, Some(I | E)) => Ch,
                (G, Some(I | E)) => Zh,
                _ => x,
            },
            SoundChangeKind::PalatT => match (x, next) {
                (T, Some(I)) => Ts,
                (D, Some(I)) => Z,
                _ => x,
            },
            SoundChangeKind::PalatS => match (x, next) {
                (S, Some(I)) => Sh,
                _ => x,
            },
            SoundChangeKind::Nasal => match (x, next) {
                (N, Some(P | B)) => M,
                _ => x,
            },
            SoundChangeKind::VShift => {
                if Some(x) == self.a && i + 1 < n {
                    self.b.unwrap_or(x)
                } else {
                    x
                }
            }
            SoundChangeKind::Spirant | SoundChangeKind::Liquid | SoundChangeKind::Fortition => {
                if Some(x) == self.a {
                    self.b.unwrap_or(x)
                } else {
                    x
                }
            }
            // Rule changes are applied by `apply` (they may change the length); never reached.
            SoundChangeKind::Rule => x,
            SoundChangeKind::Lenition => {
                if is_v(prev) && is_v(next) {
                    match x {
                        B => V,
                        D => Z,
                        G => H,
                        _ => x,
                    }
                } else {
                    x
                }
            }
        }
    }
    /// Apply to a sequence (simultaneous application; output is a copy).
    pub fn apply(&self, t: &[Phoneme]) -> Morph {
        if self.kind == SoundChangeKind::Rule {
            return match &self.rule {
                Some(r) => apply_rules(std::slice::from_ref(r), t),
                None => Morph::from_slice(t),
            };
        }
        (0..t.len()).map(|i| self.at(t, i)).collect()
    }
}

/// Fold a chain of changes in order.
pub fn evolve(changes: &[SoundChange], t: &[Phoneme]) -> Morph {
    let mut cur = Morph::from_slice(t);
    for c in changes {
        cur = c.apply(&cur);
    }
    cur
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::phoneme::morph;

    #[test]
    fn presets_follow_the_table() {
        let voice = SoundChange::plain(SoundChangeKind::Voice);
        assert_eq!(voice.apply(&[A, T, A, K]).as_slice(), &[A, D, A, K]);
        assert_eq!(voice.apply(&[A, Sh, I]).as_slice(), &[A, Zh, I]);
        assert_eq!(voice.apply(&[A, H, A]).as_slice(), &[A, H, A]);
        let devoice = SoundChange::plain(SoundChangeKind::Devoice);
        assert_eq!(devoice.apply(&[A, B, A, Z]).as_slice(), &[A, B, A, S]);
        assert_eq!(devoice.apply(&[A, Zh]).as_slice(), &[A, Sh]);
        let pk = SoundChange::plain(SoundChangeKind::PalatK);
        assert_eq!(
            pk.apply(&[K, I, G, E, K, A]).as_slice(),
            &[Ch, I, Zh, E, K, A]
        );
        let pt = SoundChange::plain(SoundChangeKind::PalatT);
        assert_eq!(
            pt.apply(&[T, I, D, I, T, E]).as_slice(),
            &[Ts, I, Z, I, T, E]
        );
        let ps = SoundChange::plain(SoundChangeKind::PalatS);
        assert_eq!(ps.apply(&[S, I, S, A]).as_slice(), &[Sh, I, S, A]);
        let nasal = SoundChange::plain(SoundChangeKind::Nasal);
        assert_eq!(nasal.apply(&[A, N, P, A, N]).as_slice(), &[A, M, P, A, N]);
        let vs = SoundChange::pair(SoundChangeKind::VShift, A, O);
        assert_eq!(vs.apply(&[A, L, A]).as_slice(), &[O, L, A]);
        let sp = SoundChange::pair(SoundChangeKind::Spirant, P, F);
        assert_eq!(sp.apply(&[P, A, P]).as_slice(), &[F, A, F]);
    }

    #[test]
    fn simultaneous_application() {
        // Voice reads the input: "atata" -> both t voiced even though the output neighbours change.
        let voice = SoundChange::plain(SoundChangeKind::Voice);
        assert_eq!(voice.apply(&[A, T, A, T, A]).as_slice(), &[A, D, A, D, A]);
    }

    #[test]
    fn invariants_over_all_kinds() {
        let words = [
            morph(&[K, A, T, I, S, A]),
            morph(&[B, A, N, P, E, G]),
            morph(&[A, V, O, Z, I, H, A]),
        ];
        let mut changes = Vec::new();
        for k in SPLIT_POOL {
            match k {
                SoundChangeKind::Spirant => {
                    changes.extend(SPIRANT_PAIRS.map(|(a, b)| SoundChange::pair(k, a, b)))
                }
                SoundChangeKind::VShift => {
                    changes.extend(VSHIFT_PAIRS.map(|(a, b)| SoundChange::pair(k, a, b)))
                }
                SoundChangeKind::Liquid => {
                    changes.extend(LIQUID_PAIRS.map(|(a, b)| SoundChange::pair(k, a, b)))
                }
                SoundChangeKind::Fortition => {
                    changes.extend(FORTITION_PAIRS.map(|(a, b)| SoundChange::pair(k, a, b)))
                }
                _ => changes.push(SoundChange::plain(k)),
            }
        }
        for c in &changes {
            for w in &words {
                let out = c.apply(w);
                assert_eq!(out.len(), w.len());
                for (a, b) in w.iter().zip(out.iter()) {
                    assert_eq!(a.is_vowel(), b.is_vowel(), "{c:?}");
                }
                if w.last().is_some_and(|p| p.is_vowel()) {
                    assert_eq!(w.last(), out.last(), "{c:?}");
                }
            }
        }
        let chain = evolve(&changes, &words[0]);
        assert_eq!(chain.len(), words[0].len());
    }

    fn all_presets() -> Vec<SoundChange> {
        let mut changes = Vec::new();
        for k in SPLIT_POOL {
            match k {
                SoundChangeKind::Spirant => {
                    changes.extend(SPIRANT_PAIRS.map(|(a, b)| SoundChange::pair(k, a, b)))
                }
                SoundChangeKind::VShift => {
                    changes.extend(VSHIFT_PAIRS.map(|(a, b)| SoundChange::pair(k, a, b)))
                }
                SoundChangeKind::Liquid => {
                    changes.extend(LIQUID_PAIRS.map(|(a, b)| SoundChange::pair(k, a, b)))
                }
                SoundChangeKind::Fortition => {
                    changes.extend(FORTITION_PAIRS.map(|(a, b)| SoundChange::pair(k, a, b)))
                }
                _ => changes.push(SoundChange::plain(k)),
            }
        }
        changes
    }

    #[test]
    fn presets_equal_their_feature_rules() {
        // Every sequence of length 1..=3 over the whole inventory.
        let mut seqs: Vec<Vec<Phoneme>> = Vec::new();
        for a in Phoneme::ALL {
            seqs.push(vec![a]);
            for b in Phoneme::ALL {
                seqs.push(vec![a, b]);
                for c in Phoneme::ALL {
                    seqs.push(vec![a, b, c]);
                }
            }
        }
        for c in all_presets() {
            let rules = c.as_rules();
            assert!(!rules.is_empty(), "{c:?}");
            for r in &rules {
                assert_eq!(r.validate(), Ok(()), "{c:?} {r}");
                assert_eq!(FeatureRule::parse(&r.notation()), Ok(*r));
            }
            assert!(c.keeps_shape(), "{c:?}");
            for s in &seqs {
                assert_eq!(
                    c.apply(s),
                    apply_rules(&rules, s),
                    "{} on {s:?}",
                    c.describe()
                );
            }
        }
    }

    #[test]
    fn rule_changes() {
        let r = FeatureRule::parse("C > 0 / V _ #").unwrap_or_else(|e| panic!("{e}"));
        let c = SoundChange::from_rule(r);
        assert_eq!(c.apply(&[K, A, N]).as_slice(), &[K, A]);
        assert!(!c.keeps_shape());
        assert_eq!(c.describe(), "rule C > 0 / V _ #");
        let j = serde_json::to_string(&c).unwrap_or_default();
        assert_eq!(j, r#"{"kind":"rule","rule":"C > 0 / V _ #"}"#);
        let back: SoundChange = serde_json::from_str(&j).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(back, c);
        // Order matters: the deletion exposes no new final obstruent here, but devoicing first does nothing to n.
        assert_eq!(
            evolve(
                &[c, SoundChange::plain(SoundChangeKind::Devoice)],
                &[A, B, A, N]
            )
            .as_slice(),
            &[A, B, A]
        );
        assert_eq!(
            evolve(
                &[SoundChange::plain(SoundChangeKind::Devoice), c],
                &[A, Z, A, B]
            )
            .as_slice(),
            &[A, Z, A]
        );
        // Presets serialize as before (no rule field).
        let p = serde_json::to_string(&SoundChange::pair(SoundChangeKind::VShift, I, E))
            .unwrap_or_default();
        assert_eq!(p, r#"{"kind":"vshift","a":"i","b":"e"}"#);
    }

    #[test]
    fn describe() {
        assert_eq!(
            SoundChange::pair(SoundChangeKind::VShift, I, E).describe(),
            "vshift i>e"
        );
        assert_eq!(
            SoundChange::plain(SoundChangeKind::PalatK).describe(),
            "palat_k"
        );
    }
}
