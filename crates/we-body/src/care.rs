//! Care and rescue between bodies (s06 3.10, 3.13, 3.20, 3.29): first aid with the helper's own check,
//! holding another person's head above water, antidotes by name, and the melee defence roll with the
//! defender's disadvantage.

use crate::bleeding::{bandage_bleed_factor, rate_now, PRESS_FACTOR};
use crate::body::{Body, BodyAction, StepCtx};
use crate::params::BodyParams;
use crate::swim::{can_hold_other, float_share, gear_in_water_kg, hold_lift_n, Floater};
use crate::types::{BodyEvent, BodyEventKind, Cause, HeadPos, Sink, SwimMode, Wound};
use serde::{Deserialize, Serialize};
use we_checks::actor::{can_act, Actor};
use we_checks::ids::WoundId;
use we_checks::resolve::IMPROVISED_QUALITY;
use we_checks::SkillId;
use we_checks::{CheckCtx, Judge, Tool};
use we_contracts::body::BodyEnv;
use we_contracts::scales::{AidKind, Treatment};
use we_contracts::substances::SubstanceUse;
use we_core::id::ActorId;
use we_core::scale::{BodyPart, Degree};

/// \[NEW\] 8.5 time a debridement takes, s. // [unverified]
pub const DEBRIDE_S: f64 = 900.0;
/// \[NEW\] 8.5 extra bleeding of a fumbled debridement, ml/min. // [unverified]
pub const DEBRIDE_FUMBLE_BLEED: f64 = 15.0;

/// Result of an aid (s06 3.13 aid -> AidResult).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AidResult {
    /// The aid was carried out (helper able to act, a target wound where one is needed).
    pub possible: bool,
    /// The aid did what it should (bandage: the helper's surgery check succeeded).
    pub ok: bool,
    /// The patient died while being helped.
    pub died: bool,
    /// The wound treated (fight aid picks the one with the highest bleed_ml_min).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wound: Option<WoundId>,
    /// Degree of the helper's check (bandage only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub degree: Option<Degree>,
    /// Seconds the helper's hands were busy.
    pub seconds: f64,
}

impl AidResult {
    fn impossible() -> AidResult {
        AidResult {
            possible: false,
            ok: false,
            died: false,
            wound: None,
            degree: None,
            seconds: 0.0,
        }
    }
}

/// \[NEW\] The hands of another on a wound until an instant of the body clock. His own hands are not kept: they press
/// what they reach whenever they are free (`Body::lay_hands`).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pressure {
    pub till_s: f64,
    pub by: ActorId,
}

/// \[NEW\] Age from which somebody presses and dresses his own wounds, human years. [unverified]
pub const SELF_CARE_AGE_Y: f64 = 4.0;
/// \[NEW\] How long legs that were propped up stay so, s: until he gets up or this time is over. [unverified]
pub const LEGS_UP_S: f64 = 1800.0;

/// The hold a holder keeps for one step (s06 3.10, scene_hooks.hold_in_water).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HoldState {
    pub other: ActorId,
    /// Tread: the holder's static buoyancy suffices; HoldOther: active work (MET 9.8 economy).
    pub mode: SwimMode,
}

/// Why a hold failed.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HoldFail {
    NotInWater,
    HolderCannotAct,
    TooHeavy,
}

/// Result of hold_in_water.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HoldResult {
    pub held: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<SwimMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fail: Option<HoldFail>,
    /// Lift the other body needs to keep its head out, N.
    pub need_n: f64,
}

/// hold_in_water(holder, other, floats_n) (s06 3.10): valid for one step; both in water, holder conscious.
/// static = can_hold_other -> Tread; else if the holder has W' left, hands not numb (exposure < 1) and the
/// head is not under -> HoldOther; else "too heavy". 'floats_n' is extra float lift the holder can use, 'g' the
/// gravity of the place, m/s2.
pub fn hold_in_water(
    holder: &mut Body,
    other: &mut Body,
    floats_n: f64,
    rho_water: f64,
    g: f64,
    p: &BodyParams,
) -> HoldResult {
    let fl = |b: &Body| Floater {
        kg: b.profile.kg,
        fat_frac: b.profile.fat_frac,
        height_m: b.profile.cm / 100.0,
        age: b.profile.age,
        sex: b.profile.sex,
    };
    let need = hold_lift_n(
        &fl(other),
        gear_in_water_kg(&other.clothing.armor),
        float_share(&other.clothing.floats),
        rho_water,
        g,
        p,
    );
    let fail = |f: HoldFail| HoldResult {
        held: false,
        mode: None,
        fail: Some(f),
        need_n: need,
    };
    if !holder.water.in_water || !other.water.in_water {
        return fail(HoldFail::NotInWater);
    }
    if !holder.vit.conscious() || holder.asleep() {
        return fail(HoldFail::HolderCannotAct);
    }
    let static_ok = can_hold_other(
        &fl(holder),
        gear_in_water_kg(&holder.clothing.armor),
        float_share(&holder.clothing.floats) + floats_n.max(0.0),
        need,
        rho_water,
        g,
        p,
    );
    let mode = if static_ok {
        SwimMode::Tread
    } else if holder.effort.frac() > 0.0
        && holder.thermal.hand_exposure < 1.0
        && holder.water.head != HeadPos::Under
    {
        SwimMode::HoldOther
    } else {
        return fail(HoldFail::TooHeavy);
    };
    holder.hold_other = Some(HoldState {
        other: other.id,
        mode,
    });
    other.hold_in_water(Some(holder.id));
    HoldResult {
        held: true,
        mode: Some(mode),
        fail: None,
        need_n: need,
    }
}

impl Body {
    /// \[NEW\] The wounds two hands can press at `at_s` of the body clock, worst bleeding first, one for each hand of
    /// `hands` (right, left). `own`: they are his own hands, and a hand does not reach the arm it belongs to. A wound
    /// another's hands are on is left to them.
    fn wounds_to_press(&self, hands: [bool; 2], own: bool, at_s: f64) -> Vec<WoundId> {
        let held = |id: &WoundId| self.hands.get(id).is_some_and(|x| x.till_s > at_s + 1e-6);
        let mut bleeding: Vec<&Wound> = self
            .wounds
            .iter()
            .filter(|w| rate_now(w) > 0.0 && !held(&w.id))
            .collect();
        bleeding.sort_by(|a, b| rate_now(b).total_cmp(&rate_now(a)).then(a.id.cmp(&b.id)));
        let mut free = hands;
        let mut out = Vec::new();
        for w in bleeding {
            let reaches = |hand: usize| {
                let arm = [BodyPart::RightArm, BodyPart::LeftArm][hand];
                free[hand] && !(own && w.part == arm)
            };
            // The arms leave him one hand each; for the rest of the body either will do.
            let Some(hand) = (0..2).find(|h| reaches(*h)) else {
                continue;
            };
            free[hand] = false;
            out.push(w.id);
        }
        out
    }

    /// \[NEW\] Old enough and awake to look after his own wounds.
    pub fn cares_for_himself(&self) -> bool {
        self.vit.conscious() && !self.asleep() && self.profile.age >= SELF_CARE_AGE_Y
    }

    /// \[NEW\] The wounds his own hands lie on at `at_s` of the body clock: who bleeds, is awake and has his hands free
    /// presses, whatever the mode of the world.
    fn own_press(&self, at_s: f64) -> Vec<WoundId> {
        if at_s + 1e-6 < self.hands_busy_till_s
            || self.wounds.is_empty()
            || self.water.in_water
            || !self.cares_for_himself()
            || !self.bleeds()
        {
            return Vec::new();
        }
        self.wounds_to_press(self.hands_work(), true, at_s)
    }

    /// \[NEW\] The hands on his wounds at `at_s`, others' and his own, join `press` for one sub-step. Returns the wounds
    /// to take out of it again; a wound the step was given a press for stays in.
    pub(crate) fn lay_hands(&mut self, at_s: f64) -> Vec<WoundId> {
        let mut laid = self.own_press(at_s);
        laid.extend(
            self.hands
                .iter()
                .filter(|(_, x)| x.till_s > at_s + 1e-6)
                .map(|(id, _)| *id),
        );
        laid.retain(|id| self.press.insert(*id, PRESS_FACTOR).is_none());
        laid
    }

    /// \[NEW\] The wounds that are pressed now, by others or by himself.
    pub fn pressed(&self) -> Vec<WoundId> {
        let mut out = self.own_press(self.t_s);
        out.extend(
            self.hands
                .iter()
                .filter(|(_, x)| x.till_s > self.t_s + 1e-6)
                .map(|(id, _)| *id),
        );
        out.sort();
        out
    }

    /// \[NEW\] The hands of `by`, who is not himself, lie for `seconds` from now on the wound named, if it bleeds and
    /// nobody holds it, and on the worst of the others: one wound for each hand (`hands`: right, left), each bleeding
    /// `PRESS_FACTOR` of its rate, however the time is cut into steps. What his hands lay on before they leave. When
    /// others hold every wound he relieves the one whose hands would leave first. Returns the wound he presses; None:
    /// nothing bleeds, or he has no hand for it.
    pub fn hold_pressure(
        &mut self,
        by: ActorId,
        hands: [bool; 2],
        wound: Option<WoundId>,
        seconds: f64,
    ) -> Option<WoundId> {
        if !self.vit.alive || by == self.id || !(seconds > 0.0) || !hands.contains(&true) {
            return None;
        }
        let (now, till_s) = (self.t_s, self.t_s + seconds);
        self.hands
            .retain(|_, x| x.by != by && x.till_s > now + 1e-6);
        let mut on = self.wounds_to_press(hands, false, now);
        if let Some(id) = wound {
            let bleeds = self.wounds.iter().any(|w| w.id == id && rate_now(w) > 0.0);
            if bleeds && !self.hands.contains_key(&id) {
                on.retain(|x| *x != id);
                on.insert(0, id);
                on.truncate(hands.iter().filter(|h| **h).count());
            }
        }
        if let Some(first) = on.first().copied() {
            for id in on {
                self.hands.insert(id, Pressure { till_s, by });
            }
            return Some(first);
        }
        let (id, x) = self
            .hands
            .iter_mut()
            .min_by(|a, b| a.1.till_s.total_cmp(&b.1.till_s).then(a.0.cmp(b.0)))?;
        *x = Pressure {
            till_s: till_s.max(x.till_s),
            by,
        };
        Some(*id)
    }

    /// \[NEW\] The hands of `by` leave his wounds at `at_s` of the body clock.
    pub fn hands_off(&mut self, by: ActorId, at_s: f64) {
        let now = self.t_s;
        self.hands.retain(|_, x| {
            if x.by == by {
                x.till_s = x.till_s.min(at_s);
            }
            x.till_s > now + 1e-6
        });
    }

    /// \[NEW\] His own hands do something else until `till_s` of the body clock: they press no wound of his meanwhile.
    pub fn hands_at_work(&mut self, till_s: f64) {
        if till_s.is_finite() {
            self.hands_busy_till_s = self.hands_busy_till_s.max(till_s);
        }
    }

    /// \[NEW\] The next instant of the body clock after `at_s` at which hands come or go or the legs sink.
    pub(crate) fn next_hold_change(&self, at_s: f64) -> Option<f64> {
        self.hands
            .values()
            .map(|x| x.till_s)
            .chain([self.hands_busy_till_s, self.legs_till_s])
            .filter(|t| *t > at_s + 1e-6)
            .reduce(f64::min)
    }

    /// \[NEW\] He bleeds so that he feels and others see it, dressed or not (`BLEED_SIGN_ML_MIN`).
    pub fn bleeds(&self) -> bool {
        self.vit.alive
            && self.wounds.iter().map(rate_now).sum::<f64>() >= crate::signs::BLEED_SIGN_ML_MIN
    }

    /// \[NEW\] Does the blood he will have lost in `seconds`, his own hands on the worst wounds, leave him conscious?
    pub fn keeps_conscious_for(&self, seconds: f64) -> bool {
        let mine = if self.cares_for_himself() {
            self.hands_work()
        } else {
            [false; 2]
        };
        let press: std::collections::BTreeMap<WoundId, f64> = self
            .wounds_to_press(mine, true, self.t_s)
            .into_iter()
            .map(|id| (id, PRESS_FACTOR))
            .collect();
        self.vit.conscious()
            && self.blood.lost_l
                + crate::bleeding::total_loss_l(&self.wounds, seconds.max(0.0), &press)
                < self.blood.faint_l(self.blood_volume_l())
    }

    /// \[NEW\] A dressing still does something for this wound: it is undressed, or the dressing on it is a bad one (worse
    /// than a success would leave) and it still bleeds so that it shows, or it is infected and nobody has cleaned it.
    /// One rule for who dresses (`aid_target`), who feels the need (`signs::wound_need`) and who offers.
    pub fn wants_dressing(w: &Wound) -> bool {
        let bad = |f: f64| f > bandage_bleed_factor(w.severity, Degree::Success) + 1e-9;
        let open = w.healed < 1.0
            && match w.treated {
                Treatment::None => true,
                Treatment::Dressing => {
                    w.dressed.is_some_and(bad) && rate_now(w) >= crate::signs::BLEED_SIGN_ML_MIN
                }
                Treatment::Surgical => false,
            };
        open || (w.infected && !w.cleaned)
    }

    /// \[NEW\] A wound under a tourniquet nobody needs any more: with it off, the wounds of that limb would bleed less
    /// than anybody notices, having clotted or been dressed well. The limb behind it dies in `TQ_LOSS_S`; while the
    /// blood behind it would still run, the limb is given for the life. Ties by the longest time, then id.
    pub fn idle_tourniquet(&self) -> Option<WoundId> {
        if !self.vit.alive {
            return None;
        }
        let would_bleed = |part: BodyPart| -> f64 {
            self.wounds
                .iter()
                .filter(|w| w.part == part)
                .map(|w| {
                    rate_now(&Wound {
                        tourniquet_s: None,
                        ..w.clone()
                    })
                })
                .sum()
        };
        self.wounds
            .iter()
            .filter(|w| {
                w.tourniquet_s.is_some() && would_bleed(w.part) < crate::signs::BLEED_SIGN_ML_MIN
            })
            .max_by(|a, b| {
                a.tourniquet_s
                    .unwrap_or(0.0)
                    .total_cmp(&b.tourniquet_s.unwrap_or(0.0))
                    .then(b.id.cmp(&a.id))
            })
            .map(|w| w.id)
    }

    /// \[NEW\] s06 8.5 surgical debridement by a helper: the wound is pressed (0.2) while the patient is
    /// stepped for 'seconds' (default DEBRIDE_S), then the helper rolls SURGERY (the item if it serves
    /// surgery, else improvised -15). Success -> treated = Surgical, cleaned, bleeding stopped (sepsis
    /// progression stops, healing at its best). A fumble opens the wound further: bleed +=
    /// DEBRIDE_FUMBLE_BLEED ml/min [NEW]. No wound given -> the worst infected wound (sepsis first, then
    /// severity, ties by id).
    #[allow(clippy::too_many_arguments)]
    pub fn debride_by(
        &mut self,
        wound: Option<WoundId>,
        helper: &Actor,
        item: Option<&Tool>,
        seconds: Option<f64>,
        env: &BodyEnv,
        ctx: &StepCtx,
        p: &BodyParams,
        out: &mut Vec<BodyEvent>,
    ) -> AidResult {
        if !can_act(helper) || !self.vit.alive {
            return AidResult::impossible();
        }
        let target = wound.or_else(|| self.aid_target(AidKind::Debride, None));
        let Some(id) = target.filter(|id| self.wounds.iter().any(|w| w.id == *id)) else {
            return AidResult::impossible();
        };
        let secs = seconds.unwrap_or(DEBRIDE_S);
        let secs = if secs.is_finite() { secs.max(0.0) } else { 0.0 };
        if secs > 0.0 {
            self.press.insert(id, PRESS_FACTOR);
            self.step(secs, env, &BodyAction::default(), ctx, p, out);
        }
        let died = !self.vit.alive;
        if died || !self.wounds.iter().any(|w| w.id == id) {
            return AidResult {
                possible: true,
                ok: false,
                died,
                wound: Some(id),
                degree: None,
                seconds: secs,
            };
        }
        let tool = item
            .filter(|t| t.for_skills.contains(&SkillId::SURGERY))
            .cloned()
            .unwrap_or_else(|| Tool::new(IMPROVISED_QUALITY, &[SkillId::SURGERY]));
        let cctx = CheckCtx {
            tool: Some(tool),
            ..CheckCtx::default()
        };
        let key = self.key().sub(("debride", self.ms_key(), id.0));
        let degree =
            match Judge::standard().check(helper, SkillId::SURGERY, &self.dice(), &key, &cctx) {
                Ok(r) => r.degree(),
                Err(_) => Degree::Impossible,
            };
        let ok = degree.is_success();
        self.apply_debride(id, degree);
        AidResult {
            possible: true,
            ok,
            died: false,
            wound: Some(id),
            degree: Some(degree),
            seconds: secs,
        }
    }

    /// The wound a care of this kind treats, on `part` when one is named: tourniquet -> worst bleeding un-tourniquetted
    /// limb wound; release_tourniquet -> longest-tourniquetted wound; debride -> worst infected, else the worst
    /// bleeding nobody operated on; clean -> infected or dirty, else worst bleeding; bandage -> what a dressing still
    /// does something for (`wants_dressing`), worst bleeding first; press -> worst bleeding; legs_up -> None. Ties by id.
    pub fn aid_target(&self, kind: AidKind, part: Option<BodyPart>) -> Option<WoundId> {
        let here = |w: &&Wound| part.is_none_or(|p| w.part == p);
        let worst = |fits: fn(&Wound) -> bool| {
            self.wounds
                .iter()
                .filter(here)
                .filter(|w| w.bleed_ml_min > 0.0 && w.tourniquet_s.is_none() && fits(w))
                .max_by(|a, b| {
                    a.bleed_ml_min
                        .total_cmp(&b.bleed_ml_min)
                        .then(b.id.cmp(&a.id))
                })
                .map(|w| w.id)
        };
        let of = self.wounds.iter().filter(here);
        match kind {
            AidKind::LegsUp => None,
            AidKind::ReleaseTourniquet => of
                .filter(|w| w.tourniquet_s.is_some())
                .max_by(|a, b| {
                    a.tourniquet_s
                        .unwrap_or(0.0)
                        .total_cmp(&b.tourniquet_s.unwrap_or(0.0))
                        .then(b.id.cmp(&a.id))
                })
                .map(|w| w.id),
            AidKind::Debride => of
                .filter(|w| w.infected)
                .max_by(|a, b| {
                    (a.sepsis, a.severity)
                        .cmp(&(b.sepsis, b.severity))
                        .then(b.id.cmp(&a.id))
                })
                .map(|w| w.id)
                .or_else(|| worst(|w| w.treated < Treatment::Surgical)),
            AidKind::Clean => of
                .filter(|w| w.infected || w.dirty_water)
                .max_by(|a, b| {
                    (a.infected, a.severity)
                        .cmp(&(b.infected, b.severity))
                        .then(b.id.cmp(&a.id))
                })
                .map(|w| w.id)
                .or_else(|| worst(|_| true)),
            AidKind::Bandage => of
                .filter(|w| Body::wants_dressing(w))
                .max_by(|a, b| {
                    let runs = |w: &Wound| {
                        if w.tourniquet_s.is_none() {
                            w.bleed_ml_min
                        } else {
                            0.0
                        }
                    };
                    runs(a)
                        .total_cmp(&runs(b))
                        .then(a.severity.cmp(&b.severity))
                        .then(b.id.cmp(&a.id))
                })
                .map(|w| w.id),
            AidKind::Tourniquet => worst(Wound::on_limb),
            AidKind::Press => worst(|_| true),
        }
    }

    /// aid(patient, wound, kind, helper, item, seconds) (s06 3.13, 3.29): the helper must be able to act;
    /// while helping, the wound is pressed (0.2) for 'seconds' of bleeding (default action_s: pressure
    /// bandage 60 s, tourniquet 30 s, press and legs-up 0 s). Bandage -> the helper's surgery check (tool =
    /// item if it serves surgery, else improvised -15), bleed *= BANDAGE_FACTOR[degree] (severity 5: not
    /// below 0.5), treated >= dressing; ok = success. Tourniquet -> all wounds on that limb. LegsUp ->
    /// legs_up. No wound given -> the fight rule: the wound with the highest bleeding.
    #[allow(clippy::too_many_arguments)]
    pub fn aid_by(
        &mut self,
        kind: AidKind,
        wound: Option<WoundId>,
        helper: &Actor,
        item: Option<&Tool>,
        seconds: Option<f64>,
        env: &BodyEnv,
        ctx: &StepCtx,
        p: &BodyParams,
        out: &mut Vec<BodyEvent>,
    ) -> AidResult {
        if kind == AidKind::Debride {
            return self.debride_by(wound, helper, item, seconds, env, ctx, p, out);
        }
        if !can_act(helper) || !self.vit.alive {
            return AidResult::impossible();
        }
        let target = match kind {
            AidKind::LegsUp => None,
            _ => match wound.or_else(|| self.aid_target(kind, None)) {
                Some(id) if self.wounds.iter().any(|w| w.id == id) => Some(id),
                _ => return AidResult::impossible(),
            },
        };
        if kind == AidKind::Tourniquet
            && !target
                .and_then(|id| self.wounds.iter().find(|w| w.id == id))
                .is_some_and(Wound::on_limb)
        {
            return AidResult::impossible();
        }
        let secs = seconds.unwrap_or(match kind {
            AidKind::Bandage | AidKind::Clean => p.cfg.action_s.pressure_bandage,
            AidKind::Tourniquet | AidKind::ReleaseTourniquet => p.cfg.action_s.tourniquet,
            _ => 0.0,
        });
        let secs = if secs.is_finite() { secs.max(0.0) } else { 0.0 };
        // the wound is pressed while the helper works; the press ends with that step
        if secs > 0.0 {
            if let Some(id) = target {
                self.press.insert(id, PRESS_FACTOR);
            }
            self.step(secs, env, &BodyAction::default(), ctx, p, out);
        }
        let died = !self.vit.alive;
        let mut res = AidResult {
            possible: true,
            ok: !died,
            died,
            wound: target,
            degree: None,
            seconds: secs,
        };
        if died {
            return res;
        }
        match kind {
            AidKind::Bandage => {
                let tool = item
                    .filter(|t| t.for_skills.contains(&SkillId::SURGERY))
                    .cloned()
                    .unwrap_or_else(|| Tool::new(IMPROVISED_QUALITY, &[SkillId::SURGERY]));
                let cctx = CheckCtx {
                    tool: Some(tool),
                    ..CheckCtx::default()
                };
                let key = self
                    .key()
                    .sub(("aid", self.ms_key(), target.map_or(0, |w| w.0)));
                let degree = match Judge::standard().check(
                    helper,
                    SkillId::SURGERY,
                    &self.dice(),
                    &key,
                    &cctx,
                ) {
                    Ok(r) => r.degree(),
                    Err(_) => Degree::Impossible,
                };
                res.degree = Some(degree);
                res.ok = degree.is_success();
                if let Some(id) = target {
                    res.possible = self.apply_bandage(id, degree);
                }
            }
            AidKind::Clean => {
                let tool = item
                    .filter(|t| t.for_skills.contains(&SkillId::SURGERY))
                    .cloned()
                    .unwrap_or_else(|| Tool::new(IMPROVISED_QUALITY, &[SkillId::SURGERY]));
                let cctx = CheckCtx {
                    tool: Some(tool),
                    ..CheckCtx::default()
                };
                let key = self
                    .key()
                    .sub(("clean", self.ms_key(), target.map_or(0, |w| w.0)));
                let degree = match Judge::standard().check(
                    helper,
                    SkillId::SURGERY,
                    &self.dice(),
                    &key,
                    &cctx,
                ) {
                    Ok(r) => r.degree(),
                    Err(_) => Degree::Impossible,
                };
                res.degree = Some(degree);
                res.ok = degree.is_success();
                if let Some(id) = target {
                    self.clean_wound(id, degree);
                }
            }
            _ => {
                res.ok = self.aid(kind, target, Degree::Success);
            }
        }
        res
    }

    /// Bandage a wound with a check degree already rolled (severity-5 floor, treated >= dressing). A new dressing takes
    /// the place of a worse one; one no better changes nothing of the bleeding. An impossible one leaves the wound as it
    /// was: false, nothing was put on it. `cleaned` is set only on an infected wound with a successful degree.
    pub(crate) fn apply_bandage(&mut self, id: WoundId, degree: Degree) -> bool {
        let Some(w) = self.wounds.iter_mut().find(|w| w.id == id) else {
            return false;
        };
        if degree == Degree::Impossible {
            return false;
        }
        let new = bandage_bleed_factor(w.severity, degree);
        match w.treated {
            Treatment::None => {
                w.bleed_ml_min *= new;
                w.dressed = Some(new);
                w.treated = Treatment::Dressing;
            }
            Treatment::Dressing => {
                if let Some(old) = w.dressed.filter(|old| new < *old) {
                    w.bleed_ml_min *= new / old;
                    w.dressed = Some(new);
                }
            }
            Treatment::Surgical => {}
        }
        if w.infected && degree.is_success() {
            w.cleaned = true;
        }
        self.press.remove(&id);
        self.hands.remove(&id);
        true
    }

    /// Clean a wound with a check degree already rolled: removes dirty water, and on an infected
    /// wound with a successful degree marks it cleaned (dressed after infection).
    pub(crate) fn clean_wound(&mut self, id: WoundId, degree: Degree) -> bool {
        let Some(w) = self.wounds.iter_mut().find(|w| w.id == id) else {
            return false;
        };
        w.dirty_water = false;
        if w.infected && degree.is_success() {
            w.cleaned = true;
        }
        true
    }

    /// Surgical debridement outcome for a check degree already rolled (sepsis stops on success; a fumble
    /// adds DEBRIDE_FUMBLE_BLEED bleeding). The helper's time is accounted by the caller's act.
    pub(crate) fn apply_debride(&mut self, id: WoundId, degree: Degree) -> bool {
        if !self.wounds.iter().any(|w| w.id == id) {
            return false;
        }
        if degree.is_success() {
            self.surgery(id);
        } else if degree == Degree::Fumble {
            if let Some(w) = self.wounds.iter_mut().find(|w| w.id == id) {
                w.bleed_ml_min += DEBRIDE_FUMBLE_BLEED;
            }
        }
        true
    }

    /// Tourniquet on a limb: every wound on that limb gets tourniquet_s = 0 (timers already running keep going).
    pub fn tourniquet_part(&mut self, part: BodyPart) -> bool {
        let mut any = false;
        for w in self
            .wounds
            .iter_mut()
            .filter(|w| w.part == part && w.on_limb())
        {
            any = true;
            if w.tourniquet_s.is_none() {
                w.tourniquet_s = Some(0.0);
            }
        }
        any
    }

    /// release_tourniquet(body, part): all wounds on that limb.
    pub fn release_tourniquet_part(&mut self, part: BodyPart) {
        for w in self.wounds.iter_mut().filter(|w| w.part == part) {
            w.tourniquet_s = None;
        }
    }

    /// give_antidote(body, name) (s06 3.20): 'name' is either a substance-table row of kind Antidote
    /// {substance}, or the antidote name a substance spec lists (spec.antidote.name). Each matched substance
    /// gets the spec's block share. False when nothing matched (no table, unknown name, no spec antidote).
    pub fn give_antidote(&mut self, name: &str, p: &BodyParams) -> bool {
        let Some(table) = p.cfg.substances.as_ref() else {
            return false;
        };
        let mut hits: Vec<(String, f64)> = Vec::new();
        if let Some(SubstanceUse::Antidote { substance }) = table.get(name) {
            if let Some(a) = table.spec_of(substance).and_then(|s| s.antidote.as_ref()) {
                hits.push((substance.clone(), a.block));
            }
        }
        for s in table.substances() {
            if let Some(a) = table.spec_of(s).and_then(|sp| sp.antidote.as_ref()) {
                if a.name == name && !hits.iter().any(|(h, _)| h == s) {
                    hits.push((s.to_string(), a.block));
                }
            }
        }
        for (s, b) in &hits {
            self.antidote(s, *b);
        }
        !hits.is_empty()
    }

    /// End-of-sub-step hold check: a holder who ran out of W', lost consciousness or left the water lets go.
    pub(crate) fn check_hold(&mut self, at: f64, out: &mut Vec<BodyEvent>) {
        let Some(h) = self.hold_other else { return };
        let spent = h.mode == SwimMode::HoldOther && self.effort.frac() <= 0.0;
        if spent || !self.vit.conscious() || !self.water.in_water {
            self.hold_other = None;
            Sink {
                epoch: self.epoch,
                out,
            }
            .push(
                BodyEventKind::ReleasedHold { other: h.other },
                Some(if spent {
                    Cause::Exhausted
                } else if !self.vit.conscious() {
                    Cause::Unconscious
                } else {
                    Cause::Climbed
                }),
                at,
            );
        }
    }
}

/// [NEW] Lockstep step of a holder and the body they hold up in water (s06 3.10 refinement).
/// Two bodies step independently, so a hold that breaks inside a step would otherwise keep the held
/// body buoyant until that step ends. step_pair advances both in ACUTE_DT_S chunks while the hold is
/// on (holder first each chunk); the second after the holder lets go (ReleasedHold), the held body's
/// held_by is cleared and it carries on alone. After a release both finish the step in one call each.
/// Calm closed forms are exact for any split, so chunking changes nothing else. Events go to 'out_h'
/// and 'out_o'. The hold lapses at the end of the step as usual.
#[allow(clippy::too_many_arguments)]
pub fn step_pair(
    holder: &mut Body,
    held: &mut Body,
    dt: f64,
    env_h: &BodyEnv,
    env_o: &BodyEnv,
    act_h: &BodyAction,
    act_o: &BodyAction,
    ctx: &StepCtx,
    p: &BodyParams,
    out_h: &mut Vec<BodyEvent>,
    out_o: &mut Vec<BodyEvent>,
) -> PairStep {
    let mut done = 0.0;
    let mut released_at: Option<f64> = None;
    let holding = |h: &Body, o: &Body| {
        h.hold_other.is_some_and(|s| s.other == o.id) && o.water.held_by == Some(h.id)
    };
    let chunk_ctx = |done: f64| {
        let local = ctx.local_min + done / 60.0;
        // without a day there is no hour to wrap
        StepCtx {
            day_min: ctx.day_min,
            local_min: if ctx.day_min > 0.0 {
                local.rem_euclid(ctx.day_min)
            } else {
                local
            },
        }
    };
    while done < dt - 1e-9 && holding(holder, held) {
        let h = crate::body::ACUTE_DT_S.min(dt - done);
        let c = chunk_ctx(done);
        let hs = holder.hold_other;
        let by = held.water.held_by;
        let n0 = out_h.len();
        holder.step(h, env_h, act_h, &c, p, out_h);
        let released = out_h[n0..]
            .iter()
            .any(|e| matches!(e.kind, BodyEventKind::ReleasedHold { .. }))
            || holder.vit.death_reported;
        held.step(h, env_o, act_o, &c, p, out_o);
        done += h;
        if released {
            released_at = Some(holder.t_s);
            break;
        }
        // the hold is still on: carry it into the next chunk
        holder.hold_other = hs;
        held.water.held_by = by;
    }
    if done < dt - 1e-9 {
        let c = chunk_ctx(done);
        holder.step(dt - done, env_h, act_h, &c, p, out_h);
        held.step(dt - done, env_o, act_o, &c, p, out_o);
    }
    holder.hold_other = None;
    held.water.held_by = None;
    PairStep {
        released_at_s: released_at,
    }
}

/// [NEW] Result of step_pair.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PairStep {
    /// Body clock second at which the holder let go, if the hold broke during the step.
    pub released_at_s: Option<f64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::{make_profile, Occupation, PopulationParams};
    use we_contracts::scales::WoundKind;
    use we_core::id::{PersonId, WorldSeed};
    use we_core::time::Instant;
    use we_core::units::G0;

    fn body(seed: u64, pid: u64) -> Body {
        let p = BodyParams::default();
        let prof = make_profile(
            WorldSeed(seed),
            PersonId(pid),
            30.0,
            Some(crate::types::Sex::Male),
            Some(Occupation::Peasant),
            true,
            &PopulationParams::default(),
            &[],
            &p,
        )
        .unwrap();
        Body::new(
            ActorId::Person(PersonId(pid)),
            WorldSeed(seed),
            prof,
            Instant::at_minute(10_000),
            &StepCtx::default(),
            &p,
        )
        .unwrap()
    }
    fn land() -> BodyEnv {
        BodyEnv {
            air_c: Some(20.0),
            rh: Some(0.5),
            wind_m_s: Some(1.0),
            depth_m: Some(0.0),
            gravity_ms2: Some(G0),
            pressure_hpa: Some(1013.25),
            ..BodyEnv::default()
        }
    }
    fn water() -> BodyEnv {
        BodyEnv {
            air_c: Some(20.0),
            water_c: Some(20.0),
            depth_m: Some(4.0),
            rh: Some(0.5),
            gravity_ms2: Some(G0),
            pressure_hpa: Some(1013.25),
            ..BodyEnv::default()
        }
    }
    fn cut(b: &mut Body, id: u64, part: BodyPart, sev: u8, bleed: f64) {
        let now = b.now();
        b.add_wound(
            Wound::new(WoundId(id), part, WoundKind::Cut, sev, bleed, now),
            &mut Vec::new(),
        );
    }

    #[test]
    fn bandage_by_helper_is_deterministic_and_targets_worst_wound() {
        let p = BodyParams::default();
        let ctx = StepCtx::default();
        let run = || {
            let mut pat = body(1, 1);
            cut(&mut pat, 1, BodyPart::LeftArm, 2, 20.0);
            cut(&mut pat, 2, BodyPart::RightLeg, 3, 80.0);
            let helper = body(2, 2)
                .actor_sheet(&ctx, &p)
                .with_skill(SkillId::SURGERY, 80)
                .unwrap();
            let mut out = Vec::new();
            let r = pat.aid_by(
                AidKind::Bandage,
                None,
                &helper,
                None,
                None,
                &land(),
                &ctx,
                &p,
                &mut out,
            );
            (
                r,
                pat.wounds
                    .iter()
                    .find(|w| w.id == WoundId(2))
                    .map(|w| (w.bleed_ml_min, w.treated)),
            )
        };
        let (r, w) = run();
        assert_eq!(run().0, r);
        assert!(r.possible && !r.died);
        assert_eq!(r.wound, Some(WoundId(2)));
        assert_eq!(r.seconds, p.cfg.action_s.pressure_bandage);
        let d = r.degree.unwrap();
        assert_eq!(r.ok, d.is_success());
        let (bleed, treated) = w.unwrap();
        assert!((bleed - 80.0 * bandage_bleed_factor(3, d)).abs() < 1e-9);
        assert_eq!(treated, Treatment::Dressing);
    }

    #[test]
    fn severity_five_floor_and_tourniquet_limb() {
        let mut b = body(3, 1);
        cut(&mut b, 1, BodyPart::LeftLeg, 5, 100.0);
        cut(&mut b, 2, BodyPart::LeftLeg, 2, 10.0);
        cut(&mut b, 3, BodyPart::Chest, 2, 10.0);
        assert!(b.aid(AidKind::Bandage, Some(WoundId(1)), Degree::Critical));
        assert!((b.wounds[0].bleed_ml_min - 50.0).abs() < 1e-9);
        assert!(b.aid(AidKind::Tourniquet, Some(WoundId(2)), Degree::Success));
        assert!(b
            .wounds
            .iter()
            .filter(|w| w.part == BodyPart::LeftLeg)
            .all(|w| w.tourniquet_s == Some(0.0)));
        assert!(!b.aid(AidKind::Tourniquet, Some(WoundId(3)), Degree::Success));
        b.release_tourniquet_part(BodyPart::LeftLeg);
        assert!(b.wounds.iter().all(|w| w.tourniquet_s.is_none()));
        assert!(b.aid(AidKind::Press, Some(WoundId(3)), Degree::Failure));
        assert_eq!(b.press.get(&WoundId(3)), Some(&PRESS_FACTOR));
    }

    #[test]
    fn debridement_by_surgeon() {
        let p = BodyParams::default();
        let ctx = StepCtx::default();
        let run = |skill: u8| {
            let mut pat = body(6, 1);
            cut(&mut pat, 1, BodyPart::LeftArm, 2, 0.0);
            cut(&mut pat, 2, BodyPart::RightLeg, 3, 0.0);
            pat.wounds[1].infected = true;
            pat.wounds[1].infected_day = Some(0);
            let helper = body(7, 2)
                .actor_sheet(&ctx, &p)
                .with_skill(SkillId::SURGERY, skill)
                .unwrap();
            let r = pat.debride_by(
                None,
                &helper,
                None,
                Some(60.0),
                &land(),
                &ctx,
                &p,
                &mut Vec::new(),
            );
            (r, pat.wounds[1].clone())
        };
        let (r, w) = run(95);
        assert_eq!(run(95).0, r, "deterministic");
        assert!(r.possible && !r.died);
        assert_eq!(r.wound, Some(WoundId(2)), "targets the infected wound");
        assert_eq!(r.ok, r.degree.unwrap().is_success());
        if r.ok {
            assert_eq!(w.treated, Treatment::Surgical);
            assert!(w.cleaned);
        } else {
            assert_ne!(w.treated, Treatment::Surgical);
        }
        // nothing infected and no wound named -> impossible
        let mut clean = body(8, 1);
        cut(&mut clean, 1, BodyPart::LeftArm, 2, 0.0);
        let helper = body(7, 2).actor_sheet(&ctx, &p);
        assert!(
            !clean
                .debride_by(
                    None,
                    &helper,
                    None,
                    None,
                    &land(),
                    &ctx,
                    &p,
                    &mut Vec::new()
                )
                .possible
        );
    }

    #[test]
    fn helper_who_cannot_act_cannot_aid() {
        let p = BodyParams::default();
        let ctx = StepCtx::default();
        let mut pat = body(4, 1);
        cut(&mut pat, 1, BodyPart::LeftArm, 2, 20.0);
        let mut helper = body(5, 2).actor_sheet(&ctx, &p);
        helper.blood_lost_l = 10.0;
        let r = pat.aid_by(
            AidKind::Press,
            None,
            &helper,
            None,
            None,
            &land(),
            &ctx,
            &p,
            &mut Vec::new(),
        );
        assert!(!r.possible);
        let ok_helper = body(5, 2).actor_sheet(&ctx, &p);
        let r = pat.aid_by(
            AidKind::LegsUp,
            None,
            &ok_helper,
            None,
            None,
            &land(),
            &ctx,
            &p,
            &mut Vec::new(),
        );
        assert!(r.possible && r.ok && pat.blood.legs_up);
    }

    #[test]
    fn pressing_during_aid_slows_bleeding() {
        let p = BodyParams::default();
        let ctx = StepCtx::default();
        let helper = body(6, 2).actor_sheet(&ctx, &p);
        let mut a = body(6, 1);
        cut(&mut a, 1, BodyPart::RightLeg, 4, 300.0);
        // the other has his hands full, else he would press it himself
        let mut b = a.clone();
        b.hands_at_work(b.t_s + 60.0);
        a.aid_by(
            AidKind::Tourniquet,
            None,
            &helper,
            None,
            Some(30.0),
            &land(),
            &ctx,
            &p,
            &mut Vec::new(),
        );
        b.step(
            30.0,
            &land(),
            &BodyAction::default(),
            &ctx,
            &p,
            &mut Vec::new(),
        );
        assert!(
            a.blood.lost_l < b.blood.lost_l,
            "{} {}",
            a.blood.lost_l,
            b.blood.lost_l
        );
        assert!(a.wounds[0].tourniquet_s.is_some());
        assert!(a.press.is_empty());
    }

    #[test]
    fn hold_in_water_modes_and_lapse() {
        let p = BodyParams::default();
        let ctx = StepCtx::default();
        let mut h = body(7, 1);
        let mut o = body(8, 2);
        assert_eq!(
            hold_in_water(&mut h, &mut o, 0.0, 1000.0, G0, &p).fail,
            Some(HoldFail::NotInWater)
        );
        h.step(
            1.0,
            &water(),
            &BodyAction::default(),
            &ctx,
            &p,
            &mut Vec::new(),
        );
        o.step(
            1.0,
            &water(),
            &BodyAction::default(),
            &ctx,
            &p,
            &mut Vec::new(),
        );
        o.clothing.armor.push(we_contracts::body::SubmergedMass {
            kg: 15.0,
            density_kg_m3: 7800.0,
        });
        let r = hold_in_water(&mut h, &mut o, 0.0, 1000.0, G0, &p);
        assert!(r.held && r.need_n > 0.0);
        assert_eq!(r.mode, Some(SwimMode::HoldOther));
        assert!(o.buoyant(1000.0, G0, &p));
        // a big float makes the hold static
        let r2 = hold_in_water(&mut h, &mut o, 2000.0, 1000.0, G0, &p);
        assert_eq!(r2.mode, Some(SwimMode::Tread));
        // the hold lapses at the step end for both
        h.step(
            2.0,
            &water(),
            &BodyAction::default(),
            &ctx,
            &p,
            &mut Vec::new(),
        );
        o.step(
            2.0,
            &water(),
            &BodyAction::default(),
            &ctx,
            &p,
            &mut Vec::new(),
        );
        assert!(h.hold_other.is_none() && o.water.held_by.is_none());
    }

    #[test]
    fn exhausted_holder_releases() {
        let p = BodyParams::default();
        let ctx = StepCtx::default();
        let mut h = body(9, 1);
        let mut o = body(10, 2);
        h.step(
            1.0,
            &water(),
            &BodyAction::default(),
            &ctx,
            &p,
            &mut Vec::new(),
        );
        o.step(
            1.0,
            &water(),
            &BodyAction::default(),
            &ctx,
            &p,
            &mut Vec::new(),
        );
        o.clothing.armor.push(we_contracts::body::SubmergedMass {
            kg: 15.0,
            density_kg_m3: 7800.0,
        });
        h.effort.w_bal_j = 1.0;
        let r = hold_in_water(&mut h, &mut o, 0.0, 1000.0, G0, &p);
        assert_eq!(r.mode, Some(SwimMode::HoldOther));
        let mut out = Vec::new();
        h.step(5.0, &water(), &BodyAction::default(), &ctx, &p, &mut out);
        let rel: Vec<_> = out
            .iter()
            .filter(|e| matches!(e.kind, BodyEventKind::ReleasedHold { .. }))
            .collect();
        assert_eq!(rel.len(), 1);
        assert_eq!(rel[0].kind, BodyEventKind::ReleasedHold { other: o.id });
        assert_eq!(rel[0].cause, Some(Cause::Exhausted));
        // too tired to start a new active hold
        h.effort.w_bal_j = 0.0;
        assert_eq!(
            hold_in_water(&mut h, &mut o, 0.0, 1000.0, G0, &p).fail,
            Some(HoldFail::TooHeavy)
        );
    }

    #[test]
    fn antidote_by_name() {
        use we_contracts::substances::{
            AntidoteSpec, EmaxCurve, PharmaEffect, SubstanceSpec, SubstanceTable,
        };
        let spec = SubstanceSpec {
            tmax_min: 30.0,
            half_life_min: 120.0,
            f: 1.0,
            vd_l_kg: 1.0,
            effects: [(
                PharmaEffect::Drowsy,
                EmaxCurve {
                    ec50_mg_l: 1.0,
                    emax: 0.9,
                },
            )]
            .into_iter()
            .collect(),
            ld50_mg_kg: None,
            antidote: Some(AntidoteSpec {
                name: "charcoal".into(),
                block: 0.6,
            }),
        };
        let table = SubstanceTable(
            [
                (
                    "poppy".to_string(),
                    SubstanceUse::Drug {
                        substance: "poppy".into(),
                        dose_mg: 100.0,
                        spec: Some(spec),
                    },
                ),
                (
                    "charcoal".to_string(),
                    SubstanceUse::Antidote {
                        substance: "poppy".into(),
                    },
                ),
            ]
            .into_iter()
            .collect(),
        );
        let mut p = BodyParams::default();
        p.cfg.substances = None;
        let mut b = body(11, 1);
        assert!(!b.give_antidote("charcoal", &p));
        p.cfg.substances = Some(table);
        assert!(!b.give_antidote("salt", &p));
        assert!(b.give_antidote("charcoal", &p));
        assert_eq!(b.pharma.antidotes.get("poppy"), Some(&0.6));
    }

    #[test]
    fn data_gaps_reported() {
        let p = BodyParams::default();
        let mut b = body(12, 1);
        b.step(
            60.0,
            &BodyEnv {
                depth_m: Some(0.0),
                ..BodyEnv::default()
            },
            &BodyAction::default(),
            &StepCtx::default(),
            &p,
            &mut Vec::new(),
        );
        assert!(b.gaps.contains(&crate::types::DataGap::AirTemp));
        b.step(
            60.0,
            &BodyEnv {
                air_c: Some(15.0),
                depth_m: Some(0.0),
                ..BodyEnv::default()
            },
            &BodyAction::default(),
            &StepCtx::default(),
            &p,
            &mut Vec::new(),
        );
        assert!(
            b.gaps.contains(&crate::types::DataGap::Humidity)
                && !b.gaps.contains(&crate::types::DataGap::AirTemp)
        );
        b.step(
            60.0,
            &land(),
            &BodyAction::default(),
            &StepCtx::default(),
            &p,
            &mut Vec::new(),
        );
        assert!(b.gaps.is_empty());
        // an unknown planet: the reference stands in, and the body says so
        use crate::types::DataGap::{Gravity, Pressure};
        b.step(
            60.0,
            &BodyEnv {
                gravity_ms2: None,
                pressure_hpa: None,
                ..land()
            },
            &BodyAction::default(),
            &StepCtx::default(),
            &p,
            &mut Vec::new(),
        );
        assert_eq!(b.gaps.iter().copied().collect::<Vec<_>>(), [Pressure]);
        b.step(
            3.0,
            &BodyEnv {
                gravity_ms2: None,
                pressure_hpa: None,
                ..water()
            },
            &BodyAction::default(),
            &StepCtx::default(),
            &p,
            &mut Vec::new(),
        );
        assert_eq!(b.gaps.iter().copied().collect::<Vec<_>>(), [Gravity]);
    }

    #[test]
    fn melee_defence_disadvantage_only_helps_the_attacker() {
        use we_checks::combat::{AttackOpts, Catalog, Defense};
        let p = BodyParams::default();
        let ctx = StepCtx::default();
        let cat = Catalog::standard();
        let sword = cat.weapon("sword").unwrap().clone();
        let opts = AttackOpts {
            defense: Defense::Dodge,
            ..AttackOpts::default()
        };
        let (mut h0, mut h2) = (0, 0);
        for i in 0..60u64 {
            let key = we_checks::RollKey::new(("dd", i));
            let mut a = body(20, 1);
            let mut d = body(21, 2);
            let r0 = crate::body::strike(
                &mut a.clone(),
                &mut d.clone(),
                &sword,
                &opts,
                0,
                &ctx,
                &p,
                &key,
                &mut Vec::new(),
                &mut Vec::new(),
            )
            .unwrap();
            let r2 = crate::body::strike(
                &mut a,
                &mut d,
                &sword,
                &opts,
                2,
                &ctx,
                &p,
                &key,
                &mut Vec::new(),
                &mut Vec::new(),
            )
            .unwrap();
            assert!(
                r2.hit || !r0.hit,
                "key {i}: a hit without disadvantage became a miss with it"
            );
            h0 += u32::from(r0.hit);
            h2 += u32::from(r2.hit);
        }
        assert!(h2 >= h0 && h2 > 0);
    }

    #[test]
    fn step_pair_drops_the_held_body_when_the_holder_lets_go() {
        let p = BodyParams::default();
        let ctx = StepCtx::default();
        let mut h = body(9, 1);
        let mut o = body(10, 2);
        h.step(
            1.0,
            &water(),
            &BodyAction::default(),
            &ctx,
            &p,
            &mut Vec::new(),
        );
        o.step(
            1.0,
            &water(),
            &BodyAction::default(),
            &ctx,
            &p,
            &mut Vec::new(),
        );
        o.clothing.armor.push(we_contracts::body::SubmergedMass {
            kg: 15.0,
            density_kg_m3: 7800.0,
        });
        h.effort.w_bal_j = 1.0;
        assert_eq!(
            hold_in_water(&mut h, &mut o, 0.0, 1000.0, G0, &p).mode,
            Some(SwimMode::HoldOther)
        );
        let t0 = h.t_s;
        let (mut oh, mut oo) = (Vec::new(), Vec::new());
        let (h2, o2) = (h.clone(), o.clone());
        let r = step_pair(
            &mut h,
            &mut o,
            30.0,
            &water(),
            &water(),
            &BodyAction::default(),
            &BodyAction::default(),
            &ctx,
            &p,
            &mut oh,
            &mut oo,
        );
        let at = r.released_at_s.expect("holder lets go");
        assert!(at > t0 && at < t0 + 30.0, "{at}");
        assert!((h.t_s - (t0 + 30.0)).abs() < 1e-9 && (o.t_s - (t0 + 30.0)).abs() < 1e-9);
        assert!(h.hold_other.is_none() && o.water.held_by.is_none());
        assert_eq!(
            oh.iter()
                .filter(|e| matches!(e.kind, BodyEventKind::ReleasedHold { .. }))
                .count(),
            1
        );
        // deterministic
        let (mut h3, mut o3) = (h2, o2);
        let (mut a, mut b) = (Vec::new(), Vec::new());
        let r2 = step_pair(
            &mut h3,
            &mut o3,
            30.0,
            &water(),
            &water(),
            &BodyAction::default(),
            &BodyAction::default(),
            &ctx,
            &p,
            &mut a,
            &mut b,
        );
        assert_eq!(r, r2);
        assert_eq!(h, h3);
        assert_eq!(o, o3);
        assert_eq!(oo, b);
    }

    #[test]
    fn step_pair_without_a_hold_is_two_plain_steps() {
        let p = BodyParams::default();
        let ctx = StepCtx::default();
        let (mut h, mut o) = (body(11, 1), body(12, 2));
        let (mut h2, mut o2) = (h.clone(), o.clone());
        let r = step_pair(
            &mut h,
            &mut o,
            60.0,
            &water(),
            &water(),
            &BodyAction::default(),
            &BodyAction::default(),
            &ctx,
            &p,
            &mut Vec::new(),
            &mut Vec::new(),
        );
        assert_eq!(r.released_at_s, None);
        h2.step(
            60.0,
            &water(),
            &BodyAction::default(),
            &ctx,
            &p,
            &mut Vec::new(),
        );
        o2.step(
            60.0,
            &water(),
            &BodyAction::default(),
            &ctx,
            &p,
            &mut Vec::new(),
        );
        assert_eq!(h, h2);
        assert_eq!(o, o2);
    }
}
