//! \[NEW\] Feature rules (s05 8.2): a small, data-driven sound-change language over phoneme features.
//!
//! A rule rewrites a target segment in an environment. It is written in a compact notation that data
//! (split nodes, events, packs) can carry as a string:
//!
//! ```text
//! rule    := target ">" effect [ "/" left "_" right ] [ "!final" ]
//! segment := "X" | "V" | "C" | phoneme | [ "V" | "C" | phoneme ] "[" feature { "," feature } "]"
//! feature := place | manner | "obstruent" | "sonorant" | "+voice" | "-voice"
//!          | height | backness | "+round" | "-round"
//! effect  := "0"                       delete the segment
//!          | phoneme                   replace by this phoneme
//!          | "[" feature { "," feature } "]"   change these features (no class, no obstruent)
//!          | "harmony(" ("back" | "round" | "height") { "," ... } ")"
//!                                      copy these vowel features from the word's first vowel
//! left, right := "" (anything, the edge included) | "#" (word edge) | segment
//! ```
//!
//! Phoneme names are lower case ("sh"), classes upper case. A feature change whose result is not in
//! the inventory leaves the segment as it is (so "[obstruent,-voice] > [+voice] / V _ V" voices p t k s f
//! sh and leaves h ch ts). "!final" protects a word-final vowel.
//!
//! Application is simultaneous (every environment is read from the input) and, within one rule set,
//! the first matching rule wins. A rule set never empties a sequence: if every segment would be
//! deleted the input is returned unchanged. The ten Python change kinds are presets
//! (`SoundChange::as_rules`); vowel harmony, final-consonant loss and the like need no new code.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::phoneme::{Backness, Features, Height, Manner, Morph, Phoneme, Place};

/// Segment class.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Class {
    Vowel,
    Consonant,
}

/// A segment pattern: every given field must hold.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FeatureMatch {
    pub class: Option<Class>,
    pub phoneme: Option<Phoneme>,
    pub place: Option<Place>,
    pub manner: Option<Manner>,
    /// Some(true): obstruent (stop, affricate, fricative); Some(false): sonorant consonant.
    pub obstruent: Option<bool>,
    pub voiced: Option<bool>,
    pub height: Option<Height>,
    pub backness: Option<Backness>,
    pub rounded: Option<bool>,
}

impl FeatureMatch {
    /// Any segment ("X").
    pub const ANY: FeatureMatch = FeatureMatch {
        class: None,
        phoneme: None,
        place: None,
        manner: None,
        obstruent: None,
        voiced: None,
        height: None,
        backness: None,
        rounded: None,
    };
    pub const fn class(c: Class) -> FeatureMatch {
        FeatureMatch {
            class: Some(c),
            ..FeatureMatch::ANY
        }
    }
    pub const fn phoneme(p: Phoneme) -> FeatureMatch {
        FeatureMatch {
            phoneme: Some(p),
            ..FeatureMatch::ANY
        }
    }
    fn has_consonant_fields(&self) -> bool {
        self.place.is_some() || self.manner.is_some() || self.obstruent.is_some()
    }
    fn has_vowel_fields(&self) -> bool {
        self.height.is_some() || self.backness.is_some() || self.rounded.is_some()
    }
    fn has_features(&self) -> bool {
        self.has_consonant_fields() || self.has_vowel_fields() || self.voiced.is_some()
    }
    pub fn matches(&self, p: Phoneme) -> bool {
        if self.phoneme.is_some_and(|q| q != p) {
            return false;
        }
        match self.class {
            Some(Class::Vowel) if !p.is_vowel() => return false,
            Some(Class::Consonant) if p.is_vowel() => return false,
            _ => {}
        }
        if self.voiced.is_some_and(|v| v != p.is_voiced()) {
            return false;
        }
        match p.features() {
            Features::Consonant { place, manner, .. } => {
                if self.has_vowel_fields() {
                    return false;
                }
                self.place.is_none_or(|x| x == place)
                    && self.manner.is_none_or(|x| x == manner)
                    && self.obstruent.is_none_or(|x| x == p.is_obstruent())
            }
            Features::Vowel {
                height,
                backness,
                rounded,
            } => {
                if self.has_consonant_fields() {
                    return false;
                }
                self.height.is_none_or(|x| x == height)
                    && self.backness.is_none_or(|x| x == backness)
                    && self.rounded.is_none_or(|x| x == rounded)
            }
        }
    }
    /// The inventory phonemes this pattern matches.
    pub fn members(&self) -> Vec<Phoneme> {
        Phoneme::ALL
            .iter()
            .copied()
            .filter(|p| self.matches(*p))
            .collect()
    }
}

/// A feature change: every given field is set.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FeatureEdit {
    pub place: Option<Place>,
    pub manner: Option<Manner>,
    pub voiced: Option<bool>,
    pub height: Option<Height>,
    pub backness: Option<Backness>,
    pub rounded: Option<bool>,
}

impl FeatureEdit {
    fn is_empty(&self) -> bool {
        *self == FeatureEdit::default()
    }
    fn has_consonant_fields(&self) -> bool {
        self.place.is_some() || self.manner.is_some()
    }
    fn has_vowel_fields(&self) -> bool {
        self.height.is_some() || self.backness.is_some() || self.rounded.is_some()
    }
    /// The edited phoneme, or None when the edit does not fit the class or leaves the inventory.
    pub fn apply(&self, p: Phoneme) -> Option<Phoneme> {
        let f = match p.features() {
            Features::Consonant {
                place,
                manner,
                voiced,
            } => {
                if self.has_vowel_fields() {
                    return None;
                }
                Features::Consonant {
                    place: self.place.unwrap_or(place),
                    manner: self.manner.unwrap_or(manner),
                    voiced: self.voiced.unwrap_or(voiced),
                }
            }
            Features::Vowel {
                height,
                backness,
                rounded,
            } => {
                if self.has_consonant_fields() || self.voiced == Some(false) {
                    return None;
                }
                Features::Vowel {
                    height: self.height.unwrap_or(height),
                    backness: self.backness.unwrap_or(backness),
                    rounded: self.rounded.unwrap_or(rounded),
                }
            }
        };
        Phoneme::from_features(f)
    }
}

/// Vowel features copied by harmony.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Harmony {
    pub backness: bool,
    pub rounded: bool,
    pub height: bool,
}

impl Harmony {
    fn is_empty(&self) -> bool {
        !(self.backness || self.rounded || self.height)
    }
    /// `p` with the chosen features of `source`, if both are vowels and the result exists.
    pub fn apply(&self, p: Phoneme, source: Phoneme) -> Option<Phoneme> {
        let (
            Features::Vowel {
                height,
                backness,
                rounded,
            },
            Features::Vowel {
                height: sh,
                backness: sb,
                rounded: sr,
            },
        ) = (p.features(), source.features())
        else {
            return None;
        };
        Phoneme::from_features(Features::Vowel {
            height: if self.height { sh } else { height },
            backness: if self.backness { sb } else { backness },
            rounded: if self.rounded { sr } else { rounded },
        })
    }
}

/// What a rule does to its target.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Effect {
    Delete,
    To(Phoneme),
    Set(FeatureEdit),
    Harmony(Harmony),
}

/// One side of the environment.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Ctx {
    /// No condition (the word edge included).
    #[default]
    Any,
    /// The word edge.
    Edge,
    /// A neighbouring segment matching this pattern.
    Seg(FeatureMatch),
}

impl Ctx {
    fn holds(&self, n: Option<Phoneme>) -> bool {
        match self {
            Ctx::Any => true,
            Ctx::Edge => n.is_none(),
            Ctx::Seg(m) => n.is_some_and(|p| m.matches(p)),
        }
    }
    fn allows_edge(&self) -> bool {
        matches!(self, Ctx::Any | Ctx::Edge)
    }
}

/// Why a rule is refused.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RuleError {
    #[error("bad rule {text:?}: {reason}")]
    Syntax { text: String, reason: String },
    #[error("rule {0:?} matches no phoneme")]
    EmptyTarget(String),
    #[error("rule {0:?}: the feature change does not fit the target class")]
    ClassMismatch(String),
    #[error("rule {0:?}: harmony applies to vowels only")]
    HarmonyNeedsVowel(String),
    #[error("rule {0:?} changes nothing")]
    NoEffect(String),
}

/// A feature rule (see the module docs for the notation).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FeatureRule {
    pub target: FeatureMatch,
    pub effect: Effect,
    pub left: Ctx,
    pub right: Ctx,
    /// Leave a word-final vowel alone ("!final").
    pub keep_final_vowel: bool,
}

impl FeatureRule {
    pub const fn new(target: FeatureMatch, effect: Effect) -> FeatureRule {
        FeatureRule {
            target,
            effect,
            left: Ctx::Any,
            right: Ctx::Any,
            keep_final_vowel: false,
        }
    }
    pub const fn between(mut self, left: Ctx, right: Ctx) -> FeatureRule {
        self.left = left;
        self.right = right;
        self
    }
    pub const fn keep_final(mut self) -> FeatureRule {
        self.keep_final_vowel = true;
        self
    }
    /// Parse and validate.
    pub fn parse(text: &str) -> Result<FeatureRule, RuleError> {
        let r = parse_rule(text).map_err(|reason| RuleError::Syntax {
            text: text.to_string(),
            reason,
        })?;
        r.validate()?;
        Ok(r)
    }
    /// The notation of this rule (`parse(r.notation()) == r` for every valid rule).
    pub fn notation(&self) -> String {
        self.to_string()
    }
    /// Reject rules that can never apply or mix classes.
    pub fn validate(&self) -> Result<(), RuleError> {
        let members = self.target.members();
        if members.is_empty() {
            return Err(RuleError::EmptyTarget(self.notation()));
        }
        match self.effect {
            Effect::Set(e) => {
                if e.is_empty() {
                    return Err(RuleError::NoEffect(self.notation()));
                }
                if e.has_consonant_fields() && e.has_vowel_fields() {
                    return Err(RuleError::ClassMismatch(self.notation()));
                }
                if (e.has_consonant_fields() && members.iter().all(|p| p.is_vowel()))
                    || (e.has_vowel_fields() && members.iter().all(|p| p.is_consonant()))
                {
                    return Err(RuleError::ClassMismatch(self.notation()));
                }
            }
            Effect::Harmony(h) => {
                if h.is_empty() {
                    return Err(RuleError::NoEffect(self.notation()));
                }
                if members.iter().any(|p| p.is_consonant()) {
                    return Err(RuleError::HarmonyNeedsVowel(self.notation()));
                }
            }
            Effect::To(p) => {
                if members == [p] {
                    return Err(RuleError::NoEffect(self.notation()));
                }
            }
            Effect::Delete => {}
        }
        for c in [self.left, self.right] {
            if let Ctx::Seg(m) = c {
                if m.members().is_empty() {
                    return Err(RuleError::EmptyTarget(self.notation()));
                }
            }
        }
        Ok(())
    }
    /// True when the rule keeps the s05 3.3 shape invariants: same length, same C/V class at every
    /// position, same final vowel.
    pub fn keeps_shape(&self) -> bool {
        let members = self.target.members();
        let class_kept = match self.effect {
            Effect::Delete => false,
            Effect::To(q) => members.iter().all(|p| p.is_vowel() == q.is_vowel()),
            Effect::Set(_) | Effect::Harmony(_) => true,
        };
        let vowel_can_change = match self.effect {
            Effect::Harmony(_) => true,
            _ => members
                .iter()
                .any(|p| p.is_vowel() && self.output(*p, None) != *p),
        };
        let final_vowel_safe =
            self.keep_final_vowel || !self.right.allows_edge() || !vowel_can_change;
        class_kept && final_vowel_safe
    }
    /// Output for a matching target (None source: no harmony source known; the phoneme is kept).
    fn output(&self, p: Phoneme, source: Option<Phoneme>) -> Phoneme {
        match self.effect {
            Effect::Delete => p,
            Effect::To(q) => q,
            Effect::Set(e) => e.apply(p).unwrap_or(p),
            Effect::Harmony(h) => source.and_then(|s| h.apply(p, s)).unwrap_or(p),
        }
    }
    /// Does the rule fire at position `i` of `t`? Returns Some(None) for a deletion.
    fn fire(&self, t: &[Phoneme], i: usize, first_vowel: Option<usize>) -> Option<Option<Phoneme>> {
        let x = t[i];
        if !self.target.matches(x) {
            return None;
        }
        let prev = if i > 0 { Some(t[i - 1]) } else { None };
        let next = t.get(i + 1).copied();
        if !self.left.holds(prev) || !self.right.holds(next) {
            return None;
        }
        if self.keep_final_vowel && i + 1 == t.len() && x.is_vowel() {
            return None;
        }
        match self.effect {
            Effect::Delete => Some(None),
            Effect::Harmony(_) => {
                let src = first_vowel.filter(|&s| s != i).map(|s| t[s]);
                src.map(|s| Some(self.output(x, Some(s))))
            }
            _ => Some(Some(self.output(x, None))),
        }
    }
    /// Apply this rule alone.
    pub fn apply(&self, t: &[Phoneme]) -> Morph {
        apply_rules(std::slice::from_ref(self), t)
    }
}

/// Apply a rule set simultaneously (first matching rule wins at each position).
pub fn apply_rules(rules: &[FeatureRule], t: &[Phoneme]) -> Morph {
    let first_vowel = t.iter().position(|p| p.is_vowel());
    let mut out = Morph::new();
    for i in 0..t.len() {
        match rules.iter().find_map(|r| r.fire(t, i, first_vowel)) {
            None => out.push(t[i]),
            Some(Some(p)) => out.push(p),
            Some(None) => {}
        }
    }
    if out.is_empty() {
        return Morph::from_slice(t);
    }
    out
}

// ---- notation ----

const PLACES: [(Place, &str); 7] = [
    (Place::Bilabial, "bilabial"),
    (Place::Labiodental, "labiodental"),
    (Place::Alveolar, "alveolar"),
    (Place::Postalveolar, "postalveolar"),
    (Place::Palatal, "palatal"),
    (Place::Velar, "velar"),
    (Place::Glottal, "glottal"),
];
const MANNERS: [(Manner, &str); 7] = [
    (Manner::Stop, "stop"),
    (Manner::Affricate, "affricate"),
    (Manner::Fricative, "fricative"),
    (Manner::Nasal, "nasal"),
    (Manner::Lateral, "lateral"),
    (Manner::Rhotic, "rhotic"),
    (Manner::Glide, "glide"),
];
const HEIGHTS: [(Height, &str); 3] = [
    (Height::Close, "close"),
    (Height::Mid, "mid"),
    (Height::Open, "open"),
];
const BACKS: [(Backness, &str); 3] = [
    (Backness::Front, "front"),
    (Backness::Central, "central"),
    (Backness::Back, "back"),
];

fn name_of<T: PartialEq + Copy>(table: &[(T, &'static str)], v: T) -> &'static str {
    table
        .iter()
        .find(|(x, _)| *x == v)
        .map(|(_, n)| *n)
        .unwrap_or("?")
}
fn lookup<T: Copy>(table: &[(T, &'static str)], s: &str) -> Option<T> {
    table.iter().find(|(_, n)| *n == s).map(|(x, _)| *x)
}
fn sign(b: bool) -> &'static str {
    if b {
        "+"
    } else {
        "-"
    }
}

fn match_features(m: &FeatureMatch) -> Vec<String> {
    let mut f = Vec::new();
    if let Some(p) = m.place {
        f.push(name_of(&PLACES, p).to_string());
    }
    if let Some(x) = m.manner {
        f.push(name_of(&MANNERS, x).to_string());
    }
    if let Some(o) = m.obstruent {
        f.push(if o { "obstruent" } else { "sonorant" }.to_string());
    }
    if let Some(v) = m.voiced {
        f.push(format!("{}voice", sign(v)));
    }
    if let Some(h) = m.height {
        f.push(name_of(&HEIGHTS, h).to_string());
    }
    if let Some(b) = m.backness {
        f.push(name_of(&BACKS, b).to_string());
    }
    if let Some(r) = m.rounded {
        f.push(format!("{}round", sign(r)));
    }
    f
}

impl fmt::Display for FeatureMatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A phoneme plus a class is written "p%V" / "p%C" (only struct-built patterns have both).
        let prefix = match (self.phoneme, self.class) {
            (Some(p), None) => p.name().to_string(),
            (Some(p), Some(Class::Vowel)) => format!("{}%V", p.name()),
            (Some(p), Some(Class::Consonant)) => format!("{}%C", p.name()),
            (None, Some(Class::Vowel)) => "V".into(),
            (None, Some(Class::Consonant)) => "C".into(),
            (None, None) => String::new(),
        };
        let feats = match_features(self);
        if feats.is_empty() {
            if prefix.is_empty() {
                f.write_str("X")
            } else {
                f.write_str(&prefix)
            }
        } else {
            write!(f, "{prefix}[{}]", feats.join(","))
        }
    }
}

impl fmt::Display for Ctx {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Ctx::Any => Ok(()),
            Ctx::Edge => f.write_str("#"),
            Ctx::Seg(m) => write!(f, "{m}"),
        }
    }
}

impl fmt::Display for Effect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Effect::Delete => f.write_str("0"),
            Effect::To(p) => f.write_str(p.name()),
            Effect::Set(e) => {
                let m = FeatureMatch {
                    place: e.place,
                    manner: e.manner,
                    voiced: e.voiced,
                    height: e.height,
                    backness: e.backness,
                    rounded: e.rounded,
                    ..FeatureMatch::ANY
                };
                write!(f, "[{}]", match_features(&m).join(","))
            }
            Effect::Harmony(h) => {
                let mut parts = Vec::new();
                if h.backness {
                    parts.push("back");
                }
                if h.rounded {
                    parts.push("round");
                }
                if h.height {
                    parts.push("height");
                }
                write!(f, "harmony({})", parts.join(","))
            }
        }
    }
}

impl fmt::Display for FeatureRule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} > {}", self.target, self.effect)?;
        if self.left != Ctx::Any || self.right != Ctx::Any {
            write!(f, " / {} _ {}", self.left, self.right)?;
        }
        if self.keep_final_vowel {
            f.write_str(" !final")?;
        }
        Ok(())
    }
}

fn parse_feature_list(body: &str, m: &mut FeatureMatch) -> Result<(), String> {
    for tok in body.split(',').map(str::trim) {
        if tok.is_empty() {
            return Err("empty feature".into());
        }
        let dup = || format!("feature {tok:?} given twice");
        macro_rules! set {
            ($field:expr, $v:expr) => {{
                if $field.is_some() {
                    return Err(dup());
                }
                $field = Some($v);
            }};
        }
        if let Some(p) = lookup(&PLACES, tok) {
            set!(m.place, p);
        } else if let Some(x) = lookup(&MANNERS, tok) {
            set!(m.manner, x);
        } else if let Some(h) = lookup(&HEIGHTS, tok) {
            set!(m.height, h);
        } else if let Some(b) = lookup(&BACKS, tok) {
            set!(m.backness, b);
        } else {
            match tok {
                "obstruent" => set!(m.obstruent, true),
                "sonorant" => set!(m.obstruent, false),
                "+voice" => set!(m.voiced, true),
                "-voice" => set!(m.voiced, false),
                "+round" => set!(m.rounded, true),
                "-round" => set!(m.rounded, false),
                _ => return Err(format!("unknown feature {tok:?}")),
            }
        }
    }
    Ok(())
}

fn parse_segment(s: &str) -> Result<FeatureMatch, String> {
    let s = s.trim();
    if s.is_empty() {
        return Err("empty segment".into());
    }
    let (head, body) = match s.find('[') {
        Some(i) => {
            let Some(inner) = s[i + 1..].strip_suffix(']') else {
                return Err(format!("unclosed bracket in {s:?}"));
            };
            (&s[..i], Some(inner))
        }
        None => (s, None),
    };
    let mut m = FeatureMatch::ANY;
    let (ph, cls) = match head.split_once('%') {
        Some((p, c)) => (p, c),
        None if head == "V" || head == "C" || head == "X" || head.is_empty() => ("", head),
        None => (head, ""),
    };
    if !ph.is_empty() {
        m.phoneme = Some(Phoneme::from_name(ph).ok_or_else(|| format!("unknown phoneme {ph:?}"))?);
    }
    match cls {
        "" => {}
        "V" => m.class = Some(Class::Vowel),
        "C" => m.class = Some(Class::Consonant),
        "X" if body.is_none() && ph.is_empty() => {}
        _ => return Err(format!("bad segment head {head:?}")),
    }
    if let Some(b) = body {
        parse_feature_list(b, &mut m)?;
        if !m.has_features() {
            return Err("empty brackets".into());
        }
    }
    Ok(m)
}

fn parse_ctx(s: &str) -> Result<Ctx, String> {
    match s.trim() {
        "" => Ok(Ctx::Any),
        "#" => Ok(Ctx::Edge),
        x => parse_segment(x).map(Ctx::Seg),
    }
}

fn parse_effect(s: &str) -> Result<Effect, String> {
    let s = s.trim();
    if s == "0" {
        return Ok(Effect::Delete);
    }
    if let Some(inner) = s.strip_prefix("harmony(").and_then(|x| x.strip_suffix(')')) {
        let mut h = Harmony::default();
        for tok in inner.split(',').map(str::trim) {
            let slot = match tok {
                "back" => &mut h.backness,
                "round" => &mut h.rounded,
                "height" => &mut h.height,
                _ => return Err(format!("unknown harmony feature {tok:?}")),
            };
            if *slot {
                return Err(format!("harmony feature {tok:?} given twice"));
            }
            *slot = true;
        }
        return Ok(Effect::Harmony(h));
    }
    if let Some(inner) = s.strip_prefix('[').and_then(|x| x.strip_suffix(']')) {
        let mut m = FeatureMatch::ANY;
        parse_feature_list(inner, &mut m)?;
        if m.obstruent.is_some() {
            return Err("an effect cannot set obstruent/sonorant".into());
        }
        return Ok(Effect::Set(FeatureEdit {
            place: m.place,
            manner: m.manner,
            voiced: m.voiced,
            height: m.height,
            backness: m.backness,
            rounded: m.rounded,
        }));
    }
    Phoneme::from_name(s)
        .map(Effect::To)
        .ok_or_else(|| format!("bad effect {s:?}"))
}

fn parse_rule(text: &str) -> Result<FeatureRule, String> {
    let mut body = text.trim();
    let mut keep_final_vowel = false;
    if let Some(b) = body.strip_suffix("!final") {
        keep_final_vowel = true;
        body = b.trim_end();
    }
    let (change, env) = match body.split_once('/') {
        Some((c, e)) => (c, Some(e)),
        None => (body, None),
    };
    let (target, effect) = change
        .split_once('>')
        .ok_or_else(|| "missing '>'".to_string())?;
    let target = parse_segment(target)?;
    let effect = parse_effect(effect)?;
    let (left, right) = match env {
        None => (Ctx::Any, Ctx::Any),
        Some(e) => {
            let (l, r) = e
                .split_once('_')
                .ok_or_else(|| "environment needs '_'".to_string())?;
            if r.contains('_') {
                return Err("environment has more than one '_'".into());
            }
            (parse_ctx(l)?, parse_ctx(r)?)
        }
    };
    Ok(FeatureRule {
        target,
        effect,
        left,
        right,
        keep_final_vowel,
    })
}

impl FromStr for FeatureRule {
    type Err = RuleError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        FeatureRule::parse(s)
    }
}

impl Serialize for FeatureRule {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.notation())
    }
}

impl<'de> Deserialize<'de> for FeatureRule {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        FeatureRule::parse(&s).map_err(serde::de::Error::custom)
    }
}

/// \[NEW\] Rule presets a history split may add (s05 8.2 examples: harmony, final-consonant loss, plus
/// word-initial s > h and loss of h between vowels).
pub const RULE_PRESETS: [&str; 4] = [
    "V > harmony(back,round) !final",
    "C > 0 / V _ #",
    "s > h / # _ V",
    "h > 0 / V _ V",
];

/// The parsed presets (in `RULE_PRESETS` order).
pub fn rule_presets() -> Vec<FeatureRule> {
    RULE_PRESETS
        .iter()
        .filter_map(|t| FeatureRule::parse(t).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use Phoneme::*;

    fn r(t: &str) -> FeatureRule {
        FeatureRule::parse(t).unwrap_or_else(|e| panic!("{e}"))
    }

    #[test]
    fn voice_by_features() {
        let v = r("[obstruent,-voice] > [+voice] / V _ V");
        assert_eq!(
            v.apply(&[A, T, A, H, A, Sh, I]).as_slice(),
            &[A, D, A, H, A, Zh, I]
        );
        assert!(v.keeps_shape());
    }

    #[test]
    fn harmony_spreads_from_first_vowel() {
        let h = r("V > harmony(back,round) !final");
        // u ... i e i: i -> u, e -> o, final i protected.
        assert_eq!(
            h.apply(&[K, U, L, I, M, E, T, I]).as_slice(),
            &[K, U, L, U, M, O, T, I]
        );
        // a (central) has no partner at the height of i: unchanged.
        assert_eq!(h.apply(&[A, L, I, K]).as_slice(), &[A, L, I, K]);
        assert!(h.keeps_shape());
        assert!(!r("V > harmony(back,round)").keeps_shape());
    }

    #[test]
    fn final_consonant_loss() {
        let l = r("C > 0 / V _ #");
        assert_eq!(l.apply(&[K, A, L, A, N]).as_slice(), &[K, A, L, A]);
        assert_eq!(l.apply(&[A, N, T]).as_slice(), &[A, N, T]);
        assert!(!l.keeps_shape());
        // A rule set never empties a sequence.
        assert_eq!(r("X > 0").apply(&[A, N]).as_slice(), &[A, N]);
    }

    #[test]
    fn first_match_wins_and_simultaneous() {
        let set = [r("k > ch / _ [front]"), r("k > ts")];
        assert_eq!(apply_rules(&set, &[K, I, K, A]).as_slice(), &[Ch, I, Ts, A]);
    }

    #[test]
    fn notation_round_trips() {
        for t in [
            "[obstruent,-voice] > [+voice] / V _ V",
            "C[stop,+voice] > [fricative] / # _ ",
            "V > harmony(back,round,height) !final",
            "sh > s",
            "C > 0 / V _ #",
            "X > a / _ i",
            "a > o / _ X",
            "V[front,-round] > [close]",
            "n > m / _ [bilabial,stop]",
        ] {
            let a = r(t);
            let b = r(&a.notation());
            assert_eq!(a, b, "{t} -> {}", a.notation());
            let j = serde_json::to_string(&a).unwrap_or_default();
            let c: FeatureRule = serde_json::from_str(&j).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(a, c);
        }
    }

    #[test]
    fn rejects_bad_rules() {
        for t in [
            "",
            "a >",
            "a > q",
            "[stop] > [front]",
            "V > [stop]",
            "C > harmony(back)",
            "a > a",
            "[stop,front] > 0",
            "[foo] > 0",
            "a > [stop,front]",
            "a > o / a",
            "a > o / _ _",
            "V[] > 0",
            "[stop,stop] > 0",
        ] {
            assert!(FeatureRule::parse(t).is_err(), "{t:?} should fail");
        }
        assert!(matches!(
            FeatureRule::parse("[stop,front] > 0"),
            Err(RuleError::EmptyTarget(_))
        ));
    }

    #[test]
    fn presets_parse() {
        assert_eq!(rule_presets().len(), RULE_PRESETS.len());
        assert_eq!(
            r("s > h / # _ V").apply(&[S, A, S, A]).as_slice(),
            &[H, A, S, A]
        );
        assert_eq!(
            r("h > 0 / V _ V").apply(&[A, H, A, H]).as_slice(),
            &[A, A, H]
        );
    }
}
