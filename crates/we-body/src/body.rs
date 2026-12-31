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
use crate::illness::{
    ill_fever, ill_mult, illness_days, FoodPoisoning, Illness, IllnessSpec, Stage, FOOD_POISONING,
};
use crate::intox::{bac_mods, widmark_r, Intox, UNCONSCIOUS_BAC};
use crate::needs::{Needs, NeedsView, Reserves, StepLosses};
use crate::pain::{band, pain_level, PainStates};
use crate::params::BodyParams;
use crate::pharma::{Dose, Pharma};
use crate::profile::{deurenberg_fat, BodyProfile, GROWTH_END_Y};
use crate::sleep::{
    inertia_min, sleep_mods, sleep_stage, wake_chance, wake_threshold_db, DozePosture, Woke,
};
use crate::swim::{
    buoyancy_n, float_share, gear_in_water_kg, head_support_n, swim_met, Floater, Lungs,
};
use crate::thermal::{self, step_thermal, ThermalIn, ThermalSignal, ThermalState};
use crate::types::*;
use crate::water::{after_mods, resuscitate, Asphyxia, Immersion, WaterIn};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_checks::actor::{Actor, Capacities, CondState, Condition, WoundCare};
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
    /// Carbon monoxide dose FED in the air around the body this step (0 = none). >= CO_FED_FAINT faints
    /// the body with `LocCause::Co` and holds it while FED stays >= 1; >= CO_FED_LETHAL kills.
    #[serde(default)]
    pub co_fed: f64,
    /// Heat pain of the scene fire, 0..1 (`SceneActor.heat_pain`). Counted with the body's own radiant
    /// heat pain by max, never summed, so the fire's heat does not count twice.
    #[serde(default)]
    pub fire_heat_pain: f64,
}

impl Default for BodyAction {
    fn default() -> Self {
        BodyAction {
            met: None,
            hold_force_n: None,
            swim: SwimMode::Tread,
            threat: 0.0,
            posture: None,
            ambient_db: None,
            bare_ground: false,
            extra_heat_w: 0.0,
            head_under: false,
            co_fed: 0.0,
            fire_heat_pain: 0.0,
        }
    }
}

/// World context of a step.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StepCtx {
    /// Minutes in a day of the planet.
    pub day_min: f64,
    /// Local time of day at the step start, minutes.
    pub local_min: f64,
}

impl Default for StepCtx {
    /// Noon of a day of 24 h: a fixture for tests. A world passes the day of its planet.
    fn default() -> Self {
        StepCtx {
            day_min: 1440.0,
            local_min: 12.0 * 60.0,
        }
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
    /// \[NEW\] The hands of others on his wounds until a known instant (`Body::hold_pressure`), by wound.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub hands: BTreeMap<WoundId, crate::care::Pressure>,
    /// \[NEW\] Until this second of the body clock his own hands do something else than press his wounds.
    #[serde(default)]
    pub hands_busy_till_s: f64,
    /// \[NEW\] Until this second of the body clock his legs lie raised, if he lies so long.
    #[serde(default)]
    pub legs_till_s: f64,
    pub intox: Intox,
    pub pharma: Pharma,
    pub arousal: Arousal,
    pub needs: Needs,
    pub illnesses: Vec<Illness>,
    /// \[NEW\] Courses of food poisoning, from the meal to their end. No illness of the table: nobody catches one from him.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub poisonings: Vec<FoodPoisoning>,
    /// Immunity until (world minute; None = lifelong).
    pub immune: BTreeMap<IllnessId, Option<f64>>,
    pub mods: Vec<Mod>,
    pub woke: Option<Woke>,
    pub asleep_told: bool,
    /// 0..100.
    pub pain: f64,
    pub airway: AirwayState,
    /// Vomiting not yet in the ledger, times.
    pub vomit_pending: u32,
    /// Daily-roll day of the last illness check (per illness, world day index).
    pub ill_day: BTreeMap<IllnessId, i64>,
    /// \[NEW\] 8.10 extra heat of this body, kcal/day (a pregnancy, [`Body::conceives`]).
    #[serde(default)]
    pub extra_kcal_day: f64,
    /// Body parts permanently lost (ischaemia `LimbLost`, `TQ_LOSS_S`): their capacity factor is 0.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lost_parts: Vec<BodyPart>,
}

/// FED of carbon monoxide at which a body faints (ISO 13571 FED 1) and below which it comes to.
pub const CO_FED_FAINT: f64 = 1.0;
/// FED of carbon monoxide lethal to the body. [unverified]
pub const CO_FED_LETHAL: f64 = 3.0;

/// Unconscious seconds a fight faint starts with (unconscious, not yet counting).
pub const FIGHT_FAINT_ON_S: f64 = 1e-6;

fn epoch_min(i: Instant) -> f64 {
    i.total_ms() as f64 / 60_000.0
}

impl Body {
    /// \[NEW\] She has conceived a child that is carried `whole_min` minutes, `gone_min` of them over. What it costs a human
    /// woman (`BodyParams::pregnancy_kcal_day`) is taken in the measure of this body: the child and the fat she lays by
    /// for its milk are built out of it, the rest is the heat of a body that carries.
    pub fn conceives(&mut self, whole_min: f64, gone_min: f64, p: &BodyParams) {
        let Ok((kg, fat)) = crate::profile::newborn(&self.profile.pop) else {
            return;
        };
        let r = &mut self.needs.reserves;
        r.conceive(kg, fat, whole_min, gone_min);
        let built = r.womb_kcal() / (whole_min.max(1.0) / crate::needs::EARTH_DAY_MIN);
        self.extra_kcal_day = (p.pregnancy_kcal_day * r.meal_x() - built).max(0.0);
    }

    /// \[NEW\] The birth: what she has built of the child leaves her, and from now on she makes milk
    /// (`BodyParams::lactation_kcal_day` of a human woman, in the measure of this body). None: she carried none.
    pub fn bears(&mut self, p: &BodyParams) -> Option<crate::book::Newborn> {
        let child = self.needs.reserves.bear();
        self.nurses(p);
        child
    }

    /// \[NEW\] She makes milk while somebody drinks it. The param is what she eats for it; the fat laid by pays the rest.
    pub fn nurses(&mut self, p: &BodyParams) {
        use crate::book::{LAID_SHARE, MILK_SHARE};
        self.extra_kcal_day = 0.0;
        let r = &mut self.needs.reserves;
        r.brood.milk_kcal_day = p.lactation_kcal_day * r.meal_x() * MILK_SHARE / (1.0 - LAID_SHARE);
    }

    /// \[NEW\] Nobody drinks her milk any more, or she carries no child: what is left of both stays in her.
    pub fn weans(&mut self) {
        self.extra_kcal_day = 0.0;
        self.needs.reserves.wean();
    }

    /// \[NEW\] The body of a newborn is what its mother has built of it, and its first meal is her milk.
    pub fn born_of(&mut self, child: crate::book::Newborn) {
        self.needs.reserves.born_of(child);
        self.sync_mass();
    }

    /// \[NEW\] So much blood leaves her or him at once, l.
    pub fn bleeds_out(&mut self, l: f64) {
        self.blood.lost_l += l;
        self.blood.rbc_lost_l += l;
        self.needs.reserves.bleed(l);
    }

    /// new_body(profile) at world instant 'now'.
    pub fn new(
        id: ActorId,
        seed: WorldSeed,
        profile: BodyProfile,
        now: Instant,
        ctx: &StepCtx,
        p: &BodyParams,
    ) -> Result<Body, CheckError> {
        let phys = profile.phys()?;
        let reserves = Reserves::of_kind(
            profile.kg,
            profile.cm,
            profile.age,
            profile.sex,
            profile.fat_frac,
            profile.pop.mass_k,
        );
        let needs = Needs::start(reserves, epoch_min(now), ctx.local_min, ctx.day_min, p);
        let effort = exertion::fresh_effort(profile.age, profile.sex, profile.fitness, profile.kg);
        let immune = profile.immunity.iter().map(|i| (*i, None)).collect();
        // an infant lies, until he is of an age to stand
        let posture = if crate::locomotion::stands_at(profile.age) {
            Posture::Stand
        } else {
            Posture::LieUp
        };
        Ok(Body {
            id,
            seed,
            phys,
            epoch: now,
            t_s: 0.0,
            vit: Vitals::default(),
            posture,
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
            hands: BTreeMap::new(),
            hands_busy_till_s: 0.0,
            legs_till_s: 0.0,
            intox: Intox::default(),
            pharma: Pharma::default(),
            arousal: Arousal::default(),
            needs,
            illnesses: Vec::new(),
            poisonings: Vec::new(),
            immune,
            mods: Vec::new(),
            woke: None,
            asleep_told: false,
            pain: 0.0,
            airway: AirwayState::Normal,
            vomit_pending: 0,
            ill_day: BTreeMap::new(),
            extra_kcal_day: 0.0,
            lost_parts: Vec::new(),
            profile,
        })
    }

    /// World instant now.
    pub fn now(&self) -> Instant {
        Sink {
            epoch: self.epoch,
            out: &mut Vec::new(),
        }
        .instant(self.t_s)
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
        self.needs
            .view(self.now_min(), ctx.local_min, ctx.day_min, p)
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
        self.needs_view(ctx, p)
            .exhausted
            .max(exertion::exhausted_level(self.effort.frac(), p))
            .min(5)
    }
    /// [NEW] Alcohol or a substance is still being absorbed or active: long calm steps are split into
    /// CHEM_DT_S chunks so faint, vomit, seizure and lethal-roll events land near their true time.
    pub fn chem_active(&self, p: &BodyParams) -> bool {
        if self.intox.gut_g() > 1e-9 || self.intox.bac_g_l > 0.0 {
            return true;
        }
        let t = self.now_min();
        p.cfg.substances.as_ref().is_some_and(|table| {
            self.pharma.doses.iter().any(|d| {
                table
                    .spec_of(&d.substance)
                    .is_some_and(|s| t >= d.t_min - 1e-9 && t - d.t_min < s.active_window_min())
            })
        })
    }

    /// \[NEW\] A course is open that must not stand still while the world goes on: a wound, an illness, a poisoning,
    /// alcohol or its hangover, a dose at work, a faint, a timed effect. Each of them ends by itself in a body that is
    /// stepped.
    pub fn course_open(&self, p: &BodyParams) -> bool {
        !self.wounds.is_empty()
            || !self.illnesses.is_empty()
            || !self.poisonings.is_empty()
            || self.chem_active(p)
            || self.intox.hangover(self.now_min()) > 0.0
            || self.vit.loc_cause.is_some()
            || self.mods.iter().any(|m| m.until_s.is_some())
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
            || self.vit.loc_cause.is_some_and(|c| {
                c != LocCause::Alcohol && c != LocCause::Substance && c != LocCause::Co
            })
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
    fn state_mult_x(
        &self,
        ctx: &StepCtx,
        p: &BodyParams,
        with_needs: bool,
        effort: &Capacities,
    ) -> Capacities {
        let mut m = self.awake_mult_x(ctx, p, with_needs, effort);
        if !self.vit.conscious() || !self.vit.alive {
            m = Capacities {
                strength: 0.0,
                speed: 0.0,
                reaction: 0.0,
                agility: 0.0,
                fine: 0.0,
                endurance: 0.0,
                speech: 0.0,
                cognition: 0.0,
                vision: 0.0,
                hearing: 0.0,
            };
        } else if self.asleep() {
            m.vision = 0.0;
            m.speech = 0.0;
        }
        m
    }

    /// `state_mult_x` of this body as if it were awake and conscious.
    fn awake_mult_x(
        &self,
        ctx: &StepCtx,
        p: &BodyParams,
        with_needs: bool,
        effort: &Capacities,
    ) -> Capacities {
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
        let an = anemia_factor(
            self.blood_volume_l(),
            self.blood.lost_l,
            self.blood.rbc_lost_l,
        );
        m.endurance *= an;
        // s06 A.2 Exhausted(level): strength, speed, endurance *= max(0, 1 - 0.15 level)
        // (left out of the shivering capacity: needs and core change within a calm step, and the closed
        // form holds its inputs fixed over the step) [NEW]
        let ex = if with_needs {
            (1.0 - 0.15 * f64::from(self.exhausted_level_of(&nv))).max(0.0)
        } else {
            1.0
        };
        m.strength *= ex;
        m.speed *= ex;
        m.endurance *= ex;
        let t = self.now_min();
        for i in &self.illnesses {
            if let Some(spec) = p.illnesses.get(&i.id) {
                if i.stage(spec, t) == Stage::Sick {
                    m = caps_mul(&m, &ill_mult(i.severe));
                }
            }
        }
        // bad meals weaken like one illness, however many there are
        if let Some(severe) = self
            .poisonings
            .iter()
            .filter(|c| c.is_sick(t))
            .map(|c| c.severe)
            .max()
        {
            m = caps_mul(&m, &ill_mult(severe));
        }
        let d = self.pharma.effects.drowsy;
        m.cognition *= 1.0 - d;
        m.reaction *= 1.0 - 0.5 * d; // [unverified]
        m.fine *= 1.0 - 0.3 * self.arousal.tremor(p);
        m
    }

    /// The ten capacities now.
    pub fn caps(&self, ctx: &StepCtx, p: &BodyParams) -> Capacities {
        full_caps(
            &self.phys,
            &self.wounds,
            &self.profile.old_wounds,
            &self.lost_parts,
            self.blood.lost_l,
            &self.state_mult(ctx, p),
        )
    }

    /// \[NEW\] The ten capacities this body has awake and conscious now. Sleep and faint are flags and conditions of their
    /// own in a scene and a fight, where one can be woken inside a moment.
    pub fn waking_caps(&self, ctx: &StepCtx, p: &BodyParams) -> Capacities {
        let m = self.awake_mult_x(ctx, p, true, &exertion::effort_mods(self.effort.frac(), p));
        full_caps(
            &self.phys,
            &self.wounds,
            &self.profile.old_wounds,
            &self.lost_parts,
            self.blood.lost_l,
            &m,
        )
    }

    /// The we-checks sheet: capacities(sheet) == caps(). Exhausted is a condition on it for its -10 a level; the
    /// capacity it takes counts once.
    pub fn actor_sheet(&self, ctx: &StepCtx, p: &BodyParams) -> Actor {
        let mut a = Actor::new(self.id, self.phys.clone());
        for w in &self.wounds {
            let Some(c) = w.to_check() else { continue };
            // without its care a healed wound would take all it took when it was fresh
            let care = WoundCare {
                healed: w.healed.clamp(0.0, 1.0),
                tourniquet: w.tourniquet_s.is_some() && w.on_limb(),
            };
            if care != WoundCare::default() {
                a.wound_care.insert(c.id, care);
            }
            a.wounds.push(c);
        }
        a.blood_lost_l = self.blood.lost_l;
        a.fatigue = 1.0 - self.effort.frac();
        let level = self.exhausted_level(ctx, p);
        if level > 0 {
            a.conditions.insert(
                Condition::Exhausted,
                CondState {
                    level,
                    until_s: None,
                },
            );
        }
        a.body = bake(&a, &self.caps(ctx, p));
        a.body.immunity = self.immune.keys().copied().collect();
        if self.posture.is_lying() {
            if let Ok(x) = we_checks::actor::add_condition(&a, Condition::Prone, None, 1) {
                a = x;
            }
        }
        a
    }

    fn floater(&self) -> Floater {
        Floater {
            kg: self.profile.kg,
            fat_frac: self.profile.fat_frac,
            height_m: self.profile.cm / 100.0,
            age: self.profile.age,
            sex: self.profile.sex,
        }
    }

    /// Floats with head out (own buoyancy, gear, aids or someone holding) in water of density 'rho' under gravity
    /// 'g', m/s2.
    pub fn buoyant(&self, rho: f64, g: f64, p: &BodyParams) -> bool {
        let n = buoyancy_n(
            &self.floater(),
            gear_in_water_kg(&self.clothing.armor),
            float_share(&self.clothing.floats),
            Lungs::Normal,
            rho,
            g,
        );
        self.water.held_by.is_some() || n >= head_support_n(self.profile.kg, g, p)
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

    /// Advance the body by dt seconds; events appended to 'out'. Gravity and air pressure come from 'env'; where it
    /// has none the reference value stands in and `gaps` says so (gravity counts in water, pressure in air).
    pub fn step(
        &mut self,
        dt: f64,
        env: &we_contracts::body::BodyEnv,
        act: &BodyAction,
        ctx: &StepCtx,
        p: &BodyParams,
        out: &mut Vec<BodyEvent>,
    ) {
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
                let c = StepCtx {
                    day_min: ctx.day_min,
                    local_min: (ctx.local_min + done / 60.0).rem_euclid(ctx.day_min),
                };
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
        let depth = env.depth_m.unwrap_or(0.0);
        let height_m = self.profile.cm / 100.0;
        let wade = we_contracts::env::wade_level(depth, height_m, p.cfg.swim_depth_frac);
        // Ankle-deep water wets the feet only: no immersion state, posture is free, air and fire still act.
        let in_immersion = env.in_water() && wade != Some(we_contracts::scales::WadeLevel::Ankle);
        if let Some(want) = act.posture {
            self.take_posture(want);
        }
        // water entry / exit
        if in_immersion && !self.water.in_water {
            self.water.enter(env.water_c);
            if depth > p.cfg.swim_depth_frac * height_m {
                self.posture = Posture::Swim;
            }
            thermal::soak_share(
                &mut self.clothing,
                thermal::clothing_wet_share(depth, height_m, self.posture, p.cfg.swim_depth_frac),
            );
        } else if !in_immersion && self.water.in_water {
            let mut sink = Sink {
                epoch: self.epoch,
                out,
            };
            self.water
                .leave(&self.vit, &mut sink, start_s, Cause::Climbed);
            if self.posture == Posture::Swim {
                self.posture = if self.vit.conscious() {
                    Posture::Stand
                } else {
                    Posture::LieDown
                };
            }
        }
        if !in_immersion {
            // Ankle-deep water still wets the feet of a body already standing on land.
            thermal::soak_share(
                &mut self.clothing,
                thermal::clothing_wet_share(depth, height_m, self.posture, p.cfg.swim_depth_frac),
            );
            // What falls out of the sky wets the clothes of who is under it.
            thermal::weather_soak(
                &mut self.clothing,
                bsa_m2(&self.phys),
                env.precip_mm_h.unwrap_or(0.0),
                env.snow_mm_h.unwrap_or(0.0),
                dt,
            );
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
        let mut cold_j = 0.0;
        let mut met_s = 0.0;
        while done < dt - 1e-9 {
            let mut h = if acute {
                ACUTE_DT_S.min(dt - done)
            } else {
                dt - done
            };
            let at0 = start_s + done;
            // Split the step where hands come to the wounds or leave them, and where raised legs sink.
            if let Some(t) = self.next_hold_change(at0) {
                h = h.min(t - at0);
            }
            self.blood.legs_up = at0 + 1e-6 < self.legs_till_s && self.posture.is_lying();
            let laid = self.lay_hands(at0);
            let met = self.step_met(act);
            met_s += met * h;
            self.fast_step(
                h,
                at0,
                met,
                env,
                act,
                ctx,
                p,
                out,
                &mut sweat_ml,
                &mut insensible,
                &mut cold_j,
            );
            self.check_hold(at0 + h, out);
            for id in laid {
                self.press.remove(&id);
            }
            done += h;
            if self.vit.death_reported {
                break;
            }
        }
        self.t_s = start_s + dt;
        let minutes = dt / 60.0;
        let avg_met = met_s / dt;
        self.slow_step(
            minutes, start_min, avg_met, sweat_ml, insensible, cold_j, act, ctx, p, out,
        );
        // a hold is valid for one step (s06 3.10): it lapses for both sides at the step end
        self.hold_other = None;
        self.water.held_by = None;
        // a press given for this step ends with it; hands that stay (`hold_pressure`) and raised legs have their own end
        self.press.clear();
        let now = self.t_s;
        self.hands.retain(|_, x| x.till_s > now + 1e-6);
        self.blood.legs_up = now + 1e-6 < self.legs_till_s && self.posture.is_lying();
        out.sort_by_key(|e| e.at);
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

#[cfg(test)]
mod care_state_tests;
#[cfg(test)]
mod state_tests;
#[cfg(test)]
mod tests;

mod stepping;

mod commands_and_views;
pub use commands_and_views::*;
