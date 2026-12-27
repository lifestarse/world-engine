use super::*;

impl Default for ActionSeconds {
    fn default() -> Self {
        ActionSeconds {
            take: 1.0,
            hand_over: 1.5,
            dive: 2.0,
            pressure_bandage: 60.0,
            tourniquet: 30.0,
        }
    }
}

impl Default for BodyConfig {
    fn default() -> Self {
        use Breath as B;
        use FearState as F;
        BodyConfig {
            action_s: ActionSeconds::default(),
            arousal_fear_level: [(F::Steady, 0.0), (F::Shaken, 0.7), (F::Panic, 0.9)]
                .into_iter()
                .collect(),
            arousal_fear_mods: [
                (
                    F::Steady,
                    FearMods {
                        modifier: 0,
                        disadvantage: 0,
                        flee: false,
                        speech: 1.0,
                    },
                ),
                (
                    F::Shaken,
                    FearMods {
                        modifier: -10,
                        disadvantage: 0,
                        flee: false,
                        speech: 0.8,
                    },
                ),
                (
                    F::Panic,
                    FearMods {
                        modifier: -25,
                        disadvantage: 1,
                        flee: true,
                        speech: 0.4,
                    },
                ),
            ]
            .into_iter()
            .collect(),
            arousal_fear_seconds: [(F::Steady, 0.0), (F::Shaken, 30.0), (F::Panic, 120.0)]
                .into_iter()
                .collect(),
            arousal_fine_at: (0.6, 0.3),
            arousal_hr_peak: 185.0,
            arousal_hr_rest: 70.0,
            arousal_pain_suppress_max: 0.5,
            arousal_rise_tau_s: 5.0,
            arousal_sense_at_tunnel: 0.3,
            arousal_speech_drop: 0.5,
            arousal_speech_from: 0.5,
            arousal_tremor_from: 0.6,
            arousal_vent_add_max: 15.0,
            arousal_yd_opt: 0.4,
            arousal_yd_k: 1.0,
            backward_of_walk: 0.6,
            breath_easy_of_vt: 0.75,
            breath_group_s: [
                (B::Even, 4.0),
                (B::Quickened, 2.0),
                (B::Heavy, 0.8),
                (B::Gasping, 0.3),
                (B::None, 0.0),
            ]
            .into_iter()
            .collect(),
            breath_w_fracs: (0.2, 0.02),
            carry_max_of_force: 2.0,
            cda_tow_m2: 0.06,
            cold_hand_grip: vec![
                (25.0, 1.0),
                (15.0, 0.85),
                (10.0, 0.7),
                (5.0, 0.5),
                (0.0, 0.3),
            ],
            conserve_from_pct: 1.0,
            crush_loc_s: 30.0,
            crush_death_s: 360.0,
            dark_speed: vec![(1.0, 0.45), (10.0, 0.75), (50.0, 1.0)],
            dehyd_mods: DehydMods {
                endurance: (1.0, 0.06),
                cognition: (2.0, 0.04),
                strength: (3.0, 0.03),
                speed: (2.0, 0.03),
                floor: 0.2,
            },
            density: 1000.0,
            depriv: Depriv {
                from_h: 16.0,
                reaction_per_h: 0.025,
                cognition_per_h: 0.015,
                cognition_floor: 0.4,
                inertia_cognition: 0.3,
            },
            diarrhea_ml: 250.0,
            vomit_ml: 300.0,
            drag_mu: smap(&[
                ("asphalt", 0.6),
                ("road", 0.6),
                ("floor", 0.4),
                ("soil", 0.55),
                ("grass", 0.45),
                ("wet_grass", 0.35),
                ("mud", 0.4),
                ("snow", 0.15),
                ("ice", 0.05),
                ("wet_ice", 0.03),
                ("sand", 0.65),
                ("stones", 0.6),
                ("riverbed", 0.5),
                ("bog", 0.5),
            ]),
            draw_s: smap(&[
                ("hand", 0.0),
                ("belt", 1.0),
                ("sheath", 1.5),
                ("holster", 1.5),
                ("back", 3.0),
                ("bag", 8.0),
            ]),
            drowsy_sign: 0.5,
            eta_snow_mud: smap(&[
                ("mud", 1.8),
                ("snow", 1.6),
                ("deep_snow", 2.5),
                ("stones", 1.3),
                ("riverbed", 1.5),
            ]),
            exhaust_w_steps: [0.75, 0.5, 0.3, 0.15, 0.05],
            fever_c: FeverC {
                infected: 1.5,
                sepsis: 2.5,
            },
            fit_from_met: (2.5, 4.0, 0.25),
            frost_grades: (1.0, 2.0, 4.0),
            gear_density: 2500.0,
            grip_recover_tau_s: 120.0,
            heal_care_factor: [
                (CareLevel::None, 1.3),
                (CareLevel::Basic, 1.0),
                (CareLevel::Good, 0.85),
            ]
            .into_iter()
            .collect(),
            heal_infected_slow: 0.3,
            hot_core_c: 38.5,
            ice_speed: Gaits {
                walk: 0.65,
                run: 0.5,
                sprint: 0.4,
            },
            inertia_min: [
                (SleepStage::N1, 5.0),
                (SleepStage::N2, 15.0),
                (SleepStage::N3, 30.0),
                (SleepStage::Rem, 10.0),
            ]
            .into_iter()
            .collect(),
            infection: Infection {
                burn_mult: 2.0,
                cap: 0.95,
                dirty_water_mult: 3.0,
                sev_ref: 2.0,
                untreated_mult: 3.0,
                window_days: 5.0,
            },
            involuntary: Involuntary {
                from: 800.0,
                span: 400.0,
                lying: 1.0,
                sitting: 0.6,
                standing: 0.2,
                moving: 0.05,
            },
            load_floor: 0.15,
            manual_floor: 0.05,
            max_pullers: 4,
            max_volume_by_breath: Breath::ALL.iter().map(|b| (*b, b.max_volume())).collect(),
            old_wound_rate: OldWoundRate {
                normal: 0.1,
                risk: 0.35,
            },
            rcp_share: 0.55,
            reaction_cog_floor: 0.05,
            recovery_breath_frac: 0.7,
            required_cof: Gaits {
                walk: 0.2,
                run: 0.35,
                sprint: 0.5,
            },
            rise_load: 1.0,
            run_of_sprint: 0.42,
            rush_m: 5.0,
            sepsis_after_days: 5.0,
            sepsis_death_day: 0.05,
            shallow_lying_m: 0.25,
            shiver_grades: (0.0, 1.0 / 3.0, 2.0 / 3.0),
            sleep_quality: SleepQuality {
                ground: 0.85,
                cold_per_c: 0.25,
                pain_per_100: 0.6,
                noise_from_db: 45.0,
                noise_per_db: 0.02,
                floor: 0.1,
            },
            slip_k: 0.2,
            slip_share: vec![(-1, 0.1), (-2, 0.3), (-3, 0.6)],
            speech_by_lang: BTreeMap::new(),
            speak_duty: [
                (B::Even, 0.9),
                (B::Quickened, 0.6),
                (B::Heavy, 0.3),
                (B::Gasping, 0.1),
                (B::None, 0.0),
            ]
            .into_iter()
            .collect(),
            speech_mults: SpeechMults {
                chest_wound: [0.85, 0.6, 0.3, 0.1],
                neck: [0.8, 0.5, 0.15, 0.0],
                head: [0.9, 0.7, 0.4, 0.0],
                shock: [1.0, 0.95, 0.8, 0.5, 0.2],
                fear_from: 600.0,
                fear_floor: 0.5,
                shiver: [1.0, 0.9, 0.7, 0.4],
                bac_per_permille: 0.15,
                bac_floor: 0.3,
                pain_from: 40.0,
                pain_floor: 0.6,
            },
            starve_mods: StarveMods {
                strength: 1.2,
                endurance: 2.0,
                speed: 1.0,
                cognition: 0.3,
                floor: 0.1,
            },
            substance_event_at: 0.5,
            substances: None,
            swim_depth_frac: crate::env::SWIM_DEPTH_FRAC,
            swim_head_out_share: 0.5,
            swim_ms: [0.0, 0.3, 0.8, 1.2],
            swim_odds: SwimOdds {
                near_water: 0.8,
                far: 0.15,
                fisher: 0.95,
                sailor: 0.95,
            },
            swim_speed_anchors: vec![
                (0.0, 0.0),
                (10.0, 0.2),
                (30.0, 0.6),
                (60.0, 1.0),
                (100.0, 1.6),
            ],
            syl_per_s: 5.0,
            threat_kinds: None,
            tow_swim_skill: 45,
            volume_air: [
                (Volume::Whisper, 0.7),
                (Volume::Undertone, 1.0),
                (Volume::Normal, 1.0),
                (Volume::Loud, 0.8),
                (Volume::Shout, 0.6),
            ]
            .into_iter()
            .collect(),
            w_mods_floor: 0.6,
            w_mods_knee: 0.3,
            wake_adj: WakeAdj {
                child_db: 15.0,
                child_age: 15.0,
                debt_db: 3.0,
                bac_db: 8.0,
                meaningful_db: -10.0,
                slope_db: 5.0,
                ambient_mask: 10.0,
            },
            wake_db: [
                (SleepStage::N1, 40.0),
                (SleepStage::N2, 55.0),
                (SleepStage::N3, 75.0),
                (SleepStage::Rem, 60.0),
            ]
            .into_iter()
            .collect(),
            width_of_height: 0.2,
            word_syl: 2.4,
        }
    }
}

pub(in super::super) fn monotone(xs: &[(f64, f64)], ascending: bool) -> bool {
    xs.windows(2).all(|w| {
        if ascending {
            w[0].0 < w[1].0
        } else {
            w[0].0 > w[1].0
        }
    })
}

impl BodyConfig {
    /// The default speech rate (s01 8.7 default entry).
    pub fn speech_rate(&self) -> crate::perception::SpeechRate {
        crate::perception::SpeechRate {
            syl_per_s: self.syl_per_s,
            word_syl: self.word_syl,
        }
    }

    /// Speech rates per language with the default entry.
    pub fn speech_rates(&self) -> crate::perception::SpeechRates {
        crate::perception::SpeechRates {
            default: self.speech_rate(),
            by_lang: self.speech_by_lang.clone(),
        }
    }

    /// Skill 0..100 that gives `speed_ms` in still water at full effort: inverse of swim_speed_anchors
    /// (Python swim.skill_of_speed), rounded to 0.1.
    pub fn skill_of_speed(&self, speed_ms: f64) -> f64 {
        let pts = &self.swim_speed_anchors;
        let Some(first) = pts.first() else { return 0.0 };
        if speed_ms <= first.1 {
            return first.0;
        }
        for w in pts.windows(2) {
            let ((x0, y0), (x1, y1)) = (w[0], w[1]);
            if speed_ms <= y1 {
                if y1 <= y0 {
                    return x0;
                }
                return ((x0 + (x1 - x0) * (speed_ms - y0) / (y1 - y0)) * 10.0).round() / 10.0;
            }
        }
        pts[pts.len() - 1].0
    }

    /// Swim level 0..=3 (swim_ms) -> unified skill 0..100 (Python swim.skill_of_level).
    pub fn skill_of_level(&self, level: usize) -> u8 {
        let v = self.swim_ms[level.min(self.swim_ms.len() - 1)];
        self.skill_of_speed(v).round().clamp(0.0, 100.0) as u8
    }
}

impl Validate for BodyConfig {
    fn validate(&self) -> Vec<ConfigError> {
        let mut e = Vec::new();
        for r in std::iter::once(self.speech_rate()).chain(self.speech_by_lang.values().copied()) {
            rules::range(
                &mut e,
                "body.syl_per_s",
                r.syl_per_s,
                crate::perception::SPEECH_RATE_MIN,
                crate::perception::SPEECH_RATE_MAX,
            );
            rules::range(&mut e, "body.word_syl", r.word_syl, 1.0, 10.0);
        }
        let a = &self.action_s;
        for x in [
            a.take,
            a.hand_over,
            a.dive,
            a.pressure_bandage,
            a.tourniquet,
        ] {
            rules::range(&mut e, "body.action_s", x, 0.0, 86_400.0);
        }
        for x in self.arousal_fear_level.values() {
            rules::share(&mut e, "body.arousal_fear_level", *x);
        }
        let lv: Vec<f64> = FearState::ALL
            .iter()
            .filter_map(|f| self.arousal_fear_level.get(f).copied())
            .collect();
        if lv.windows(2).any(|w| w[0] > w[1]) {
            e.push(ConfigError::new(
                "body.arousal_fear_level",
                InvalidReason::Other("not ascending"),
            ));
        }
        // [NEW] A state without a level has no arousal floor; without the panic one a mostly
        // survivable hazard never reaches the flee threshold (a threat that reaches it by itself needs no panic).
        if lv.len() < FearState::ALL.len() {
            e.push(ConfigError::new(
                "body.arousal_fear_level",
                InvalidReason::Other("a fear state has no level"),
            ));
        }
        for m in self.arousal_fear_mods.values() {
            rules::share(&mut e, "body.arousal_fear_mods.speech", m.speech);
        }
        for x in [
            self.arousal_fine_at.0,
            self.arousal_fine_at.1,
            self.arousal_pain_suppress_max,
            self.arousal_sense_at_tunnel,
            self.arousal_speech_drop,
            self.arousal_speech_from,
            self.arousal_tremor_from,
            self.arousal_yd_opt,
        ] {
            rules::share(&mut e, "body.arousal", x);
        }
        if !(self.arousal_hr_rest > 0.0
            && self.arousal_hr_peak > self.arousal_hr_rest
            && self.arousal_hr_peak.is_finite())
        {
            e.push(ConfigError::new(
                "body.arousal_hr_peak",
                InvalidReason::Other("peak > rest > 0"),
            ));
        }
        for x in [
            self.arousal_rise_tau_s,
            self.carry_max_of_force,
            self.cda_tow_m2,
            self.density,
            self.gear_density,
            self.grip_recover_tau_s,
            self.syl_per_s,
            self.word_syl,
            self.rush_m,
        ] {
            rules::positive(&mut e, "body.positive", x);
        }
        for x in [
            self.backward_of_walk,
            self.breath_easy_of_vt,
            self.drowsy_sign,
            self.heal_infected_slow,
            self.load_floor,
            self.manual_floor,
            self.rcp_share,
            self.reaction_cog_floor,
            self.recovery_breath_frac,
            self.run_of_sprint,
            self.substance_event_at,
            self.swim_depth_frac,
            self.swim_head_out_share,
            self.w_mods_floor,
            self.w_mods_knee,
            self.width_of_height,
            self.slip_k,
            self.sepsis_death_day,
        ] {
            rules::share(&mut e, "body.share", x);
        }
        // [NEW] A swim threshold at or below hip height would make people swim in waist-deep water.
        if !(self.swim_depth_frac > crate::env::BODY_FRACTIONS.hip && self.swim_depth_frac <= 1.0) {
            e.push(ConfigError::new(
                "body.swim_depth_frac",
                InvalidReason::Other("must be in (hip 0.53, 1]"),
            ));
        }
        for (_, v) in &self.cold_hand_grip {
            rules::share(&mut e, "body.cold_hand_grip", *v);
        }
        if !monotone(&self.cold_hand_grip, false) {
            e.push(ConfigError::new(
                "body.cold_hand_grip",
                InvalidReason::Other("temperatures not descending"),
            ));
        }
        if !monotone(&self.dark_speed, true) {
            e.push(ConfigError::new(
                "body.dark_speed",
                InvalidReason::Other("lux not ascending"),
            ));
        }
        if !monotone(&self.swim_speed_anchors, true)
            || self.swim_speed_anchors.windows(2).any(|w| w[0].1 > w[1].1)
        {
            e.push(ConfigError::new(
                "body.swim_speed_anchors",
                InvalidReason::Other("not monotone"),
            ));
        }
        if self.exhaust_w_steps.windows(2).any(|w| w[0] <= w[1]) {
            e.push(ConfigError::new(
                "body.exhaust_w_steps",
                InvalidReason::Other("not descending"),
            ));
        }
        if self.swim_ms.windows(2).any(|w| w[0] > w[1]) {
            e.push(ConfigError::new(
                "body.swim_ms",
                InvalidReason::Other("not ascending"),
            ));
        }
        for v in self
            .drag_mu
            .values()
            .chain(self.draw_s.values())
            .chain(self.eta_snow_mud.values())
        {
            rules::range(&mut e, "body.tables", *v, 0.0, 100.0);
        }
        for v in self
            .breath_group_s
            .values()
            .chain(self.heal_care_factor.values())
            .chain(self.inertia_min.values())
            .chain(self.wake_db.values())
        {
            rules::range(&mut e, "body.tables", *v, 0.0, 1e4);
        }
        for v in self.speak_duty.values().chain(self.volume_air.values()) {
            rules::range(&mut e, "body.tables", *v, 0.0, 2.0);
        }
        for (_, v) in &self.slip_share {
            rules::share(&mut e, "body.slip_share", *v);
        }
        let s = &self.speech_mults;
        for v in s
            .chest_wound
            .iter()
            .chain(&s.neck)
            .chain(&s.head)
            .chain(&s.shock)
            .chain(&s.shiver)
        {
            rules::share(&mut e, "body.speech_mults", *v);
        }
        rules::share(&mut e, "body.speech_mults.fear_floor", s.fear_floor);
        rules::share(&mut e, "body.speech_mults.bac_floor", s.bac_floor);
        rules::share(&mut e, "body.speech_mults.pain_floor", s.pain_floor);
        rules::share(&mut e, "body.infection.cap", self.infection.cap);
        if let Some(t) = &self.substances {
            use crate::validate::Record;
            if !t.errors().is_empty() {
                e.push(ConfigError::new(
                    "body.substances",
                    InvalidReason::Other("invalid substance table"),
                ));
            }
        }
        if let Some(t) = &self.threat_kinds {
            for (k, v) in t {
                if k.trim().is_empty() {
                    e.push(ConfigError::new("body.threat_kinds", InvalidReason::Empty));
                }
                if *v > 100 {
                    e.push(ConfigError::new(
                        "body.threat_kinds",
                        InvalidReason::OutOfRange {
                            lo: 0.0,
                            hi: 100.0,
                            got: f64::from(*v),
                        },
                    ));
                }
            }
        }
        if self.tow_swim_skill > crate::fight::SWIM_SKILL_MAX {
            e.push(ConfigError::new(
                "body.tow_swim_skill",
                InvalidReason::OutOfRange {
                    lo: 0.0,
                    hi: 100.0,
                    got: f64::from(self.tow_swim_skill),
                },
            ));
        }
        e
    }
    fn pending(&self) -> Vec<PendingKey> {
        let mut p = Vec::new();
        if self.substances.is_none() {
            p.push(PendingKey {
                key: "body.substances",
                why: "drinks, drugs, herbs and poisons: load from a world data file",
            });
        }
        if self.threat_kinds.is_none() {
            p.push(PendingKey {
                key: "body.threat_kinds",
                why: "threat 0..100 by kind (weapon aimed, ...) for arousal",
            });
        }
        p
    }
}
