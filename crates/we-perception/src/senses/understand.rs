//! Understanding heard speech (s08 3.18, understand.py): language distance, own command level, accent,
//! the words caught under partial understanding.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::keys::LangId;
use we_contracts::polity::Tongues;
use we_contracts::scales::{HearLevel, LangLevel, Understand};
use we_core::rng::{Domain, Stream};

/// Domain of the word sampling under partial understanding.
pub const D_WORDS: Domain = Domain("perception.words");
/// Distance of two languages of one family \[REG\].
pub const LANG_SAME_FAMILY: f64 = 0.5;
/// Distance of languages of different families \[REG\].
pub const LANG_OTHER_FAMILY: f64 = 1.0;
/// Largest distance still giving the gist \[REG\].
pub const GIST_DISTANCE: f64 = 0.5;
/// Largest distance still giving words \[REG\].
pub const WORDS_DISTANCE: f64 = 0.75;
/// One token in WORDS_SHARE is caught \[REG\].
pub const WORDS_SHARE: u64 = 3;
/// At most this many tokens are caught \[REG\].
pub const WORDS_MAX: usize = 4;

/// Distance between two languages, 0 = same.
pub trait LangDistance {
    fn distance(&self, a: LangId, b: LangId) -> f64;
}

/// Distance by family: same 0, same family 0.5, else 1.0. Families by table, else `id / 4`
/// (the world-language numbering of langgen.family_of).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct FamilyDistance {
    pub families: BTreeMap<LangId, u64>,
}

impl FamilyDistance {
    pub fn family(&self, l: LangId) -> u64 {
        self.families.get(&l).copied().unwrap_or(l.0 / 4)
    }
}

impl LangDistance for FamilyDistance {
    fn distance(&self, a: LangId, b: LangId) -> f64 {
        if a == b {
            0.0
        } else if self.family(a) == self.family(b) {
            LANG_SAME_FAMILY
        } else {
            LANG_OTHER_FAMILY
        }
    }
}

/// \[NEW\] By the part of the words two languages have in common; where nobody knows how they came to be, by the family.
impl LangDistance for Tongues {
    fn distance(&self, a: LangId, b: LangId) -> f64 {
        if self.is_empty() {
            return FamilyDistance::default().distance(a, b);
        }
        1.0 - self.shared(a.0 as u32, b.0 as u32)
    }
}

/// Mode when the listener knows the language itself (OWN_MODE \[REG\]).
pub fn own_mode(l: LangLevel) -> Understand {
    match l {
        LangLevel::Native | LangLevel::Fluent => Understand::Full,
        LangLevel::Daily => Understand::Gist,
        LangLevel::Words => Understand::Words,
    }
}

/// s08 3.18 `understood(level, dist)`.
pub fn understood(level: Option<LangLevel>, dist: f64) -> Understand {
    let Some(l) = level else {
        return Understand::Foreign;
    };
    if dist <= 0.0 {
        return own_mode(l);
    }
    match l {
        LangLevel::Daily | LangLevel::Words => {
            if dist <= GIST_DISTANCE && l == LangLevel::Daily {
                Understand::Words
            } else {
                Understand::Foreign
            }
        }
        LangLevel::Native | LangLevel::Fluent => {
            if dist <= GIST_DISTANCE {
                Understand::Gist
            } else if dist <= WORDS_DISTANCE {
                Understand::Words
            } else {
                Understand::Foreign
            }
        }
    }
}

fn rank(u: Understand) -> u8 {
    match u {
        Understand::Full => 0,
        Understand::Gist => 1,
        Understand::Words => 2,
        Understand::Foreign => 3,
        Understand::None => 4,
    }
}

/// A repertoire: languages and command levels.
pub type Repertoire = [(LangId, LangLevel)];

fn level_in(rep: &Repertoire, l: LangId) -> Option<LangLevel> {
    rep.iter().find(|(x, _)| *x == l).map(|(_, v)| *v)
}

/// Shared language minimising (max(rank_spk, rank_lis), rank_spk, lang).
pub fn common_lang(spk: &Repertoire, lis: &Repertoire) -> Option<LangId> {
    spk.iter()
        .filter_map(|(l, ls)| {
            level_in(lis, *l).map(|ll| ((ls.index().max(ll.index()), ls.index(), *l), *l))
        })
        .min_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, l)| l)
}

/// What the listener got of an utterance.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HeardText {
    pub mode: Understand,
    pub words: Vec<String>,
    pub accent: bool,
    /// The language spoken (None when nothing was heard).
    pub lang: Option<LangId>,
}

/// Tokens `[\w-]+`.
pub fn tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in text.chars() {
        if c.is_alphanumeric() || c == '_' || c == '-' {
            cur.push(c);
        } else if !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// s08 3.18 `heard_text`. `seed_key` keys the sampled words (moment, speaker, listener).
pub fn heard_text(
    text: &str,
    spk: &Repertoire,
    lis: &Repertoire,
    dist: &dyn LangDistance,
    level: HearLevel,
    lang: Option<LangId>,
    seed_key: Stream,
) -> HeardText {
    if level != HearLevel::Words {
        return HeardText {
            mode: Understand::None,
            words: Vec::new(),
            accent: false,
            lang: None,
        };
    }
    let Some(lang) = lang
        .or_else(|| common_lang(spk, lis))
        .or_else(|| spk.first().map(|x| x.0))
    else {
        return HeardText {
            mode: Understand::Foreign,
            words: Vec::new(),
            accent: false,
            lang: None,
        };
    };
    let mode = match level_in(lis, lang) {
        Some(l) => understood(Some(l), 0.0),
        None => {
            let mut ls: Vec<(LangId, LangLevel)> = lis.to_vec();
            ls.sort();
            ls.iter()
                .map(|(o, l)| understood(Some(*l), dist.distance(lang, *o)))
                .min_by_key(|u| rank(*u))
                .unwrap_or(Understand::Foreign)
        }
    };
    let accent = level_in(spk, lang).is_some_and(|l| l != LangLevel::Native)
        && level_in(lis, lang).is_some_and(|l| l <= LangLevel::Daily);
    let toks = tokens(text);
    let words = match mode {
        Understand::Full => toks,
        Understand::Words => {
            let s = seed_key.domain(D_WORDS);
            toks.into_iter()
                .enumerate()
                .filter(|(i, t)| s.u64((*i as u64, t.as_str())).is_multiple_of(WORDS_SHARE))
                .map(|(_, t)| t)
                .take(WORDS_MAX)
                .collect()
        }
        _ => Vec::new(),
    };
    HeardText {
        mode,
        words,
        accent,
        lang: Some(lang),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::WorldSeed;

    fn s() -> Stream {
        Stream::root(WorldSeed(1)).sub("t")
    }
    const L1: LangId = LangId(1);
    const L2: LangId = LangId(2);
    const L9: LangId = LangId(9);

    #[test]
    fn modes() {
        let d = FamilyDistance::default();
        let native = |l| vec![(l, LangLevel::Native)];
        assert_eq!(
            heard_text(
                "hello there",
                &native(L1),
                &native(L1),
                &d,
                HearLevel::Words,
                None,
                s()
            )
            .mode,
            Understand::Full
        );
        assert_eq!(
            heard_text(
                "hello",
                &native(L1),
                &native(L2),
                &d,
                HearLevel::Words,
                None,
                s()
            )
            .mode,
            Understand::Gist
        );
        assert_eq!(
            heard_text(
                "hello",
                &native(L1),
                &native(L9),
                &d,
                HearLevel::Words,
                None,
                s()
            )
            .mode,
            Understand::Foreign
        );
        assert_eq!(
            heard_text(
                "hello",
                &native(L1),
                &[(L1, LangLevel::Daily)],
                &d,
                HearLevel::Words,
                None,
                s()
            )
            .mode,
            Understand::Gist
        );
        let h = heard_text(
            "hello",
            &[(L1, LangLevel::Daily)],
            &native(L1),
            &d,
            HearLevel::Words,
            None,
            s(),
        );
        assert_eq!((h.mode, h.accent), (Understand::Full, true));
        assert_eq!(
            heard_text(
                "hello",
                &native(L1),
                &native(L1),
                &d,
                HearLevel::Voice,
                None,
                s()
            )
            .mode,
            Understand::None
        );
    }

    #[test]
    fn partial_words_come_from_the_text() {
        let d = FamilyDistance::default();
        let text =
            "the quick brown fox jumps over the lazy dog near the old mill by the river bank today";
        let h = heard_text(
            text,
            &[(L1, LangLevel::Native)],
            &[(L1, LangLevel::Words)],
            &d,
            HearLevel::Words,
            None,
            s(),
        );
        assert_eq!(h.mode, Understand::Words);
        assert!(h.words.len() <= WORDS_MAX);
        let all = tokens(text);
        assert!(h.words.iter().all(|w| all.contains(w)));
    }
}
