//! Read-outs (s06 3.24 signs, 3.25 wound tier, 3.27 body_view, 3.26 verb table, \[NEW\] 8.8 urges).
//! Observers get signs, never numbers.

use crate::bleeding::{rate_now, shock_class_of, wound_lethality};
use crate::body::{Body, BodyAction, StepCtx};
use crate::exertion::Activity;
use crate::illness::Stage;
use crate::params::BodyParams;
use crate::thermal::{cold_level, hand_function};
use crate::types::{AirwayState, FearState, HeadPos, PainBand};
use serde::{Deserialize, Serialize};
use we_contracts::body::{tier_from, BodyView, OwnSign, VisibleSign};
use we_contracts::scales::{Posture, SwimMode, WoundKind, WoundTier};
use we_core::scale::BodyPart;

/// Bleeding sign threshold, ml/min.
pub const BLEED_SIGN_ML_MIN: f64 = 1.0;

fn shiver_on(b: &Body) -> bool {
    b.thermal.shiver > crate::thermal::SHIVER_SEEN
}

/// own_signs (alive and conscious only), sorted and deduplicated.
pub fn own_signs(b: &Body, ctx: &StepCtx, p: &BodyParams) -> Vec<OwnSign> {
    let mut s = Vec::new();
    if !b.vit.alive || !b.vit.conscious() {
        return s;
    }
    let head = b.water.head;
    let inw = b.water.in_water;
    if inw && head == HeadPos::Under {
        s.push(OwnSign::UnderWater);
    }
    if b.airway == AirwayState::Choking || (inw && b.water.aspirated) {
        s.push(OwnSign::Choking);
    } else if b.airway == AirwayState::Coughing {
        s.push(OwnSign::Coughing);
    }
    if b.airway == AirwayState::Held {
        s.push(OwnSign::BreathHeld);
    }
    let frac = b.effort.frac();
    if frac <= 0.15 {
        s.push(OwnSign::OutOfBreath);
    } else if b.airway == AirwayState::Gasping || frac <= 0.5 {
        s.push(OwnSign::BreathHeavy);
    }
    match cold_level(b.thermal.core_c, b.thermal.shiver, b.thermal.hand_exposure) {
        3 => s.push(OwnSign::VeryCold),
        1 | 2 => s.push(OwnSign::Cold),
        _ => {}
    }
    if shiver_on(b) {
        s.push(OwnSign::Shivering);
    }
    if b.thermal.hand_exposure >= 1.0
        || hand_function(b.thermal.hand_exposure, b.thermal.shiver) < 0.5
    {
        s.push(OwnSign::HandsNumb);
    }
    if inw || crate::thermal::wet_frac(&b.clothing) > 0.1 {
        s.push(OwnSign::Wet);
    }
    if b.thermal.core_c >= 39.0 {
        s.push(OwnSign::Overheated);
    } else if b.thermal.core_c >= 38.0 || (b.effort.met > 3.0 && b.thermal.core_c > 37.3) {
        s.push(OwnSign::Hot);
    }
    if b.thermal.heat_pain > 0.0 {
        s.push(OwnSign::Scorched);
    }
    for w in &b.wounds {
        s.push(OwnSign::Wound(w.part));
    }
    if b.wounds.iter().map(rate_now).sum::<f64>() >= BLEED_SIGN_ML_MIN {
        s.push(OwnSign::Bleeding);
    }
    let sc = shock_class_of(b.blood.lost_l, b.blood_volume_l());
    if sc >= 2 {
        s.push(OwnSign::Dizzy);
    }
    if sc >= 1 || frac <= 0.0 {
        s.push(OwnSign::Weak);
    }
    if b.intox.bac_g_l >= 0.5 {
        s.push(OwnSign::Drunk);
    }
    match crate::pain::band(b.pain) {
        PainBand::Severe => s.push(OwnSign::SeverePain),
        PainBand::Moderate | PainBand::Mild => s.push(OwnSign::Pain),
        PainBand::None => {}
    }
    if b.arousal.hr_bpm(p) >= 145.0 {
        s.push(OwnSign::HeartPounding);
    }
    if b.arousal.tremor(p) > 0.0 && !shiver_on(b) {
        s.push(OwnSign::Trembling);
    }
    if b.pharma.effects.drowsy >= 0.5 || b.needs_view(ctx, p).sleep_level >= 3 {
        s.push(OwnSign::Sleepy);
    }
    if b.intox.bac_g_l >= 1.8 || b.intox.vomit_told {
        s.push(OwnSign::Nauseous);
    }
    match b.arousal.fear.state {
        FearState::Panic => s.push(OwnSign::Panic),
        FearState::Shaken => s.push(OwnSign::Afraid),
        FearState::Steady => {}
    }
    if (inw && matches!(head, HeadPos::Under | HeadPos::MouthIn))
        || matches!(
            b.airway,
            AirwayState::Held | AirwayState::Choking | AirwayState::None
        )
    {
        s.push(OwnSign::CannotSpeak);
    }
    s.sort();
    s.dedup();
    s
}

/// All visible signs (each gated by its own min_range in we_contracts::body::visible_at).
pub fn visible_signs(b: &Body) -> Vec<VisibleSign> {
    let mut s = Vec::new();
    let inw = b.water.in_water;
    let out = !b.vit.alive || !b.vit.conscious();
    if inw {
        if out && b.water.head == HeadPos::Under {
            s.push(VisibleSign::FaceDownInWater);
        } else if b.water.head == HeadPos::Under {
            s.push(VisibleSign::HeadUnder);
        } else if b.water.struggle_s > 0.0 || b.water.head == HeadPos::MouthIn {
            s.push(VisibleSign::StrugglingInWater);
        } else {
            s.push(VisibleSign::InWater);
        }
    } else {
        s.push(VisibleSign::Posture(b.posture.arena(false)));
        if out {
            s.push(VisibleSign::Still);
        } else if b.asleep() {
            s.push(VisibleSign::Asleep);
        }
    }
    if b.vit.alive && (b.effort.frac() <= 0.5 || b.airway == AirwayState::Gasping) {
        s.push(VisibleSign::BreathHeavy);
    }
    if b.vit.alive && b.airway == AirwayState::Coughing {
        s.push(VisibleSign::Coughing);
    }
    if b.vit.alive && shiver_on(b) {
        s.push(VisibleSign::Shivering);
    }
    let legs = b
        .wounds
        .iter()
        .any(|w| matches!(w.part, BodyPart::LeftLeg | BodyPart::RightLeg) && w.severity >= 2);
    if legs && b.posture == Posture::Stand && !inw && !out {
        s.push(VisibleSign::Limp);
    }
    if b.vit.alive && (b.thermal.core_c >= 38.0 || b.effort.met > 6.0) && !inw {
        s.push(VisibleSign::Sweating);
    }
    if inw || crate::thermal::wet_frac(&b.clothing) > 0.1 {
        s.push(VisibleSign::Wet);
    }
    let bleeding = b.wounds.iter().map(rate_now).sum::<f64>() >= BLEED_SIGN_ML_MIN;
    if bleeding
        || b.wounds
            .iter()
            .any(|w| w.kind != WoundKind::Blunt && w.severity >= 2)
    {
        s.push(VisibleSign::Blood);
    }
    let sc = shock_class_of(b.blood.lost_l, b.blood_volume_l());
    if sc >= 2 || b.thermal.core_c < 35.0 || !b.vit.alive {
        s.push(VisibleSign::Pale);
    }
    for w in &b.wounds {
        if rate_now(w) >= BLEED_SIGN_ML_MIN {
            s.push(VisibleSign::BloodOn(w.part));
        }
    }
    if b.vit.conscious() && b.vit.alive && crate::pain::band(b.pain) == PainBand::Severe {
        if let Some(w) = b
            .wounds
            .iter()
            .max_by(|a, c| a.severity.cmp(&c.severity).then(c.id.cmp(&a.id)))
        {
            s.push(VisibleSign::Clutching(w.part));
        }
    }
    s.sort();
    s.dedup();
    s
}

/// wound_tier of a part (None = whole body; shock only for the whole body).
pub fn wound_tier(b: &Body, part: Option<BodyPart>) -> Option<WoundTier> {
    let v = b.blood_volume_l();
    let ws: Vec<_> = b
        .wounds
        .iter()
        .filter(|w| part.is_none_or(|p| w.part == p))
        .collect();
    let sev = ws.iter().map(|w| w.severity).max().unwrap_or(0).min(5);
    let leth = ws
        .iter()
        .map(|w| wound_lethality(w, v))
        .sum::<f64>()
        .min(1.0);
    let shock = if part.is_none() {
        shock_class_of(b.blood.lost_l, v).min(4)
    } else {
        0
    };
    tier_from(sev, leth, shock).ok().flatten()
}

/// pain_places for others' description.
pub fn pain_places(b: &Body) -> Vec<(BodyPart, PainBand)> {
    crate::pain::pain_places(&b.wounds)
}

/// body_view: the contract read-out.
pub fn body_view(b: &Body, p: &BodyParams) -> BodyView {
    let shiver = if b.thermal.shiver <= 0.0 {
        0
    } else {
        crate::speech::shiver_grade(b.thermal.shiver, p) as u8
    };
    let head_under = b.water.in_water && b.water.head == HeadPos::Under;
    BodyView {
        mass_kg: Some(b.profile.kg),
        cm: Some(b.profile.cm),
        age: b.profile.age,
        sex: b.profile.sex,
        fitness: b.profile.fitness,
        breath: Some(crate::exertion::breath(
            &b.effort,
            None,
            matches!(b.airway, AirwayState::Held | AirwayState::None),
            p,
        )),
        w_bal: b.effort.frac(),
        wounds: b.wounds.iter().map(|w| w.to_contract()).collect(),
        blood_lost_l: b.blood.lost_l.min(b.blood_volume_l()),
        bac_g_l: b.intox.bac_g_l,
        pain: crate::pain::pain01(b.pain),
        arousal: b.arousal.level.clamp(-1.0, 1.0),
        core_c: b.thermal.core_c,
        shiver,
        hand_c: None,
        hand_function: Some(hand_function(b.thermal.hand_exposure, b.thermal.shiver)),
        wet: b.water.in_water || crate::thermal::wet_frac(&b.clothing) > 0.1,
        posture: b.posture,
        head_under,
        load_frac: 0.0,
    }
}

/// Engine verbs a body can perform (s06 3.26 verb table).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verb {
    Walk,
    Approach,
    Leave,
    Step,
    Retreat,
    Run,
    BreakThrough,
    Swim,
    Dive,
    TreadWater,
    Strike,
    Shove,
    Press,
    Grab,
    Wrest,
    Restrain,
    Guard,
    PullOut,
    Bandage,
    Tourniquet,
    Signal,
    Freeze,
    Surrender,
    Wait,
    Look,
    Listen,
    Silent,
    Talk,
    Rest,
    StandUp,
    Sit,
    LieDown,
    Eat,
    Drink,
    Wash,
    Cook,
}

/// action_body(verb, run_ms, in_water, holding): (MET, posture, swim mode). In water the posture is
/// always Swim; holding someone forces HoldOther.
pub fn action_body(verb: Verb, run_ms: f64, in_water: bool, holding: bool) -> BodyAction {
    use Verb::*;
    let (met, posture, swim) = match verb {
        Walk | Approach | Leave | Step | Retreat => (3.5, Some(Posture::Stand), SwimMode::Swim),
        Run | BreakThrough => (
            crate::exertion::met_of_speed(run_ms),
            Some(Posture::Stand),
            SwimMode::Swim,
        ),
        Swim | Dive => (6.0, Some(Posture::Swim), SwimMode::Swim),
        TreadWater => (3.5, Some(Posture::Swim), SwimMode::Tread),
        Strike | Shove | Press | Grab | Wrest | Restrain | Guard => {
            (Activity::Fight.met(), None, SwimMode::Tread)
        }
        PullOut => (7.8, None, SwimMode::HoldOther),
        Bandage | Tourniquet => (1.5, Some(Posture::Kneel), SwimMode::Tread),
        Signal | Freeze | Surrender | Wait | Look | Listen | Silent | Talk | Rest => {
            (1.0, None, SwimMode::Tread)
        }
        StandUp => (1.0, Some(Posture::Stand), SwimMode::Tread),
        Sit => (1.5, Some(Posture::Sit), SwimMode::Tread),
        LieDown => (1.0, Some(Posture::LieUp), SwimMode::Tread),
        Eat | Drink | Wash => (1.5, None, SwimMode::Tread),
        Cook => (2.0, Some(Posture::Stand), SwimMode::Tread),
    };
    BodyAction {
        met: Some(met),
        posture: if in_water {
            Some(Posture::Swim)
        } else {
            posture
        },
        swim: if holding { SwimMode::HoldOther } else { swim },
        ..BodyAction::default()
    }
}

/// \[NEW\] 8.8 urges 0..1 for the mind/utility subsystem (the body decides nothing).
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Urges {
    pub sleep: f64,
    pub hunger: f64,
    pub thirst: f64,
    pub warmth: f64,
    pub cool: f64,
    pub pain_relief: f64,
    pub breath: f64,
    pub safety: f64,
}

pub fn urges(b: &Body, ctx: &StepCtx, p: &BodyParams) -> Urges {
    let nv = b.needs_view(ctx, p);
    let lvl = |x: u8| f64::from(x) / 5.0;
    let core = b.thermal.core_c;
    Urges {
        sleep: if nv.asleep {
            0.0
        } else {
            crate::util::ramp(nv.sleepy_pm, 800.0, 1200.0, 0.0, 1.0).max(lvl(nv.sleep_level))
        },
        hunger: (nv.hunger_pm / 1000.0)
            .clamp(0.0, 1.0)
            .max(lvl(nv.food_level)),
        thirst: (nv.thirst_pm / 1000.0)
            .clamp(0.0, 1.0)
            .max(lvl(nv.water_level)),
        warmth: (f64::from(cold_level(core, b.thermal.shiver, b.thermal.hand_exposure)) / 3.0)
            .clamp(0.0, 1.0),
        cool: crate::util::ramp(core, 37.5, 39.5, 0.0, 1.0),
        pain_relief: crate::pain::pain01(b.pain),
        breath: if matches!(
            b.airway,
            AirwayState::Held | AirwayState::Choking | AirwayState::None
        ) {
            1.0
        } else {
            1.0 - b.effort.frac()
        },
        safety: b.arousal.level.clamp(0.0, 1.0),
    }
}

/// \[NEW\] What the wounds of a body ask for, the least first.
#[derive(
    Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum WoundNeed {
    #[default]
    None,
    /// A tourniquet nobody needs any more (`Body::idle_tourniquet`): it is to be loosened before the limb dies.
    Tourniquet,
    /// A wound of severity 2 up a dressing still does something for (`Body::wants_dressing`), or an infected one nobody
    /// has cleaned.
    Open,
    /// A wound a dressing still does something for bleeds so that it shows.
    Bleeding,
}

/// \[NEW\] What the wounds of a living body ask for: a bandage at once, a dressing, or nothing.
pub fn wound_need(b: &Body) -> WoundNeed {
    if !b.vit.alive {
        return WoundNeed::None;
    }
    let open = || b.wounds.iter().filter(|w| Body::wants_dressing(w));
    if open().any(|w| rate_now(w) >= BLEED_SIGN_ML_MIN) {
        WoundNeed::Bleeding
    } else if open().any(|w| w.severity >= 2 || w.infected) {
        WoundNeed::Open
    } else if b.idle_tourniquet().is_some() {
        WoundNeed::Tourniquet
    } else {
        WoundNeed::None
    }
}

/// \[NEW\] Is he ill: an illness in its sick stage or an infected wound; Some(true) with a severe illness or sepsis.
pub fn sickness(b: &Body, _ctx: &StepCtx, p: &BodyParams) -> Option<bool> {
    let t = b.now_min();
    let ill = b
        .illnesses
        .iter()
        .filter(|i| {
            p.illnesses
                .get(&i.id)
                .is_some_and(|s| i.stage(s, t) == Stage::Sick)
        })
        .map(|i| i.severe);
    ill.chain(b.wounds.iter().filter(|w| w.infected).map(|w| w.sepsis))
        .max()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::{make_profile, Occupation, PopulationParams};
    use crate::types::{Sex, Wound};
    use we_checks::ids::WoundId;
    use we_contracts::body::{visible_at, ViewRange};
    use we_contracts::scales::Treatment;
    use we_core::id::{ActorId, PersonId, WorldSeed};
    use we_core::time::Instant;

    fn body() -> Body {
        let p = BodyParams::default();
        let prof = make_profile(
            WorldSeed(1),
            PersonId(1),
            30.0,
            Some(Sex::Female),
            Some(Occupation::Peasant),
            false,
            &PopulationParams::default(),
            &[],
            &p,
        )
        .unwrap();
        Body::new(
            ActorId::Person(PersonId(1)),
            WorldSeed(1),
            prof,
            Instant::at_minute(0),
            &StepCtx::default(),
            &p,
        )
        .unwrap()
    }

    #[test]
    fn signs_and_tier() {
        let p = BodyParams::default();
        let ctx = StepCtx::default();
        let mut b = body();
        assert!(own_signs(&b, &ctx, &p).is_empty());
        assert_eq!(wound_tier(&b, None), None);
        let mut out = Vec::new();
        b.add_wound(
            Wound::new(
                WoundId(1),
                BodyPart::LeftLeg,
                WoundKind::Cut,
                3,
                30.0,
                b.now(),
            ),
            &mut out,
        );
        let own = own_signs(&b, &ctx, &p);
        assert!(
            own.contains(&OwnSign::Bleeding) && own.contains(&OwnSign::Wound(BodyPart::LeftLeg))
        );
        // So severe a wound of a leg throws him down (`add_wound`); on his feet again he limps.
        let vis = visible_signs(&b);
        assert!(b.posture != Posture::Stand && !vis.contains(&VisibleSign::Limp));
        b.posture = Posture::Stand;
        let vis = visible_signs(&b);
        assert!(vis.contains(&VisibleSign::Limp));
        let far = visible_at(&vis, ViewRange::Far);
        assert!(!far.contains(&VisibleSign::BloodOn(BodyPart::LeftLeg)));
        assert!(
            visible_at(&vis, ViewRange::Near).contains(&VisibleSign::BloodOn(BodyPart::LeftLeg))
        );
        assert_eq!(
            wound_tier(&b, Some(BodyPart::LeftLeg)),
            Some(WoundTier::Heavy)
        );
        assert_eq!(wound_tier(&b, Some(BodyPart::Head)), None);
        let v = body_view(&b, &p);
        assert_eq!(v.wounds.len(), 1);
        let u = urges(&b, &ctx, &p);
        assert!(u.pain_relief >= 0.0 && u.safety == 0.0);
    }

    /// REQ-SIM-29: a wound outside the schema shows no blood and does not hide that of a valid one.
    #[test]
    fn an_unfit_wound_does_not_hide_the_bleeding() {
        let mut b = body();
        let blow = |id: u64, part: BodyPart, bleed_ml_min: f64| {
            Wound::new(
                WoundId(id),
                part,
                WoundKind::Blunt,
                1,
                bleed_ml_min,
                Instant::at_minute(0),
            )
        };
        b.wounds = vec![
            blow(1, BodyPart::LeftArm, 30.0),
            blow(2, BodyPart::RightArm, f64::NAN),
        ];
        assert!(
            own_signs(&b, &StepCtx::default(), &BodyParams::default()).contains(&OwnSign::Bleeding)
        );
        let vis = visible_signs(&b);
        assert!(vis.contains(&VisibleSign::Blood), "{vis:?}");
        let on: Vec<_> = vis
            .iter()
            .filter(|s| matches!(s, VisibleSign::BloodOn(_)))
            .collect();
        assert_eq!(on, [&VisibleSign::BloodOn(BodyPart::LeftArm)]);
    }

    #[test]
    fn what_the_wounds_ask_for() {
        let mut b = body();
        assert_eq!(wound_need(&b), WoundNeed::None);
        let cut = |severity: u8, bleed: f64| {
            Wound::new(
                WoundId(u64::from(severity)),
                BodyPart::LeftArm,
                WoundKind::Cut,
                severity,
                bleed,
                Instant::at_minute(0),
            )
        };
        b.wounds = vec![cut(1, 0.0)];
        assert_eq!(wound_need(&b), WoundNeed::None, "a scratch");
        b.wounds = vec![cut(2, 0.0)];
        assert_eq!(wound_need(&b), WoundNeed::Open);
        b.wounds.push(cut(3, 30.0));
        assert_eq!(wound_need(&b), WoundNeed::Bleeding);
        // dressed wounds ask for nothing more
        for w in &mut b.wounds {
            w.treated = Treatment::Dressing;
            w.cleaned = true;
        }
        assert_eq!(wound_need(&b), WoundNeed::None);
        b.wounds[0].infected = true;
        assert_eq!(wound_need(&b), WoundNeed::None, "cleaned");
        b.wounds[0].cleaned = false;
        assert_eq!(wound_need(&b), WoundNeed::Open);
        b.vit.alive = false;
        assert_eq!(wound_need(&b), WoundNeed::None);
        assert!(WoundNeed::None < WoundNeed::Open && WoundNeed::Open < WoundNeed::Bleeding);
    }

    #[test]
    fn who_is_ill() {
        let p = BodyParams::default();
        let ctx = StepCtx::default();
        let mut b = body();
        assert_eq!(sickness(&b, &ctx, &p), None);
        let cold = |days_ago: f64, severe: bool| crate::illness::Illness {
            id: crate::types::IllnessId::named("common_cold"),
            since: b.now_min() - days_ago * ctx.day_min,
            days: 7,
            severe,
        };
        let (fresh, mild, severe) = (cold(1.0, false), cold(3.0, false), cold(3.0, true));
        b.illnesses = vec![fresh];
        assert_eq!(sickness(&b, &ctx, &p), None, "still in its incubation");
        b.illnesses = vec![mild];
        assert_eq!(sickness(&b, &ctx, &p), Some(false));
        b.illnesses.push(severe);
        assert_eq!(sickness(&b, &ctx, &p), Some(true));
        b.illnesses.clear();
        let mut w = Wound::new(
            WoundId(1),
            BodyPart::LeftArm,
            WoundKind::Cut,
            2,
            0.0,
            Instant::at_minute(0),
        );
        w.infected = true;
        b.wounds = vec![w];
        assert_eq!(sickness(&b, &ctx, &p), Some(false));
        b.wounds[0].sepsis = true;
        assert_eq!(sickness(&b, &ctx, &p), Some(true));
    }

    #[test]
    fn verbs() {
        let a = action_body(Verb::Walk, 3.0, false, false);
        assert_eq!(a.met, Some(3.5));
        assert_eq!(a.posture, Some(Posture::Stand));
        assert_eq!(
            action_body(Verb::Bandage, 3.0, true, false).posture,
            Some(Posture::Swim)
        );
        assert_eq!(
            action_body(Verb::Swim, 3.0, true, true).swim,
            SwimMode::HoldOther
        );
        assert_eq!(
            action_body(Verb::Strike, 3.0, false, false).met,
            Some(Activity::Fight.met())
        );
    }
}
