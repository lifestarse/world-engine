//! Immersion and drowning (s06 3.10, water.py) and chest-compression asphyxia (s06 3.11, asphyxia.py).
//! 1-second ticks while in water; a fractional remainder is carried, never dropped (fixes 7.4).

use crate::params::BodyParams;
use crate::thermal::cold_shock;
use crate::types::{
    AirwayState, BodyEventKind, Cause, DeathCause, HeadPos, LocCause, Posture, Sink, Vitals,
};
use crate::util::interp;
use serde::{Deserialize, Serialize};
use we_checks::{DiceSource, RollKey};
use we_core::id::ActorId;

/// Mouth height by posture, share of standing height (Drillis & Contini 1966).
pub fn mouth_share(p: Posture) -> f64 {
    match p {
        Posture::Stand => 0.90,
        Posture::Kneel => 0.90 - 0.285,
        Posture::Sit => 0.52 - (1.0 - 0.90),
        _ => 0.42,
    }
}
pub const HEAD_DEPTH: f64 = 0.11;
pub const HEAD_TOP_ABOVE_MOUTH: f64 = 0.10;
/// Breath-hold, s: rest (untrained 30-90), trained (owner), cold (Tipton 1995, Hayward 1984), minimum.
pub const APNEA_REST: f64 = 60.0;
pub const APNEA_TRAINED_ADD: f64 = 90.0;
pub const APNEA_COLD: f64 = 15.0;
pub const APNEA_MIN: f64 = 5.0;
/// Instinctive drowning response, s (Pia 1974).
pub const IDR_S: f64 = 40.0;
/// Owner timings.
pub const MOUTH_IN_UNDER_PCT: u32 = 50;
pub const LOC_AFTER_BREAK_S: f64 = 60.0;
pub const ARREST_AFTER_LOC_S: f64 = 120.0;
pub const WAKE_AFTER_BREATH_S: f64 = 60.0;
/// Cold-water survival stretch (Tipton & Golden 2011, Resuscitation 82:819).
pub const COLD_WATER_C: f64 = 6.0;
pub const COLD_STRETCH: f64 = 3.0;
pub const HOPELESS_S: f64 = 1500.0;
/// Poor outcome by submersion minutes (Szpilman, Bierens, Handley, Orlowski, NEJM 2012).
pub const POOR_BY_MIN: [(f64, f64); 3] = [(5.0, 10.0), (10.0, 56.0), (25.0, 88.0)];
/// Death % by grade (Szpilman 1997, Chest 112:660).
pub const GRADE_DEATH_PCT: [f64; 7] = [0.0, 0.0, 0.6, 5.2, 19.4, 44.0, 93.0];
/// Freeboard by skill (owner); a float aid adds 0.10 m.
pub const FREEBOARD: [(f64, f64); 3] = [(0.0, 0.0), (10.0, 0.05), (100.0, 0.2)];
pub const FLOAT_FREEBOARD: f64 = 0.10;
/// Chest compression (owner; Fruin 1993) [unverified]: see BodyConfig crush_loc_s / crush_death_s.
pub const CRUSH_REPAY_PER_S: f64 = 30.0 / 60.0;

fn deep(conscious: bool, skill: f64, wave: f64, buoyant: bool) -> HeadPos {
    if !conscious {
        return if buoyant {
            HeadPos::Above
        } else {
            HeadPos::Under
        };
    }
    if skill < 10.0 && !buoyant {
        return HeadPos::MouthIn;
    }
    let board = interp(&FREEBOARD, skill) + if buoyant { FLOAT_FREEBOARD } else { 0.0 };
    if wave / 2.0 > board {
        HeadPos::MouthIn
    } else {
        HeadPos::Above
    }
}

/// head_position(depth, cm, posture, conscious, skill, wave, flow, buoyant, g): a current of 'flow' piles up
/// flow^2 / 2g against the body.
#[allow(clippy::too_many_arguments)]
pub fn head_position(
    depth: f64,
    cm: f64,
    posture: Posture,
    conscious: bool,
    skill: f64,
    wave: f64,
    flow: f64,
    buoyant: bool,
    g: f64,
) -> HeadPos {
    if depth <= 0.0 {
        return HeadPos::Above;
    }
    let h = cm / 100.0;
    let level = depth + wave / 2.0 + flow * flow / (2.0 * g);
    let lie_unconscious = |level: f64| -> HeadPos {
        if buoyant && level > HEAD_DEPTH * h {
            HeadPos::Above
        } else if level > HEAD_DEPTH / 2.0 * h {
            HeadPos::Under
        } else {
            HeadPos::Above
        }
    };
    match posture {
        Posture::LieDown => {
            if conscious {
                if level <= 0.42 * h {
                    HeadPos::Above
                } else {
                    deep(conscious, skill, wave, buoyant)
                }
            } else {
                lie_unconscious(level)
            }
        }
        Posture::LieUp => {
            if conscious {
                if level <= 0.42 * h {
                    HeadPos::Above
                } else {
                    deep(conscious, skill, wave, buoyant)
                }
            } else if level <= 0.099 * h || buoyant {
                HeadPos::Above
            } else {
                HeadPos::Under
            }
        }
        Posture::Swim => deep(conscious, skill, wave, buoyant),
        Posture::Stand | Posture::Kneel | Posture::Sit => {
            if !conscious {
                return lie_unconscious(level);
            }
            if level <= mouth_share(posture) * h || (posture != Posture::Stand && level <= 0.90 * h)
            {
                HeadPos::Above
            } else if level <= 0.95 * h {
                HeadPos::MouthIn
            } else {
                deep(conscious, skill, wave, buoyant)
            }
        }
    }
}

/// apnea_s(met, cold_shock, trained) = max(5, min(base, 15 + (base - 15)(1 - cs))), base = (60 + 90 trained)/max(1, met).
pub fn apnea_s(met: f64, cold_shock_level: f64, trained: f64) -> f64 {
    let base = (APNEA_REST + APNEA_TRAINED_ADD * trained.clamp(0.0, 1.0)) / met.max(1.0);
    (base.min(APNEA_COLD + (base - APNEA_COLD) * (1.0 - cold_shock_level.clamp(0.0, 1.0))))
        .max(APNEA_MIN)
}

/// grade_of(under_s, breath_limit).
pub fn grade_of(under_s: f64, breath_limit: f64) -> u8 {
    let after = under_s - breath_limit;
    if after <= 0.0 {
        0
    } else if after <= 10.0 {
        1
    } else if after <= 30.0 {
        2
    } else if after <= 60.0 {
        3
    } else if after <= 180.0 {
        5
    } else {
        6
    }
}

/// Poor-outcome percent of a submersion (cold water stretches time by 3).
pub fn poor_pct(under_s: f64, water_c: Option<f64>) -> f64 {
    let mut m = under_s / 60.0;
    if water_c.is_some_and(|t| t < COLD_WATER_C) {
        m /= COLD_STRETCH;
    }
    POOR_BY_MIN
        .iter()
        .find(|(lim, _)| m <= *lim)
        .map_or(100.0, |(_, p)| *p)
}

/// After-drowning sequelae by grade (owner AFTER_MODS): (seconds, speech, endurance, strength, cognition).
pub fn after_mods(grade: u8) -> Option<(f64, f64, f64, f64, f64)> {
    match grade {
        1 => Some((600.0, 0.8, 1.0, 1.0, 1.0)),
        2 => Some((6.0 * 3600.0, 0.7, 0.8, 0.9, 1.0)),
        3 => Some((12.0 * 3600.0, 0.6, 0.6, 0.8, 1.0)),
        5 => Some((24.0 * 3600.0, 0.5, 0.4, 0.6, 0.8)),
        6 => Some((72.0 * 3600.0, 0.4, 0.3, 0.5, 0.6)),
        _ => None,
    }
}

/// Outcome of a resuscitation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Resuscitation {
    pub alive: bool,
    pub grade: u8,
    pub death_pct: f64,
}

/// resuscitate(under_s, water_c, breath_limit): pct from POOR_BY_MIN for grade 6, else GRADE_DEATH_PCT;
/// alive = pct <= 0 || (pct < 100 && roll > pct).
pub fn resuscitate(
    under_s: f64,
    water_c: Option<f64>,
    breath_limit: f64,
    dice: &DiceSource,
    key: &RollKey,
) -> Resuscitation {
    let grade = grade_of(under_s, breath_limit);
    let pct = if grade == 6 {
        poor_pct(under_s, water_c)
    } else {
        GRADE_DEATH_PCT[usize::from(grade)]
    };
    let alive = pct <= 0.0
        || (pct < 100.0
            && f64::from(dice.d100(&key.sub(("resuscitate", (under_s * 1000.0) as i64)))) > pct);
    Resuscitation {
        alive,
        grade,
        death_pct: pct,
    }
}

/// Immersion block of the acute state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Immersion {
    pub in_water: bool,
    pub head: HeadPos,
    pub under_s: f64,
    pub immersed_s: f64,
    pub held_s: f64,
    pub airway: AirwayState,
    pub aspirated: bool,
    /// Cardiac arrest in water (still rescuable).
    pub arrest: bool,
    pub since_break_s: f64,
    pub break_at: Option<f64>,
    pub struggle_s: f64,
    pub hypoxic_s: f64,
    pub shock_told: bool,
    pub water_c: Option<f64>,
    /// Fraction of a second not yet ticked.
    pub carry_s: f64,
    /// Held up by another this step (hold_in_water, valid for one step).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_by: Option<ActorId>,
    /// Kept under by a dive or a shove (`BodyAction::head_under`) and still holding his breath.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub diving: bool,
}

impl Default for Immersion {
    fn default() -> Self {
        Immersion {
            in_water: false,
            head: HeadPos::Above,
            under_s: 0.0,
            immersed_s: 0.0,
            held_s: 0.0,
            airway: AirwayState::Normal,
            aspirated: false,
            arrest: false,
            since_break_s: 0.0,
            break_at: None,
            struggle_s: 0.0,
            hypoxic_s: 0.0,
            shock_told: false,
            water_c: None,
            carry_s: 0.0,
            held_by: None,
            diving: false,
        }
    }
}

/// Inputs of one immersion tick.
#[derive(Clone, Debug, PartialEq)]
pub struct WaterIn {
    pub posture: Posture,
    pub depth_m: Option<f64>,
    pub wave_m: f64,
    pub flow_ms: f64,
    pub cm: f64,
    pub skill: f64,
    pub buoyant: bool,
    pub met: f64,
    pub trained: f64,
    pub hand_exposure: f64,
    pub w_frac: f64,
    pub water_c: Option<f64>,
    /// \[NEW\] How much warmer than a human the species lives, C (0 = human): water shocks it as water colder by this
    /// shocks a human.
    pub shift_c: f64,
    /// Gravity of the place, m/s2.
    pub g_ms2: f64,
    /// The blood loss alone keeps the body unconscious.
    pub blood_down: bool,
}

impl Immersion {
    /// Entering water: reset counters.
    pub fn enter(&mut self, water_c: Option<f64>) {
        *self = Immersion {
            in_water: true,
            water_c,
            carry_s: 0.0,
            ..Immersion::default()
        };
    }
    /// Leaving water alive: airway clears to Coughing if aspirated; counters reset.
    pub fn leave(&mut self, vit: &Vitals, sink: &mut Sink<'_>, at_s: f64, cause: Cause) {
        if !self.in_water {
            return;
        }
        let aspirated = self.aspirated;
        let arrest = self.arrest;
        *self = Immersion::default();
        self.arrest = arrest && !vit.alive;
        if vit.alive {
            self.airway = if aspirated {
                AirwayState::Coughing
            } else {
                AirwayState::Normal
            };
        } else {
            self.airway = AirwayState::None;
        }
        sink.push(BodyEventKind::OutOfWater, Some(cause), at_s);
    }

    /// One 1-second immersion tick ending at body time 'at_s'.
    pub fn tick(
        &mut self,
        vit: &mut Vitals,
        inp: &WaterIn,
        dice: &DiceSource,
        key: &RollKey,
        at_s: f64,
        sink: &mut Sink<'_>,
    ) {
        self.immersed_s += 1.0;
        if self.arrest {
            if self.head == HeadPos::Under || !inp.buoyant {
                self.under_s += 1.0;
            }
            let k = if self.water_c.is_some_and(|t| t < COLD_WATER_C) {
                1.0 / COLD_STRETCH
            } else {
                1.0
            };
            if self.under_s * k > HOPELESS_S && !vit.death_reported {
                vit.die(DeathCause::Drowning, sink, at_s);
            }
            return;
        }
        let conscious = vit.conscious();
        let mut head = match inp.depth_m {
            Some(d) => head_position(
                d,
                inp.cm,
                inp.posture,
                conscious,
                inp.skill,
                inp.wave_m,
                inp.flow_ms,
                inp.buoyant,
                inp.g_ms2,
            ),
            None if inp.posture == Posture::Swim => head_position(
                10.0,
                inp.cm,
                inp.posture,
                conscious,
                inp.skill,
                inp.wave_m,
                inp.flow_ms,
                inp.buoyant,
                inp.g_ms2,
            ),
            None => self.head,
        };
        if conscious && head == HeadPos::MouthIn && inp.skill < 10.0 && !inp.buoyant {
            self.struggle_s += 1.0;
            if self.struggle_s > IDR_S {
                head = HeadPos::Under;
            }
        }
        if conscious
            && head == HeadPos::Above
            && inp.posture == Posture::Swim
            && (inp.hand_exposure >= 1.0 || inp.w_frac <= 0.0)
            && !inp.buoyant
        {
            head = HeadPos::MouthIn;
        }
        let cs = cold_shock(true, self.water_c.map(|w| w - inp.shift_c), self.immersed_s);
        // A dive or a shove under lasts while the breath does: he comes up by himself before its limit and stays
        // up until the next one.
        self.diving = self.diving
            && conscious
            && !self.aspirated
            && self.held_by.is_none()
            && self.held_s + 1.0 <= apnea_s(inp.met, cs.level, inp.trained);
        if self.diving {
            head = HeadPos::Under;
        }
        self.head = head;
        let mouth_wet = head == HeadPos::MouthIn
            && dice.roll(&key.sub(("water", "mouth", (at_s * 1000.0) as i64)), 100)
                <= MOUTH_IN_UNDER_PCT;
        let wet_breath = head == HeadPos::Under || mouth_wet;
        let was_unconscious = vit.unconscious();
        if wet_breath {
            self.under_s += 1.0;
            self.held_s += 1.0;
            self.airway = AirwayState::Held;
            let limit = if conscious {
                apnea_s(inp.met, cs.level, inp.trained)
            } else {
                0.0
            };
            let forced = (cs.gasp && self.held_s <= 1.0) || self.held_s > limit;
            if forced && !self.aspirated {
                self.aspirated = true;
                self.break_at = Some(self.under_s);
                if cs.gasp {
                    sink.push(BodyEventKind::Gasp, Some(Cause::ColdShock), at_s);
                }
                sink.push(
                    BodyEventKind::Aspirate,
                    Some(if cs.gasp {
                        Cause::ColdShock
                    } else {
                        Cause::BreathLimit
                    }),
                    at_s,
                );
            }
            if self.aspirated {
                self.airway = AirwayState::Choking;
                self.since_break_s += 1.0;
                if vit.conscious() && self.since_break_s > LOC_AFTER_BREAK_S {
                    vit.faint(LocCause::Drowning, sink, at_s);
                }
            }
            if vit.loc_cause == Some(LocCause::Drowning)
                || (was_unconscious && head == HeadPos::Under)
            {
                self.hypoxic_s += 1.0;
                if self.hypoxic_s > ARREST_AFTER_LOC_S {
                    self.arrest = true;
                    vit.alive = false;
                    vit.death_cause = Some(DeathCause::Drowning);
                    self.airway = AirwayState::None;
                    sink.push(BodyEventKind::Drowned, Some(Cause::Drowning), at_s);
                }
            }
        } else {
            if cs.gasp {
                self.airway = AirwayState::Gasping;
                if !self.shock_told {
                    self.shock_told = true;
                    sink.push(BodyEventKind::ColdShock, Some(Cause::ColdShock), at_s);
                }
            } else {
                self.airway = if self.aspirated {
                    AirwayState::Coughing
                } else {
                    AirwayState::Normal
                };
            }
            self.held_s = 0.0;
            if vit.loc_cause == Some(LocCause::Drowning) && vit.alive {
                vit.breathing_s += 1.0;
                if vit.breathing_s >= WAKE_AFTER_BREATH_S {
                    vit.end_faint(inp.blood_down, Cause::Breathing, sink, at_s);
                    self.hypoxic_s = 0.0;
                }
            }
        }
        if vit.unconscious() && vit.alive {
            vit.unconscious_s += 1.0;
        }
    }
}

/// Chest compression state (s06 3.11).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Asphyxia {
    /// (ventilation 0..1, seconds left) while compressed.
    pub crush: Option<(f64, f64)>,
    /// Hypoxia debt, s.
    pub hypoxia_s: f64,
}

impl Asphyxia {
    /// compress_chest(vent, seconds): keeps the worst vent and the longest duration.
    pub fn compress(&mut self, vent: f64, seconds: f64) {
        let v = vent.clamp(0.0, 1.0);
        let s = seconds.max(0.0);
        self.crush = Some(match self.crush {
            Some((v0, s0)) => (v0.min(v), s0.max(s)),
            None => (v, s),
        });
    }
    /// One step; returns the airway to show on land (None = leave unchanged). A compressed body whose debt has
    /// reached the faint line does not stay conscious, also when another faint ended meanwhile. `blood_down`:
    /// the blood loss alone keeps the body unconscious, so a repaid debt does not wake it. `thin` = the share of the
    /// breath that is lost because the air holds too little oxygen (`thin_air`); the larger loss counts.
    #[allow(clippy::too_many_arguments)]
    pub fn step(
        &mut self,
        vit: &mut Vitals,
        dt: f64,
        at0: f64,
        blood_down: bool,
        thin: f64,
        p: &BodyParams,
        sink: &mut Sink<'_>,
    ) -> Option<AirwayState> {
        // In thin air the breath that is left repays the debt as good air does, so only a loss that outruns it adds up.
        let drift = thin - CRUSH_REPAY_PER_S * (1.0 - thin);
        if self.crush.is_none() && self.hypoxia_s <= 0.0 && drift <= 0.0 {
            return None;
        }
        let (vent, left) = self.crush.unwrap_or((1.0, 0.0));
        let on = dt.min(left);
        let was = self.hypoxia_s;
        self.owe((1.0 - vent).max(thin), on, at0, vit, p, sink);
        let off = dt - on;
        if off > 0.0 && vit.alive {
            if drift > 0.0 {
                self.owe(drift, off, at0 + on, vit, p, sink);
            } else if drift < 0.0 {
                let was = self.hypoxia_s;
                self.hypoxia_s = (self.hypoxia_s + off * drift).max(0.0);
                if was > 0.0 && self.hypoxia_s <= 0.0 && vit.loc_cause == Some(LocCause::Asphyxia) {
                    vit.end_faint(blood_down, Cause::Breathing, sink, at0 + on - was / drift);
                }
            }
        }
        let left = left - on;
        self.crush = if left > 0.0 { Some((vent, left)) } else { None };
        if self.crush.is_none() && self.hypoxia_s <= 0.0 && was <= 0.0 && on <= 0.0 {
            return None;
        }
        Some(if self.crush.is_some() {
            AirwayState::Choking
        } else if self.hypoxia_s > 0.0 {
            AirwayState::Gasping
        } else {
            AirwayState::Normal
        })
    }

    /// The debt grows by `rate` a second for `on` seconds: the faint and the death come at their own instants.
    fn owe(
        &mut self,
        rate: f64,
        on: f64,
        at0: f64,
        vit: &mut Vitals,
        p: &BodyParams,
        sink: &mut Sink<'_>,
    ) {
        let before = self.hypoxia_s;
        self.hypoxia_s += rate * on;
        let loc = p.cfg.crush_loc_s;
        let death = p.cfg.crush_death_s;
        // the debt grew in this step, so the rate is not 0
        if self.hypoxia_s > before {
            if self.hypoxia_s >= loc && vit.conscious() {
                vit.faint(
                    LocCause::Asphyxia,
                    sink,
                    at0 + ((loc - before) / rate).max(0.0),
                );
            }
            if before < death && self.hypoxia_s >= death {
                vit.die(DeathCause::Asphyxia, sink, at0 + (death - before) / rate);
            }
        }
    }
}

/// Share of the oxygen of the home air under which a breath begins to fall short, and over how much less it is worth
/// nothing \[unverified\].
const THIN_FROM: f64 = 0.5;
const THIN_OVER: f64 = 0.3;

/// Share of the breath that is lost in air with so little oxygen. 0 where either pressure is not known.
pub fn thin_air(o2_hpa: Option<f64>, o2_home_hpa: Option<f64>) -> f64 {
    match (o2_hpa, o2_home_hpa) {
        (Some(o2), Some(home)) if home > 0.0 => {
            ((THIN_FROM - o2 / home) / THIN_OVER).clamp(0.0, 1.0)
        }
        _ => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::BodyEvent;
    use we_core::id::WorldSeed;
    use we_core::time::Instant;
    use we_core::units::G0;

    #[test]
    fn head_positions() {
        assert_eq!(
            head_position(
                0.15,
                175.0,
                Posture::LieDown,
                false,
                0.0,
                0.0,
                0.0,
                false,
                G0
            ),
            HeadPos::Under
        );
        assert_eq!(
            head_position(
                0.05,
                175.0,
                Posture::LieDown,
                false,
                0.0,
                0.0,
                0.0,
                false,
                G0
            ),
            HeadPos::Above
        );
        assert_eq!(
            head_position(1.0, 175.0, Posture::Stand, true, 0.0, 0.0, 0.0, false, G0),
            HeadPos::Above
        );
        assert_eq!(
            head_position(3.0, 175.0, Posture::Swim, true, 0.0, 0.0, 0.0, false, G0),
            HeadPos::MouthIn
        );
        assert_eq!(
            head_position(3.0, 175.0, Posture::Swim, true, 60.0, 0.0, 0.0, false, G0),
            HeadPos::Above
        );
        assert_eq!(
            head_position(3.0, 175.0, Posture::Swim, false, 60.0, 0.0, 0.0, false, G0),
            HeadPos::Under
        );
        assert_eq!(
            head_position(3.0, 175.0, Posture::Swim, false, 60.0, 0.0, 0.0, true, G0),
            HeadPos::Above
        );
        // 2 m/s piles up 0.20 m of water here and 1.25 m under a gravity of 1.6
        let knee =
            |g: f64| head_position(0.5, 175.0, Posture::Stand, true, 0.0, 0.0, 2.0, false, g);
        assert_eq!((knee(G0), knee(1.6)), (HeadPos::Above, HeadPos::MouthIn));
    }

    #[test]
    fn apnea_values() {
        assert_eq!(apnea_s(1.0, 0.0, 0.0), 60.0);
        assert!(apnea_s(4.0, 0.0, 0.0) < 20.0);
        assert_eq!(apnea_s(1.0, 1.0, 0.0), 15.0);
        assert_eq!(apnea_s(1.0, 0.0, 1.0), 150.0);
        assert!((apnea_s(1.0, 0.5, 0.0) - (60.0 + 15.0) / 2.0).abs() < 1e-12);
    }

    #[test]
    fn drowning_timeline() {
        let dice = DiceSource::new(WorldSeed(1), we_checks::DiceScope::Test);
        let key = RollKey::new("drown");
        let mut imm = Immersion::default();
        imm.enter(Some(28.0));
        let mut vit = Vitals::default();
        let mut out: Vec<BodyEvent> = Vec::new();
        let inp = WaterIn {
            posture: Posture::Swim,
            depth_m: Some(3.0),
            wave_m: 0.0,
            flow_ms: 0.0,
            cm: 175.0,
            skill: 0.0,
            buoyant: false,
            met: 1.0,
            trained: 0.0,
            hand_exposure: 0.0,
            w_frac: 1.0,
            water_c: Some(28.0),
            shift_c: 0.0,
            g_ms2: G0,
            blood_down: false,
        };
        let mut t = 0.0;
        for _ in 0..4000 {
            t += 1.0;
            let mut sink = Sink {
                epoch: Instant::ZERO,
                out: &mut out,
            };
            imm.tick(&mut vit, &inp, &dice, &key, t, &mut sink);
        }
        let at = |k: BodyEventKind| out.iter().find(|e| e.kind == k).map(|e| e.at_s);
        let asp = at(BodyEventKind::Aspirate).unwrap();
        let faint = at(BodyEventKind::Faint).unwrap();
        let drowned = at(BodyEventKind::Drowned).unwrap();
        assert!((faint - asp - 61.0).abs() <= 1.0, "{asp} {faint}");
        assert!((drowned - faint - 121.0).abs() <= 1.0, "{faint} {drowned}");
        assert_eq!(
            out.iter()
                .filter(|e| e.kind == BodyEventKind::Death)
                .count(),
            1
        );
    }

    #[test]
    fn a_diver_comes_up_before_his_breath_runs_out() {
        let dice = DiceSource::new(WorldSeed(1), we_checks::DiceScope::Test);
        let key = RollKey::new("dive");
        let inp = WaterIn {
            posture: Posture::Swim,
            depth_m: Some(3.0),
            wave_m: 0.0,
            flow_ms: 0.0,
            cm: 175.0,
            skill: 60.0,
            buoyant: false,
            met: 1.0,
            trained: 0.0,
            hand_exposure: 0.0,
            w_frac: 1.0,
            water_c: Some(28.0),
            shift_c: 0.0,
            g_ms2: G0,
            blood_down: false,
        };
        let start = |water_c: f64| {
            let mut imm = Immersion::default();
            imm.enter(Some(water_c));
            imm.diving = true;
            imm
        };
        // the whole breath-hold at rest: 60 s in warm water, 15 + 45 * 0.7 = 46.5 s at cold shock 0.3 (22 C)
        for (water_c, last) in [(28.0, 60), (22.0, 46)] {
            let inp = WaterIn {
                water_c: Some(water_c),
                ..inp.clone()
            };
            let (mut imm, mut vit, mut out) =
                (start(water_c), Vitals::default(), Vec::<BodyEvent>::new());
            let mut under = 0;
            for t in 1..=200 {
                let was = imm.held_s;
                imm.tick(
                    &mut vit,
                    &inp,
                    &dice,
                    &key,
                    f64::from(t),
                    &mut Sink {
                        epoch: Instant::ZERO,
                        out: &mut out,
                    },
                );
                if imm.head == HeadPos::Under {
                    assert_eq!(under, t - 1, "once up he stays up ({water_c} C)");
                    assert_eq!(imm.held_s, was + 1.0);
                    under = t;
                }
            }
            assert_eq!(under, last, "{water_c} C");
            assert!(!imm.diving && !imm.aspirated && vit.conscious());
            assert!(
                !out.iter().any(|e| e.kind == BodyEventKind::Aspirate),
                "{water_c} C: {out:?}"
            );
        }
        let mut out: Vec<BodyEvent> = Vec::new();
        // held up by another, or unconscious, he does not dive
        let mut held = start(28.0);
        held.held_by = Some(ActorId::Person(we_core::id::PersonId(2)));
        let mut fainted = Vitals::default();
        fainted.faint(
            LocCause::Shock,
            &mut Sink {
                epoch: Instant::ZERO,
                out: &mut out,
            },
            0.0,
        );
        for (mut imm, mut vit) in [(held, Vitals::default()), (start(28.0), fainted)] {
            imm.tick(
                &mut vit,
                &inp,
                &dice,
                &key,
                1.0,
                &mut Sink {
                    epoch: Instant::ZERO,
                    out: &mut out,
                },
            );
            assert!(!imm.diving);
        }
    }

    #[test]
    fn a_diver_who_gasps_in_cold_water_comes_up_at_once() {
        let dice = DiceSource::new(WorldSeed(1), we_checks::DiceScope::Test);
        let key = RollKey::new("dive");
        let inp = WaterIn {
            posture: Posture::Swim,
            depth_m: Some(3.0),
            wave_m: 0.0,
            flow_ms: 0.0,
            cm: 175.0,
            skill: 60.0,
            buoyant: false,
            met: 1.0,
            trained: 0.0,
            hand_exposure: 0.0,
            w_frac: 1.0,
            water_c: Some(10.0),
            shift_c: 0.0,
            g_ms2: G0,
            blood_down: false,
        };
        let mut imm = Immersion::default();
        imm.enter(inp.water_c);
        imm.diving = true;
        let (mut vit, mut out) = (Vitals::default(), Vec::<BodyEvent>::new());
        // full cold shock: the first breath under is a gasp of water
        imm.tick(
            &mut vit,
            &inp,
            &dice,
            &key,
            1.0,
            &mut Sink {
                epoch: Instant::ZERO,
                out: &mut out,
            },
        );
        assert_eq!(imm.head, HeadPos::Under);
        assert!(imm.aspirated);
        assert_eq!(
            out.iter().map(|e| e.kind).collect::<Vec<_>>(),
            [BodyEventKind::Gasp, BodyEventKind::Aspirate]
        );
        // the same dive shocks a species 20 C warmer already at 30 C
        let warm = |shift_c: f64| {
            let inp = WaterIn {
                water_c: Some(30.0),
                shift_c,
                ..inp.clone()
            };
            let (mut imm, mut vit, mut out) = (
                Immersion::default(),
                Vitals::default(),
                Vec::<BodyEvent>::new(),
            );
            imm.enter(inp.water_c);
            imm.diving = true;
            imm.tick(
                &mut vit,
                &inp,
                &dice,
                &key,
                1.0,
                &mut Sink {
                    epoch: Instant::ZERO,
                    out: &mut out,
                },
            );
            imm.aspirated
        };
        assert_eq!((warm(0.0), warm(20.0)), (false, true));
        // he does not hold on to the 15 s limit
        imm.tick(
            &mut vit,
            &inp,
            &dice,
            &key,
            2.0,
            &mut Sink {
                epoch: Instant::ZERO,
                out: &mut out,
            },
        );
        assert!(!imm.diving && vit.conscious());
        assert_eq!(imm.head, HeadPos::Above);
    }

    #[test]
    fn resuscitation() {
        let dice = DiceSource::new(WorldSeed(1), we_checks::DiceScope::Test);
        let r = resuscitate(40.0 * 60.0, Some(20.0), 60.0, &dice, &RollKey::new("r"));
        assert!(!r.alive);
        assert!(poor_pct(20.0 * 60.0, Some(4.0)) < poor_pct(20.0 * 60.0, Some(20.0)));
        for u in 0..400 {
            assert_ne!(grade_of(f64::from(u), 60.0), 4);
        }
    }

    #[test]
    fn asphyxia() {
        let p = BodyParams::default();
        let mut a = Asphyxia::default();
        let mut vit = Vitals::default();
        let mut out = Vec::new();
        a.compress(0.0, 40.0);
        let mut sink = Sink {
            epoch: Instant::ZERO,
            out: &mut out,
        };
        a.step(&mut vit, 60.0, 0.0, false, 0.0, &p, &mut sink);
        assert_eq!(vit.loc_cause, Some(LocCause::Asphyxia));
        a.step(&mut vit, 200.0, 60.0, false, 0.0, &p, &mut sink);
        assert!(vit.conscious());
        assert!(out.iter().any(|e| e.kind == BodyEventKind::Woke));
    }

    #[test]
    fn a_debt_past_the_faint_line_faints_a_conscious_body_while_it_is_compressed() {
        let p = BodyParams::default();
        // woken from a shock faint with the debt of a choke already above 30 s
        let run = |choked: bool| {
            let mut a = Asphyxia {
                hypoxia_s: 35.0,
                ..Asphyxia::default()
            };
            let (mut vit, mut out) = (Vitals::default(), Vec::<BodyEvent>::new());
            if choked {
                a.compress(0.0, 1.0);
            }
            a.step(
                &mut vit,
                1.0,
                7.0,
                false,
                0.0,
                &p,
                &mut Sink {
                    epoch: Instant::ZERO,
                    out: &mut out,
                },
            );
            (
                vit.loc_cause,
                out.iter().map(|e| (e.kind, e.at_s)).collect::<Vec<_>>(),
            )
        };
        assert_eq!(
            run(true),
            (Some(LocCause::Asphyxia), vec![(BodyEventKind::Faint, 7.0)])
        );
        assert_eq!(
            run(false),
            (None, vec![]),
            "breathing freely he stays awake"
        );
    }

    #[test]
    fn a_body_its_blood_loss_keeps_down_does_not_wake_from_asphyxia_or_drowning() {
        let p = BodyParams::default();
        let dice = DiceSource::new(WorldSeed(1), we_checks::DiceScope::Test);
        let key = RollKey::new("bled");
        for (blood_down, after) in [(true, Some(LocCause::BloodLoss)), (false, None)] {
            let faint = |cause: LocCause| {
                let (mut vit, mut out) = (Vitals::default(), Vec::<BodyEvent>::new());
                vit.faint(
                    cause,
                    &mut Sink {
                        epoch: Instant::ZERO,
                        out: &mut out,
                    },
                    0.0,
                );
                (vit, Vec::<BodyEvent>::new())
            };
            let woke = |out: &[BodyEvent]| out.iter().any(|e| e.kind == BodyEventKind::Woke);
            // the debt is repaid
            let (mut vit, mut out) = faint(LocCause::Asphyxia);
            let mut a = Asphyxia {
                hypoxia_s: 5.0,
                ..Asphyxia::default()
            };
            a.step(
                &mut vit,
                20.0,
                0.0,
                blood_down,
                0.0,
                &p,
                &mut Sink {
                    epoch: Instant::ZERO,
                    out: &mut out,
                },
            );
            assert_eq!(
                (vit.loc_cause, woke(&out), a.hypoxia_s),
                (after, !blood_down, 0.0)
            );
            // the head of a drowning man is held up long enough
            let (mut vit, mut out) = faint(LocCause::Drowning);
            let inp = WaterIn {
                posture: Posture::Stand,
                depth_m: Some(1.0),
                wave_m: 0.0,
                flow_ms: 0.0,
                cm: 175.0,
                skill: 0.0,
                buoyant: true,
                met: 1.0,
                trained: 0.0,
                hand_exposure: 0.0,
                w_frac: 1.0,
                water_c: Some(28.0),
                shift_c: 0.0,
                g_ms2: G0,
                blood_down,
            };
            let mut imm = Immersion::default();
            imm.enter(inp.water_c);
            imm.hypoxic_s = 10.0;
            for t in 1..=WAKE_AFTER_BREATH_S as i32 {
                imm.tick(
                    &mut vit,
                    &inp,
                    &dice,
                    &key,
                    f64::from(t),
                    &mut Sink {
                        epoch: Instant::ZERO,
                        out: &mut out,
                    },
                );
            }
            assert_eq!(
                (vit.loc_cause, woke(&out), imm.hypoxic_s),
                (after, !blood_down, 0.0)
            );
        }
    }
}
