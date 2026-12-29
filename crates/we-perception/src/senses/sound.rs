//! Hearing physics (s08 3.11: sound.py, core._hearing): spreading and air absorption, energy sums,
//! background and masking, SNR thresholds, the water surface, ranges, sound and background tables.

use serde::{Deserialize, Serialize};
use we_contracts::perception::{BgSound, Pos3};
use we_contracts::scales::{HearLevel, Medium, SoundKind, Volume};
use we_core::math;
use we_core::units::ZERO_CELSIUS_K;

/// Silence, dB.
pub const SILENCE: f64 = -100.0;
/// Default ambient level, dB(A) (physics default).
pub const AMBIENT_DEFAULT_DB: f64 = 30.0;
/// Speech audiometer 0 dB HL (ANSI S3.6).
pub const HEAR_THRESHOLD_DB: f64 = 20.0;
/// 50 % words in sentences (Miller, Heise & Lichten 1951, J Exp Psychol 41:329; Plomp & Mimpen 1979).
pub const SNR_WORDS_DB: f64 = -2.0;
/// Physics detection threshold.
pub const SNR_VOICE_DB: f64 = -6.0;
/// \[REG\]
pub const SNR_NOISE_DB: f64 = -12.0;
/// Air absorption of the reference air, dB per m (ISO 9613-1, ~1 kHz, 20 C, 70 % RH, 1.01325 bar: 5 dB/km). It stands
/// in, as a gap, where the air of the place is unknown; a known one goes through `air_absorption_db_m`.
pub const AIR_ABSORPTION_DB_M: f64 = 0.005;
/// Loss across the water surface, dB (Urick).
pub const WATER_SURFACE_LOSS_DB: f64 = 30.0;
/// Weapon clash at 1 m, dB(A) \[unverified\].
pub const WEAPON_CLASH_DB: f64 = 100.0;
/// Fist reach when a fighter has no weapon reach, m \[unverified\].
pub const FIST_REACH_M: f64 = 0.7;

/// Voice level at 1 m by volume (body/speech VOICE_DB, the single table; bug B9 drops the fallback).
pub fn voice_db(v: Volume) -> f64 {
    match v {
        Volume::Whisper => 35.0,
        Volume::Undertone => 52.0,
        Volume::Normal => 60.0,
        Volume::Loud => 72.0,
        Volume::Shout => 85.0,
    }
}

/// Named sounds with their dB(A) at 1 m (SOUND_DB_1M, all \[unverified\]).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoundEvent {
    Footsteps,
    FootstepsQuiet,
    Running,
    RunningInWater,
    WeaponClash,
    BodyFall,
    Horn,
    Whistle,
    Drum,
    Breathing,
    Splash,
    /// ISO 9921 shout.
    PainScream,
    Horse,
    Bird,
}

impl SoundEvent {
    pub fn db_1m(self) -> f64 {
        match self {
            SoundEvent::Footsteps => 55.0,
            SoundEvent::FootstepsQuiet => 40.0,
            SoundEvent::Running => 65.0,
            SoundEvent::RunningInWater => 70.0,
            SoundEvent::WeaponClash => WEAPON_CLASH_DB,
            SoundEvent::BodyFall => 75.0,
            SoundEvent::Horn => 105.0,
            SoundEvent::Whistle => 100.0,
            SoundEvent::Drum => 105.0,
            SoundEvent::Breathing => 25.0,
            SoundEvent::Splash => 60.0,
            SoundEvent::PainScream => 84.0,
            SoundEvent::Horse => 65.0,
            SoundEvent::Bird => 70.0,
        }
    }
    /// The kind an observer can tell apart.
    pub fn kind(self) -> SoundKind {
        match self {
            SoundEvent::Footsteps | SoundEvent::FootstepsQuiet | SoundEvent::Running => {
                SoundKind::Footsteps
            }
            SoundEvent::RunningInWater | SoundEvent::Splash => SoundKind::Water,
            SoundEvent::WeaponClash => SoundKind::Struggle,
            SoundEvent::BodyFall => SoundKind::Crash,
            SoundEvent::Horn | SoundEvent::Whistle | SoundEvent::Drum => SoundKind::Bell,
            SoundEvent::Breathing => SoundKind::Other,
            SoundEvent::PainScream => SoundKind::Cry,
            SoundEvent::Horse | SoundEvent::Bird => SoundKind::Animal,
        }
    }
}

/// Diffuse backgrounds at the listener, dB(A) (BG_DB; all but the first two \[unverified\]).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BgKind {
    /// WHO Night Noise Guidelines 2009.
    NightQuiet,
    Quiet,
    LightRain,
    Rain,
    Downpour,
    /// Beaufort 2-3.
    LightWind,
    /// Beaufort 4-5.
    Wind,
    /// Beaufort 6-8.
    StrongWind,
    /// \[NEW\] Beaufort 9+ \[unverified\].
    Gale,
    River,
    Surf,
    Crowd,
    Street,
    Indoors,
}

impl BgKind {
    pub fn db(self) -> f64 {
        match self {
            BgKind::NightQuiet => 25.0,
            BgKind::Quiet => 30.0,
            BgKind::LightRain => 45.0,
            BgKind::Rain => 55.0,
            BgKind::Downpour => 70.0,
            BgKind::LightWind => 35.0,
            BgKind::Wind => 50.0,
            BgKind::StrongWind => 65.0,
            BgKind::Gale => 75.0,
            BgKind::River => 60.0,
            BgKind::Surf => 75.0,
            BgKind::Crowd => 65.0,
            BgKind::Street => 60.0,
            BgKind::Indoors => 35.0,
        }
    }
    pub fn kind(self) -> SoundKind {
        match self {
            BgKind::LightRain | BgKind::Rain | BgKind::Downpour => SoundKind::Rain,
            BgKind::LightWind | BgKind::Wind | BgKind::StrongWind | BgKind::Gale => SoundKind::Wind,
            BgKind::River | BgKind::Surf => SoundKind::Water,
            _ => SoundKind::Other,
        }
    }
    /// A diffuse background record.
    pub fn diffuse(self) -> BgSound {
        BgSound::Diffuse {
            kind: self.kind(),
            db: self.db(),
        }
    }
}

/// \[NEW\] (s08 8.7) Rain noise band: < 2.5 mm/h light rain, < 7.6 rain, else downpour.
pub fn rain_bg(rain_mm_h: f64) -> Option<BgKind> {
    if !(rain_mm_h > 0.0) {
        None
    } else if rain_mm_h < 2.5 {
        Some(BgKind::LightRain)
    } else if rain_mm_h < 7.6 {
        Some(BgKind::Rain)
    } else {
        Some(BgKind::Downpour)
    }
}

/// \[NEW\] (s08 8.7) Wind noise by Beaufort band of the wind speed (m/s).
pub fn wind_bg(wind_ms: f64) -> Option<BgKind> {
    if !(wind_ms >= 1.6) {
        None
    } else if wind_ms < 5.5 {
        Some(BgKind::LightWind)
    } else if wind_ms < 10.8 {
        Some(BgKind::Wind)
    } else if wind_ms < 20.8 {
        Some(BgKind::StrongWind)
    } else {
        Some(BgKind::Gale)
    }
}

/// Absorption of sound in air, dB per m (ISO 9613-1; laws/library.json sound.air_absorption): 'rh' is 0..1. The
/// relaxation terms of N2 and O2 are those of the standard air composition. 0 without air: no sound goes through, and
/// the caller has nothing to attenuate.
pub fn air_absorption_db_m(freq_hz: f64, air_c: f64, rh: f64, pressure_bar: f64) -> f64 {
    const T0_K: f64 = 293.15;
    const T_TRIPLE_K: f64 = 273.16;
    const P0_BAR: f64 = 1.01325;
    let t = air_c + ZERO_CELSIUS_K;
    if !(t > 0.0 && pressure_bar > 0.0 && freq_hz > 0.0) {
        return 0.0;
    }
    let (p, tr) = (pressure_bar / P0_BAR, t / T0_K);
    // molar concentration of water vapour, %
    let h = 100.0
        * rh.clamp(0.0, 1.0)
        * math::powf(10.0, -6.8346 * math::powf(T_TRIPLE_K / t, 1.261) + 4.6151)
        / p;
    let fr_o = p * (24.0 + 4.04e4 * h * (0.02 + h) / (0.391 + h));
    let fr_n = p
        * math::powf(tr, -0.5)
        * (9.0 + 280.0 * h * math::exp(-4.170 * (math::powf(tr, -1.0 / 3.0) - 1.0)));
    let f2 = freq_hz * freq_hz;
    let relax = 0.01275 * math::exp(-2239.1 / t) / (fr_o + f2 / fr_o)
        + 0.1068 * math::exp(-3352.0 / t) / (fr_n + f2 / fr_n);
    8.686 * f2 * (1.84e-11 / p * math::sqrt(tr) + math::powf(tr, -2.5) * relax)
}

/// Level at a distance: spherical spreading, absorption by the air of the place and path losses.
pub fn level_at(db_1m: f64, d: f64, losses: f64, absorption_db_m: f64) -> f64 {
    if !db_1m.is_finite() {
        return SILENCE;
    }
    db_1m - 20.0 * math::log10(d.max(0.01)) - absorption_db_m * (d - 1.0).max(0.0) - losses.max(0.0)
}

/// Energy sum of levels above silence; empty -> silence.
pub fn energy_sum(levels: &[f64]) -> f64 {
    let s: f64 = math::sum_neumaier(
        levels
            .iter()
            .filter(|l| **l > SILENCE && l.is_finite())
            .map(|l| math::powf(10.0, l / 10.0)),
    );
    if s > 0.0 {
        10.0 * math::log10(s)
    } else {
        SILENCE
    }
}

/// Background level at a position: the ambient floor plus every background source (point sources
/// attenuated by distance and their path loss `loss(pos_of_source)`).
pub fn background_db(
    bg: &[BgSound],
    at: Pos3,
    floor: Option<f64>,
    loss: &dyn Fn(Pos3) -> f64,
    absorption_db_m: f64,
) -> f64 {
    let mut levels = vec![floor.unwrap_or(AMBIENT_DEFAULT_DB)];
    for b in bg {
        match b {
            BgSound::Diffuse { db, .. } => levels.push(*db),
            BgSound::Point { db_1m, pos, .. } => {
                levels.push(level_at(*db_1m, at.dist(*pos), loss(*pos), absorption_db_m))
            }
        }
    }
    energy_sum(&levels)
}

/// The way of a voice to one ear.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct VoicePath {
    pub dist_m: f64,
    /// Walls and water surfaces, dB.
    pub losses_db: f64,
    pub background_db: f64,
    pub absorption_db_m: f64,
    pub hearing_loss_db: f64,
}

/// The one hearing rule of speech, in a scene and outside: the level at the ear, dB, and what it is heard as.
pub fn voice_at_ear(volume: Volume, p: &VoicePath) -> (f64, HearLevel) {
    let sig = level_at(voice_db(volume), p.dist_m, p.losses_db, p.absorption_db_m);
    (
        sig,
        hear_level(sig, p.background_db, p.hearing_loss_db, true),
    )
}

/// The effective floor: background or the elevated hearing threshold.
pub fn floor_db(bg: f64, loss: f64) -> f64 {
    bg.max(HEAR_THRESHOLD_DB + loss.max(0.0))
}

/// Signal-to-noise ratio.
pub fn snr(sig: f64, bg: f64, loss: f64) -> f64 {
    sig - floor_db(bg, loss)
}

/// s08 3.11 `hear_level`.
pub fn hear_level(sig: f64, bg: f64, loss: f64, speech: bool) -> HearLevel {
    let s = snr(sig, bg, loss);
    if speech && s >= SNR_WORDS_DB {
        HearLevel::Words
    } else if s >= SNR_VOICE_DB {
        if speech {
            HearLevel::Voice
        } else {
            HearLevel::Noise
        }
    } else if s >= SNR_NOISE_DB {
        HearLevel::Noise
    } else {
        HearLevel::None
    }
}

/// A non-speech sound is recognised by its kind.
pub fn identified(sig: f64, bg: f64, loss: f64) -> bool {
    snr(sig, bg, loss) >= SNR_VOICE_DB
}

/// Level that gives a normal ear the same SNR.
pub fn heard_as_db(sig: f64, bg: f64, loss: f64) -> f64 {
    sig - (floor_db(bg, loss) - floor_db(bg, 0.0))
}

/// 30 dB when exactly one of the two media is water, applied once per path.
pub fn medium_loss(a: Medium, b: Medium) -> f64 {
    if (a == Medium::Water) != (b == Medium::Water) {
        WATER_SURFACE_LOSS_DB
    } else {
        0.0
    }
}

/// Largest distance at which a source of `db_1m` is heard at `need` (doubling then 40 bisections).
/// Bg 30, reference air: normal voice 60 dB -> words to 38.95 m, voice to 60.96 m; 78 dB -> words to 270.7 m.
pub fn max_range(
    db_1m: f64,
    bg: f64,
    need: HearLevel,
    loss: f64,
    losses: f64,
    speech: bool,
    absorption_db_m: f64,
) -> f64 {
    let reached = |d: f64| {
        hear_level(
            level_at(db_1m, d, losses, absorption_db_m),
            bg,
            loss,
            speech,
        ) >= need
    };
    if !reached(1.0) {
        return 0.0;
    }
    let mut hi = 2.0;
    while reached(hi) && hi < 1.0e6 {
        hi *= 2.0;
    }
    if reached(hi) {
        return hi;
    }
    let mut lo = hi / 2.0;
    for _ in 0..40 {
        let mid = 0.5 * (lo + hi);
        if reached(mid) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo
}

/// One engaged pair of fighters for the battle background.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EngagedPair {
    pub a: Pos3,
    pub b: Pos3,
    /// Weapon reach of each, m (None = fist reach).
    pub reach_a: Option<f64>,
    pub reach_b: Option<f64>,
}

/// Battle background (glue link_perception.battle_bg): every engaged pair within the reach of either is
/// a weapon clash (100 dB at 1 m) at the pair midpoint.
pub fn battle_bg(pairs: &[EngagedPair]) -> Vec<BgSound> {
    pairs
        .iter()
        .filter(|p| {
            p.a.dist(p.b)
                <= p.reach_a
                    .unwrap_or(FIST_REACH_M)
                    .max(p.reach_b.unwrap_or(FIST_REACH_M))
        })
        .map(|p| BgSound::Point {
            kind: SoundKind::Struggle,
            db_1m: WEAPON_CLASH_DB,
            pos: Pos3::new(
                0.5 * (p.a.x + p.b.x),
                0.5 * (p.a.y + p.b.y),
                0.5 * (p.a.z + p.b.z),
            ),
        })
        .collect()
}
