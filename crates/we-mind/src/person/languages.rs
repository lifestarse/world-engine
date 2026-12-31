//! \[NEW\] How well a mind comes to speak what is spoken around it. Who hears it while he is small speaks it as his own
//! (Johnson and Newport 1989, Cognitive Psychology 21:60-99); a grown one learns it word by word, and those his own speech
//! shares with it he has already.

use we_contracts::keys::LangId;
use we_contracts::scales::LangLevel;

/// Human years up to which speech is taken up as one's own.
pub const CRITICAL_AGE: f64 = 7.0;
/// Years among speakers until a grown human speaks for daily use, and until he speaks fluently, when nothing of it is known
/// to him \[unverified\].
pub const DAILY_YEARS: f64 = 2.0;
pub const FLUENT_YEARS: f64 = 10.0;

/// One language a person commands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LangSkill {
    pub lang: LangId,
    pub level: LangLevel,
}

/// The level after `years` of a human mind among the speakers from the age `from_age`. `known` is the part of the words he
/// has from the speech he knows.
pub fn level_after(years: f64, from_age: f64, known: f64) -> LangLevel {
    let left = 1.0 - known.clamp(0.0, 1.0);
    if from_age < CRITICAL_AGE && years >= 3.0 {
        LangLevel::Native
    } else if years >= FLUENT_YEARS * left {
        LangLevel::Fluent
    } else if years >= DAILY_YEARS * left {
        LangLevel::Daily
    } else {
        LangLevel::Words
    }
}

/// Level a person commands in a language.
pub fn level_in(langs: &[LangSkill], lang: LangId) -> Option<LangLevel> {
    langs
        .iter()
        .filter(|s| s.lang == lang)
        .map(|s| s.level)
        .min()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_by_years() {
        assert_eq!(level_after(0.5, 30.0, 0.0), LangLevel::Words);
        assert_eq!(level_after(3.0, 30.0, 0.0), LangLevel::Daily);
        assert_eq!(level_after(12.0, 30.0, 0.0), LangLevel::Fluent);
        assert_eq!(level_after(4.0, 2.0, 0.0), LangLevel::Native);
        // A speech of the same family comes sooner.
        assert_eq!(level_after(3.1, 30.0, 0.7), LangLevel::Fluent);
        assert_eq!(level_after(3.1, 30.0, 0.6), LangLevel::Daily);
    }
}
