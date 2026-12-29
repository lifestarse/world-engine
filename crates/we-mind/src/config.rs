//! Every [OWNER] constant of s07 in one serde struct (s07 8.8: no global mutable OWNER dicts).
//!
//! `MindConfig::default()` is the IMPROVED behaviour (DECISIONS.md 11: [NEW] mechanics on by default);
//! `MindConfig::python_parity()` switches the [NEW] behavioural additions off so the Python test values
//! of s07 6 are reproduced exactly.

use serde::{Deserialize, Serialize};

/// Mood, stress and memory constants (s07 3.3).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MoodConfig {
    /// MOOD_HALF_MIN = 480 \[own\].
    pub mood_half_min: f64,
    /// STRESS_HALF_MIN = 1440 \[own\]: 24 h of the human body, whatever the day of the planet.
    pub stress_half_min: f64,
    /// PAD_SCALE = 50: strength 10 moves half an axis.
    pub pad_scale: i64,
    /// STRESS_PER_PAIN = 2.
    pub stress_per_pain: i64,
    /// LOW_PLEASURE = -300 (B5).
    pub low_pleasure: i16,
    /// EVENTS_MAX = 32.
    pub events_max: usize,
    /// WEIGHT_STEP = 40.
    pub weight_step: i64,
    /// RECENCY = 0.995 per hour (Park et al. 2023) // [unverified]
    pub recency: f64,
}

impl Default for MoodConfig {
    fn default() -> Self {
        MoodConfig {
            mood_half_min: 480.0,
            stress_half_min: 1440.0,
            pad_scale: 50,
            stress_per_pain: 2,
            low_pleasure: -300,
            events_max: 32,
            weight_step: 40,
            recency: 0.995,
        }
    }
}

/// Morale and fear constants (s07 3.4), all [OWNER].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MoraleConfig {
    pub own_fell_p: f64,
    pub enemy_rear: f64,
    pub enemy_flank: f64,
    pub leader_fell: f64,
    pub leader_fled: f64,
    pub cold: f64,
    pub water: f64,
    pub dark: f64,
    pub unknown: f64,
    pub panic_shift: f64,
    pub bravery_shift: f64,
    pub stress_shift: f64,
    pub cover_share: f64,
    pub cohesion_damp: f64,
    pub fear_half_min: f64,
    pub rally_max: f64,
    /// [NEW] s07 8.5 (DECISIONS 29): fear at or above this makes Flee a role that scores the highest
    /// score of the other roles + 10 * fear, so it comes before all of them.
    pub flee_threshold: f64,
}

impl Default for MoraleConfig {
    fn default() -> Self {
        MoraleConfig {
            own_fell_p: 0.2,
            enemy_rear: 0.4,
            enemy_flank: 0.25,
            leader_fell: 0.3,
            leader_fled: 0.4,
            cold: 0.1,
            water: 0.2,
            dark: 0.1,
            unknown: 0.15,
            panic_shift: 10.0,
            bravery_shift: 10.0,
            stress_shift: 20.0,
            cover_share: 0.3,
            cohesion_damp: 0.5,
            fear_half_min: 10.0,
            rally_max: 25.0,
            flee_threshold: 60.0, // [unverified]
        }
    }
}

/// Work rules (s07 3.7).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WorkConfig {
    /// late_grace_min [OWNER, default 0].
    pub late_grace_min: u32,
    /// deduct_factor [OWNER, default 1.0].
    pub deduct_factor: f64,
    /// fire_after [OWNER, default None].
    pub fire_after: Option<u16>,
    /// RENTING_PERMILLE = 500.
    pub renting_permille: u32,
    /// [NEW] spread of incomes around the occupation level, +-permille.
    pub income_spread_permille: u32,
}

impl Default for WorkConfig {
    fn default() -> Self {
        WorkConfig {
            late_grace_min: 0,
            deduct_factor: 1.0,
            fire_after: None,
            renting_permille: 500,
            income_spread_permille: 200,
        }
    }
}

/// Tie rules (s07 3.11).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TieConfig {
    /// Half-lives in local days [OWNER]: fear 7.
    pub fear_half_days: f64,
    /// respect 90.
    pub respect_half_days: f64,
    /// grudge 30.
    pub grudge_half_days: f64,
    /// MAX_STEP = 30 per shift.
    pub max_step: i32,
    /// The talk rule acts only if the tie changed at least this long ago.
    pub talk_gap_min: i64,
}

impl Default for TieConfig {
    fn default() -> Self {
        TieConfig {
            fear_half_days: 7.0,
            respect_half_days: 90.0,
            grudge_half_days: 30.0,
            max_step: 30,
            talk_gap_min: 60,
        }
    }
}

/// Agency switches (s07 3.10, 8.2-8.5).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AgencyConfig {
    /// [NEW] 8.4: personality multiplies talk, rest and work scores.
    pub personality: bool,
    /// [NEW] 8.3: hygiene and social needs, and the rule of the night's sleep (DECISIONS.md 36): the night
    /// window sends no rested person back to bed, and nobody goes to bed outside it before a normal waking
    /// day is over.
    pub extra_needs: bool,
    /// [NEW] 8.2: needs-to-goals expansion (eat -> cook -> buy; housing -> pay rent).
    pub planner: bool,
    /// [NEW] 8.5: fear makes a Flee role.
    pub fear_role: bool,
    /// [NEW] Cold, heat, pain, illness and wounds, his own and those of who lies beside him, count in the choice.
    pub body_needs: bool,
    /// [NEW] Nobody seeks the company of somebody who is worth less to him than this. // [unverified]
    pub partner_floor: i16,
    /// [NEW] The grudge from which two people under one roof can quarrel. // [unverified]
    pub quarrel_grudge: u8,
    /// [NEW] The chance of a quarrel per hour that they are together. // [unverified]
    pub quarrel_per_h: f64,
    /// Retries on refusal (TRIES = 3).
    pub tries: u32,
    /// MIN_MINUTES = 30: the shortest slot.
    pub min_minutes: u32,
    /// [NEW] The shortest slot while he bleeds or somebody he helps does: the grain of the plans.
    pub urgent_minutes: u32,
    /// [NEW] How long hands stay on a wound before he looks at it again. // [unverified]
    pub press_minutes: u32,
}

impl Default for AgencyConfig {
    fn default() -> Self {
        AgencyConfig {
            personality: true,
            extra_needs: true,
            planner: true,
            fear_role: true,
            body_needs: true,
            partner_floor: -15,
            quarrel_grudge: 20,
            quarrel_per_h: 0.02,
            tries: 3,
            min_minutes: 30,
            urgent_minutes: 1,
            press_minutes: 10,
        }
    }
}

impl AgencyConfig {
    /// Python behaviour: no [NEW] terms.
    pub fn python_parity() -> Self {
        AgencyConfig {
            personality: false,
            extra_needs: false,
            planner: false,
            fear_role: false,
            body_needs: false,
            ..AgencyConfig::default()
        }
    }
}

/// Skill growth and decay (s07 3.2, 8.10).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SkillConfig {
    /// [NEW] 8.10: learned levels above the derived level decay toward it.
    pub decay: bool,
    /// Half-life of that decay, standard years.
    pub decay_half_years: f64,
}

impl Default for SkillConfig {
    fn default() -> Self {
        // s07 8.10 is "[NEW, optional] ... (off by default)".
        SkillConfig {
            decay: false,
            decay_half_years: 5.0,
        }
    }
}

/// The whole crate configuration.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MindConfig {
    pub mood: MoodConfig,
    pub morale: MoraleConfig,
    pub work: WorkConfig,
    pub ties: TieConfig,
    pub agency: AgencyConfig,
    pub skills: SkillConfig,
}

impl MindConfig {
    /// Python-parity behaviour (the [NEW] behavioural switches off).
    pub fn python_parity() -> Self {
        MindConfig {
            agency: AgencyConfig::python_parity(),
            skills: SkillConfig {
                decay: false,
                ..SkillConfig::default()
            },
            ..MindConfig::default()
        }
    }

    /// [NEW] s07 8.8: the config override path. Reads a (partial) JSON override, where absent fields keep their
    /// defaults and unknown fields are refused, then validates it.
    pub fn from_json(s: &str) -> crate::MindResult<Self> {
        let c: MindConfig = serde_json::from_str(s)
            .map_err(|_| crate::error::bad("config", "malformed JSON or unknown field"))?;
        c.validate()?;
        Ok(c)
    }

    /// Serializes the whole configuration (every field written).
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("MindConfig serializes")
    }

    /// Checks the ranges every consumer relies on: half-lives finite and > 0, shares in [0, 1], a non-empty
    /// memory, recency in (0, 1], at least one try and slot minute, the chance of a quarrel in [0, 1].
    pub fn validate(&self) -> crate::MindResult<()> {
        use crate::error::bad;
        let pos = |x: f64| x.is_finite() && x > 0.0;
        let unit = |x: f64| x.is_finite() && (0.0..=1.0).contains(&x);
        let m = &self.mood;
        if !pos(m.mood_half_min) || !pos(m.stress_half_min) {
            return Err(bad("mood", "half-lives must be finite and > 0"));
        }
        if m.events_max == 0 || m.pad_scale <= 0 || m.weight_step <= 0 || m.stress_per_pain < 0 {
            return Err(bad(
                "mood",
                "events_max, pad_scale, weight_step must be > 0, stress_per_pain >= 0",
            ));
        }
        if !(m.recency.is_finite() && m.recency > 0.0 && m.recency <= 1.0) {
            return Err(bad("mood.recency", "must be in (0, 1]"));
        }
        let mo = &self.morale;
        let shares = [
            mo.own_fell_p,
            mo.enemy_rear,
            mo.enemy_flank,
            mo.leader_fell,
            mo.leader_fled,
            mo.cold,
            mo.water,
            mo.dark,
            mo.unknown,
            mo.cover_share,
            mo.cohesion_damp,
        ];
        if !shares.iter().all(|&x| unit(x)) {
            return Err(bad("morale", "probability terms must be in [0, 1]"));
        }
        if !pos(mo.fear_half_min)
            || ![
                mo.panic_shift,
                mo.bravery_shift,
                mo.stress_shift,
                mo.rally_max,
                mo.flee_threshold,
            ]
            .iter()
            .all(|x| x.is_finite() && *x >= 0.0)
        {
            return Err(bad(
                "morale",
                "fear half-life > 0; shifts, rally_max, flee_threshold finite and >= 0",
            ));
        }
        let w = &self.work;
        if !(w.deduct_factor.is_finite() && w.deduct_factor >= 0.0)
            || w.renting_permille > 1000
            || w.income_spread_permille > 1000
        {
            return Err(bad("work", "deduct_factor >= 0; permille fields <= 1000"));
        }
        let t = &self.ties;
        if !pos(t.fear_half_days)
            || !pos(t.respect_half_days)
            || !pos(t.grudge_half_days)
            || t.max_step <= 0
            || t.talk_gap_min < 0
        {
            return Err(bad(
                "ties",
                "half-lives > 0, max_step > 0, talk_gap_min >= 0",
            ));
        }
        let ag = &self.agency;
        if ag.tries == 0 || ag.min_minutes == 0 || ag.urgent_minutes == 0 || ag.press_minutes == 0 {
            return Err(bad(
                "agency",
                "tries, min_minutes, urgent_minutes and press_minutes must be > 0",
            ));
        }
        if !unit(self.agency.quarrel_per_h) {
            return Err(bad("agency", "quarrel_per_h must be in [0, 1]"));
        }
        if !pos(self.skills.decay_half_years) {
            return Err(bad("skills.decay_half_years", "must be finite and > 0"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// s07 8.10: skill decay is "[NEW, optional] ... (off by default)".
    #[test]
    fn skill_decay_off_by_default() {
        assert!(!MindConfig::default().skills.decay);
        assert!(!MindConfig::python_parity().skills.decay);
        let on = MindConfig::from_json(r#"{"skills":{"decay":true}}"#).unwrap();
        assert!(on.skills.decay);
    }

    #[test]
    fn serde_roundtrip_and_partial() {
        let c = MindConfig::default();
        let j = serde_json::to_string(&c).unwrap();
        assert_eq!(serde_json::from_str::<MindConfig>(&j).unwrap(), c);
        let p: MindConfig = serde_json::from_str(r#"{"work":{"fire_after":2}}"#).unwrap();
        assert_eq!(p.work.fire_after, Some(2));
        assert_eq!(p.mood, MoodConfig::default());
        assert!(!MindConfig::python_parity().agency.planner);
        assert!(c.agency.body_needs && !MindConfig::python_parity().agency.body_needs);
    }

    #[test]
    fn override_path_validates() {
        assert!(MindConfig::default().validate().is_ok());
        assert!(MindConfig::python_parity().validate().is_ok());
        let c = MindConfig::from_json(r#"{"ties":{"max_step":10}}"#).unwrap();
        assert_eq!(c.ties.max_step, 10);
        assert_eq!(MindConfig::from_json(&c.to_json()).unwrap(), c);
        for bad in [
            r#"{"mood":{"mood_half_min":0}}"#,
            r#"{"mood":{"events_max":0}}"#,
            r#"{"mood":{"recency":1.5}}"#,
            r#"{"morale":{"cold":2}}"#,
            r#"{"work":{"renting_permille":1001}}"#,
            r#"{"agency":{"tries":0}}"#,
            r#"{"agency":{"quarrel_per_h":1.5}}"#,
            r#"{"skills":{"decay_half_years":-1}}"#,
            r#"{"nonsense":1}"#,
            "not json",
        ] {
            assert!(MindConfig::from_json(bad).is_err(), "{bad}");
        }
    }
}
