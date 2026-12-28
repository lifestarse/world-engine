//! Capacity pipeline (s06 8.3): one place where every body state becomes a multiplier on the ten
//! capacities, and the bridge to we-checks (an Actor sheet whose capacities() equal ours).

use crate::types::{caps_mul, caps_one, Wound};
use we_checks::actor::{capacities, Actor, Capacities, SHOCK_FACTOR};
use we_checks::body_ref::{shock_class, Body, REF_GRIP_KG, REF_REACTION_MS, REF_SPRINT_M_S};
use we_core::math;
use we_core::scale::BodyPart;

/// Wound and old-wound part factors with healing and tourniquets (finer than the checks Wound).
pub fn wound_caps(
    base: &Capacities,
    wounds: &[Wound],
    old: &[crate::profile::OldWound],
    lost: &[BodyPart],
) -> Capacities {
    let mut f = crate::injury::part_factors(wounds);
    for &p in lost {
        f[p as usize] = 0.0;
    }
    for o in old {
        f[o.part as usize] *= crate::profile::old_wound_factor(o.severity);
    }
    let g = |p: BodyPart| f[p as usize];
    let (la, ra, ll, rl) = (
        g(BodyPart::LeftArm),
        g(BodyPart::RightArm),
        g(BodyPart::LeftLeg),
        g(BodyPart::RightLeg),
    );
    let head = g(BodyPart::Head) * g(BodyPart::Neck);
    let trunk = g(BodyPart::Chest) * g(BodyPart::Abdomen);
    let mut c = *base;
    c.strength *= (la + ra) / 2.0 * math::sqrt(trunk);
    c.fine *= la.max(ra);
    c.speed *= ll.min(rl);
    c.agility *= (ll + rl) / 2.0;
    c.endurance *= trunk;
    c.cognition *= head;
    c.vision *= head;
    c.hearing *= head;
    c.reaction *= head;
    c.speech *= head;
    c
}

/// Shock factor of blood loss (the checks SHOCK_FACTOR).
pub fn shock_caps(c: &Capacities, class: u8) -> Capacities {
    let k = SHOCK_FACTOR[usize::from(class.min(4))];
    let mut m = caps_one();
    m.strength = k;
    m.speed = k;
    m.agility = k;
    m.reaction = k;
    m.endurance = k;
    m.cognition = k;
    caps_mul(c, &m)
}

/// Full capacities: base x wounds x shock x state.
pub fn full_caps(
    phys: &Body,
    wounds: &[Wound],
    old: &[crate::profile::OldWound],
    lost: &[BodyPart],
    blood_lost_l: f64,
    state: &Capacities,
) -> Capacities {
    let base = Capacities::of_body(phys);
    let w = wound_caps(&base, wounds, old, lost);
    let s = shock_caps(&w, shock_class(blood_lost_l, phys));
    let c = caps_mul(&s, state);
    clamp_caps(&c)
}

fn clamp_caps(c: &Capacities) -> Capacities {
    let f = |x: f64| if x.is_finite() { x.max(0.0) } else { 0.0 };
    Capacities {
        strength: f(c.strength),
        speed: f(c.speed),
        reaction: f(c.reaction),
        agility: f(c.agility),
        fine: f(c.fine),
        endurance: f(c.endurance),
        speech: f(c.speech),
        cognition: f(c.cognition),
        vision: f(c.vision),
        hearing: f(c.hearing).min(1.0),
    }
}

fn ratio(target: f64, checks: f64, base: f64) -> f64 {
    if checks > 1e-12 {
        target / checks * base
    } else {
        base
    }
}

/// Bake target capacities into the physical body of an actor, so that capacities(actor with that body) gives the
/// target: each attribute = base x target / checks(actor). `probe` has the physical body, its wounds with their care,
/// the blood loss and the Exhausted condition already set, so what these take counts once.
pub fn bake(probe: &Actor, target: &Capacities) -> Body {
    let ch = capacities(probe);
    let base = Capacities::of_body(&probe.body);
    let mut b = probe.body.clone();
    b.grip_kg = ratio(target.strength, ch.strength, base.strength) * REF_GRIP_KG;
    b.sprint_m_s = ratio(target.speed, ch.speed, base.speed) * REF_SPRINT_M_S;
    let r = ratio(target.reaction, ch.reaction, base.reaction);
    b.reaction_ms = if r > 1e-9 { REF_REACTION_MS / r } else { 1e9 };
    b.agility = ratio(target.agility, ch.agility, base.agility);
    b.fine_motor = ratio(target.fine, ch.fine, base.fine);
    b.endurance = ratio(target.endurance, ch.endurance, base.endurance);
    b.speech = ratio(target.speech, ch.speech, base.speech);
    b.cognition = ratio(target.cognition, ch.cognition, base.cognition);
    b.vision = ratio(target.vision, ch.vision, base.vision);
    let h = ratio(target.hearing, ch.hearing, base.hearing).clamp(0.0, 1.0);
    b.hearing_db = 100.0 * (1.0 - h);
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_checks::ids::WoundId;
    use we_contracts::scales::WoundKind;
    use we_core::id::{ActorId, PersonId};
    use we_core::time::Instant;

    #[test]
    fn bake_roundtrip() {
        let phys = Body::reference(30.0).unwrap();
        let mut w = Wound::new(
            WoundId(1),
            BodyPart::LeftArm,
            WoundKind::Cut,
            3,
            15.0,
            Instant::ZERO,
        );
        w.healed = 0.5;
        let ws = vec![w];
        let mut state = caps_one();
        state.cognition = 0.8;
        state.fine = 0.5;
        let target = full_caps(&phys, &ws, &[], &[], 1.0, &state);
        let cw: Vec<_> = ws.iter().filter_map(|w| w.to_check()).collect();
        let id = ActorId::Person(PersonId(1));
        let mut a = Actor::new(id, phys.clone());
        a.wounds = cw;
        a.blood_lost_l = 1.0;
        a.body = bake(&a, &target);
        let got = capacities(&a);
        for (x, y) in [
            (got.strength, target.strength),
            (got.fine, target.fine),
            (got.cognition, target.cognition),
            (got.speed, target.speed),
            (got.reaction, target.reaction),
            (got.hearing, target.hearing),
        ] {
            assert!((x - y).abs() < 1e-9, "{x} {y}");
        }
        assert!(target.fine < 0.5);
    }
}
