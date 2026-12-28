//! Speech budget (s06 3.22, speech.py, engine form): syllables per window and loudness; no text.

use crate::params::BodyParams;
use crate::types::Breath;
use serde::{Deserialize, Serialize};
use we_contracts::body::SpeechBudget;
use we_contracts::scales::{SpeechBand, Volume};

/// Voice level at 1 m, dB (Pearsons, Bennett, Fidell 1977, EPA-600/1-77-025; ANSI S3.5-1997). // [unverified]
pub fn voice_db(v: Volume) -> f64 {
    match v {
        Volume::Whisper => 35.0,
        Volume::Undertone => 52.0,
        Volume::Normal => 60.0,
        Volume::Loud => 72.0,
        Volume::Shout => 85.0,
    }
}

/// What the body brings to speech.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct SpeechInput {
    pub breath: Option<Breath>,
    /// Max wound severity on chest, neck, head.
    pub chest_sev: u8,
    pub neck_sev: u8,
    pub head_sev: u8,
    /// Blended per-part wound multipliers from the body's wounds (eased by healing, worst per part);
    /// None falls back to `sev_mult` of the severity above.
    #[serde(default)]
    pub chest_mult: Option<f64>,
    #[serde(default)]
    pub neck_mult: Option<f64>,
    #[serde(default)]
    pub head_mult: Option<f64>,
    pub shock_class: u8,
    /// 0..1.
    pub arousal: f64,
    /// 0..1.
    pub shiver: f64,
    pub bac: f64,
    /// 0..100.
    pub pain: f64,
    /// caps.speech.
    pub speech_cap: f64,
    /// Unconscious, asleep, head under water, mouth busy.
    pub silenced: bool,
    /// Speech multiplier from cold shock, fear and mods.
    pub extra_mult: f64,
}

pub fn sev_mult(table: &[f64; 4], sev: u8) -> f64 {
    if sev >= 2 {
        table[usize::from(sev.min(5) - 2)]
    } else {
        1.0
    }
}

/// Shiver grade 0..3: count of (0, 1/3, 2/3) < shiver.
pub fn shiver_grade(shiver: f64, p: &BodyParams) -> usize {
    let (a, b, c) = p.cfg.shiver_grades;
    [a, b, c].iter().filter(|&&g| shiver > g).count()
}

/// Body multiplier of speech (all owner, unverified).
pub fn body_mult(i: &SpeechInput, p: &BodyParams) -> f64 {
    let m = &p.cfg.speech_mults;
    let mut k = i.chest_mult.unwrap_or_else(|| sev_mult(&m.chest_wound, i.chest_sev))
        * i.neck_mult.unwrap_or_else(|| sev_mult(&m.neck, i.neck_sev))
        * i.head_mult.unwrap_or_else(|| sev_mult(&m.head, i.head_sev));
    k *= m.shock[usize::from(i.shock_class.min(4))];
    let a_pm = i.arousal * 1000.0;
    if a_pm > m.fear_from {
        k *= 1.0 - m.fear_floor * (a_pm - m.fear_from) / (1000.0 - m.fear_from);
    }
    k *= m.shiver[shiver_grade(i.shiver, p)];
    k *= (1.0 - m.bac_per_permille * i.bac).max(m.bac_floor);
    if i.pain > m.pain_from {
        k *= 1.0 - (1.0 - m.pain_floor) * (i.pain - m.pain_from) / (100.0 - m.pain_from);
    }
    k * i.speech_cap.min(1.0) * i.extra_mult
}

/// The loudest volume possible.
pub fn max_volume(i: &SpeechInput, p: &BodyParams) -> Option<Volume> {
    let b = i.breath?;
    let mut v = p.cfg.max_volume_by_breath.get(&b).copied().flatten()?;
    if i.chest_sev >= 3 {
        v = v.min(Volume::Normal);
    }
    if i.neck_sev >= 3 {
        v = v.min(Volume::Whisper);
    }
    Some(v)
}

/// Band of a phrase length in syllables (engine form of the word bands): 0 none, <= 2 one word, <= 7 two-three
/// words, <= 15 a short phrase, else free.
pub fn band_of(phrase: u32, word_syl: f64) -> SpeechBand {
    let words = f64::from(phrase) / word_syl.max(1.0);
    if phrase == 0 {
        SpeechBand::NoWord
    } else if words < 1.5 {
        SpeechBand::OneWord
    } else if words < 3.5 {
        SpeechBand::TwoThreeWords
    } else if words < 7.0 {
        SpeechBand::ShortPhrase
    } else {
        SpeechBand::Free
    }
}

/// speech_budget(seconds, volume).
pub fn speech_budget(i: &SpeechInput, seconds: f64, volume: Volume, p: &BodyParams) -> SpeechBudget {
    let zero = |reason: &str| SpeechBudget {
        syllables: 0,
        max_volume: None,
        db_at_1m: 0.0,
        reason: we_contracts::actions::CodeKey::new(reason).ok(),
        band: SpeechBand::NoWord,
        phrase_syllables: 0,
        seconds,
    };
    if i.silenced {
        return zero("body.silenced");
    }
    if i.speech_cap < 0.3 {
        return zero("body.no_speech");
    }
    let Some(breath) = i.breath.filter(|b| *b != Breath::None) else { return zero("body.no_breath") };
    let Some(maxv) = max_volume(i, p) else { return zero("body.no_breath") };
    let v = volume.min(maxv);
    let air = p.cfg.volume_air.get(&v).copied().unwrap_or(1.0);
    let mult = body_mult(i, p).max(0.0);
    let duty = p.cfg.speak_duty.get(&breath).copied().unwrap_or(0.0);
    let group = p.cfg.breath_group_s.get(&breath).copied().unwrap_or(0.0);
    let rate = p.cfg.syl_per_s;
    let total = (rate * seconds.max(0.0) * duty * air * mult).floor().max(0.0) as u32;
    let phrase = ((rate * group * air * mult).floor().max(0.0) as u32).min(total);
    SpeechBudget { syllables: total, max_volume: Some(maxv), db_at_1m: voice_db(v), reason: None, band: band_of(phrase, p.cfg.word_syl), phrase_syllables: phrase, seconds }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calm() -> SpeechInput {
        SpeechInput { breath: Some(Breath::Even), speech_cap: 1.0, extra_mult: 1.0, ..SpeechInput::default() }
    }

    #[test]
    fn budgets() {
        let p = BodyParams::default();
        let b = speech_budget(&calm(), 10.0, Volume::Normal, &p);
        assert_eq!(b.syllables, 45);
        assert_eq!(b.phrase_syllables, 20);
        assert_eq!(b.max_volume, Some(Volume::Shout));
        let silent = SpeechInput { silenced: true, ..calm() };
        assert_eq!(speech_budget(&silent, 10.0, Volume::Normal, &p).syllables, 0);
        let none = SpeechInput { breath: Some(Breath::None), ..calm() };
        assert_eq!(speech_budget(&none, 10.0, Volume::Normal, &p).syllables, 0);
        let gasp = SpeechInput { breath: Some(Breath::Gasping), ..calm() };
        let g = speech_budget(&gasp, 10.0, Volume::Shout, &p);
        assert!(g.max_volume < Some(Volume::Shout), "no shout when gasping");
        let neck = SpeechInput { neck_sev: 3, ..calm() };
        assert_eq!(max_volume(&neck, &p), Some(Volume::Whisper));
        assert!(b.check_ok());
    }

    trait Ok_ {
        fn check_ok(&self) -> bool;
    }
    impl Ok_ for SpeechBudget {
        fn check_ok(&self) -> bool {
            self.phrase_syllables <= self.syllables
        }
    }
}
