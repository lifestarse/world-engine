//! The one continuous body (s06 8.1): profile, physical body, needs and the acute state advanced by a
//! single step function with its own clock. Acute processes (water, bleeding, compression, holding,
//! arousal, effort) run in 1 s sub-steps while anything acute is going on; calm stretches use the
//! closed forms of each subsystem in one call (s06 8.1, fixes the scene/daily split of 7.1).
//! Order inside a sub-step (s06 3.26): effort -> hold -> thermal -> water -> bleeding -> asphyxia ->
//! arousal; then once per step: alcohol, substances, needs ledger, healing, illness, sleep, mods, pain.

use crate::arousal::Arousal;
use crate::bleeding::{anemia_factor, Blood};
use crate::caps::{bake, full_caps};
use crate::exertion::{self, HoldOutcome};
use crate::healing::{fever_c, step_healing, HealCtx};
use crate::illness::{ill_fever, ill_mult, illness_days, Illness, Stage};
use crate::intox::{bac_mods, widmark_r, Intox, UNCONSCIOUS_BAC};
use crate::needs::{Needs, NeedsView, Reserves, StepLosses};
use crate::pain::{band, pain_level, PainStates};
use crate::params::BodyParams;
use crate::pharma::{Dose, Pharma};
use crate::profile::{deurenberg_fat, BodyProfile, GROWTH_END_Y};
use crate::sleep::{inertia_min, sleep_mods, sleep_stage, wake_chance, wake_threshold_db, DozePosture, Woke};
use crate::swim::{buoyancy_n, gear_in_water_kg, float_share, head_support_n, swim_met, Floater, Lungs};
use crate::thermal::{self, step_thermal, ThermalIn, ThermalSignal, ThermalState};
use crate::types::*;
use crate::water::{after_mods, resuscitate, Asphyxia, Immersion, WaterIn};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_checks::actor::{Actor, Capacities};
use we_checks::body_ref::{blood_volume_l, bsa_m2};
use we_checks::ids::{WoundId, WoundIds};
use we_checks::{CheckError, DiceScope, DiceSource, Judge, RollKey};
use we_contracts::body::{Clothing, EffortState, GripState};
use we_contracts::scales::{Posture, SwimMode, WoundKind};
use we_contracts::substances::SubstanceTable;
use we_core::id::{ActorId, WorldSeed};
use we_core::scale::BodyPart;
use we_core::time::Instant;

/// Length of an acute sub-step, s.
pub const ACUTE_DT_S: f64 = 1.0;
/// [NEW] Calm-step chunk while alcohol or a substance is active, s. [unverified]
pub const CHEM_DT_S: f64 = 60.0;
/// \[NEW\] Alcohol coma lifts below this level, g/L. // [unverified]
pub const BAC_WAKE: f64 = 3.0;
/// \[NEW\] Drowsiness that knocks a body out. // [unverified]
pub const DROWSY_OUT: f64 = 0.95;
/// \[NEW\] Involuntary dozing is a per-hour chance (the step length does not change the odds). // [unverified]
pub const DOZE_HAZARD_S: f64 = 3600.0;

/// What the body does during a step.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BodyAction {
    /// Activity MET (None = rest, 1.0).
    pub met: Option<f64>,
    /// Holding something with this force, N.
    pub hold_force_n: Option<f64>,
    /// Mode in deep water.
    pub swim: SwimMode,
    /// Threat intensity 0..100 felt this step (s06 3.18).
    pub threat: f64,
    /// Wanted posture (applied when conscious).
    pub posture: Option<Posture>,
    /// Ambient noise, dB.
    pub ambient_db: Option<f64>,
    /// Sleeping place is bare ground.
    pub bare_ground: bool,
    /// Extra internal heat (fire, warm drink), W.
    pub extra_heat_w: f64,
    /// Somebody or he himself puts his head under water for this step (a dive, a shove under). A conscious
    /// body holds its breath and comes up before that runs out.
    #[serde(default)]
    pub head_under: bool,
}

impl Default for BodyAction {
    fn default() -> Self {
        BodyAction { met: None, hold_force_n: None, swim: SwimMode::Tread, threat: 0.0, posture: None, ambient_db: None, bare_ground: false, extra_heat_w: 0.0, head_under: false }
    }
}

/// World context of a step.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StepCtx {
    /// Minutes in a world day (EARTH 1440).
    pub day_min: f64,
    /// Local time of day at the step start, minutes.
    pub local_min: f64,
}

impl Default for StepCtx {
    fn default() -> Self {
        StepCtx { day_min: 1440.0, local_min: 12.0 * 60.0 }
    }
}

/// The body.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Body {
    pub id: ActorId,
    pub seed: WorldSeed,
    pub profile: BodyProfile,
    /// Physical body of the profile (we-checks reference tables).
    pub phys: we_checks::body_ref::Body,
    /// Clock: epoch + t_s seconds.
    pub epoch: Instant,
    pub t_s: f64,
    pub vit: Vitals,
    pub posture: Posture,
    pub clothing: Clothing,
    pub effort: EffortState,
    pub grip: GripState,
    pub holding: bool,
    /// Holding another person's head above water for this step (s06 3.10).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold_other: Option<crate::care::HoldState>,
    /// Data gaps the last step met (engine diagnostics, 7.17).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub gaps: BTreeSet<DataGap>,
    pub thermal: ThermalState,
    pub water: Immersion,
    pub asph: Asphyxia,
    pub blood: Blood,
    pub wounds: Vec<Wound>,
    /// Pressure on wounds (factor 0..1 of bleeding left).
    pub press: BTreeMap<WoundId, f64>,
    pub intox: Intox,
    pub pharma: Pharma,
    pub arousal: Arousal,
    pub needs: Needs,
    pub illnesses: Vec<Illness>,
    /// Immunity until (world minute; None = lifelong).
    pub immune: BTreeMap<IllnessId, Option<f64>>,
    pub mods: Vec<Mod>,
    pub woke: Option<Woke>,
    pub asleep_told: bool,
    /// 0..100.
    pub pain: f64,
    pub airway: AirwayState,
    /// Vomit/diarrhoea episodes not yet in the ledger.
    pub vomit_pending: u32,
    pub diarrhea_pending: u32,
    /// Daily-roll day of the last illness check (per illness, world day index).
    pub ill_day: BTreeMap<IllnessId, i64>,
    /// \[NEW\] 8.10 extra energy demand (pregnancy 300, lactation 500 kcal/day; set by the life subsystem).
    #[serde(default)]
    pub extra_kcal_day: f64,
}

/// Unconscious seconds a fight faint starts with (unconscious, not yet counting).
pub const FIGHT_FAINT_ON_S: f64 = 1e-6;

fn epoch_min(i: Instant) -> f64 {
    i.total_ms() as f64 / 60_000.0
}

impl Body {
    /// new_body(profile) at world instant 'now'.
    pub fn new(id: ActorId, seed: WorldSeed, profile: BodyProfile, now: Instant, ctx: &StepCtx, p: &BodyParams) -> Result<Body, CheckError> {
        let phys = profile.phys()?;
        let reserves = Reserves::new(profile.kg, profile.cm, profile.age, profile.sex, profile.fat_frac);
        let needs = Needs::start(reserves, epoch_min(now), ctx.local_min, ctx.day_min, p);
        let effort = exertion::fresh_effort(profile.age, profile.sex, profile.fitness, profile.kg);
        let immune = profile.immunity.iter().map(|i| (*i, None)).collect();
        Ok(Body {
            id,
            seed,
            phys,
            epoch: now,
            t_s: 0.0,
            vit: Vitals::default(),
            posture: Posture::Stand,
            clothing: Clothing::default(),
            effort,
            grip: GripState::default(),
            holding: false,
            hold_other: None,
            gaps: BTreeSet::new(),
            thermal: ThermalState::default(),
            water: Immersion::default(),
            asph: Asphyxia::default(),
            blood: Blood::default(),
            wounds: Vec::new(),
            press: BTreeMap::new(),
            intox: Intox::default(),
            pharma: Pharma::default(),
            arousal: Arousal::default(),
            needs,
            illnesses: Vec::new(),
            immune,
            mods: Vec::new(),
            woke: None,
            asleep_told: false,
            pain: 0.0,
            airway: AirwayState::Normal,
            vomit_pending: 0,
            diarrhea_pending: 0,
            ill_day: BTreeMap::new(),
            extra_kcal_day: 0.0,
            profile,
        })
    }

    /// World instant now.
    pub fn now(&self) -> Instant {
        Sink { epoch: self.epoch, out: &mut Vec::new() }.instant(self.t_s)
    }
    /// World minute now (fractional).
    pub fn now_min(&self) -> f64 {
        epoch_min(self.epoch) + self.t_s / 60.0
    }
    pub(crate) fn dice(&self) -> DiceSource {
        DiceSource::new(self.seed, DiceScope::Body)
    }
    pub(crate) fn key(&self) -> RollKey {
        RollKey::new(("body", self.id))
    }
    pub(crate) fn ms_key(&self) -> i64 {
        (self.t_s * 1000.0).round() as i64
    }
    pub fn blood_volume_l(&self) -> f64 {
        blood_volume_l(&self.phys)
    }
    pub fn asleep(&self) -> bool {
        self.needs.sleep.asleep_at(self.now_min())
    }
    pub fn needs_view(&self, ctx: &StepCtx, p: &BodyParams) -> NeedsView {
        self.needs.view(self.now_min(), ctx.local_min, ctx.day_min, p)
    }

    fn exhausted_level_of(&self, nv: &NeedsView) -> u8 {
        let mut l = nv.exhausted;
        if self.thermal.core_c < 35.0 {
            l += 1;
        }
        if self.effort.frac() <= 0.0 {
            l += 1;
        }
        l.min(5)
    }
    /// Sheet Exhausted level (s06 3.27): min(5, exhausted_day + (1 if core < 35) + (1 if W' frac <= 0)).
    pub fn exhausted_level(&self, ctx: &StepCtx, p: &BodyParams) -> u8 {
        self.exhausted_level_of(&self.needs_view(ctx, p))
    }
    /// Scene exhaustion (s06 3.27): max(exhausted_day, exhausted_level(W')) capped 5.
    pub fn scene_exhausted(&self, ctx: &StepCtx, p: &BodyParams) -> u8 {
        self.needs_view(ctx, p).exhausted.max(exertion::exhausted_level(self.effort.frac(), p)).min(5)
    }
    /// [NEW] Alcohol or a substance is still being absorbed or active: long calm steps are split into
    /// CHEM_DT_S chunks so faint, vomit, seizure and lethal-roll events land near their true time.
    pub fn chem_active(&self, p: &BodyParams) -> bool {
        if self.intox.gut_g() > 1e-9 || self.intox.bac_g_l > 0.0 {
            return true;
        }
        let t = self.now_min();
        p.cfg.substances.as_ref().is_some_and(|table| {
            self.pharma.doses.iter().any(|d| table.spec_of(&d.substance).is_some_and(|s| t >= d.t_min - 1e-9 && t - d.t_min < s.active_window_min()))
        })
    }

    /// Anything acute going on (decides 1 s sub-steps).
    pub fn is_acute(&self, env: &we_contracts::body::BodyEnv) -> bool {
        env.in_water()
            || self.water.in_water
            || self.wounds.iter().any(crate::bleeding::bleeding_active)
            || self.asph.crush.is_some()
            || self.asph.hypoxia_s > 0.0
            || self.holding
            || self.hold_other.is_some()
            || self.arousal.level > 0.05
            || self.effort.frac() < 0.999
            || self.vit.loc_cause.is_some_and(|c| c != LocCause::Alcohol && c != LocCause::Substance)
    }

    /// State multipliers of the capacities (everything but wounds and blood-loss shock).
    pub fn state_mult(&self, ctx: &StepCtx, p: &BodyParams) -> Capacities {
        self.state_mult_x(ctx, p, true, &exertion::effort_mods(self.effort.frac(), p))
    }

    /// state_mult; with_needs = false leaves out the needs-ledger factors (hunger/thirst mods and the
    /// Exhausted(level) factor). Used for the shivering capacity: the ledger is settled only at the step
    /// end and the core would feed back into its own controller, so the calm closed form stays
    /// step-length independent. [NEW]
    ///
    /// `effort` is the W' factor to count (`exertion::effort_mods`), or a part of it where the caller
    /// applies the rest itself (`mover_view`).
    fn state_mult_x(&self, ctx: &StepCtx, p: &BodyParams, with_needs: bool, effort: &Capacities) -> Capacities {
        let mut m = caps_mul(effort, &mods_product(&self.mods));
        let hf = thermal::hand_function(self.thermal.hand_exposure, self.thermal.shiver);
        m.fine *= hf;
        m.strength *= 0.5 + 0.5 * hf; // [NEW] grip keeps half its force with numb hands [unverified]
        m.cognition *= thermal::cognition_mult(self.thermal.core_c);
        m.cognition *= crate::pain::cognition_mult(band(self.pain));
        let a = &self.arousal;
        m.fine *= a.fine_motor(p);
        m.cognition *= a.cognition(p);
        m.speech *= a.speech(p);
        m.vision *= a.vision_cone(p);
        m.hearing *= a.hearing(p);
        let b = bac_mods(self.intox.bac_g_l);
        m.reaction /= b.reaction_time;
        m.fine *= b.fine_motor;
        m.agility *= b.balance;
        m.cognition *= b.cognition;
        let nv = self.needs_view(ctx, p);
        let (r, c) = sleep_mods(nv.awake_min, self.woke.as_ref(), p);
        m.reaction *= r;
        m.cognition *= c;
        if let Some(h) = self.needs.reserves.hunger_mods(p).filter(|_| with_needs) {
            m = caps_mul(&m, &h);
        }
        let an = anemia_factor(self.blood_volume_l(), self.blood.lost_l, self.blood.rbc_lost_l);
        m.endurance *= an;
        // s06 A.2 Exhausted(level): strength, speed, endurance *= max(0, 1 - 0.15 level)
        // (left out of the shivering capacity: needs and core change within a calm step, and the closed
        // form holds its inputs fixed over the step) [NEW]
        let ex = if with_needs { (1.0 - 0.15 * f64::from(self.exhausted_level_of(&nv))).max(0.0) } else { 1.0 };
        m.strength *= ex;
        m.speed *= ex;
        m.endurance *= ex;
        let t = self.now_min();
        for i in &self.illnesses {
            if let Some(spec) = p.illnesses.get(&i.id) {
                if i.stage(spec, t, ctx.day_min) == Stage::Sick {
                    m = caps_mul(&m, &ill_mult(i.severe));
                }
            }
        }
        let d = self.pharma.effects.drowsy;
        m.cognition *= 1.0 - d;
        m.reaction *= 1.0 - 0.5 * d; // [unverified]
        m.fine *= 1.0 - 0.3 * self.arousal.tremor(p);
        if !self.vit.conscious() || !self.vit.alive {
            m = Capacities { strength: 0.0, speed: 0.0, reaction: 0.0, agility: 0.0, fine: 0.0, endurance: 0.0, speech: 0.0, cognition: 0.0, vision: 0.0, hearing: 0.0 };
        } else if self.asleep() {
            m.vision = 0.0;
            m.speech = 0.0;
        }
        m
    }

    /// The ten capacities now.
    pub fn caps(&self, ctx: &StepCtx, p: &BodyParams) -> Capacities {
        full_caps(&self.phys, &self.wounds, &self.profile.old_wounds, self.blood.lost_l, &self.state_mult(ctx, p))
    }

    /// The we-checks sheet: capacities(sheet) == caps().
    pub fn actor_sheet(&self, ctx: &StepCtx, p: &BodyParams) -> Actor {
        let cw: Vec<_> = self.wounds.iter().filter_map(|w| w.to_check()).collect();
        let target = self.caps(ctx, p);
        let mut a = Actor::new(self.id, bake(&self.phys, &cw, self.blood.lost_l, &target, self.id));
        a.body.immunity = self.immune.keys().copied().collect();
        a.wounds = cw;
        a.blood_lost_l = self.blood.lost_l;
        a.fatigue = 1.0 - self.effort.frac();
        if self.posture.is_lying() {
            if let Ok(x) = we_checks::actor::add_condition(&a, we_checks::actor::Condition::Prone, None, 1) {
                a = x;
            }
        }
        a
    }

    fn floater(&self) -> Floater {
        Floater { kg: self.profile.kg, fat_frac: self.profile.fat_frac, height_m: self.profile.cm / 100.0, age: self.profile.age, sex: self.profile.sex }
    }

    /// Floats with head out (own buoyancy, gear, aids or someone holding).
    pub fn buoyant(&self, rho: f64, p: &BodyParams) -> bool {
        let n = buoyancy_n(&self.floater(), gear_in_water_kg(&self.clothing.armor), float_share(&self.clothing.floats), Lungs::Normal, rho);
        self.water.held_by.is_some() || n >= head_support_n(self.profile.kg, p)
    }

    fn step_met(&self, act: &BodyAction) -> f64 {
        if !self.vit.conscious() {
            return 1.0;
        }
        if self.water.in_water && self.posture == Posture::Swim {
            let mode = match self.hold_other {
                Some(h) if h.mode == SwimMode::HoldOther => SwimMode::HoldOther,
                _ => act.swim,
            };
            return swim_met(self.profile.swim, mode).max(act.met.unwrap_or(1.0));
        }
        if self.asleep() {
            // s06 3.26 step 1: met = max(1, action.met); sleep is 1.0 in the MET table
            return 1.0;
        }
        act.met.unwrap_or(1.0).max(1.0)
    }

    /// Advance the body by dt seconds; events appended to 'out'.
    pub fn step(&mut self, dt: f64, env: &we_contracts::body::BodyEnv, act: &BodyAction, ctx: &StepCtx, p: &BodyParams, out: &mut Vec<BodyEvent>) {
        if !(dt > 0.0) {
            return;
        }
        if self.vit.death_reported {
            self.t_s += dt;
            return;
        }
        if dt > CHEM_DT_S && !self.is_acute(env) && self.chem_active(p) {
            let mut done = 0.0;
            while done < dt - 1e-9 {
                let h = CHEM_DT_S.min(dt - done);
                let c = StepCtx { day_min: ctx.day_min, local_min: (ctx.local_min + done / 60.0).rem_euclid(ctx.day_min) };
                self.step(h, env, act, &c, p, out);
                done += h;
            }
            out.sort_by_key(|e| e.at);
            return;
        }
        let start_s = self.t_s;
        let start_min = self.now_min();
        self.gaps.clear();
        if env.in_water() && env.depth_m.is_none() {
            self.gaps.insert(DataGap::Depth);
        }
        // posture
        if let Some(want) = act.posture {
            if self.vit.conscious() && !self.water.in_water {
                self.posture = want;
            }
        }
        // water entry / exit
        if env.in_water() && !self.water.in_water {
            self.water.enter(env.water_c);
            if env.depth_m.unwrap_or(0.0) > p.cfg.swim_depth_frac * self.profile.cm / 100.0 {
                self.posture = Posture::Swim;
            }
            thermal::soak(&mut self.clothing);
        } else if !env.in_water() && self.water.in_water {
            let mut sink = Sink { epoch: self.epoch, out };
            self.water.leave(&self.vit, &mut sink, start_s, Cause::Climbed);
            if self.posture == Posture::Swim {
                self.posture = if self.vit.conscious() { Posture::Stand } else { Posture::LieDown };
            }
        }
        self.water.diving = act.head_under && self.water.in_water;
        if self.water.in_water && env.water_clean != Some(true) {
            // s06 3.26 step 2: wounds in water not known to be clean get dirty_water.
            for w in &mut self.wounds {
                w.dirty_water = true;
            }
        }
        let acute = self.is_acute(env);
        let mut done = 0.0;
        let mut sweat_ml = 0.0;
        let mut insensible: Option<f64> = None;
        let mut met_s = 0.0;
        while done < dt - 1e-9 {
            let h = if acute { ACUTE_DT_S.min(dt - done) } else { dt - done };
            let at0 = start_s + done;
            let met = self.step_met(act);
            met_s += met * h;
            self.fast_step(h, at0, met, env, act, ctx, p, out, &mut sweat_ml, &mut insensible);
            self.check_hold(at0 + h, out);
            done += h;
            if self.vit.death_reported {
                break;
            }
        }
        self.t_s = start_s + dt;
        let minutes = dt / 60.0;
        let avg_met = met_s / dt;
        self.slow_step(minutes, start_min, avg_met, sweat_ml, insensible, act, ctx, p, out);
        // a hold is valid for one step (s06 3.10): it lapses for both sides at the step end
        self.hold_other = None;
        self.water.held_by = None;
        out.sort_by_key(|e| e.at);
    }

    #[allow(clippy::too_many_arguments)]
    fn fast_step(&mut self, h: f64, at0: f64, met: f64, env: &we_contracts::body::BodyEnv, act: &BodyAction, ctx: &StepCtx, p: &BodyParams, out: &mut Vec<BodyEvent>, sweat_ml: &mut f64, insensible: &mut Option<f64>) {
        let at1 = at0 + h;
        // effort
        exertion::step_effort(&mut self.effort, met, h);
        // hold
        if let Some(force) = act.hold_force_n.filter(|_| self.holding || self.vit.conscious()) {
            self.holding = true;
            let caps = self.caps(ctx, p);
            let max_n = self.force_of(&caps);
            let frac = exertion::frac_needed(force, max_n);
            let hf = thermal::hand_function(self.thermal.hand_exposure, self.thermal.shiver).max(0.05);
            let out_ = if self.vit.conscious() {
                exertion::step_hold(&mut self.grip, frac, h, &[1.0 / hf], p)
            } else {
                // s06 3.5: unconscious with a hold need -> grip.left = 0, ReleasedGrip(unconscious)
                self.grip.left = 0.0;
                HoldOutcome::Released
            };
            if out_ == HoldOutcome::Released {
                self.holding = false;
                Sink { epoch: self.epoch, out }.push(BodyEventKind::ReleasedGrip, Some(if self.vit.conscious() { Cause::Hands } else { Cause::Unconscious }), at1);
            }
        } else {
            if self.holding {
                self.holding = false;
            }
            exertion::step_hold(&mut self.grip, 0.0, h, &[], p);
        }
        // thermal
        let in_water = self.water.in_water;
        let bm = bac_mods(self.intox.bac_g_l);
        let fever = fever_c(&self.wounds, p) + self.illness_fever(ctx, p);
        let inp = ThermalIn {
            in_water,
            air_c: env.air_c,
            water_c: env.water_c,
            wind: env.wind_m_s.unwrap_or(0.0),
            rh: env.rh,
            heat_w_m2: if in_water { 0.0 } else { env.heat_w_m2.unwrap_or(0.0) },
            met,
            extra_heat_w: act.extra_heat_w,
            t_set: 37.0 + fever,
            heat_loss: bm.heat_loss,
            endurance: full_caps(&self.phys, &self.wounds, &self.profile.old_wounds, self.blood.lost_l, &self.state_mult_x(ctx, p, false, &exertion::effort_mods(self.effort.frac(), p))).endurance,
        };
        let th = step_thermal(&mut self.thermal, &mut self.clothing, &self.phys, h, &inp, p);
        if th.gap_air {
            self.gaps.insert(if in_water { DataGap::WaterTemp } else { DataGap::AirTemp });
        }
        if th.gap_rh {
            self.gaps.insert(DataGap::Humidity);
        }
        *sweat_ml += th.sweat_ml;
        if let Some(i) = th.insensible_ml {
            *insensible = Some(insensible.unwrap_or(0.0) + i);
        }
        for (sig, t) in th.signals {
            self.on_thermal(sig, at0 + t, p, out);
        }
        // water
        if self.water.in_water {
            self.water.carry_s += h;
            let dice = self.dice();
            let key = self.key();
            let wi = WaterIn {
                posture: self.posture,
                depth_m: env.depth_m,
                wave_m: env.wave_m.unwrap_or(0.0),
                flow_ms: env.flow_ms.unwrap_or(0.0),
                cm: self.profile.cm,
                skill: self.profile.swim,
                buoyant: self.buoyant(env.water_density.unwrap_or(1000.0), p),
                met,
                trained: self.profile.apnea_trained,
                hand_exposure: self.thermal.hand_exposure,
                w_frac: self.effort.frac(),
                water_c: env.water_c,
                blood_down: self.blood.keeps_down(self.blood_volume_l()),
            };
            let mut k: f64 = 0.0;
            while self.water.carry_s >= 1.0 - 1e-9 {
                self.water.carry_s -= 1.0;
                k += 1.0;
                let mut sink = Sink { epoch: self.epoch, out };
                self.water.tick(&mut self.vit, &wi, &dice, &key, at0 + k.min(h), &mut sink);
            }
            self.airway = self.water.airway;
        }
        // bleeding (wounds outside the schema do not bleed, w1 3.15 c)
        let v = self.blood_volume_l();
        let valid = self.valid_wounds_first();
        {
            let mut sink = Sink { epoch: self.epoch, out };
            self.blood.step(&mut self.wounds[..valid], v, h, &self.press, &mut self.vit, at0, &mut sink);
        }
        let blood_down = self.blood.keeps_down(v);
        // compression
        {
            let mut sink = Sink { epoch: self.epoch, out };
            if let Some(a) = self.asph.step(&mut self.vit, h, at0, blood_down, p, &mut sink) {
                if !self.water.in_water {
                    self.airway = a;
                }
            }
        }
        // arousal
        self.arousal.step(act.threat, h, at1, p);
        // s06 3.26 step 6: on land, alive, unconscious: unconscious_s += dt (every cause)
        if !self.water.in_water && self.vit.alive && self.vit.unconscious() {
            self.vit.unconscious_s += h;
        }
        // waking from shock after shock_wake_s with the class back below 3 and status not Unconscious/Dead
        if self.vit.loc_cause == Some(LocCause::Shock) && crate::bleeding::shock_class_of(self.blood.lost_l, v) < 3 && !blood_down && self.vit.unconscious_s >= p.shock_wake_s {
            self.vit.wake(Cause::Rested, &mut Sink { epoch: self.epoch, out }, at1);
        }
        // waking from blood loss when below the faint threshold again (transfusion/restoration)
        if self.vit.loc_cause == Some(LocCause::BloodLoss) && self.vit.alive && !blood_down {
            self.vit.wake(Cause::Rested, &mut Sink { epoch: self.epoch, out }, at1);
        }
        // heat/cold faints lift when the core is back in range
        let core = self.thermal.core_c;
        // s06 3.26 step 6: Hypothermia wakes at core >= 28, Heatstroke below 39; never while the blood loss keeps it down
        if self.vit.alive
            && !blood_down
            && ((self.vit.loc_cause == Some(LocCause::Hypothermia) && core >= thermal::UNCONSCIOUS_C) || (self.vit.loc_cause == Some(LocCause::Heatstroke) && core < 39.0))
        {
            self.vit.wake(Cause::Rested, &mut Sink { epoch: self.epoch, out }, at1);
        }
        if !self.vit.conscious() && !self.water.in_water && !self.posture.is_lying() {
            self.posture = Posture::LieDown;
            Sink { epoch: self.epoch, out }.push(BodyEventKind::Prone, Some(Cause::Unconscious), at1);
        }
    }

    fn illness_fever(&self, ctx: &StepCtx, p: &BodyParams) -> f64 {
        let t = self.now_min();
        self.illnesses
            .iter()
            .filter(|i| p.illnesses.get(&i.id).is_some_and(|s| i.stage(s, t, ctx.day_min) == Stage::Sick))
            .map(|i| ill_fever(i.severe))
            .fold(0.0, f64::max)
    }

    fn on_thermal(&mut self, sig: ThermalSignal, at: f64, p: &BodyParams, out: &mut Vec<BodyEvent>) {
        let mut sink = Sink { epoch: self.epoch, out };
        match sig {
            ThermalSignal::Hypothermia => sink.push(BodyEventKind::Hypothermia, Some(Cause::Hypothermia), at),
            ThermalSignal::FaintCold => self.vit.faint(LocCause::Hypothermia, &mut sink, at),
            ThermalSignal::DeathCold => self.vit.die(DeathCause::Hypothermia, &mut sink, at),
            ThermalSignal::HeatExhaustion => {
                sink.push(BodyEventKind::HeatExhaustion, Some(Cause::Heatstroke), at);
                let (a, b) = p.heat_exhaustion_mults;
                let mut m = caps_one();
                // s06 8.4: endurance 0.8, cognition 0.95
                m.endurance = a;
                m.cognition = b;
                self.mods.retain(|x| x.name != ModName::HeatExhaustion);
                self.mods.push(Mod { name: ModName::HeatExhaustion, until_s: Some(at + 3600.0), mult: m, cough: false });
            }
            ThermalSignal::Heatstroke => {
                sink.push(BodyEventKind::Heatstroke, Some(Cause::Heatstroke), at);
                self.vit.faint(LocCause::Heatstroke, &mut sink, at);
            }
            ThermalSignal::DeathHeat => self.vit.die(DeathCause::Heatstroke, &mut sink, at),
            ThermalSignal::HandsNumb => sink.push(BodyEventKind::HandsNumb, Some(Cause::Hypothermia), at),
            ThermalSignal::Frostbite(part, sev) => {
                sink.push(BodyEventKind::Frostbite { part }, Some(Cause::Frost), at);
                let since = sink.instant(at);
                let id = WoundId::derived(("frost", self.id, part, sev));
                self.wounds.retain(|w| !(w.part == part && w.kind == WoundKind::Frost));
                self.wounds.push(Wound::new(id, part, WoundKind::Frost, sev, 0.0, since));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn slow_step(&mut self, minutes: f64, start_min: f64, met: f64, sweat_ml: f64, insensible: Option<f64>, act: &BodyAction, ctx: &StepCtx, p: &BodyParams, out: &mut Vec<BodyEvent>) {
        let now_min = start_min + minutes;
        let at = self.t_s;
        let dice = self.dice();
        let key = self.key();
        let judge = Judge::standard();
        // alcohol
        let r = widmark_r(self.profile.sex);
        self.intox.step(minutes, now_min, r, self.profile.kg);
        if let Some((dose_mg, ep, n)) = self.intox.lethal_roll_due(r, self.profile.kg) {
            let sheet = self.actor_sheet(ctx, p);
            if let Ok(res) = judge.save_poison(&sheet, dose_mg, 1.0, &dice, &key.sub(("alcohol", (ep * 60_000.0) as i64, n))) {
                if res.effect == we_checks::saves::SaveEffect::Lethal {
                    self.vit.die(DeathCause::Alcohol, &mut Sink { epoch: self.epoch, out }, at);
                }
            }
        }
        if self.intox.bac_g_l >= UNCONSCIOUS_BAC && self.vit.conscious() {
            self.vit.faint(LocCause::Alcohol, &mut Sink { epoch: self.epoch, out }, at);
        } else if self.vit.loc_cause == Some(LocCause::Alcohol) && self.intox.bac_g_l < BAC_WAKE && self.vit.alive && !self.blood.keeps_down(self.blood_volume_l()) {
            self.vit.wake(Cause::Rested, &mut Sink { epoch: self.epoch, out }, at);
        }
        if bac_mods(self.intox.bac_g_l).vomit && !self.intox.vomit_told {
            self.intox.vomit_told = true;
            self.vomit_pending += 1;
            Sink { epoch: self.epoch, out }.push(BodyEventKind::Vomit, Some(Cause::Alcohol), at);
        }
        // substances
        if let Some(table) = p.cfg.substances.as_ref() {
            self.pharma_step(table, now_min, at, ctx, p, &judge, &dice, &key, out);
        }
        // needs ledger
        let losses = StepLosses {
            met,
            sweat_ml,
            vomit: std::mem::take(&mut self.vomit_pending),
            diarrhea: std::mem::take(&mut self.diarrhea_pending),
            diuresis_ml: self.intox.take_diuresis_ml(),
            insensible_ml: insensible,
            extra_kcal_day: self.extra_kcal_day,
        };
        let (evs, death) = self.needs.reserves.step(minutes, &losses, ctx.day_min, p);
        {
            let mut sink = Sink { epoch: self.epoch, out };
            for e in evs {
                sink.push(e, None, at);
            }
            if let Some(d) = death {
                self.vit.die(d, &mut sink, at);
            }
        }
        // blood restoration while nothing bleeds
        if !self.wounds.iter().any(crate::bleeding::bleeding_active) {
            let v = self.blood_volume_l();
            self.blood.restore(minutes, ctx.day_min, v);
        }
        // healing
        let nutrition = if self.needs.reserves.store_kcal >= 0.0 { 1.0 } else { 0.5 };
        {
            let ep = epoch_min(self.epoch);
            let hc = HealCtx { dice: &dice, key: key.sub("heal"), day_min: ctx.day_min, nutrition, params: p };
            let mut sink = Sink { epoch: self.epoch, out };
            // w1 3.15 c: wounds outside the schema neither heal nor bleed; they stay after the valid ones
            let valid = self.valid_wounds_first();
            let unfit = self.wounds.split_off(valid);
            step_healing(&mut self.wounds, start_min, minutes, &hc, &mut self.vit, &|m| (m - ep) * 60.0, &mut sink);
            self.wounds.extend(unfit);
        }
        let ids: Vec<WoundId> = self.wounds.iter().map(|w| w.id).collect();
        self.press.retain(|k, _| ids.contains(k));
        // illness
        self.illness_step(start_min, now_min, ctx, p, &dice, &key, out);
        // sleep
        self.sleep_step(minutes, now_min, act, ctx, p, &dice, &key, out);
        // after-drowning, heat exhaustion and other mods expire
        let t = self.t_s;
        self.mods.retain(|m| m.until_s.is_none_or(|u| u > t));
        if let Some(w) = self.woke.as_mut() {
            w.left_min = (w.left_min - minutes).max(0.0);
        }
        // pain
        let nv = self.needs_view(ctx, p);
        // Thirst hurts as it is felt (s06 3.26 "thirst levels from needs": the felt level, the one an
        // observation reports): water drunk and still in the gut already quenches it.
        let st = PainStates { cold_hands: self.thermal.hand_exposure, hangover: self.intox.hangover(now_min), hunger_level: nv.food_level, thirst_level: nv.felt_water_level, heat: self.thermal.heat_pain };
        let analgesia = 1.0 - (1.0 - bac_mods(self.intox.bac_g_l).analgesia) * (1.0 - self.pharma.effects.analgesia);
        self.pain = pain_level(&self.wounds, &st, analgesia, self.arousal.level);
        // the physical body follows the energy ledger's mass
        self.sync_mass();
        // s06 3.26 step 7: an alcohol/substance faint on land lies the body down
        if !self.vit.conscious() && !self.water.in_water && !self.posture.is_lying() {
            self.posture = Posture::LieDown;
            Sink { epoch: self.epoch, out }.push(BodyEventKind::Prone, Some(Cause::Unconscious), at);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn pharma_step(&mut self, table: &SubstanceTable, now_min: f64, at: f64, ctx: &StepCtx, p: &BodyParams, judge: &Judge, dice: &DiceSource, key: &RollKey, out: &mut Vec<BodyEvent>) {
        if !self.pharma.update(table, self.profile.kg, now_min).is_empty() {
            self.gaps.insert(DataGap::Substance);
        }
        for (s, dose, ld50, ep) in self.pharma.lethal_due(table, now_min) {
            let sheet = self.actor_sheet(ctx, p);
            if let Ok(res) = judge.save_poison(&sheet, dose, ld50, dice, &key.sub(("poison", s.as_str(), (ep * 60_000.0) as i64, (dose * 1000.0) as i64))) {
                if res.effect == we_checks::saves::SaveEffect::Lethal {
                    self.vit.die(DeathCause::Poison, &mut Sink { epoch: self.epoch, out }, at);
                }
            }
        }
        let e = self.pharma.effects.clone();
        let th = p.cfg.substance_event_at;
        for s in self.pharma.substances() {
            let told = self.pharma.told.entry(s).or_insert((false, false));
            if e.vomit >= th && !told.0 {
                told.0 = true;
                self.vomit_pending += 1;
                Sink { epoch: self.epoch, out }.push(BodyEventKind::Vomit, Some(Cause::Substance), at);
            }
            if e.seizure >= th && !told.1 {
                told.1 = true;
                let mut sink = Sink { epoch: self.epoch, out };
                sink.push(BodyEventKind::Seizure, Some(Cause::Substance), at);
                self.vit.faint(LocCause::Substance, &mut sink, at);
            }
        }
        if e.drowsy >= DROWSY_OUT && self.vit.conscious() {
            self.vit.faint(LocCause::Substance, &mut Sink { epoch: self.epoch, out }, at);
        } else if self.vit.loc_cause == Some(LocCause::Substance) && e.drowsy < 0.5 && e.seizure < th && self.vit.alive && !self.blood.keeps_down(self.blood_volume_l()) {
            self.vit.wake(Cause::Rested, &mut Sink { epoch: self.epoch, out }, at);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn illness_step(&mut self, start_min: f64, now_min: f64, ctx: &StepCtx, p: &BodyParams, dice: &DiceSource, key: &RollKey, out: &mut Vec<BodyEvent>) {
        let ep = epoch_min(self.epoch);
        let mut over = Vec::new();
        for i in &self.illnesses {
            let Some(spec) = p.illnesses.get(&i.id) else { continue };
            let d0 = i.days_passed(start_min, ctx.day_min);
            let d1 = i.days_passed(now_min, ctx.day_min);
            for d in (d0 + 1)..=d1 {
                let day_min = i.since + d as f64 * ctx.day_min;
                let at = (day_min - ep) * 60.0;
                let st = i.stage(spec, day_min, ctx.day_min);
                if st == Stage::Sick {
                    self.diarrhea_pending += spec.diarrhea_per_day;
                    if i.severe {
                        let pd = daily_p_roll(crate::illness::daily_death_p(spec, i.days));
                        if pd > 0 && dice.roll(&key.sub(("ill", i.id, d)), 10_000) <= pd {
                            self.vit.die(DeathCause::Illness(i.id), &mut Sink { epoch: self.epoch, out }, at);
                        }
                    }
                }
            }
            if i.stage(spec, now_min, ctx.day_min) == Stage::Over {
                let at = (i.over_at(spec, ctx.day_min) - ep) * 60.0;
                over.push((i.id, at, spec.immunity_days.map(|d| i.over_at(spec, ctx.day_min) + f64::from(d) * ctx.day_min)));
            }
        }
        for (id, at, until) in over {
            self.illnesses.retain(|x| x.id != id);
            self.immune.insert(id, until);
            Sink { epoch: self.epoch, out }.push(BodyEventKind::Recovered { id }, Some(Cause::Illness), at);
        }
        self.immune.retain(|_, u| u.is_none_or(|u| u > now_min));
    }

    #[allow(clippy::too_many_arguments)]
    fn sleep_step(&mut self, minutes: f64, now_min: f64, act: &BodyAction, ctx: &StepCtx, p: &BodyParams, dice: &DiceSource, key: &RollKey, out: &mut Vec<BodyEvent>) {
        let at = self.t_s;
        let asleep = self.needs.sleep.asleep_at(now_min);
        if self.asleep_told && !asleep {
            self.asleep_told = false;
            let stage = sleep_stage((now_min - self.needs.sleep.since).max(0.0));
            let lvl = self.needs_view(ctx, p).sleep_level;
            let total = inertia_min(stage, lvl, p);
            self.woke = Some(Woke { stage, total_min: total, left_min: total });
            Sink { epoch: self.epoch, out }.push(BodyEventKind::Woke, Some(Cause::Rested), at);
        } else if !self.asleep_told && asleep {
            self.asleep_told = true;
            Sink { epoch: self.epoch, out }.push(BodyEventKind::FellAsleep, Some(Cause::Exhausted), at);
        }
        if !asleep && self.vit.conscious() && !self.water.in_water {
            let nv = self.needs_view(ctx, p);
            let posture = match self.posture {
                Posture::LieDown | Posture::LieUp => DozePosture::Lying,
                Posture::Sit | Posture::Kneel => DozePosture::Sitting,
                _ if act.met.unwrap_or(1.0) > 1.5 => DozePosture::Moving,
                _ => DozePosture::Standing,
            };
            let ph = crate::sleep::involuntary_chance(nv.sleepy_pm, posture, self.arousal.level, p);
            if ph > 0.0 {
                let pstep = 1.0 - we_core::math::powf(1.0 - ph.min(1.0), minutes * 60.0 / DOZE_HAZARD_S);
                if f64::from(dice.roll(&key.sub(("doze", self.ms_key())), 10_000)) <= (pstep * 10_000.0).round() {
                    let q = crate::sleep::sleep_quality(act.bare_ground, self.thermal.core_c, self.pain, act.ambient_db, p);
                    self.needs.sleep = self.needs.sleep.apply_sleep(now_min, 8.0 * ctx.day_min / 24.0, Some(q));
                    self.asleep_told = true;
                    Sink { epoch: self.epoch, out }.push(BodyEventKind::FellAsleep, Some(Cause::Exhausted), at);
                }
            }
        }
    }

    // ----- commands -----

    /// Eat food (kcal, water in it).
    pub fn eat(&mut self, kcal: f64, water_ml: f64) {
        self.needs.reserves.eat(kcal, water_ml);
    }
    /// Drink water; dirty water may carry a waterborne illness (rolled with the body's dice).
    pub fn drink(&mut self, ml: f64, sea: bool, dirty: bool, p: &BodyParams) -> Option<IllnessId> {
        self.needs.reserves.drink(ml, sea);
        self.blood.drank_ml += ml;
        if !dirty {
            return None;
        }
        let dice = self.dice();
        let key = self.key().sub(("dirty", self.ms_key()));
        let waterborne: Vec<IllnessId> = p.illnesses.iter().filter(|(_, s)| s.waterborne).map(|(k, _)| *k).collect();
        waterborne.into_iter().find(|&id| self.catch(id, 1, 1.0, p, &dice, &key))
    }
    /// Alcohol: grams of ethanol, fed or fasted.
    pub fn alcohol(&mut self, g: f64, fed: bool) {
        let m = self.now_min();
        self.intox.drink(g, fed, m);
    }
    /// Take a substance dose.
    pub fn dose(&mut self, substance: &str, mg: f64) {
        let t = self.now_min();
        self.pharma.doses.push(Dose { substance: substance.to_string(), mg, t_min: t });
    }
    /// An antidote blocks a substance by a share.
    pub fn antidote(&mut self, substance: &str, block: f64) {
        let e = self.pharma.antidotes.entry(substance.to_string()).or_insert(0.0);
        *e = e.max(block.clamp(0.0, 1.0));
    }
    /// Fall asleep for 'minutes' (None = 8 h of the world day).
    pub fn fall_asleep(&mut self, minutes: Option<f64>, quality: Option<f64>, ctx: &StepCtx, out: &mut Vec<BodyEvent>) {
        if !self.vit.conscious() || self.asleep() {
            return;
        }
        let m = minutes.unwrap_or(8.0 * ctx.day_min / 24.0);
        self.needs.sleep = self.needs.sleep.apply_sleep(self.now_min(), m, quality);
        self.asleep_told = true;
        Sink { epoch: self.epoch, out }.push(BodyEventKind::FellAsleep, None, self.t_s);
    }
    /// Wake now (forced).
    pub fn wake(&mut self, cause: Cause, ctx: &StepCtx, p: &BodyParams, out: &mut Vec<BodyEvent>) {
        if !self.asleep() {
            return;
        }
        let now = self.now_min();
        let stage = sleep_stage(now - self.needs.sleep.since);
        let lvl = self.needs_view(ctx, p).sleep_level;
        self.needs.sleep = self.needs.sleep.wake_at(now);
        let total = inertia_min(stage, lvl, p);
        self.woke = Some(Woke { stage, total_min: total, left_min: total });
        self.asleep_told = false;
        Sink { epoch: self.epoch, out }.push(BodyEventKind::Woke, Some(cause), self.t_s);
    }
    /// A sound reaches a sleeper: rolls the wake chance; true when woken.
    pub fn hear_sound(&mut self, db: f64, meaningful: bool, ambient_db: Option<f64>, ctx: &StepCtx, p: &BodyParams, out: &mut Vec<BodyEvent>) -> bool {
        if !self.asleep() || !self.vit.conscious() {
            return false;
        }
        let stage = sleep_stage(self.now_min() - self.needs.sleep.since);
        let lvl = self.needs_view(ctx, p).sleep_level;
        let th = wake_threshold_db(stage, self.profile.age, lvl, self.intox.bac_g_l, meaningful, p);
        let pw = wake_chance(db, th, ambient_db, p);
        let roll = self.dice().roll(&self.key().sub(("sound", self.ms_key(), (db * 10.0) as i64)), 10_000);
        if f64::from(roll) <= (pw * 10_000.0).round() {
            self.wake(Cause::Sound, ctx, p, out);
            true
        } else {
            false
        }
    }
    /// Add a wound (combat, falls, burns...).
    pub fn add_wound(&mut self, w: Wound, out: &mut Vec<BodyEvent>) {
        let at = self.t_s;
        let mut sink = Sink { epoch: self.epoch, out };
        if w.severity >= 5 && matches!(w.part, BodyPart::Head | BodyPart::Neck | BodyPart::Chest) {
            self.vit.die(DeathCause::Wound, &mut sink, at);
        }
        self.wounds.retain(|x| x.id != w.id);
        self.wounds.push(w);
    }
    /// A we-checks wound record (from resolve_damage).
    pub fn add_check_wound(&mut self, w: &we_checks::actor::Wound, out: &mut Vec<BodyEvent>) {
        let now = self.now();
        self.add_wound(Wound::from_check(w, now), out);
    }
    /// Fall from height onto a surface.
    pub fn fall(&mut self, height_m: f64, surface: crate::injury::FallSurface, out: &mut Vec<BodyEvent>) -> crate::injury::FallResult {
        let r = crate::injury::fall(&self.phys, height_m, surface, we_checks::body_ref::G, None, &self.dice(), &self.key().sub(("fall", self.ms_key())), self.now());
        if let Some(w) = r.wound.clone() {
            self.add_wound(w, out);
        }
        if !self.posture.is_lying() {
            self.posture = Posture::LieDown;
            Sink { epoch: self.epoch, out }.push(BodyEventKind::Prone, Some(Cause::Fall), self.t_s);
        }
        r
    }
    /// Burn by a radiant flux over exposed parts.
    pub fn burn(&mut self, flux_kw_m2: f64, seconds: f64, parts: &[BodyPart], side_share: f64, out: &mut Vec<BodyEvent>) -> crate::injury::BurnResult {
        let r = crate::injury::burn(&self.phys, flux_kw_m2, seconds, parts, side_share, &self.key().sub(("burn", self.ms_key())), self.now());
        for w in r.wounds.clone() {
            self.add_wound(w, out);
        }
        if r.burn_shock {
            Sink { epoch: self.epoch, out }.push(BodyEventKind::BurnShock, Some(Cause::Burn), self.t_s);
        }
        r
    }
    /// First aid with a degree the caller already rolled: press (PRESS_FACTOR 0.2), bandage (degree; severity-5
    /// floor), tourniquet (all wounds on the limb), legs up. See care::aid_by for the helper's own check.
    pub fn aid(&mut self, kind: we_contracts::scales::AidKind, wound: Option<WoundId>, degree: we_core::scale::Degree) -> bool {
        use we_contracts::scales::AidKind;
        match kind {
            AidKind::LegsUp => {
                self.blood.legs_up = true;
                true
            }
            _ => {
                let Some(id) = wound else { return false };
                let Some(w) = self.wounds.iter().find(|w| w.id == id) else { return false };
                let (on_limb, part) = (w.on_limb(), w.part);
                match kind {
                    AidKind::Press => {
                        self.press.insert(id, crate::bleeding::PRESS_FACTOR);
                        true
                    }
                    AidKind::Bandage => self.apply_bandage(id, degree),
                    AidKind::Tourniquet => on_limb && self.tourniquet_part(part),
                    AidKind::LegsUp => true,
                }
            }
        }
    }
    /// Surgical care of a wound (stops sepsis progression, best healing).
    pub fn surgery(&mut self, id: WoundId) -> bool {
        match self.wounds.iter_mut().find(|w| w.id == id) {
            Some(w) => {
                w.treated = we_contracts::scales::Treatment::Surgical;
                w.cleaned = true;
                w.bleed_ml_min = 0.0;
                true
            }
            None => false,
        }
    }
    pub fn release_tourniquet(&mut self, id: WoundId) {
        if let Some(w) = self.wounds.iter_mut().find(|w| w.id == id) {
            w.tourniquet_s = None;
        }
    }
    /// Chest compression (crush, choke): ventilation share for seconds.
    pub fn compress_chest(&mut self, vent: f64, seconds: f64) {
        self.asph.compress(vent, seconds);
    }
    /// Fear from a save (s06 3.17).
    pub fn fear(&mut self, state: FearState, p: &BodyParams) {
        let t = self.t_s;
        self.arousal.apply_fear(state, t, p);
    }
    /// A faint laid on by a fight (w3 3.15 body_faint): unconscious at the body clock from `cause` (Shock for a
    /// failed shock save, Asphyxia for a choke), the Faint event goes to `out`; the unconscious time starts at
    /// `FIGHT_FAINT_ON_S` so the body counts as out before its next step. False when the body was not conscious
    /// (nothing changes).
    pub fn faint_from_fight(&mut self, cause: LocCause, out: &mut Vec<BodyEvent>) -> bool {
        if !self.vit.alive || !self.vit.conscious() {
            return false;
        }
        let at = self.t_s;
        self.vit.faint(cause, &mut Sink { epoch: self.epoch, out }, at);
        self.vit.unconscious_s = FIGHT_FAINT_ON_S;
        true
    }
    /// The fight's faint ends (w3 3.15 body_faint: a shock save that held, a choked-out body that came to): the
    /// body wakes with a Woke event in `out` (cause Shock after a shock faint, Breathing after a choke). Only
    /// these two faints are ended. A body its blood loss keeps down does not wake: its faint goes on as a
    /// blood-loss faint, which ends when the blood is back. True only when the body woke.
    /// The end of an asphyxia faint is the end of its hypoxia debt (s06 3.11: that faint lasts until the debt is
    /// 0), so the fight's shorter wait settles the debt too: a body left awake above the faint line would not faint
    /// from the next choke.
    pub fn wake_from_fight(&mut self, out: &mut Vec<BodyEvent>) -> bool {
        if !self.vit.alive {
            return false;
        }
        let cause = match self.vit.loc_cause {
            Some(LocCause::Shock) => Cause::Shock,
            Some(LocCause::Asphyxia) => Cause::Breathing,
            _ => return false,
        };
        if cause == Cause::Breathing {
            self.asph.hypoxia_s = 0.0;
            // With no debt and no load the asphyxia step leaves the airway alone, so it is opened here.
            if self.asph.crush.is_none() && !self.water.in_water {
                self.airway = AirwayState::Normal;
            }
        }
        let (at, blood_down) = (self.t_s, self.blood.keeps_down(self.blood_volume_l()));
        self.vit.end_faint(blood_down, cause, &mut Sink { epoch: self.epoch, out }, at)
    }
    /// A death in a fight (w3 3.15): the body dies of `cause` at its clock, the Death event goes to `out`. False
    /// when it was dead already (nothing changes).
    pub fn die_from_fight(&mut self, cause: DeathCause, out: &mut Vec<BodyEvent>) -> bool {
        if !self.vit.alive {
            return false;
        }
        let at = self.t_s;
        self.vit.die(cause, &mut Sink { epoch: self.epoch, out }, at);
        true
    }
    /// Someone holds this body up in water for the next step. Only for a body that is in water already (s06 3.10,
    /// checked by `care::hold_in_water`): entering water starts a new immersion, which nobody holds yet.
    pub fn hold_in_water(&mut self, by: Option<ActorId>) {
        self.water.held_by = by;
    }
    /// Rescue from water arrest: resuscitation roll; on success the body lives with after-drowning mods.
    pub fn rescue(&mut self, out: &mut Vec<BodyEvent>) -> Option<crate::water::Resuscitation> {
        if !self.water.arrest && self.water.under_s <= 0.0 {
            return None;
        }
        let limit = crate::water::apnea_s(1.0, 0.0, self.profile.apnea_trained);
        let r = resuscitate(self.water.under_s, self.water.water_c, limit, &self.dice(), &self.key());
        let at = self.t_s;
        let mut sink = Sink { epoch: self.epoch, out };
        if self.water.arrest {
            if r.alive && !self.vit.death_reported {
                self.vit.alive = true;
                self.vit.death_cause = None;
                self.water.arrest = false;
                self.water.hypoxic_s = 0.0;
                self.vit.wake(Cause::Rescued, &mut sink, at);
            } else {
                self.vit.die(DeathCause::Drowning, &mut sink, at);
            }
        }
        if let Some((secs, speech, endur, strength, cog)) = after_mods(r.grade) {
            let mut m = caps_one();
            m.speech = speech;
            m.endurance = endur;
            m.strength = strength;
            m.cognition = cog;
            self.mods.retain(|x| x.name != ModName::AfterDrowning);
            self.mods.push(Mod { name: ModName::AfterDrowning, until_s: Some(at + secs), mult: m, cough: true });
        }
        Some(r)
    }
    /// Contact with the sick: one disease save per illness with n contacts (s06 3.15).
    pub fn expose(&mut self, id: IllnessId, contacts: u32, mult: f64, p: &BodyParams) -> bool {
        let dice = self.dice();
        let key = self.key().sub(("expose", self.ms_key()));
        self.catch(id, contacts, mult, p, &dice, &key)
    }
    fn catch(&mut self, id: IllnessId, n: u32, mult: f64, p: &BodyParams, dice: &DiceSource, key: &RollKey) -> bool {
        let Some(spec) = p.illnesses.get(&id) else { return false };
        if self.illnesses.iter().any(|i| i.id == id) || self.immune.contains_key(&id) || n == 0 {
            return false;
        }
        let v = crate::illness::effective_virulence(spec.virulence, n, mult);
        let ctx = StepCtx::default();
        let sheet = self.actor_sheet(&ctx, p);
        let Ok(res) = Judge::standard().save_disease(&sheet, id, v, dice, &key.sub(("disease", id))) else { return false };
        if res.success {
            return false;
        }
        let severe = res.effect == we_checks::saves::SaveEffect::Severe;
        let days = illness_days(spec, dice.unit(&key.sub(("days", id))));
        self.illnesses.push(Illness { id, since: self.now_min(), days, severe });
        true
    }
    /// Mover view for locomotion (s06 3.7) from the current capacities.
    ///
    /// Spent effort counts once: `speed_cap` is the speed capacity without `effort_mods`, because the
    /// formulas of s06 3.6 and 3.7 multiply by `effort_speed` themselves (also the speeds that water
    /// limits and the power of a drag). `caps().speed` is `speed_cap * effort_speed`. `strength` holds
    /// the effort already, so `max_force_n` gets the factor 1.
    pub fn mover_view(&self, load_kg: f64, ctx: &StepCtx, p: &BodyParams) -> crate::locomotion::MoverView {
        let mut effort = exertion::effort_mods(self.effort.frac(), p);
        let effort_speed = std::mem::replace(&mut effort.speed, 1.0);
        let c = full_caps(&self.phys, &self.wounds, &self.profile.old_wounds, self.blood.lost_l, &self.state_mult_x(ctx, p, true, &effort));
        let healthy = Capacities::of_body(&self.phys);
        crate::locomotion::MoverView {
            age: self.profile.age,
            height_m: self.profile.cm / 100.0,
            mass_kg: self.profile.kg,
            speed_cap: c.speed,
            healthy_speed_cap: healthy.speed,
            effort_speed,
            lying: self.posture.is_lying(),
            agility: c.agility,
            strength: c.strength,
            swim_skill: self.profile.swim,
            load_frac: load_kg / self.profile.kg.max(1.0),
        }
    }
    /// Speech budget of the body for a window (s06 3.22).
    pub fn speech_budget(&self, seconds: f64, volume: we_contracts::scales::Volume, ctx: &StepCtx, p: &BodyParams) -> we_contracts::body::SpeechBudget {
        let sev = |part: BodyPart| self.wounds.iter().filter(|w| w.part == part).map(|w| w.severity).max().unwrap_or(0);
        let silenced = !self.vit.alive || !self.vit.conscious() || self.asleep() || (self.water.in_water && self.water.head != HeadPos::Above) || matches!(self.airway, AirwayState::Held | AirwayState::Choking | AirwayState::None);
        let cs = thermal::cold_shock(self.water.in_water, self.water.water_c, self.water.immersed_s);
        let inp = crate::speech::SpeechInput {
            breath: Some(exertion::breath(&self.effort, None, false, p)),
            chest_sev: sev(BodyPart::Chest),
            neck_sev: sev(BodyPart::Neck),
            head_sev: sev(BodyPart::Head),
            shock_class: crate::bleeding::shock_class_of(self.blood.lost_l, self.blood_volume_l()),
            arousal: self.arousal.level,
            shiver: self.thermal.shiver,
            bac: self.intox.bac_g_l,
            pain: self.pain,
            speech_cap: self.caps(ctx, p).speech / Capacities::of_body(&self.phys).speech.max(1e-9),
            silenced,
            extra_mult: cs.speech_mult * mods_product(&self.mods).speech.min(1.0),
        };
        crate::speech::speech_budget(&inp, seconds, volume, p)
    }
    /// The body's bmi-independent skin area, m2.
    pub fn bsa_m2(&self) -> f64 {
        bsa_m2(&self.phys)
    }
    /// \[NEW\] 8.10 age the body to `new_age` years (the identity age: the caller calls it as the
    /// person ages, e.g. at the daily tick or on a birthday). The profile regrows along its
    /// percentiles (`BodyProfile::grow`) and everything built from the age follows it:
    /// * reserves: age and height. A child (younger than `GROWTH_END_Y` before the call) adds the
    ///   growth of its curve mass up to `GROWTH_END_Y` as tissue. The fat part is the change of the
    ///   fat of the reference body (`kg0` at the Deurenberg share of its height and age), the rest is
    ///   lean, and `kg0` and `lean0_kg` follow, so a deficit or surplus of the ledger is kept and the
    ///   result does not depend on how the years are split into calls. The share is the one
    ///   `make_profile` gives, with its step at 16 (child to adult formula): there tissue changes from
    ///   fat to lean or back at the same mass. From `GROWTH_END_Y` on, also inside one call, the
    ///   height stays and the mass is the ledger's: it changes only by energy balance.
    /// * total body water `tbw0_l` (Watson) and the water norm (`water_norm_for`) of the new age.
    /// * effort: VO2max of the new age, W'0 of the mass (the W' balance keeps its share).
    /// * the physical body (`phys`) of the new profile, whose mass is the ledger's mass.
    ///
    /// BMR and the food and water capacities follow, since they are computed from the reserves.
    ///
    /// All or nothing: on Err (a profile the physical body refuses) the body keeps its age and its
    /// reserves, so a caller that retries every day does not add the same growth again.
    pub fn grow_to(&mut self, new_age: f64) -> Result<(), CheckError> {
        self.sync_mass();
        let growing = self.profile.age < GROWTH_END_Y;
        // The growth ends inside this call: grow up to its end first, then age as an adult.
        let grown = self.profile.grow(if growing && new_age > GROWTH_END_Y { GROWTH_END_Y } else { new_age })?;
        let mut r = self.needs.reserves.clone();
        if growing {
            let fat_ref = |kg0: f64, at: &BodyProfile| kg0 * deurenberg_fat(kg0 / (at.cm / 100.0 * at.cm / 100.0), at.age, at.sex);
            let dk = grown.kg - self.profile.kg;
            let kg0 = (r.kg0 + dk).max(1e-3);
            let d_fat = fat_ref(kg0, &grown) - fat_ref(r.kg0, &self.profile);
            // A body with less fat than its reference sheds gives up only what it has; the mass still
            // grows by dk. (Only then can the split of the years show in fat and lean.)
            let fat_gain = d_fat.max(-r.fat_kg);
            r.fat_kg += fat_gain;
            r.lean_kg = (r.lean_kg + dk - fat_gain).max(0.0);
            r.kg = r.fat_kg + r.lean_kg;
            r.kg0 = kg0;
            r.lean0_kg = (r.lean0_kg + dk - d_fat).max(1e-3);
        }
        let mut np = if grown.age < new_age { grown.grow(new_age)? } else { grown };
        r.age = np.age;
        r.cm = np.cm;
        r.tbw0_l = crate::needs::tbw_l(r.kg0, r.cm, r.age, r.sex);
        if !r.kleiber {
            r.water_norm_ml_day = crate::needs::water_norm_for(r.kg, r.age, r.sex);
        }
        if r.kg > 0.0 {
            np.kg = r.kg;
            np.fat_frac = (r.fat_kg / r.kg).clamp(0.03, 0.6);
        }
        let phys = np.phys()?;
        let fresh = exertion::fresh_effort(np.age, np.sex, np.fitness, np.kg);
        let share = self.effort.frac();
        self.effort.vo2max = fresh.vo2max;
        self.effort.w0_j = fresh.w0_j;
        self.effort.w_bal_j = fresh.w0_j * share;
        self.effort.mass_kg = fresh.mass_kg;
        self.needs.reserves = r;
        self.phys = phys;
        self.profile = np;
        Ok(())
    }
    /// \[NEW\] The physical body follows the energy ledger (integration v2, T1): the mass of the
    /// profile, of the checks body (`phys`) and of the effort state is the reserves' mass, and the
    /// profile's fat share is the reserves' (clamped to the profile range 0.03..=0.6). Called at the
    /// end of every step and by `grow_to`; a no-op while the mass is unchanged.
    pub fn sync_mass(&mut self) {
        let r = &self.needs.reserves;
        let kg = r.kg;
        if !(kg.is_finite() && kg > 0.0) {
            return;
        }
        if kg != self.profile.kg || kg != self.phys.mass_kg || kg != self.effort.mass_kg {
            if self.effort.mass_kg > 0.0 {
                let k = kg / self.effort.mass_kg;
                self.effort.w0_j *= k;
                self.effort.w_bal_j *= k;
            }
            self.effort.mass_kg = kg;
            self.phys.mass_kg = kg;
            self.profile.kg = kg;
        }
        self.profile.fat_frac = (r.fat_kg / kg).clamp(0.03, 0.6);
    }
    /// \[NEW\] Energy a calm step of `minutes` world minutes with `act` spends, kcal: the reserves'
    /// `spend_kcal` at the MET the body takes for the step (`act.met`, 1 asleep or unconscious, the
    /// swim MET in deep water) plus the life subsystem's extra demand. A ration of this much plus
    /// `Reserves::owed_kcal` keeps the body's mass (integration v2, T1). A step cut into chemistry or
    /// acute pieces re-reads the MET per piece, so this is exact for one calm piece only.
    pub fn spend_kcal(&self, minutes: f64, act: &BodyAction) -> f64 {
        self.needs.reserves.spend_kcal(minutes, self.step_met(act), self.extra_kcal_day)
    }
    /// Maximal force of a hand at these capacities, N (s06 3.5). The strength holds the effort and the
    /// cold hands already, so both factors are 1 (each counts once, DECISIONS 59).
    fn force_of(&self, caps: &Capacities) -> f64 {
        exertion::max_force_n(caps.strength, self.profile.kg, 1.0, None)
    }
    /// \[NEW\] What the body can take into its hands and carry now (s09 3.18 hold check), from the same
    /// maximal force as `timing_view`. A hand is usable while its arm bears anything: an arm wound of
    /// severity 5 or a tourniquet takes it away. Who is unconscious or dead has no usable hand and no
    /// strength.
    pub fn hold_limits(&self, ctx: &StepCtx, p: &BodyParams) -> crate::locomotion::HoldLimits {
        let arms = crate::injury::part_factors(&self.wounds);
        let hands = if self.vit.conscious() {
            [BodyPart::LeftArm, BodyPart::RightArm].into_iter().filter(|&a| arms[a as usize] > 0.0).count() as u8
        } else {
            0
        };
        crate::locomotion::HoldLimits::of(self.force_of(&self.caps(ctx, p)), hands, p)
    }
    /// \[NEW\] Timing view of the body now (s06 3.23): mover view with `load_kg`, walk speed on the
    /// ground, slope, water and light of `env`, sprint speed, rise time, fine hands (the fine motor
    /// capacity: age, arm wounds, cold, arousal, alcohol), maximal force and `reaction_ms` as the
    /// caller measured it. Ready for `timing::action_seconds`, `timing::item_seconds` and for a
    /// per-body timing port (requests/we-acts-social.md 6).
    ///
    /// `load_kg` is the whole load the body carries (it becomes `MoverView::load_frac`);
    /// `env.load_kg` is extra and `speed_ms` adds it on top, so a load belongs in one of the two,
    /// never in both. Only `walk_ms` reads `env`: `sprint_ms` is the sprint speed with the effort left
    /// and nothing of the ground (the vmax of a dash in s06 3.23) and `rise_s` knows only `load_kg`.
    pub fn timing_view(&self, load_kg: f64, env: &crate::locomotion::MoveEnv, reaction_ms: f64, ctx: &StepCtx, p: &BodyParams) -> crate::timing::TimingView {
        let mover = self.mover_view(load_kg, ctx, p);
        let caps = self.caps(ctx, p);
        crate::timing::TimingView {
            walk_ms: crate::locomotion::speed_ms(&mover, crate::locomotion::Gait::Walk, env, p),
            sprint_ms: crate::locomotion::sprint_ms(&mover) * mover.effort_speed,
            rise_s: crate::locomotion::rise_seconds(mover.speed_cap, mover.load_frac, p),
            fine_hands: caps.fine,
            max_force_n: self.force_of(&caps),
            reaction_ms,
            mover,
        }
    }
    /// Stable-partitions the wounds so the ones that fit the schema come first and returns their
    /// count; records `DataGap::WoundRow` when any does not fit (w1 3.15 c).
    fn valid_wounds_first(&mut self) -> usize {
        if self.wounds.iter().all(Wound::fits_schema) {
            return self.wounds.len();
        }
        self.wounds.sort_by_key(|w| !w.fits_schema());
        self.gaps.insert(DataGap::WoundRow);
        self.wounds.iter().filter(|w| w.fits_schema()).count()
    }
}

/// Result of a strike through the combat kernel.
#[derive(Clone, Debug, PartialEq)]
pub struct StrikeResult {
    pub hit: bool,
    pub part: Option<BodyPart>,
    pub wound: Option<WoundId>,
    pub striker_wound: Option<WoundId>,
}

/// strike (s06 3.29): attack -> resolve_damage of the kernel; wounds completed to the body schema, the
/// striker's hand bruise applied to the attacker. Melee: the defender's dodge/parry is rolled here with
/// 'defense_dis' and compared by opposed(); missiles: defence disadvantage becomes attacker advantage.
#[allow(clippy::too_many_arguments)]
pub fn strike(attacker: &mut Body, defender: &mut Body, weapon: &we_checks::combat::Weapon, opts: &we_checks::combat::AttackOpts, defense_dis: u32, ctx: &StepCtx, p: &BodyParams, key: &RollKey, out_att: &mut Vec<BodyEvent>, out_def: &mut Vec<BodyEvent>) -> Result<StrikeResult, CheckError> {
    let judge = Judge::standard();
    let src = DiceSource::new(defender.seed, DiceScope::Fight);
    let att = attacker.actor_sheet(ctx, p);
    let def = defender.actor_sheet(ctx, p);
    let mut o = opts.clone();
    // s06 3.29 (d): in melee the defender's dodge/parry rolls with the disadvantage (the kernel's
    // AttackOpts.defense_disadvantage, so the sealed record holds the defence); missiles: each level
    // becomes one level of attacker advantage (owner defense_dis_ranged_as_advantage = 1).
    if weapon.is_ranged() {
        o.advantage = o.advantage.saturating_add(defense_dis);
    } else {
        o.defense_disadvantage = o.defense_disadvantage.saturating_add(defense_dis);
    }
    let rec = judge.attack(&att, &def, weapon, &src, key, &o)?;
    let hit = rec.hit();
    let at = defender.t_s;
    if !hit {
        Sink { epoch: defender.epoch, out: out_def }.push(BodyEventKind::Miss, Some(Cause::Fight), at);
        return Ok(StrikeResult { hit: false, part: rec.part(), wound: None, striker_wound: None });
    }
    let dmg = judge.resolve_damage(&rec, &att, &def, weapon, &src, None)?;
    Sink { epoch: defender.epoch, out: out_def }.push(BodyEventKind::Hit, Some(Cause::Fight), at);
    let wound = dmg.wound().map(|w| {
        defender.add_check_wound(w, out_def);
        w.id
    });
    let striker_wound = dmg.striker_wound().map(|w| {
        attacker.add_check_wound(w, out_att);
        w.id
    });
    let legs_out = defender.wounds.iter().any(|w| matches!(w.part, BodyPart::LeftLeg | BodyPart::RightLeg) && w.severity >= 4);
    if legs_out && !defender.posture.is_lying() && !defender.water.in_water {
        defender.posture = Posture::LieDown;
        Sink { epoch: defender.epoch, out: out_def }.push(BodyEventKind::Prone, Some(Cause::Fight), at);
    }
    Ok(StrikeResult { hit: true, part: rec.part(), wound, striker_wound })
}

impl Body {
    /// threat (s06 3.17-3.18): intensity from facts; with dice a fear save sets the fear state.
    pub fn threat(&mut self, kind: &crate::arousal::ThreatKind<'_>, roll: bool, ctx: &StepCtx, p: &BodyParams) -> (f64, Option<FearState>) {
        let i = crate::arousal::threat_level(kind, &self.phys, self.blood_volume_l(), p);
        if !roll || i <= 0.0 || !self.vit.conscious() {
            return (i, None);
        }
        let sheet = self.actor_sheet(ctx, p);
        let key = self.key().sub(("fear", self.ms_key(), (i * 10.0) as i64));
        let st = match Judge::standard().save_fear(&sheet, i, &self.dice(), &key).map(|r| r.effect) {
            Ok(we_checks::saves::SaveEffect::Panic) => FearState::Panic,
            Ok(we_checks::saves::SaveEffect::Shaken) => FearState::Shaken,
            _ => FearState::Steady,
        };
        self.fear(st, p);
        (i, Some(st))
    }
    /// Frostbite from a wind chill exposure on parts.
    pub fn frostbite(&mut self, air_c: f64, wind_kmh: f64, minutes: f64, parts: &[BodyPart], p: &BodyParams, out: &mut Vec<BodyEvent>) {
        let g = p.cfg.frost_grades;
        let ws = crate::injury::frostbite(air_c, wind_kmh, minutes, parts, g, &self.key().sub(("frost", self.ms_key())), self.now());
        for w in ws {
            Sink { epoch: self.epoch, out }.push(BodyEventKind::Frostbite { part: w.part }, Some(Cause::Frost), self.t_s);
            self.add_wound(w, out);
        }
    }
    /// step_daily: exposure to sick contacts (one save per illness), then a day of stepping.
    pub fn step_daily(&mut self, contacts_ill: &[(IllnessId, u32)], env: &we_contracts::body::BodyEnv, act: &BodyAction, ctx: &StepCtx, p: &BodyParams, out: &mut Vec<BodyEvent>) {
        let mut caught = Vec::new();
        for &(id, n) in contacts_ill {
            if self.expose(id, n, 1.0, p) {
                caught.push(id);
            }
        }
        for id in caught {
            Sink { epoch: self.epoch, out }.push(BodyEventKind::FellIll { id }, Some(Cause::Illness), self.t_s);
        }
        self.step(ctx.day_min * 60.0, env, act, ctx, p, out);
    }
}

fn daily_p_roll(p: f64) -> u32 {
    (p * 10_000.0).round().clamp(0.0, 10_000.0) as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::{make_profile, Occupation, PopulationParams};
    use we_contracts::body::BodyEnv;
    use we_core::id::PersonId;

    fn body(seed: u64) -> Body {
        let p = BodyParams::default();
        let prof = make_profile(WorldSeed(seed), PersonId(1), 30.0, Some(Sex::Male), Some(Occupation::Peasant), true, &PopulationParams::default(), &[], &p).unwrap();
        Body::new(ActorId::Person(PersonId(1)), WorldSeed(seed), prof, Instant::at_minute(10_000), &StepCtx::default(), &p).unwrap()
    }

    fn land() -> BodyEnv {
        BodyEnv { air_c: Some(20.0), rh: Some(0.5), wind_m_s: Some(1.0), depth_m: Some(0.0), ..BodyEnv::default() }
    }

    #[test]
    fn calm_day_alive_and_caps_match_sheet() {
        let p = BodyParams::default();
        let mut b = body(1);
        let mut out = Vec::new();
        let ctx = StepCtx::default();
        b.eat(2500.0, 500.0);
        b.drink(2000.0, false, false, &p);
        b.step(3600.0, &land(), &BodyAction::default(), &ctx, &p, &mut out);
        assert!(b.vit.alive);
        let caps = b.caps(&ctx, &p);
        let sheet = b.actor_sheet(&ctx, &p);
        let c2 = we_checks::actor::capacities(&sheet);
        assert!((caps.strength - c2.strength).abs() < 1e-9);
        assert!((caps.cognition - c2.cognition).abs() < 1e-9);
    }

    #[test]
    fn wounds_in_clean_water_stay_clean() {
        let p = BodyParams::default();
        for (clean, want) in [(Some(true), false), (Some(false), true), (None, true)] {
            let mut b = body(3);
            let mut out = Vec::new();
            b.add_wound(Wound::new(WoundId(9), BodyPart::LeftLeg, WoundKind::Cut, 1, 0.0, b.now()), &mut out);
            let env = BodyEnv { air_c: Some(20.0), water_c: Some(20.0), depth_m: Some(1.0), rh: Some(0.5), water_clean: clean, ..BodyEnv::default() };
            b.step(30.0, &env, &BodyAction::default(), &StepCtx::default(), &p, &mut out);
            assert_eq!(b.wounds[0].dirty_water, want, "water_clean {clean:?}");
        }
    }

    #[test]
    fn blood_restores_after_clotting_wound() {
        let p = BodyParams::default();
        let mut b = body(3);
        let mut out = Vec::new();
        b.eat(2500.0, 500.0);
        b.drink(2000.0, false, false, &p);
        let w = Wound::new(WoundId(9), BodyPart::LeftLeg, WoundKind::Cut, 3, 60.0, b.now());
        b.add_wound(w, &mut out);
        // tau 900 s: 60 ml/min falls below BLEED_ACTIVE_ML_MIN after ~2.75 h
        b.step(4.0 * 3600.0, &land(), &BodyAction::default(), &StepCtx::default(), &p, &mut out);
        assert!(!b.is_acute(&land()), "a clotted wound must not keep acute sub-steps");
        let l0 = b.blood.lost_l;
        assert!(l0 > 0.1);
        b.step(24.0 * 3600.0, &land(), &BodyAction::default(), &StepCtx::default(), &p, &mut out);
        assert!(b.blood.lost_l < l0 * 0.5, "{} -> {}", l0, b.blood.lost_l);
    }

    #[test]
    fn blood_loss_keeps_other_cause_down_and_faints_by_state() {
        let p = BodyParams::default();
        let v = body(4).blood_volume_l();
        // already out from alcohol, BAC back to 0: the blood loss keeps it down
        let mut b = body(4);
        let mut out = Vec::new();
        b.vit.loc_cause = Some(LocCause::Alcohol);
        b.blood.lost_l = 0.45 * v;
        b.step(60.0, &land(), &BodyAction::default(), &StepCtx::default(), &p, &mut out);
        assert!(b.vit.unconscious(), "{out:?}");
        assert!(!out.iter().any(|e| e.kind == BodyEventKind::Woke));
        // conscious with a loss past the faint threshold (no crossing this step): faints
        let mut b = body(4);
        let mut out = Vec::new();
        b.blood.lost_l = 0.42 * v;
        b.step(60.0, &land(), &BodyAction::default(), &StepCtx::default(), &p, &mut out);
        assert_eq!(b.vit.loc_cause, Some(LocCause::BloodLoss));
        assert!(b.posture.is_lying());
    }

    #[test]
    fn a_fight_faint_and_wake_go_through_the_body_events() {
        let mut b = body(6);
        let mut out = Vec::new();
        assert!(b.faint_from_fight(LocCause::Shock, &mut out));
        assert_eq!(b.vit.loc_cause, Some(LocCause::Shock));
        assert!(b.vit.unconscious_s > 0.0);
        assert!(out.iter().any(|e| e.kind == BodyEventKind::Faint));
        assert!(!b.faint_from_fight(LocCause::Asphyxia, &mut out), "already out");
        assert_eq!(b.vit.loc_cause, Some(LocCause::Shock));
        assert!(b.wake_from_fight(&mut out));
        assert!(b.vit.conscious());
        assert!(out.iter().any(|e| e.kind == BodyEventKind::Woke && e.cause == Some(Cause::Shock)));
        // a faint of another cause is not ended by the fight
        b.vit.loc_cause = Some(LocCause::Alcohol);
        assert!(!b.wake_from_fight(&mut out));
        assert_eq!(b.vit.loc_cause, Some(LocCause::Alcohol));
    }

    #[test]
    fn the_fight_does_not_wake_a_body_its_blood_loss_keeps_down() {
        let p = BodyParams::default();
        for cause in [LocCause::Asphyxia, LocCause::Shock] {
            let mut b = body(6);
            let mut out = Vec::new();
            assert!(b.faint_from_fight(cause, &mut out));
            b.blood.lost_l = 0.45 * b.blood_volume_l();
            assert!(!b.wake_from_fight(&mut out), "{cause:?}");
            assert_eq!(b.vit.loc_cause, Some(LocCause::BloodLoss), "{cause:?}");
            // one faint and no waking, in the body's own step too
            b.step(6.0, &land(), &BodyAction::default(), &StepCtx::default(), &p, &mut out);
            assert!(b.vit.alive && b.vit.unconscious(), "{cause:?}: {out:?}");
            assert!(!out.iter().any(|e| e.kind == BodyEventKind::Woke), "{cause:?}: {out:?}");
            assert_eq!(out.iter().filter(|e| e.kind == BodyEventKind::Faint).count(), 1, "{cause:?}: {out:?}");
            // he comes to when the blood is back
            b.blood.lost_l = 0.0;
            b.step(6.0, &land(), &BodyAction::default(), &StepCtx::default(), &p, &mut out);
            assert!(b.vit.conscious(), "{cause:?}: {out:?}");
        }
        // a dead body is not woken
        let mut b = body(6);
        let mut out = Vec::new();
        assert!(b.faint_from_fight(LocCause::Asphyxia, &mut out));
        assert!(b.die_from_fight(DeathCause::Asphyxia, &mut out));
        assert!(!b.wake_from_fight(&mut out));
        assert_eq!(b.vit.loc_cause, Some(LocCause::Asphyxia));
    }

    #[test]
    fn a_choke_faint_and_a_death_in_the_fight_go_through_the_body_events() {
        let mut b = body(6);
        let mut out = Vec::new();
        assert!(b.faint_from_fight(LocCause::Asphyxia, &mut out));
        assert_eq!(b.vit.loc_cause, Some(LocCause::Asphyxia));
        assert!(b.vit.unconscious_s > 0.0);
        assert!(b.wake_from_fight(&mut out));
        assert!(b.vit.conscious());
        assert!(out.iter().any(|e| e.kind == BodyEventKind::Woke && e.cause == Some(Cause::Breathing)));
        assert!(b.die_from_fight(DeathCause::Asphyxia, &mut out));
        assert!(!b.vit.alive);
        assert_eq!(b.vit.death_cause, Some(DeathCause::Asphyxia));
        assert!(!b.die_from_fight(DeathCause::BloodLoss, &mut out), "one death");
        assert_eq!(b.vit.death_cause, Some(DeathCause::Asphyxia));
        assert_eq!(out.iter().filter(|e| e.kind == BodyEventKind::Death).count(), 1);
    }

    #[test]
    fn a_wake_from_a_choke_settles_the_hypoxia_debt() {
        let p = BodyParams::default();
        let mut b = body(6);
        let mut out = Vec::new();
        let run = |b: &mut Body, out: &mut Vec<BodyEvent>, choked: bool, steps: usize| {
            for _ in 0..steps {
                if choked {
                    b.compress_chest(0.0, 5.0);
                }
                b.step(5.0, &land(), &BodyAction::default(), &StepCtx::default(), &p, out);
            }
        };
        let count = |out: &[BodyEvent], k: BodyEventKind| out.iter().filter(|e| e.kind == k).count();
        // 45 s of choke, then the fight's 20 s of free breathing: 10 s of the debt are repaid
        run(&mut b, &mut out, true, 9);
        assert_eq!(b.vit.loc_cause, Some(LocCause::Asphyxia));
        run(&mut b, &mut out, false, 4);
        assert!((b.asph.hypoxia_s - 35.0).abs() < 1e-6, "{}", b.asph.hypoxia_s);
        assert!(!b.vit.conscious());
        assert_eq!(b.airway, AirwayState::Gasping);
        assert!(b.wake_from_fight(&mut out));
        assert!(b.vit.conscious());
        assert_eq!(b.asph.hypoxia_s, 0.0);
        run(&mut b, &mut out, false, 1);
        assert_eq!(b.airway, AirwayState::Normal);
        // a second choke puts him out at the body's own line, not before it and not never
        run(&mut b, &mut out, true, 5);
        assert!(b.vit.conscious());
        run(&mut b, &mut out, true, 2);
        assert_eq!(b.vit.loc_cause, Some(LocCause::Asphyxia));
        assert_eq!(count(&out, BodyEventKind::Faint), 2);
        assert_eq!(count(&out, BodyEventKind::Woke), 1);
    }

    #[test]
    fn a_step_with_the_head_put_under_ends_with_the_next_step() {
        let p = BodyParams::default();
        let mut b = body(6);
        b.profile.swim = 60.0;
        let mut out = Vec::new();
        let env = BodyEnv { air_c: Some(20.0), water_c: Some(28.0), depth_m: Some(3.0), rh: Some(0.5), ..BodyEnv::default() };
        let under = BodyAction { head_under: true, ..BodyAction::default() };
        for (act, head) in [(&under, HeadPos::Under), (&BodyAction::default(), HeadPos::Above)] {
            b.step(3.0, &env, act, &StepCtx::default(), &p, &mut out);
            assert_eq!(b.water.head, head);
        }
        // on land there is nothing to be under
        b.step(3.0, &land(), &under, &StepCtx::default(), &p, &mut out);
        assert!(!b.water.diving && b.water.head == HeadPos::Above);
    }

    #[test]
    fn heat_exhaustion_lowers_endurance_and_cognition() {
        let p = BodyParams::default();
        let mut b = body(5);
        let mut out = Vec::new();
        b.on_thermal(ThermalSignal::HeatExhaustion, 0.0, &p, &mut out);
        let m = b.mods.iter().find(|m| m.name == ModName::HeatExhaustion).unwrap().mult;
        assert_eq!(m.endurance, 0.8);
        assert_eq!(m.cognition, 0.95);
        assert_eq!(m.strength, 1.0);
        assert_eq!(m.speed, 1.0);
    }

    #[test]
    fn exhaustion_level_scales_strength_speed_endurance() {
        let p = BodyParams::default();
        let ctx = StepCtx::default();
        let mut b = body(6);
        let l0 = b.exhausted_level(&ctx, &p);
        let m0 = b.state_mult(&ctx, &p);
        b.thermal.core_c = 34.5;
        assert_eq!(b.exhausted_level(&ctx, &p), l0 + 1);
        let m1 = b.state_mult(&ctx, &p);
        let k = (1.0 - 0.15 * f64::from(l0 + 1)) / (1.0 - 0.15 * f64::from(l0));
        assert!((m1.speed / m0.speed - k).abs() < 1e-9);
        assert!((m1.endurance / m0.endurance - k).abs() < 1e-9);
    }

    #[test]
    fn sleeping_met_is_one() {
        let mut b = body(7);
        let mut out = Vec::new();
        b.fall_asleep(Some(480.0), None, &StepCtx::default(), &mut out);
        if b.asleep() {
            assert_eq!(b.step_met(&BodyAction::default()), 1.0);
        }
    }

    #[test]
    fn alcohol_events_independent_of_step_length() {
        let p = BodyParams::default();
        let run = |n: usize, dt: f64| {
            let mut b = body(8);
            let mut out = Vec::new();
            b.eat(2500.0, 500.0);
            b.drink(2000.0, false, false, &p);
            b.alcohol(300.0, false);
            for _ in 0..n {
                b.step(dt, &land(), &BodyAction::default(), &StepCtx::default(), &p, &mut out);
            }
            out
        };
        let a = run(1, 21_600.0);
        let c = run(360, 60.0);
        let faint = |o: &Vec<BodyEvent>| o.iter().find(|e| e.kind == BodyEventKind::Faint).map(|e| e.at);
        assert_eq!(faint(&a).is_some(), faint(&c).is_some());
        if let (Some(x), Some(y)) = (faint(&a), faint(&c)) {
            assert_eq!(x, y);
            assert!(a.iter().any(|e| e.kind == BodyEventKind::Prone));
        }
        let kinds = |o: &Vec<BodyEvent>| o.iter().filter(|e| e.kind == BodyEventKind::Vomit).count();
        assert_eq!(kinds(&a), kinds(&c));
    }

    #[test]
    fn bleeding_out_once() {
        let p = BodyParams::default();
        let mut b = body(2);
        let mut out = Vec::new();
        let w = Wound::new(WoundId(7), BodyPart::LeftLeg, WoundKind::Cut, 5, 500.0, b.now());
        b.add_wound(w, &mut out);
        for _ in 0..30 {
            b.step(60.0, &land(), &BodyAction::default(), &StepCtx::default(), &p, &mut out);
        }
        let deaths = out.iter().filter(|e| e.kind == BodyEventKind::Death).count();
        let faints = out.iter().filter(|e| e.kind == BodyEventKind::Faint).count();
        assert_eq!(deaths, 1, "{out:?}");
        assert_eq!(faints, 1);
        let fa = out.iter().find(|e| e.kind == BodyEventKind::Faint).unwrap().at;
        let de = out.iter().find(|e| e.kind == BodyEventKind::Death).unwrap().at;
        assert!(fa < de);
    }

    #[test]
    fn tourniquet_saves() {
        let p = BodyParams::default();
        let mut b = body(2);
        let mut out = Vec::new();
        let w = Wound::new(WoundId(7), BodyPart::LeftLeg, WoundKind::Cut, 5, 500.0, b.now());
        b.add_wound(w, &mut out);
        b.step(60.0, &land(), &BodyAction::default(), &StepCtx::default(), &p, &mut out);
        assert!(b.aid(we_contracts::scales::AidKind::Tourniquet, Some(WoundId(7)), we_core::scale::Degree::Success));
        for _ in 0..30 {
            b.step(60.0, &land(), &BodyAction::default(), &StepCtx::default(), &p, &mut out);
        }
        assert!(b.vit.alive);
        assert_eq!(b.caps(&StepCtx::default(), &p).speed, 0.0);
    }

    #[test]
    fn deterministic() {
        let p = BodyParams::default();
        let run = || {
            let mut b = body(9);
            let mut out = Vec::new();
            let env = BodyEnv { air_c: Some(10.0), water_c: Some(12.0), depth_m: Some(3.0), rh: Some(0.8), ..BodyEnv::default() };
            for _ in 0..120 {
                b.step(3.0, &env, &BodyAction { swim: SwimMode::Swim, ..BodyAction::default() }, &StepCtx::default(), &p, &mut out);
            }
            (serde_json::to_string(&b).unwrap(), serde_json::to_string(&out).unwrap())
        };
        assert_eq!(run(), run());
    }

    #[test]
    fn step_splitting_land() {
        let p = BodyParams::default();
        let env = BodyEnv { air_c: Some(-5.0), rh: Some(0.5), wind_m_s: Some(3.0), depth_m: Some(0.0), ..BodyEnv::default() };
        let mut a = body(3);
        a.clothing.clo = 1.5;
        a.clothing.worn = true;
        let mut b = a.clone();
        let (mut oa, mut ob) = (Vec::new(), Vec::new());
        a.step(6.0 * 3600.0, &env, &BodyAction::default(), &StepCtx::default(), &p, &mut oa);
        for _ in 0..36 {
            b.step(600.0, &env, &BodyAction::default(), &StepCtx::default(), &p, &mut ob);
        }
        assert!((a.thermal.core_c - b.thermal.core_c).abs() < 0.05, "{} {}", a.thermal.core_c, b.thermal.core_c);
        assert!((a.needs.reserves.store_kcal - b.needs.reserves.store_kcal).abs() < 1.0);
        // the water deficit floors at zero (excess is urine), so a split step differs by a few ml in 6 h
        assert!((a.needs.reserves.water_def_ml - b.needs.reserves.water_def_ml).abs() < 10.0, "{} {} {:?}", a.needs.reserves.water_def_ml, b.needs.reserves.water_def_ml, (a.needs.reserves.gut_ml, a.thermal.core_c, b.thermal.core_c));
    }

    #[test]
    fn drowning_non_swimmer() {
        let p = BodyParams::default();
        let mut b = body(4);
        b.profile.swim = 0.0;
        b.clothing.armor.push(we_contracts::body::SubmergedMass { kg: 20.0, density_kg_m3: 7800.0 });
        let env = BodyEnv { air_c: Some(20.0), water_c: Some(18.0), depth_m: Some(5.0), rh: Some(0.5), ..BodyEnv::default() };
        let mut out = Vec::new();
        for _ in 0..200 {
            b.step(3.0, &env, &BodyAction::default(), &StepCtx::default(), &p, &mut out);
        }
        assert!(out.iter().any(|e| e.kind == BodyEventKind::Aspirate));
        assert!(out.iter().any(|e| e.kind == BodyEventKind::Faint));
        assert!(!b.vit.alive);
        assert!(out.iter().filter(|e| e.kind == BodyEventKind::Death).count() <= 1);
    }

    #[test]
    fn sleep_cycle_events() {
        let p = BodyParams::default();
        let mut b = body(5);
        let ctx = StepCtx::default();
        let mut out = Vec::new();
        b.fall_asleep(Some(60.0), None, &ctx, &mut out);
        assert!(b.asleep());
        b.step(30.0 * 60.0, &land(), &BodyAction::default(), &ctx, &p, &mut out);
        assert!(b.asleep());
        b.step(40.0 * 60.0, &land(), &BodyAction::default(), &ctx, &p, &mut out);
        assert!(!b.asleep());
        assert!(out.iter().any(|e| e.kind == BodyEventKind::Woke));
        assert!(b.woke.is_some());
    }

    #[test]
    fn strike_and_illness() {
        let p = BodyParams::default();
        let ctx = StepCtx::default();
        let mut a = body(7);
        let mut d = body(8);
        d.id = ActorId::Person(PersonId(2));
        let cat = we_checks::combat::Catalog::standard();
        let sword = cat.weapon("sword").unwrap().clone();
        let (mut oa, mut od) = (Vec::new(), Vec::new());
        let mut hits = 0;
        for i in 0..20u64 {
            let r = strike(&mut a, &mut d, &sword, &we_checks::combat::AttackOpts::default(), 1, &ctx, &p, &RollKey::new(("t", i)), &mut oa, &mut od).unwrap();
            if r.hit {
                hits += 1;
            }
        }
        assert!(hits > 0);
        assert!(!d.wounds.is_empty() || !d.vit.alive);
        let cold = IllnessId::named("common_cold");
        let mut sick = 0;
        for s in 0..20u64 {
            let mut b = body(100 + s);
            let mut out = Vec::new();
            b.step_daily(&[(cold, 10)], &land(), &BodyAction::default(), &ctx, &p, &mut out);
            if !b.illnesses.is_empty() {
                sick += 1;
                for _ in 0..14 {
                    b.eat(2500.0, 500.0);
                    b.drink(2500.0, false, false, &p);
                    b.step_daily(&[], &land(), &BodyAction::default(), &ctx, &p, &mut out);
                }
                assert!(b.vit.alive);
                assert!(b.illnesses.is_empty(), "the cold passes");
                assert!(out.iter().any(|e| matches!(e.kind, BodyEventKind::Recovered { .. })));
                assert!(!b.expose(cold, 10, 1.0, &p), "immune after recovery");
            }
        }
        assert!(sick > 0);
    }

    #[test]
    fn speech_and_mover() {
        let p = BodyParams::default();
        let ctx = StepCtx::default();
        let b = body(11);
        let s = b.speech_budget(10.0, we_contracts::scales::Volume::Normal, &ctx, &p);
        assert!(s.syllables > 0);
        let mv = b.mover_view(0.0, &ctx, &p);
        let v = crate::locomotion::speed_ms(&mv, crate::locomotion::Gait::Walk, &crate::locomotion::MoveEnv::default(), &p);
        assert!(v > 0.8 && v < 2.0, "{v}");
    }

    #[test]
    fn spent_effort_slows_a_mover_once() {
        use crate::locomotion::{speed_ms, sprint_ms, swim_speed, Gait, MoveEnv, MoverView};
        let p = BodyParams::default();
        let ctx = StepCtx::default();
        let mut rested = body(11);
        rested.profile.swim = 45.0;
        let mut spent = rested.clone();
        spent.effort.w_bal_j = 0.0;
        // an empty W' also adds one Exhausted level (s06 3.27)
        let level = rested.exhausted_level(&ctx, &p);
        assert_eq!(spent.exhausted_level(&ctx, &p), level + 1);
        let exhausted = (1.0 - 0.15 * f64::from(level + 1)) / (1.0 - 0.15 * f64::from(level));
        let effort = exertion::effort_mods(0.0, &p).speed;
        assert!(effort < 1.0);
        let (a, b) = (rested.mover_view(0.0, &ctx, &p), spent.mover_view(0.0, &ctx, &p));
        let check = |what: &str, share: f64, f: &dyn Fn(&MoverView) -> f64| {
            let (r, s) = (f(&a), f(&b));
            assert!(r > 0.0 && (s / r - share).abs() < 1e-9, "{what}: {s} of {r}, not {share}");
        };
        let flat = MoveEnv::default();
        for gait in [Gait::Walk, Gait::Run, Gait::Sprint] {
            check(&format!("{gait:?}"), effort * exhausted, &|v| speed_ms(v, gait, &flat, &p));
        }
        check("swim", effort * exhausted, &|v| swim_speed(v, &p));
        check("crawl", effort * exhausted, &|v| speed_ms(&MoverView { lying: true, ..v.clone() }, Gait::Walk, &flat, &p));
        // where the water sets the pace, the legs do not matter and the effort still does (s06 3.6)
        let wade = MoveEnv { depth_m: 1.0, ..MoveEnv::default() };
        check("wade", effort, &|v| speed_ms(v, Gait::Walk, &wade, &p));
        // the force of the hands holds the effort once too (s06 3.5)
        let force = |b: &Body| b.timing_view(0.0, &flat, 240.0, &ctx, &p).max_force_n;
        let share = exertion::effort_mods(0.0, &p).strength * exhausted;
        let (r, s) = (force(&rested), force(&spent));
        assert!(r > 0.0 && (s / r - share).abs() < 1e-9, "force: {s} of {r}, not {share}");
        // the split keeps the capacity whole, and a dash runs at it
        for (body, view) in [(&rested, &a), (&spent, &b)] {
            let caps = body.caps(&ctx, &p);
            assert!((view.speed_cap * view.effort_speed - caps.speed).abs() < 1e-12);
            assert_eq!(view.strength, caps.strength);
            let dash = body.timing_view(0.0, &flat, 240.0, &ctx, &p).sprint_ms;
            assert!((dash - sprint_ms(&MoverView { speed_cap: caps.speed, ..view.clone() })).abs() < 1e-9, "{dash}");
        }
    }

    #[test]
    fn alcohol_coma_and_vomit() {
        let p = BodyParams::default();
        let mut b = body(6);
        let mut out = Vec::new();
        b.alcohol(250.0, false);
        b.step(120.0 * 60.0, &land(), &BodyAction::default(), &StepCtx::default(), &p, &mut out);
        // the one lethal roll per episode fires when the potential peak reaches 3.5 (it may end the run first)
        assert!(out.iter().any(|e| e.kind == BodyEventKind::Vomit) || !b.vit.alive, "{out:?}");
        assert!(b.vit.unconscious() || !b.vit.alive);
    }

    // ---------------------------------------------------------------- integration v2 (T1, WB-07, WB-08, SIM-29)

    use crate::needs::EARTH_DAY_MIN;

    fn person(seed: u64, age: f64, sex: Sex, day_min: f64) -> Body {
        let p = BodyParams::default();
        let ctx = StepCtx { day_min, local_min: 0.0 };
        let prof = make_profile(WorldSeed(seed), PersonId(7), age, Some(sex), Some(Occupation::Peasant), true, &PopulationParams::default(), &[], &p).unwrap();
        let mut b = Body::new(ActorId::Person(PersonId(7)), WorldSeed(seed), prof, Instant::at_minute(10_000), &ctx, &p).unwrap();
        b.clothing.clo = 1.0;
        b.clothing.worn = true;
        b
    }

    /// One local day as the daily tick lives it: the day's ration (what the body spends and the
    /// water norm turns over, per Earth minute, plus what it owes), then one step over the day.
    fn live_day(b: &mut Body, day_min: f64, act: &BodyAction, sleep: bool, p: &BodyParams) {
        let ctx = StepCtx { day_min, local_min: 0.0 };
        let mut out = Vec::new();
        if sleep {
            b.fall_asleep(None, None, &ctx, &mut out);
        }
        let r = &b.needs.reserves;
        let kcal = b.spend_kcal(day_min, act) + r.owed_kcal();
        let ml = r.norm_water_ml(day_min) + r.owed_water_ml();
        b.eat(kcal, 0.0);
        b.drink(ml, false, false, p);
        b.step(day_min * 60.0, &land(), act, &ctx, p, &mut out);
    }

    #[test]
    fn spend_kcal_is_the_ledger_debit_per_earth_minute() {
        let p = BodyParams::default();
        for day_min in [1130.0, 1440.0, 1706.0] {
            let mut b = person(4, 35.0, Sex::Male, day_min);
            // a full store, so the half day's spend comes out of it and no tissue is burned
            let cap = b.needs.reserves.food_cap(day_min, &p);
            b.needs.reserves.store_kcal = cap;
            b.needs.reserves.gut_kcal = 0.0;
            let r0 = b.needs.reserves.clone();
            let mut r = r0.clone();
            let loss = StepLosses { met: 1.6, ..StepLosses::default() };
            r.step(day_min / 2.0, &loss, day_min, &p);
            let spent = r0.spend_kcal(day_min / 2.0, 1.6, 0.0);
            assert!(spent < cap);
            assert!((cap - r.store_kcal - spent).abs() < 1e-6, "{day_min}: {} vs {spent}", cap - r.store_kcal);
            assert_eq!((r.kg, r.fat_kg), (r0.kg, r0.fat_kg));
            // per Earth minute: a local day of 1130 min spends 1130/1440 of an Earth day's BMR at rest
            assert!((r0.spend_kcal(day_min, 1.0, 0.0) - r0.bmr() * day_min / EARTH_DAY_MIN).abs() < 1e-9);
            assert!((r0.norm_water_ml(day_min) - r0.water_norm_ml_day * day_min / EARTH_DAY_MIN).abs() < 1e-9);
        }
    }

    #[test]
    fn fed_its_spend_a_body_keeps_its_weight_for_a_year() {
        let p = BodyParams::default();
        for day_min in [1130.0, 1706.0] {
            // an adult awake at a light activity, and one put to sleep each day as off screen
            for (sleep, met) in [(false, Some(1.5)), (true, None)] {
                let mut b = person(5, 40.0, Sex::Female, day_min);
                let kg0 = b.needs.reserves.kg;
                let act = BodyAction { met, ..BodyAction::default() };
                for d in 0..365 {
                    live_day(&mut b, day_min, &act, sleep, &p);
                    let kg = b.needs.reserves.kg;
                    assert!(b.vit.alive, "{day_min} day {d}");
                    assert!((kg / kg0 - 1.0).abs() <= 0.10, "{day_min} sleep={sleep} day {d}: {kg} vs {kg0}");
                    // the physical body carries the ledger's mass
                    assert_eq!(b.phys.mass_kg, kg);
                    assert_eq!(b.profile.kg, kg);
                }
            }
        }
    }

    #[test]
    fn a_fed_toddler_grows_along_its_curve() {
        let p = BodyParams::default();
        for day_min in [1130.0, 1706.0] {
            let mut b = person(6, 2.2, Sex::Female, day_min);
            let prof0 = b.profile.clone();
            let age0 = b.profile.age;
            let act = BodyAction::default();
            let mut minutes = 0.0;
            for _ in 0..365 {
                live_day(&mut b, day_min, &act, true, &p);
                minutes += day_min;
                b.grow_to(age0 + minutes / (365.25 * EARTH_DAY_MIN)).unwrap();
            }
            let want = prof0.grow(b.profile.age).unwrap();
            let kg = b.needs.reserves.kg;
            assert!((kg / want.kg - 1.0).abs() <= 0.10, "{day_min}: {kg} vs curve {}", want.kg);
            assert!((b.needs.reserves.cm - want.cm).abs() < 1e-9);
            assert!(b.needs.reserves.cm > prof0.cm);
        }
    }

    #[test]
    fn grow_to_ages_the_reserves_and_the_physical_body() {
        // a two-year-old one year on: taller, heavier, a higher BMR and water norm
        let mut kid = person(8, 2.0, Sex::Male, 1440.0);
        let r0 = kid.needs.reserves.clone();
        let (bmr0, cm0) = (r0.bmr(), kid.profile.cm);
        kid.grow_to(3.0).unwrap();
        let r = &kid.needs.reserves;
        assert_eq!(r.age, 3.0);
        assert_eq!(kid.profile.age, 3.0);
        assert!(kid.profile.cm > cm0 && r.cm == kid.profile.cm, "{} {}", cm0, kid.profile.cm);
        assert!((kid.phys.height_m - r.cm / 100.0).abs() < 1e-9);
        assert!(r.kg > r0.kg && r.kg0 > r0.kg0 && r.lean_kg > r0.lean_kg && r.lean0_kg > r0.lean0_kg);
        assert_eq!(kid.phys.mass_kg, r.kg);
        assert!(r.bmr() != bmr0 && r.bmr() > bmr0, "{} {}", bmr0, r.bmr());
        assert!(r.water_norm_ml_day > r0.water_norm_ml_day);
        assert_eq!(r.water_norm_ml_day, crate::needs::water_norm_for(r.kg, 3.0, Some(Sex::Male)));
        assert!((r.tbw0_l - crate::needs::tbw_l(r.kg0, r.cm, 3.0, Some(Sex::Male))).abs() < 1e-12);
        // the store keeps its state (ageing is not a meal)
        assert_eq!(r.store_kcal, r0.store_kcal);
        assert_eq!(r.water_def_ml, r0.water_def_ml);
        // an adult a year on: same mass and height (energy balance alone moves the mass), BMR 5 kcal lower
        let mut man = person(9, 47.57, Sex::Male, 1440.0);
        let a0 = man.needs.reserves.clone();
        man.grow_to(48.57).unwrap();
        let a = &man.needs.reserves;
        assert_eq!(a.age, 48.57);
        assert_eq!((a.kg, a.cm, a.kg0), (a0.kg, a0.cm, a0.kg0));
        assert!((a0.bmr() - a.bmr() - 5.0).abs() < 1e-9);
        assert_eq!(man.phys.mass_kg, a.kg);
        assert_eq!(man.profile.kg, a.kg);
    }

    /// The masses and the height `grow_to` sets.
    fn build(b: &Body) -> [(&'static str, f64); 7] {
        let r = &b.needs.reserves;
        [("cm", b.profile.cm), ("reserves cm", r.cm), ("kg", r.kg), ("kg0", r.kg0), ("fat", r.fat_kg), ("lean", r.lean_kg), ("lean0", r.lean0_kg)]
    }

    fn assert_same_build(a: &Body, b: &Body, tol: f64, what: &str) {
        for ((name, x), (_, y)) in build(a).into_iter().zip(build(b)) {
            assert!((x - y).abs() < tol, "{what}: {name} {x} vs {y}");
        }
    }

    #[test]
    fn growth_ends_at_20_also_inside_one_call() {
        for sex in [Sex::Male, Sex::Female] {
            let start = person(8, 15.0, sex, 1440.0);
            let mut one = start.clone();
            one.grow_to(35.0).unwrap();
            let mut two = start.clone();
            two.grow_to(20.0).unwrap();
            let at_20 = two.clone();
            two.grow_to(35.0).unwrap();
            assert_eq!((one.profile.age, one.needs.reserves.age), (35.0, 35.0));
            assert_same_build(&one, &two, 1e-9, "15 to 35 against 15 to 20 to 35");
            assert_same_build(&one, &at_20, 1e-9, "35 against 20");
            assert!((one.needs.reserves.bmr() - two.needs.reserves.bmr()).abs() < 1e-9);
            assert!(at_20.needs.reserves.kg > start.needs.reserves.kg);
        }
    }

    #[test]
    fn growth_tissue_follows_the_curve_whatever_the_step() {
        for sex in [Sex::Male, Sex::Female] {
            let start = person(8, 10.0, sex, 1440.0);
            let daily = |mut b: Body| {
                for d in 1..=3650_u32 {
                    b.grow_to(10.0 + f64::from(d) / 365.0).unwrap();
                }
                b
            };
            let mut one = start.clone();
            one.grow_to(20.0).unwrap();
            let many = daily(start.clone());
            assert_same_build(&one, &many, 1e-6, "one call against daily calls");
            // the same person generated at 20
            let adult = person(8, 20.0, sex, 1440.0);
            assert_same_build(&many, &adult, 1e-6, "grown against generated");
            assert!((many.profile.fat_frac - adult.profile.fat_frac).abs() < 1e-6);
            // a deficit of the ledger is neither healed nor deepened by growth
            let mut thin = start.clone();
            let r = &mut thin.needs.reserves;
            r.fat_kg -= 1.0;
            r.lean_kg -= 0.5;
            r.kg = r.fat_kg + r.lean_kg;
            let mut thin_one = thin.clone();
            thin_one.grow_to(20.0).unwrap();
            let thin_many = daily(thin);
            assert_same_build(&thin_one, &thin_many, 1e-6, "thin: one call against daily calls");
            let r = &thin_many.needs.reserves;
            assert!((r.kg0 - r.kg - 1.5).abs() < 1e-6 && (r.lean0_kg - r.lean_kg - 0.5).abs() < 1e-6, "{r:?}");
        }
    }

    #[test]
    fn growth_takes_no_more_fat_than_the_body_has() {
        // the adult formula gives a boy less fat than the child one: at 16 his curve sheds some
        let mut boy = person(8, 15.9, Sex::Male, 1440.0);
        let r = &mut boy.needs.reserves;
        r.lean_kg = r.kg - 0.5;
        r.fat_kg = r.kg - r.lean_kg;
        let kg = r.kg;
        let dk = boy.profile.grow(16.1).unwrap().kg - kg;
        assert!(dk > 0.0);
        boy.grow_to(16.1).unwrap();
        let r = &boy.needs.reserves;
        assert_eq!(r.fat_kg, 0.0);
        assert!((r.kg - (kg + dk)).abs() < 1e-9, "{} vs {}", r.kg, kg + dk);
        assert_eq!(boy.phys.mass_kg, r.kg);
    }

    #[test]
    fn a_refused_grow_to_changes_nothing() {
        let mut kid = person(8, 2.0, Sex::Male, 1440.0);
        kid.sync_mass();
        kid.profile.fitness = 2.0; // outside the -1..=1 the physical body accepts
        let (reserves, profile) = (kid.needs.reserves.clone(), kid.profile.clone());
        for _ in 0..3 {
            assert!(kid.grow_to(3.0).is_err());
            assert_eq!(kid.needs.reserves, reserves, "no growth without its age");
            assert_eq!(kid.profile, profile);
        }
        kid.profile.fitness = 0.0;
        kid.grow_to(3.0).unwrap();
        assert_eq!((kid.profile.age, kid.needs.reserves.age), (3.0, 3.0));
        assert!(kid.needs.reserves.kg > reserves.kg);
    }

    #[test]
    fn watered_at_the_norm_nobody_stays_dry_or_thirsty() {
        let p = BodyParams::default();
        for day_min in [1130.0, 1706.0] {
            for (age, sex) in [(35.0, Sex::Male), (30.0, Sex::Female), (2.2, Sex::Female)] {
                let mut b = person(10, age, sex, day_min);
                let act = BodyAction::default();
                for d in 0..30 {
                    live_day(&mut b, day_min, &act, true, &p);
                    let r = &b.needs.reserves;
                    let pct = r.dehydration_pct();
                    assert!(pct < 1.0, "{day_min} age {age} day {d}: {pct} % ({} ml)", r.water_def_ml);
                    let ctx = StepCtx { day_min, local_min: 0.0 };
                    let nv = b.needs_view(&ctx, &p);
                    assert_eq!((nv.water_level, nv.felt_water_level, nv.food_level), (0, 0, 0), "{day_min} age {age} day {d}");
                    if age < 14.0 {
                        assert_eq!(b.pain, 0.0, "{day_min} toddler day {d}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_toddler_gets_a_childs_water_norm() {
        let b = person(11, 2.2, Sex::Female, 1440.0);
        let r = &b.needs.reserves;
        assert!(r.water_norm_ml_day < 0.7 * crate::needs::water_norm_ml_day(Some(Sex::Female)), "{}", r.water_norm_ml_day);
        assert_eq!(r.water_norm_ml_day, crate::needs::holliday_segar_ml_day(r.kg));
    }

    #[test]
    fn a_wound_outside_the_schema_neither_bleeds_nor_heals() {
        let p = BodyParams::default();
        let mut b = body(12);
        let mut out = Vec::new();
        let now = b.now();
        let mut bad = Wound::new(WoundId(1), BodyPart::LeftArm, WoundKind::Cut, 2, 30.0, now);
        bad.severity = 9; // outside 0..=5
        b.wounds.push(bad.clone());
        b.add_wound(Wound::new(WoundId(2), BodyPart::RightLeg, WoundKind::Blunt, 1, 0.0, now), &mut out);
        b.step(3.0 * 1440.0 * 60.0, &land(), &BodyAction::default(), &StepCtx::default(), &p, &mut out);
        assert!(b.gaps.contains(&DataGap::WoundRow));
        let last = b.wounds.last().unwrap();
        assert_eq!(last, &bad, "unchanged and after the valid ones");
        assert_eq!(b.blood.lost_l, 0.0, "the unfit wound did not bleed");
        assert!(b.wounds.iter().filter(|w| w.id == WoundId(2)).all(|w| w.healed > 0.0) || !b.wounds.iter().any(|w| w.id == WoundId(2)));
        // a clean body has no gap
        let mut c = body(12);
        c.step(60.0, &land(), &BodyAction::default(), &StepCtx::default(), &p, &mut out);
        assert!(!c.gaps.contains(&DataGap::WoundRow));
        assert!(Wound::new(WoundId(3), BodyPart::Head, WoundKind::Cut, 5, 1.0, now).fits_schema());
        let mut h = Wound::new(WoundId(3), BodyPart::Head, WoundKind::Cut, 1, 1.0, now);
        h.healed = 1.5;
        assert!(!h.fits_schema());
    }

    #[test]
    fn timing_view_times_actions_of_this_body() {
        let p = BodyParams::default();
        let ctx = StepCtx::default();
        let b = body(13);
        let env = crate::locomotion::MoveEnv::default();
        let v = b.timing_view(0.0, &env, 240.0, &ctx, &p);
        assert!(v.walk_ms > 0.8 && v.sprint_ms > v.walk_ms);
        let door = crate::timing::action_seconds(&crate::timing::ActionKind::DoorOpen, &v, &p);
        assert!(door.is_finite() && door > 0.0);
    }

    #[test]
    fn hold_limits_are_those_of_the_carry_plan() {
        use crate::locomotion::{carry_plan, MoveEnv};
        let p = BodyParams::default();
        let ctx = StepCtx::default();
        let rested = body(13);
        let mut hurt = rested.clone();
        hurt.wounds = vec![Wound::new(WoundId(1), BodyPart::RightArm, WoundKind::Cut, 3, 0.0, hurt.now())];
        let mut spent = rested.clone();
        spent.effort.w_bal_j = 0.0;
        let env = MoveEnv::default();
        for b in [&rested, &hurt, &spent] {
            let lim = b.hold_limits(&ctx, &p);
            let v = b.timing_view(0.0, &env, 240.0, &ctx, &p);
            assert_eq!(lim.hands, 2);
            for kg in [0.5, 10.0, 0.99 * lim.carry_kg, 1.01 * lim.carry_kg, 500.0] {
                let plan = carry_plan(&v.mover, v.max_force_n, kg, &env, 10.0, &p);
                assert_eq!(plan.limit_kg, lim.carry_kg);
                assert_eq!(plan.possible, lim.load_ok(kg), "{kg} kg of {lim:?}");
                assert_eq!(plan.possible, lim.can_hold(kg, 0.0, 0), "{kg} kg in both hands of {lim:?}");
            }
        }
        let full = rested.hold_limits(&ctx, &p);
        assert!(full.can_hold(5.0, 0.0, 1) && !full.can_hold(5.0, 0.0, 2));
        for (what, b) in [("wounded", &hurt), ("spent", &spent)] {
            let less = b.hold_limits(&ctx, &p);
            assert!(less.carry_kg < full.carry_kg && less.one_hand_kg < full.one_hand_kg, "{what}: {less:?} of {full:?}");
            let kg = 0.99 * full.carry_kg;
            assert!(full.can_hold(kg, 0.0, 0) && !less.can_hold(kg, 0.0, 0), "{what}");
        }
    }

    #[test]
    fn an_arm_that_is_out_has_no_hand_and_the_senseless_hold_nothing() {
        let p = BodyParams::default();
        let ctx = StepCtx::default();
        let mut sound = body(13);
        sound.profile.old_wounds.clear();
        let full = sound.hold_limits(&ctx, &p);
        let cut = |part: BodyPart, id: u64, severity: u8| Wound::new(WoundId(id), part, WoundKind::Cut, severity, 0.0, sound.now());
        let mut tied = cut(BodyPart::LeftArm, 1, 1);
        tied.tourniquet_s = Some(0.0);
        for w in [cut(BodyPart::LeftArm, 1, 5), tied] {
            let mut b = sound.clone();
            b.wounds = vec![w];
            let one = b.hold_limits(&ctx, &p);
            assert_eq!(one.hands, 1);
            assert!((one.one_hand_kg - full.one_hand_kg).abs() < 1e-9, "the sound hand is as strong: {one:?} of {full:?}");
            assert!(one.can_hold(5.0, 0.0, 0) && !one.can_hold(5.0, 0.0, 1));
            b.wounds.push(cut(BodyPart::RightArm, 2, 5));
            assert!(!b.hold_limits(&ctx, &p).can_hold(0.1, 0.0, 0), "both arms out");
        }
        // a leg is not a hand
        let mut lame = sound.clone();
        lame.wounds = vec![cut(BodyPart::LeftLeg, 1, 5)];
        assert_eq!(lame.hold_limits(&ctx, &p), full);

        let mut out = sound.clone();
        out.vit.loc_cause = Some(LocCause::Shock);
        let mut dead = sound.clone();
        dead.vit.alive = false;
        for b in [&out, &dead] {
            let lim = b.hold_limits(&ctx, &p);
            assert_eq!(lim.hands, 0);
            assert!(!lim.can_hold(0.1, 0.0, 0) && !lim.load_ok(0.1), "{lim:?}");
        }
    }

    #[test]
    fn numb_hands_are_slower_at_hand_work_only() {
        use crate::timing::{action_seconds, item_seconds, ActionKind};
        let p = BodyParams::default();
        let ctx = StepCtx::default();
        let warm = body(13);
        let mut numb = warm.clone();
        numb.thermal.hand_exposure = 1.0;
        let view = |b: &Body| b.timing_view(0.0, &crate::locomotion::MoveEnv::default(), 240.0, &ctx, &p);
        let (w, n) = (view(&warm), view(&numb));
        // the cold counts once: it is in the fine motor capacity
        let share = thermal::hand_function(1.0, numb.thermal.shiver) / thermal::hand_function(warm.thermal.hand_exposure, warm.thermal.shiver);
        assert!((n.fine_hands / w.fine_hands - share).abs() < 1e-9, "{} {}", n.fine_hands, w.fine_hands);
        for key in ["take", "put", "draw:belt", "search:place"] {
            let (a, b) = (item_seconds(key, &w, &p).unwrap(), item_seconds(key, &n, &p).unwrap());
            assert!(b > 2.0 * a, "{key}: {b} vs {a}");
        }
        assert!(action_seconds(&ActionKind::DoorOpen, &n, &p) > action_seconds(&ActionKind::DoorOpen, &w, &p));
        let step = ActionKind::Step { n: 1 };
        assert_eq!(action_seconds(&step, &n, &p), action_seconds(&step, &w, &p));
    }

    #[test]
    fn the_ground_slows_a_timed_step_but_not_a_door() {
        use crate::locomotion::{Ground, MoveEnv};
        use crate::timing::ActionKind;
        let p = BodyParams::default();
        let ctx = StepCtx::default();
        let b = body(13);
        let secs = |kind: &ActionKind, load_kg: f64, env: &MoveEnv| crate::timing::action_seconds(kind, &b.timing_view(load_kg, env, 240.0, &ctx, &p), &p);
        let step = ActionKind::Step { n: 1 };
        let flat = MoveEnv { slope: 0.0, ground: Ground::Dirt, depth_m: 0.0, lux: None, load_kg: 0.0 };
        let hill = MoveEnv { slope: 0.3, ..flat.clone() };
        let ice = MoveEnv { ground: Ground::Ice, ..flat.clone() };
        let mud = MoveEnv { ground: Ground::Mud, ..flat.clone() };
        let base = secs(&step, 0.0, &flat);
        assert!(base.is_finite() && base > 0.0);
        assert_eq!(base, secs(&step, 0.0, &MoveEnv::default()));
        for env in [&hill, &ice] {
            let s = secs(&step, 0.0, env);
            assert!(s.is_finite() && s > base, "{env:?}: {s} vs {base}");
        }
        // mud with a load: slower than the default ground, and slower than the same load on dirt
        let (on_mud, on_dirt) = (secs(&step, 20.0, &mud), secs(&step, 20.0, &flat));
        assert!(on_mud.is_finite() && on_mud > on_dirt && on_dirt > base, "{on_mud} {on_dirt} {base}");
        // a door is hand work: the same time everywhere
        let door = secs(&ActionKind::DoorOpen, 0.0, &flat);
        for (load_kg, env) in [(0.0, &hill), (0.0, &ice), (20.0, &mud)] {
            assert_eq!(secs(&ActionKind::DoorOpen, load_kg, env), door, "{env:?}");
        }
        // a load counts once, in either place; the sprint speed and the rise time ignore the ground
        let carried = b.timing_view(20.0, &flat, 240.0, &ctx, &p);
        let extra = b.timing_view(0.0, &MoveEnv { load_kg: 20.0, ..flat.clone() }, 240.0, &ctx, &p);
        assert!((carried.walk_ms - extra.walk_ms).abs() < 1e-9, "{} {}", carried.walk_ms, extra.walk_ms);
        let steep = b.timing_view(20.0, &hill, 240.0, &ctx, &p);
        assert_eq!((steep.sprint_ms, steep.rise_s), (carried.sprint_ms, carried.rise_s));
    }

    #[test]
    fn the_physical_body_follows_the_ledger_mass() {
        let p = BodyParams::default();
        let day_min = 1440.0;
        let ctx = StepCtx { day_min, local_min: 0.0 };
        let mut b = person(14, 35.0, Sex::Male, day_min);
        let kg0 = b.needs.reserves.kg;
        let w0 = b.effort.w0_j;
        let mut out = Vec::new();
        // five days on water alone: the ledger burns tissue, and the checks body, the profile and the
        // effort state carry the mass the ledger has left
        for _ in 0..5 {
            let ml = b.needs.reserves.norm_water_ml(day_min) + b.needs.reserves.owed_water_ml();
            b.drink(ml, false, false, &p);
            b.step(day_min * 60.0, &land(), &BodyAction::default(), &ctx, &p, &mut out);
        }
        assert!(b.vit.alive);
        let kg = b.needs.reserves.kg;
        assert!(kg < kg0 - 0.5, "{kg} vs {kg0}");
        assert_eq!(b.phys.mass_kg, kg);
        assert_eq!(b.profile.kg, kg);
        assert_eq!(b.effort.mass_kg, kg);
        assert!((b.effort.w0_j - w0 * kg / kg0).abs() < 1e-6 * w0);
        let ff = b.needs.reserves.fat_kg / kg;
        assert!((b.profile.fat_frac - ff.clamp(0.03, 0.6)).abs() < 1e-12);
    }

    #[test]
    fn thirst_pain_follows_the_felt_thirst() {
        let p = BodyParams::default();
        let day_min = 1440.0;
        let ctx = StepCtx { day_min, local_min: 0.0 };
        let mut dry = person(15, 35.0, Sex::Male, day_min);
        dry.needs.reserves.water_def_ml = 0.04 * dry.needs.reserves.kg0 * 1000.0;
        let mut drank = dry.clone();
        let def = drank.needs.reserves.water_def_ml;
        drank.drink(def, false, false, &p);
        let mut out = Vec::new();
        dry.step(60.0, &land(), &BodyAction::default(), &ctx, &p, &mut out);
        drank.step(60.0, &land(), &BodyAction::default(), &ctx, &p, &mut out);
        let nd = dry.needs_view(&ctx, &p);
        let nk = drank.needs_view(&ctx, &p);
        // the water is still in the gut: the body is as dry as before, but the drinker feels no thirst
        assert!(nd.water_level > 0 && nd.felt_water_level == nd.water_level, "{nd:?}");
        assert_eq!(nk.water_level, nd.water_level, "{nk:?}");
        assert_eq!(nk.felt_water_level, 0, "{nk:?}");
        assert!(dry.pain > 0.0);
        assert!(drank.pain < dry.pain, "{} vs {}", drank.pain, dry.pain);
    }

}
