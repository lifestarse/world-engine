//! Perception contract (s01 3.10, s08 2.3). Engine side: sources, observers, percepts with their
//! internal strength. What crosses to a controller is built from these in 'control' without numbers.

use crate::body::VisibleSign;
use crate::error::ContractError;
use crate::keys::*;
use crate::scales::*;
use crate::validate::{Errs, Record};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_core::geo::Xy;
use we_core::units::Compass;

/// Specific extinction of smoke, m2/g: beta = k C [1/m]. Mulholland G., Croarkin C. (2000) Fire Mater. 24:227. [unverified]
pub const SMOKE_EXTINCTION_M2_G: f64 = 8.7;

/// Default ambient illuminance at the observer, lx.
pub const DEFAULT_LUX: f64 = 500.0;

/// Default critical size of a source (human height), m.
pub const DEFAULT_SOURCE_SIZE_M: f64 = 1.7;

/// A position in metres (x east, y north, z up).
#[derive(Copy, Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pos3 {
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub z: f64,
}

impl Pos3 {
    pub fn new(x: f64, y: f64, z: f64) -> Pos3 {
        Pos3 { x, y, z }
    }
    pub fn xy(self) -> Xy {
        Xy::new(self.x, self.y)
    }
    pub fn dist(self, o: Pos3) -> f64 {
        let (dx, dy, dz) = (o.x - self.x, o.y - self.y, o.z - self.z);
        (dx * dx + dy * dy + dz * dz).sqrt()
    }
}

/// Background sound at the listener.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BgSound {
    /// Diffuse at the listener.
    Diffuse { kind: SoundKind, db: f64 },
    /// A point source.
    Point { kind: SoundKind, db_1m: f64, pos: Pos3 },
}

/// Ambient conditions of one perception pass. None = gap; 0.0 = measured nothing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PerceptionEnv {
    pub lux: f64,
    pub bg_sources: Vec<BgSound>,
    pub medium: Medium,
    /// Free line-of-sight length (forest); None = unobstructed.
    pub sight_path_m: Option<f64>,
    pub wind_ms: Option<f64>,
    /// Where the wind blows TO (compass, s01 7 B1).
    pub wind_to: Option<Compass>,
    pub rain_mm_h: Option<f64>,
    /// Water equivalent per hour.
    pub snow_mm_h: Option<f64>,
    /// Meteorological visibility of fog or haze, m (s08 8.7); None = clear air. Rain and snow
    /// extinction come from `rain_mm_h` / `snow_mm_h` and are combined with it by the senses.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visibility_m: Option<f64>,
    /// \[NEW\] Absorption of sound by the air of the place, dB/m; None = a gap.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sound_absorption_db_m: Option<f64>,
}

impl Default for PerceptionEnv {
    fn default() -> PerceptionEnv {
        PerceptionEnv { lux: DEFAULT_LUX, bg_sources: Vec::new(), medium: Medium::Air, sight_path_m: None, wind_ms: None, wind_to: None, rain_mm_h: None, snow_mm_h: None, visibility_m: None, sound_absorption_db_m: None }
    }
}

impl Record for PerceptionEnv {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.nonneg("perception.lux", self.lux);
        e.opt_positive("perception.sight_path_m", self.sight_path_m);
        e.opt_nonneg("perception.wind_ms", self.wind_ms);
        e.opt_nonneg("perception.rain_mm_h", self.rain_mm_h);
        e.opt_nonneg("perception.snow_mm_h", self.snow_mm_h);
        e.opt_positive("perception.visibility_m", self.visibility_m);
        e.opt_nonneg("perception.sound_absorption_db_m", self.sound_absorption_db_m);
        for b in &self.bg_sources {
            match b {
                BgSound::Diffuse { db, .. } => e.finite("perception.bg.db", *db),
                BgSound::Point { db_1m, .. } => e.finite("perception.bg.db_1m", *db_1m),
            }
        }
        e.finish()
    }
}

/// What stands between two points.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Barrier {
    pub sight_blocked: bool,
    pub sound_loss_db: f64,
    pub smell_blocked: bool,
    pub through: Option<BarrierWhere>,
}

/// Fields of a scene the senses sample (closures in Python). Default = open field, no smoke, no smell.
pub trait PerceptionField {
    /// Mean smoke concentration g/m3 along the segment source -> observer (sum over fires); 0 = none.
    fn smoke_g_m3(&self, _src: Xy, _obs: Xy) -> f64 {
        0.0
    }
    /// Odour concentration at the observer from a source (same unit as threshold); None = gap.
    fn smell(&self, _src: Xy, _obs: Xy) -> Option<f64> {
        None
    }
    /// Barrier between two points (used when the geometry has none).
    fn barrier(&self, _a: Pos3, _b: Pos3) -> Option<Barrier> {
        None
    }
}

/// The open field.
#[derive(Copy, Clone, Debug, Default)]
pub struct OpenField;
impl PerceptionField for OpenField {}

/// Geometry of a scene (all optional; default = open field).
pub trait Geometry {
    fn dist(&self, a: Pos3, b: Pos3) -> f64 {
        a.dist(b)
    }
    /// Compass bearing from a to b (None when they coincide).
    fn bearing(&self, a: Pos3, b: Pos3) -> Option<Compass> {
        a.xy().bearing_to(b.xy())
    }
    fn barrier(&self, _a: Pos3, _b: Pos3) -> Option<Barrier> {
        None
    }
    fn medium(&self, _p: Pos3) -> Medium {
        Medium::Air
    }
}

impl Geometry for OpenField {}

/// Identity of a perceived source on the engine side.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PerceptSource {
    Actor(ActorId),
    Item(ItemId),
    Door(DoorId),
    Place(PlaceId),
    /// A fire or other running process.
    Process(ProcessId),
    /// A transient sound or event, numbered within the moment.
    Transient(u32),
}

/// A sound a source emits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoundEmission {
    pub kind: SoundKind,
    pub db_1m: f64,
    #[serde(default)]
    pub speech: bool,
}

/// A smell a source emits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SmellEmission {
    /// S = C / C_threshold at the nose is sampled from the scene's 'PerceptionField::smell'.
    Field { kind: FeltKind },
    /// Well-mixed indoor smell, no wind: perceived within range_m.
    MixedIndoor { kind: FeltKind, range_m: f64 },
}

/// A perceivable source (engine side).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub id: PerceptSource,
    pub pos: Pos3,
    pub kind: SourceKind,
    /// Critical size, m.
    pub size_m: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<SoundEmission>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub smell: Option<SmellEmission>,
    /// Luminous intensity, cd (torch, lamp).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub light_cd: Option<f64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub traits: BTreeMap<TraitKey, PropKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub posture: Option<Posture>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub signs: Vec<VisibleSign>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gear: Vec<SpecKey>,
    #[serde(default)]
    pub moving: bool,
    #[serde(default)]
    pub medium: Medium,
    /// 0 = none.
    #[serde(default)]
    pub vibration_m: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub threat_to: Vec<ActorId>,
}

impl Source {
    pub fn person(id: ActorId, pos: Pos3) -> Source {
        Source {
            id: PerceptSource::Actor(id),
            pos,
            kind: SourceKind::Person,
            size_m: DEFAULT_SOURCE_SIZE_M,
            sound: None,
            smell: None,
            light_cd: None,
            traits: BTreeMap::new(),
            posture: None,
            signs: Vec::new(),
            gear: Vec::new(),
            moving: false,
            medium: Medium::Air,
            vibration_m: 0.0,
            threat_to: Vec::new(),
        }
    }
}

impl Record for Source {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.positive("source.size_m", self.size_m);
        e.opt_nonneg("source.light_cd", self.light_cd);
        e.nonneg("source.vibration_m", self.vibration_m);
        if let Some(s) = &self.sound {
            e.finite("source.sound.db_1m", s.db_1m);
        }
        if let Some(SmellEmission::MixedIndoor { range_m, .. }) = &self.smell {
            e.nonneg("source.smell.range_m", *range_m);
        }
        e.finish()
    }
}

/// Sensory capability of an observer this moment (output of senses_of, s08 3.9).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Senses {
    /// Acuity multiplier, 1 = 1 arcmin by day; 0 = blind.
    pub sight: f64,
    /// 10^(-loss/20); 0 = deaf.
    pub hearing: f64,
    /// None = total loss (infinite dB).
    pub hearing_loss_db: Option<f64>,
    pub smell: f64,
    pub touch: f64,
    /// Width of the attended visual cone, degrees.
    pub cone_deg: f64,
    pub asleep: bool,
    pub lux_factor: f64,
    pub near_ok: Option<bool>,
    pub medium: Medium,
    pub stunned: bool,
}

impl Default for Senses {
    fn default() -> Senses {
        Senses { sight: 1.0, hearing: 1.0, hearing_loss_db: Some(0.0), smell: 1.0, touch: 1.0, cone_deg: 180.0, asleep: false, lux_factor: 1.0, near_ok: Some(true), medium: Medium::Air, stunned: false }
    }
}

impl Record for Senses {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.nonneg("senses.sight", self.sight);
        e.share("senses.hearing", self.hearing);
        e.opt_nonneg("senses.hearing_loss_db", self.hearing_loss_db);
        e.nonneg("senses.smell", self.smell);
        e.nonneg("senses.touch", self.touch);
        e.range("senses.cone_deg", self.cone_deg, 0.0, 360.0);
        e.nonneg("senses.lux_factor", self.lux_factor);
        e.finish()
    }
}

/// One perceiving agent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observer {
    pub id: ActorId,
    pub pos: Pos3,
    /// Compass facing (one angle convention, s01 7 B1).
    pub facing: Compass,
    pub senses: Senses,
    pub medium: Medium,
}

key_type!(
    /// Descriptor key of what is perceived at a level ("figure.armed", "voice.child").
    WhatKey, crate::keys::is_dotted);

/// One percept (engine side). 'strength' is the internal margin for attention only, never exported.
/// 'dist_m' and 'place' are internal in the same way: the place filter turns them into a distance band
/// and a neighbouring place, and no viewer is ever shown the metres or the place id.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Percept {
    pub src: PerceptSource,
    pub level: PerceptLevel,
    pub bearing: BearingKey,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub what: Vec<WhatKey>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub traits: Vec<(TraitKey, PropKey)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flags: Vec<PerceptFlag>,
    /// Sight: angular size in thresholds; hearing: SNR dB.
    pub strength: f64,
    /// Metres from the observer to the source when the observer can judge it (sight, touch); None = not
    /// known. Internal, like 'strength'.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dist_m: Option<f64>,
    /// The place the source is in; None = not known. Internal, like 'strength'.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<PlaceId>,
}

impl Percept {
    pub fn channel(&self) -> Channel {
        self.level.channel()
    }
}

impl Record for Percept {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.finite("percept.strength", self.strength);
        e.opt_nonneg("percept.dist_m", self.dist_m);
        e.rule(self.level.is_none(), "percept.level", "a percept at level none");
        e.finish()
    }
}

/// Sort percepts by the only output order (critic C7): channel (derived Ord, s01 order), then source,
/// then level descending.
pub fn sort_percepts(ps: &mut [Percept]) {
    ps.sort_by(|a, b| a.channel().cmp(&b.channel()).then(a.src.cmp(&b.src)).then(b.level.rank().cmp(&a.level.rank())));
}

/// Opaque text of an utterance (the engine reads only its length, language and volume).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SpeechText(pub String);

impl SpeechText {
    /// \[NEW\] Syllable estimate used by speech budgets when no language plugin is present: vowel groups
    /// of the Latin orthography (DECISIONS 7), at least one per word.
    pub fn syllables(&self) -> u32 {
        let mut n = 0u32;
        for w in self.0.split_whitespace() {
            let mut groups = 0u32;
            let mut prev = false;
            for c in w.chars() {
                let v = matches!(c.to_ascii_lowercase(), 'a' | 'e' | 'i' | 'o' | 'u' | 'y');
                if v && !prev {
                    groups += 1;
                }
                prev = v;
            }
            n = n.saturating_add(groups.max(1));
        }
        n
    }
}

/// \[NEW\] Speech timing of one language (s01 8.7): conversational syllable rate and mean word length.
/// Default entry 5.0 syl/s and 2.4 syl/word; across languages the rate spans 4-7 syl/s (Pellegrino F.,
/// Coupe C., Marsico E. (2011) Language 87:539). The word length is \[unverified\].
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpeechRate {
    pub syl_per_s: f64,
    pub word_syl: f64,
}

/// Lowest accepted syllable rate, syl/s (well below the 4 syl/s of the slowest language, for slow speakers).
pub const SPEECH_RATE_MIN: f64 = 1.0;
/// Highest accepted syllable rate, syl/s (above the 7-8 syl/s of the fastest languages, for fast speakers).
pub const SPEECH_RATE_MAX: f64 = 12.0;

impl Default for SpeechRate {
    fn default() -> Self {
        SpeechRate::DEFAULT
    }
}

impl SpeechRate {
    /// The default entry (s01 3.19 body.syl_per_s / body.word_syl).
    pub const DEFAULT: SpeechRate = SpeechRate { syl_per_s: 5.0, word_syl: 2.4 };

    /// Seconds needed to say n syllables.
    pub fn seconds_for_syllables(&self, n: u32) -> f64 {
        f64::from(n) / self.syl_per_s
    }
    /// Seconds needed to say a number of words of mean length.
    pub fn seconds_for_words(&self, words: f64) -> f64 {
        words.max(0.0) * self.word_syl / self.syl_per_s
    }
    /// Seconds needed to say a text (syllables by 'SpeechText::syllables').
    pub fn seconds_for(&self, text: &SpeechText) -> f64 {
        self.seconds_for_syllables(text.syllables())
    }
    /// Whole syllables that fit into a time budget (floor; 0 for a non-positive budget).
    pub fn syllables_in(&self, seconds: f64) -> u32 {
        if !(seconds > 0.0) {
            return 0;
        }
        let n = (seconds * self.syl_per_s + 1e-9).floor();
        if n >= f64::from(u32::MAX) { u32::MAX } else { n as u32 }
    }
    /// Words of mean length that fit into a time budget.
    pub fn words_in(&self, seconds: f64) -> f64 {
        if !(seconds > 0.0) {
            return 0.0;
        }
        seconds * self.syl_per_s / self.word_syl
    }
    /// \[NEW\] The world's cut of a line longer than the speaker's budget (s01 9: the "world" truncation
    /// mode is the physical one): whole leading words whose syllables fit into 'max_syllables'. Returns the
    /// kept text and whether anything was cut. A first word longer than the budget is dropped too (nothing
    /// is said rather than half a word).
    pub fn cut(text: &SpeechText, max_syllables: u32) -> (SpeechText, bool) {
        let mut used = 0u32;
        let mut kept: Vec<&str> = Vec::new();
        let mut cut = false;
        for w in text.0.split_whitespace() {
            let n = SpeechText(w.to_string()).syllables();
            if used.saturating_add(n) > max_syllables {
                cut = true;
                break;
            }
            used += n;
            kept.push(w);
        }
        (SpeechText(kept.join(" ")), cut)
    }
}

impl Record for SpeechRate {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.range("speech_rate.syl_per_s", self.syl_per_s, SPEECH_RATE_MIN, SPEECH_RATE_MAX);
        e.range("speech_rate.word_syl", self.word_syl, 1.0, 10.0);
        e.finish()
    }
}

/// \[NEW\] Speech timing per language (s01 8.7) with a default for languages that have no entry. The
/// names crate fills 'by_lang' from its generated languages; the body crate reads 'rate'.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpeechRates {
    #[serde(default)]
    pub default: SpeechRate,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub by_lang: BTreeMap<LangId, SpeechRate>,
}

impl SpeechRates {
    /// The rate of a language, or the default when the language is unknown or has no entry.
    pub fn rate(&self, lang: Option<LangId>) -> SpeechRate {
        lang.and_then(|l| self.by_lang.get(&l).copied()).unwrap_or(self.default)
    }
}

impl Record for SpeechRates {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.nested(&self.default);
        for r in self.by_lang.values() {
            e.nested(r);
        }
        e.finish()
    }
}

/// A spoken utterance as a physical event of a moment.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Utterance {
    pub speaker: ActorId,
    pub pos: Pos3,
    /// Level at 1 m by volume step (body speech VOICE_DB).
    pub db_1m: f64,
    /// Seconds within the moment; overlap = mutual background noise.
    pub t0: f64,
    pub t1: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<SpeechText>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub act: Option<SpeechAct>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lang: Option<LangId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub to: Vec<ActorId>,
    pub medium: Medium,
    pub volume: Volume,
}

impl Utterance {
    /// Two utterances overlap in time.
    pub fn overlaps(&self, o: &Utterance) -> bool {
        self.t0 < o.t1 && o.t0 < self.t1
    }
}

impl Record for Utterance {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.finite("utterance.db_1m", self.db_1m);
        e.nonneg("utterance.t0", self.t0);
        e.finite("utterance.t1", self.t1);
        e.rule(self.t1 < self.t0, "utterance.t1", "ends before it starts");
        e.rule(self.to.contains(&self.speaker), "utterance.to", "addressed to oneself");
        e.finish()
    }
}

/// Deserialize a present field (null included) as Some(..); an absent field falls to #[serde(default)] = None.
pub(crate) fn de_double_opt<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    <Option<T> as serde::Deserialize>::deserialize(d).map(Some)
}

/// Body inputs to the senses; an absent field = gap (unknown), NOT zero. Canonical scales:
/// pain, arousal, sleep depth, fatigue 0..1; blood alcohol g/L.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SensesBodyView {
    pub bac_g_l: Option<f64>,
    pub pain: Option<f64>,
    pub arousal: Option<f64>,
    pub asleep: Option<bool>,
    pub sleep_depth: Option<f64>,
    pub age_years: Option<f64>,
    pub submerged: Option<bool>,
    pub water_in_ears: Option<bool>,
    pub shock: Option<bool>,
    pub fatigue: Option<f64>,
    pub stunned_db: Option<f64>,
    pub part_functions: Option<SensesPartFunctions>,
    pub blinded: Option<bool>,
    /// Minutes in the dark after bright light; Some(None) = eye fully adapted (JSON null),
    /// None = gap (field absent). Double-option serde keeps the three states apart.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::perception::de_double_opt")]
    pub dark_adapt_min: Option<Option<f64>>,
    pub lux_before: Option<f64>,
}

/// Functions of sense organs 0..1 (eyes both, or left/right: take the best).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SensesPartFunctions {
    pub eyes: Option<f64>,
    pub left_eye: Option<f64>,
    pub right_eye: Option<f64>,
    pub ears: Option<f64>,
    pub head: Option<f64>,
}

impl SensesPartFunctions {
    /// Best eye function: 'eyes' if given, else the better of left and right, a missing eye counting
    /// as 1 (s08 3.9: an injury model reporting only the damaged eye must not blind the person).
    /// None when no eye is reported at all.
    pub fn best_eye(&self) -> Option<f64> {
        self.eyes.or(match (self.left_eye, self.right_eye) {
            (None, None) => None,
            (l, r) => Some(l.unwrap_or(1.0).max(r.unwrap_or(1.0))),
        })
    }
}

impl SensesBodyView {
    /// Blood alcohol in percent (BAC_PERMILLE_PER_PERCENT = 10).
    pub fn bac_pct(&self) -> Option<f64> {
        self.bac_g_l.map(|g| g / 10.0)
    }
}

impl Record for SensesBodyView {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.opt_nonneg("senses_body.bac_g_l", self.bac_g_l);
        e.opt_share("senses_body.pain", self.pain);
        e.opt_share("senses_body.arousal", self.arousal);
        e.opt_share("senses_body.sleep_depth", self.sleep_depth);
        e.opt_nonneg("senses_body.age_years", self.age_years);
        e.opt_share("senses_body.fatigue", self.fatigue);
        e.opt_nonneg("senses_body.stunned_db", self.stunned_db);
        if let Some(Some(m)) = self.dark_adapt_min {
            e.nonneg("senses_body.dark_adapt_min", m);
        }
        e.opt_nonneg("senses_body.lux_before", self.lux_before);
        if let Some(p) = &self.part_functions {
            e.opt_share("senses_body.part_functions.eyes", p.eyes);
            e.opt_share("senses_body.part_functions.left_eye", p.left_eye);
            e.opt_share("senses_body.part_functions.right_eye", p.right_eye);
            e.opt_share("senses_body.part_functions.ears", p.ears);
            e.opt_share("senses_body.part_functions.head", p.head);
        }
        e.finish()
    }
}

scale!(
    /// Guard codes: an exported observation must not contain any of these (s01 3.10; invariants of the
    /// observation API, s01 4.3).
    LeakCode { WorldId => "world_id", EngineNumber => "engine_number", OtherMind => "other_mind", Future => "future", NumberGap => "number_gap", TextUnheard => "text_unheard", UnknownName => "unknown_name", LangKey => "lang_key" });

#[cfg(test)]
mod tests {
    use super::*;
    use crate::validate::{parse, to_json};
    use we_core::error::InvalidReason;
    use we_core::id::PersonId;

    #[test]
    fn env_gap_vs_zero() {
        let a = PerceptionEnv { rain_mm_h: Some(0.0), ..PerceptionEnv::default() };
        assert_ne!(a, PerceptionEnv::default(), "rain 0.0 is measured, None is a gap");
        assert_eq!(parse::<PerceptionEnv>("{}").unwrap().lux, 500.0);
        assert!(!to_json(&PerceptionEnv::default()).unwrap().contains("sound_absorption"), "an unknown absorption is not written");
        let b = PerceptionEnv { sound_absorption_db_m: Some(0.02), ..PerceptionEnv::default() };
        assert_eq!(parse::<PerceptionEnv>(&to_json(&b).unwrap()).unwrap(), b);
        assert!(PerceptionEnv { sound_absorption_db_m: Some(-0.1), ..b }.check().is_err());
    }

    #[test]
    fn percept_order_is_channel_order() {
        let p = |ch: PerceptLevel, id: u64| Percept { src: PerceptSource::Actor(ActorId::Person(PersonId(id))), level: ch, bearing: BearingKey::Ahead, what: vec![], traits: vec![], flags: vec![], strength: 1.0, dist_m: None, place: None };
        let mut v = vec![p(PerceptLevel::Hearing(HearLevel::Voice), 1), p(PerceptLevel::Sight(SightLevel::Figure), 2), p(PerceptLevel::Sight(SightLevel::Face), 2)];
        sort_percepts(&mut v);
        assert_eq!(v[0].level, PerceptLevel::Sight(SightLevel::Face));
        assert_eq!(v[2].channel(), Channel::Hearing);
        let back: Percept = parse(&to_json(&v[0]).unwrap()).unwrap();
        assert_eq!(back, v[0]);
    }

    fn figure_ahead() -> Percept {
        Percept { src: PerceptSource::Actor(ActorId::Person(PersonId(2))), level: PerceptLevel::Sight(SightLevel::Figure), bearing: BearingKey::Ahead, what: vec![], traits: vec![], flags: vec![], strength: 1.0, dist_m: None, place: None }
    }

    #[test]
    fn percept_without_distance_and_place_keeps_its_json() {
        // the text written before the two fields existed
        let old = r#"{"bearing":"ahead","level":{"sight":"figure"},"src":{"actor":{"person":2}},"strength":1.0}"#;
        assert_eq!(to_json(&figure_ahead()).unwrap(), old);
        assert_eq!(parse::<Percept>(old).unwrap(), figure_ahead());
    }

    #[test]
    fn percept_distance_and_place_round_trip() {
        let p = Percept { dist_m: Some(3.25), place: Some(PlaceId(7)), ..figure_ahead() };
        let j = to_json(&p).unwrap();
        assert_eq!(j, r#"{"bearing":"ahead","dist_m":3.25,"level":{"sight":"figure"},"place":7,"src":{"actor":{"person":2}},"strength":1.0}"#);
        assert_eq!(parse::<Percept>(&j).unwrap(), p);
    }

    #[test]
    fn percept_distance_is_finite_and_not_negative() {
        let at = |d: f64| Percept { dist_m: Some(d), ..figure_ahead() };
        assert!(at(0.0).check().is_ok(), "touching: zero metres is a distance, not a gap");
        for (d, why) in [(f64::NAN, InvalidReason::NonFinite), (f64::INFINITY, InvalidReason::NonFinite), (-0.5, InvalidReason::Negative)] {
            assert_eq!(at(d).check(), Err(ContractError::invalid("percept.dist_m", why)), "dist_m {d}");
        }
        assert!(parse::<Percept>(r#"{"bearing":"ahead","dist_m":-0.5,"level":{"sight":"figure"},"src":{"actor":{"person":2}},"strength":1.0}"#).is_err());
    }

    #[test]
    fn utterance_rules() {
        let me = ActorId::Person(PersonId(1));
        let u = Utterance { speaker: me, pos: Pos3::default(), db_1m: 60.0, t0: 0.0, t1: 1.0, text: Some(SpeechText("hello there".into())), act: None, lang: None, to: vec![], medium: Medium::Air, volume: Volume::Normal };
        assert!(u.check().is_ok());
        assert!(Utterance { to: vec![me], ..u.clone() }.check().is_err());
        assert!(u.overlaps(&Utterance { t0: 0.5, t1: 2.0, ..u.clone() }));
        assert!(!u.overlaps(&Utterance { t0: 1.0, t1: 2.0, ..u.clone() }));
        assert_eq!(SpeechText("hello there".into()).syllables(), 4);
        assert_eq!(SpeechText("brr".into()).syllables(), 1);
    }

    #[test]
    fn speech_rate_timing_and_cut() {
        let r = SpeechRate::DEFAULT;
        assert!(r.check().is_ok());
        assert!((r.seconds_for_syllables(10) - 2.0).abs() < 1e-12);
        assert!((r.seconds_for_words(5.0) - 2.4).abs() < 1e-12);
        assert_eq!(r.syllables_in(1.2), 6);
        assert_eq!(r.syllables_in(-1.0), 0);
        assert!((r.words_in(2.4) - 5.0).abs() < 1e-12);
        // one vowel group per word
        let t = SpeechText("go to the cart".into());
        assert!((r.seconds_for(&t) - 0.8).abs() < 1e-12);
        assert_eq!(SpeechRate::cut(&t, 2), (SpeechText("go to".into()), true));
        assert_eq!(SpeechRate::cut(&t, 9), (t.clone(), false));
        assert_eq!(SpeechRate::cut(&SpeechText("banana".into()), 2).0, SpeechText(String::new()));
        assert!(SpeechRate { syl_per_s: 0.0, word_syl: 2.4 }.check().is_err());
        assert!(SpeechRate { syl_per_s: 5.0, word_syl: f64::NAN }.check().is_err());
        let mut rs = SpeechRates::default();
        rs.by_lang.insert(LangId(3), SpeechRate { syl_per_s: 7.0, word_syl: 2.0 });
        assert_eq!(rs.rate(Some(LangId(3))).syl_per_s, 7.0);
        assert_eq!(rs.rate(Some(LangId(4))), SpeechRate::DEFAULT);
        assert_eq!(rs.rate(None), SpeechRate::DEFAULT);
        let back: SpeechRates = parse(&to_json(&rs).unwrap()).unwrap();
        assert_eq!(back, rs);
    }

    #[test]
    fn senses_body_view() {
        let v = SensesBodyView { part_functions: Some(SensesPartFunctions { left_eye: Some(0.2), right_eye: Some(0.7), ..Default::default() }), bac_g_l: Some(0.8), ..Default::default() };
        assert_eq!(v.part_functions.as_ref().unwrap().best_eye(), Some(0.7));
        assert!((v.bac_pct().unwrap() - 0.08).abs() < 1e-12);
        assert!(SensesBodyView { pain: Some(2.0), ..Default::default() }.check().is_err());
        assert!(parse::<SensesBodyView>(r#"{"dark_adapt_min":null}"#).is_ok());
    }

    #[test]
    fn a_bad_part_function_names_the_part() {
        // One bad part at a time, the others in range: a swapped or missing name shows up.
        let ok = SensesPartFunctions { eyes: Some(0.7), left_eye: Some(0.7), right_eye: Some(0.7), ears: Some(0.7), head: Some(0.7) };
        let bad = Some(2.0);
        let cases = [
            (ok.clone(), None),
            (SensesPartFunctions { eyes: bad, ..ok.clone() }, Some("senses_body.part_functions.eyes")),
            (SensesPartFunctions { left_eye: bad, ..ok.clone() }, Some("senses_body.part_functions.left_eye")),
            (SensesPartFunctions { right_eye: bad, ..ok.clone() }, Some("senses_body.part_functions.right_eye")),
            (SensesPartFunctions { ears: bad, ..ok.clone() }, Some("senses_body.part_functions.ears")),
            (SensesPartFunctions { head: bad, ..ok }, Some("senses_body.part_functions.head")),
        ];
        for (parts, want) in cases {
            let errs = SensesBodyView { part_functions: Some(parts), ..Default::default() }.errors();
            let got: Vec<_> = errs.iter().map(|e| e.field()).collect();
            assert_eq!(got, want.map(Some).into_iter().collect::<Vec<_>>());
        }
    }

    #[test]
    fn dark_adapt_round_trips_three_states() {
        for st in [None, Some(None), Some(Some(4.5))] {
            let v = SensesBodyView { dark_adapt_min: st, ..Default::default() };
            let back: SensesBodyView = parse(&to_json(&v).unwrap()).unwrap();
            assert_eq!(back, v, "state {st:?}");
        }
        assert_eq!(parse::<SensesBodyView>("{}").unwrap().dark_adapt_min, None);
        assert_eq!(parse::<SensesBodyView>(r#"{"dark_adapt_min":null}"#).unwrap().dark_adapt_min, Some(None));
    }
}
