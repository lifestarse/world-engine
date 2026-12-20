//! Orthography plugins (s05 3.6, 4): phonemes -> script. The world name is the phoneme sequence (B6); one
//! **canonical** orthography is fixed at world creation and its forbidden substrings take part in generation;
//! any other orthography only renders.

use std::sync::Arc;

use crate::phoneme::{Morph, Phoneme};

/// Phonemes -> written form.
pub trait Orthography: Send + Sync {
    /// Stable identifier (enters the generator hash when this is the canonical orthography).
    fn id(&self) -> &'static str;
    /// Written form of a phoneme sequence (capitalised as a proper name where the script has case).
    fn render(&self, p: &[Phoneme]) -> String;
    /// Syllables of a written form (vowel letters).
    fn syllables(&self, s: &str) -> u8;
    /// Substrings a name must not contain (lower case).
    fn forbidden_substrings(&self) -> &[String];
    /// True if the written form is an ordinary word of the script's language (a name must not be one).
    fn is_common_word(&self, _s: &str) -> bool {
        false
    }
}

/// Capitalise the first character.
pub fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// \[NEW\] Short list of crude Latin-script substrings (the Latin counterpart of the Russian `ROUGH` list of
/// s05 3.4; it also covers transliterations of the Russian list, since names may reach Russian readers).
pub const LATIN_ROUGH: &[&str] = &[
    "fuk", "fuck", "shit", "kunt", "cunt", "fag", "nigg", "slut", "whor", "porn", "penis", "vagin",
    "anus", "pizd", "hui", "huj", "huy", "blja", "blya", "eba", "jeb", "zhop", "suka", "suk",
    "pidor", "muda", "govn", "gandon", "droch", "gei", "lokh",
];

/// \[NEW\] Default orthography: phoneme names (sh, zh, ch, ts, j), capitalised (s05 3.6).
#[derive(Clone, Debug)]
pub struct LatinOrthography {
    forbidden: Vec<String>,
}

impl Default for LatinOrthography {
    fn default() -> Self {
        LatinOrthography {
            forbidden: LATIN_ROUGH.iter().map(|s| s.to_string()).collect(),
        }
    }
}

impl LatinOrthography {
    /// A Latin orthography with a custom forbidden list.
    pub fn with_forbidden(list: Vec<String>) -> Self {
        LatinOrthography {
            forbidden: list.into_iter().map(|s| s.to_lowercase()).collect(),
        }
    }
}

impl Orthography for LatinOrthography {
    fn id(&self) -> &'static str {
        "latin"
    }
    fn render(&self, p: &[Phoneme]) -> String {
        let s: String = p.iter().map(|x| x.name()).collect();
        capitalise(&s)
    }
    fn syllables(&self, s: &str) -> u8 {
        let n = s
            .to_lowercase()
            .chars()
            .filter(|c| matches!(c, 'a' | 'e' | 'i' | 'o' | 'u'))
            .count();
        u8::try_from(n).unwrap_or(u8::MAX)
    }
    fn forbidden_substrings(&self) -> &[String] {
        &self.forbidden
    }
}

/// \[NEW\] Broad IPA transcription (render-only; no case, no forbidden list).
#[derive(Clone, Debug, Default)]
pub struct IpaOrthography;

impl Orthography for IpaOrthography {
    fn id(&self) -> &'static str {
        "ipa"
    }
    fn render(&self, p: &[Phoneme]) -> String {
        p.iter()
            .map(|x| match x {
                Phoneme::Sh => "ʃ",
                Phoneme::Zh => "ʒ",
                Phoneme::Ch => "tʃ",
                Phoneme::Ts => "ts",
                Phoneme::H => "h",
                Phoneme::R => "r",
                Phoneme::G => "ɡ",
                other => other.name(),
            })
            .collect()
    }
    fn syllables(&self, s: &str) -> u8 {
        let n = s
            .chars()
            .filter(|c| matches!(c, 'a' | 'e' | 'i' | 'o' | 'u'))
            .count();
        u8::try_from(n).unwrap_or(u8::MAX)
    }
    fn forbidden_substrings(&self) -> &[String] {
        &[]
    }
}

/// Forbidden-substring filter of the canonical orthography plus world-reserved substrings (s05 3.4; the
/// book's banned list is replaced by config `reserved_substrings`).
#[derive(Clone)]
pub struct Filter {
    orth: Arc<dyn Orthography>,
    subs: Vec<String>,
}

impl core::fmt::Debug for Filter {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Filter")
            .field("orth", &self.orth.id())
            .field("subs", &self.subs)
            .finish()
    }
}

impl Filter {
    pub fn new(orth: Arc<dyn Orthography>, reserved: &[String]) -> Filter {
        let mut subs: Vec<String> = orth
            .forbidden_substrings()
            .iter()
            .map(|s| s.to_lowercase())
            .collect();
        subs.extend(reserved.iter().map(|s| s.to_lowercase()));
        subs.retain(|s| !s.is_empty());
        subs.sort();
        subs.dedup();
        Filter { orth, subs }
    }
    pub fn orthography(&self) -> &Arc<dyn Orthography> {
        &self.orth
    }
    /// The forbidden list in effect (sorted, lower case).
    pub fn substrings(&self) -> &[String] {
        &self.subs
    }
    /// True if a written form contains a forbidden substring.
    pub fn text_hit(&self, text: &str) -> bool {
        let low = text.to_lowercase();
        self.subs.iter().any(|b| low.contains(b.as_str()))
    }
    /// True if a written form contains a forbidden or one of `extra` substrings.
    pub fn text_hit_with(&self, text: &str, extra: &[String]) -> bool {
        let low = text.to_lowercase();
        self.subs
            .iter()
            .chain(extra.iter())
            .any(|b| !b.is_empty() && low.contains(b.to_lowercase().as_str()))
    }
    /// s05 3.4 `rough_morpheme`: a morpheme that, at the start of a word, after a consonant (t) or after a
    /// vowel (a), renders to a forbidden substring by itself (the left context's letters cut off the front).
    pub fn rough_morpheme(&self, m: &[Phoneme]) -> bool {
        let lefts: [&[Phoneme]; 3] = [&[], &[Phoneme::T], &[Phoneme::A]];
        for left in lefts {
            let mut seq = Morph::from_slice(left);
            seq.extend_from_slice(m);
            let full = self.orth.render(&seq).to_lowercase();
            let cut = self.orth.render(left).to_lowercase().chars().count();
            let tail: String = full.chars().skip(cut).collect();
            if self.subs.iter().any(|b| tail.contains(b.as_str())) {
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Phoneme::*;

    #[test]
    fn latin_render() {
        let o = LatinOrthography::default();
        assert_eq!(o.render(&[Sh, A, L, I, M]), "Shalim");
        assert_eq!(o.syllables("Shalim"), 2);
        assert_eq!(o.render(&[]), "");
        let ipa = IpaOrthography;
        assert_eq!(ipa.render(&[Sh, A, Ch]), "ʃatʃ");
    }

    #[test]
    fn rough_morphemes() {
        let f = Filter::new(Arc::new(LatinOrthography::default()), &[]);
        // (e, b, a) is rough (s05 6: "(e,b,a) is rough").
        assert!(f.rough_morpheme(&[E, B, A]));
        assert!(f.rough_morpheme(&[U, K]) == f.text_hit("uk")); // "-uk" alone is clean
        assert!(!f.rough_morpheme(&[A, N]));
        let g = Filter::new(Arc::new(LatinOrthography::default()), &["Tal".to_string()]);
        assert!(g.rough_morpheme(&[T, A, L]));
        assert!(g.text_hit("Vatala"));
        assert!(g.text_hit_with("Moro", &["ro".into()]));
    }
}
