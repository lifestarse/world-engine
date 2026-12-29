//! Forced moves, strongest cause first (s10 5.4).

use crate::codes::ForcedVerb;
use crate::ctx::Cx;
use crate::ops::cond;
use crate::options::in_water;
use crate::predicates::*;
use we_contracts::actions::TargetRef;
use we_contracts::fight::*;
use we_contracts::scales::{FightStatus, ForcedCause, GrabWhat, VitalStatus};
use we_core::gap::{Gap, Known};
use we_core::id::ActorId;
use we_core::math;

/// Panic in force for an actor: Some(until) if a panic forced move is running or the Panic status is set.
pub fn fear_state(st: &FightState, a: ActorId) -> Option<Option<f64>> {
    if let Some(f) = st.forced.get(&a) {
        if f.cause == ForcedCause::Panic && f.until_s.is_none_or(|u| u > st.time_s) {
            return Some(f.until_s);
        }
    }
    st.has_status(a, FightStatus::Panic).then_some(None)
}

fn fm(
    a: ActorId,
    verb: ForcedVerb,
    cause: ForcedCause,
    until: Option<f64>,
    target: Option<ActorId>,
) -> ForcedMove {
    ForcedMove {
        actor: a,
        verb: verb.move_key(),
        cause,
        until_s: until,
        target: target.map(TargetRef::Actor),
    }
}

/// \[NEW\] The feet hold (DECISIONS.md 58), by the one rule of the engine (`we_contracts::env::feet_hold`).
fn has_footing(s: &ActorSheet, w: &FightWater, flow: f64) -> bool {
    we_contracts::env::feet_hold(
        w.depth_m,
        flow,
        s.height_m,
        s.mass_kg,
        we_contracts::env::SWIM_DEPTH_FRAC,
    )
}

/// The verb of a stored forced move.
pub fn verb_of(f: &ForcedMove) -> Option<ForcedVerb> {
    ForcedVerb::from_key(f.verb.as_str())
}

/// The forced move of an actor this moment, if any.
pub fn forced_for(
    cx: &Cx,
    st: &FightState,
    a: ActorId,
    fear: Option<Option<f64>>,
) -> Known<Option<ForcedMove>> {
    let Some(s) = st.bodies.get(&a) else {
        return Known::Value(None);
    };
    // Every death of the fight has a status. A body-port or shock death and a drowning have nothing else:
    // the sheet's vital status may still read Ok (a death by wounds or blood loss shows there too).
    if st.has_status(a, FightStatus::Dead) || st.has_status(a, FightStatus::Drowned) {
        return Known::Value(None);
    }
    let v = match cx.p.vital_status(s) {
        Known::Value(v) => v,
        Known::Gap(g) => return Known::Gap(g),
    };
    if v == VitalStatus::Dead || st.has_status(a, FightStatus::Out) {
        return Known::Value(None);
    }
    let end = st.time_s + cx.ctx.step_s;
    if v == VitalStatus::Unconscious {
        return Known::Value(Some(fm(
            a,
            ForcedVerb::Lie,
            ForcedCause::Unconscious,
            None,
            None,
        )));
    }
    if fainted(st, a) {
        return Known::Value(Some(fm(
            a,
            ForcedVerb::Collapse,
            ForcedCause::Shock,
            None,
            None,
        )));
    }
    if has_cond(s, cond::UNCONSCIOUS) {
        return Known::Value(Some(fm(
            a,
            ForcedVerb::Lie,
            ForcedCause::Unconscious,
            None,
            None,
        )));
    }
    if let Some(w) = in_water(cx, st, a) {
        // A current with a speed but no direction sweeps too, but nobody knows where to.
        let flow = w
            .undirected_ms
            .unwrap_or_else(|| math::hypot(w.flow_m_s.x, w.flow_m_s.y));
        let swept = || match w.undirected_ms {
            Some(_) => Known::Gap(Gap::new("fight.water.flow_to").about(a)),
            None => Known::Value(Some(fm(
                a,
                ForcedVerb::Swept,
                ForcedCause::Swept,
                Some(end),
                None,
            ))),
        };
        if flow > 0.0 {
            if !able(cx, st, a) {
                return swept();
            }
            // Who stands is not asked how he swims.
            if !has_footing(s, &w, flow) {
                match cx.p.swim_speed_m_s(s, &w) {
                    Known::Value(sw) if flow > sw => return swept(),
                    Known::Value(_) => {}
                    Known::Gap(g) => return Known::Gap(g),
                }
            }
        }
    }
    if has_cond(s, cond::GRABBED)
        || st
            .grabbed
            .values()
            .any(|g| g.target == a && g.what == GrabWhat::Body)
    {
        let holder = st
            .grabbed
            .iter()
            .find(|(h, g)| **h != a && g.target == a && g.what == GrabWhat::Body)
            .map(|(h, _)| *h);
        if let Some(h) = holder {
            // \[NEW\] s10 5.4 asks the holder to be able; an unconscious holder would then never let go. Here
            // the captive tries whenever it is able, and 'escape' frees it without a contest from a holder
            // who is not able (s10 5.9).
            if able(cx, st, a) {
                return Known::Value(Some(fm(
                    a,
                    ForcedVerb::Escape,
                    ForcedCause::Grabbed,
                    Some(end),
                    Some(h),
                )));
            }
        }
    }
    if let Some(until) = fear {
        // Whom panic finds with no way out has only what he chooses himself.
        // Nor does he run who has given himself up.
        if able(cx, st, a)
            && !st.has_status(a, FightStatus::Surrendered)
            && !crate::movement::cornered(cx, st, a)
        {
            return Known::Value(Some(fm(
                a,
                ForcedVerb::Flee,
                ForcedCause::Panic,
                Some(until.unwrap_or(end)),
                None,
            )));
        }
    }
    Known::Value(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codes::Code;
    use crate::ctx::FightCtx;
    use crate::resolve::resolve_moment;
    use crate::stub::{fight_state, StubPorts};
    use std::collections::BTreeMap;
    use we_contracts::body::BodyEnv;
    use we_contracts::keys::SideId;
    use we_core::geo::Xy;
    use we_core::id::{PersonId, WorldSeed};
    use we_core::rng::Stream;
    use we_core::units::Compass;

    /// One fighter at the origin with these statuses.
    fn state(a: ActorId, statuses: &[FightStatus]) -> FightState {
        let mut st = fight_state(&[(a, Xy::new(0.0, 0.0), SideId(1))]);
        st.status.insert(a, statuses.iter().copied().collect());
        st
    }

    #[test]
    fn a_drowned_body_has_no_forced_move() {
        let a = ActorId::Person(PersonId(1));
        let ctx = FightCtx::new(Stream::root(WorldSeed(7)), 3.0);
        let still = StubPorts {
            water_x_min: Some(-1.0),
            ..StubPorts::default()
        };
        let river = StubPorts {
            flow: Xy::new(1.0, 0.0),
            swim_speed: 0.5,
            ..still.clone()
        };
        // The living body: a faint makes the legs give way, a current sweeps it.
        // The drowned one: neither, though its sheet still reads Ok.
        for (ports, statuses, alive) in [
            (&still, vec![FightStatus::Fainted], ForcedCause::Shock),
            (&river, vec![], ForcedCause::Swept),
        ] {
            let cx = Cx {
                p: ports,
                ctx: &ctx,
                m: 0,
            };
            let mut st = state(a, &statuses);
            let f = forced_for(&cx, &st, a, None)
                .value()
                .unwrap()
                .expect("a forced move while alive");
            assert_eq!(f.cause, alive);

            st.forced.insert(a, f);
            st.status.entry(a).or_default().insert(FightStatus::Drowned);
            assert_eq!(
                cx.p.vital_status(&st.bodies[&a]).value(),
                Some(VitalStatus::Ok)
            );
            assert_eq!(
                forced_for(&cx, &st, a, None).value().unwrap(),
                None,
                "{alive:?}"
            );
            // the moment tells no feeling of the corpse and drops the move stored while it lived
            let r = resolve_moment(&st, &BTreeMap::new(), &ctx, ports).expect("resolves");
            assert!(
                !r.events
                    .iter()
                    .any(|e| e.code.as_str() == Code::Forced.key()),
                "{:?}",
                r.events
            );
            assert!(!r.state.forced.contains_key(&a), "{alive:?}");
        }
    }

    #[test]
    fn a_current_without_a_direction_is_a_gap_for_whom_it_would_sweep() {
        let a = ActorId::Person(PersonId(1));
        let ctx = FightCtx::new(Stream::root(WorldSeed(7)), 3.0);
        let slow = StubPorts {
            swim_speed: 0.5,
            ..StubPorts::default()
        };
        let fast = StubPorts {
            swim_speed: 2.5,
            ..StubPorts::default()
        };
        let mut st = state(a, &[]);
        st.env.body = BodyEnv {
            depth_m: Some(1.5),
            flow_ms: Some(2.0),
            ..BodyEnv::default()
        };
        let gap = forced_for(
            &Cx {
                p: &slow,
                ctx: &ctx,
                m: 0,
            },
            &st,
            a,
            None,
        );
        assert_eq!(
            gap.gap().map(|g| g.code.as_str()),
            Some("fight.water.flow_to")
        );
        let r = resolve_moment(&st, &BTreeMap::new(), &ctx, &slow).expect("resolves");
        let told = r
            .events
            .iter()
            .filter(|e| {
                e.code.as_str() == Code::Gap.key() && e.data.get()["what"] == "fight.water.flow_to"
            })
            .count();
        assert_eq!(told, 1, "{:?}", r.events);
        // who swims faster than the current stays whatever its direction
        assert_eq!(
            forced_for(
                &Cx {
                    p: &fast,
                    ctx: &ctx,
                    m: 0
                },
                &st,
                a,
                None
            )
            .value()
            .unwrap(),
            None
        );
        // with a direction it sweeps
        st.env.body.flow_to = Some(Compass::new(90.0));
        let f = forced_for(
            &Cx {
                p: &slow,
                ctx: &ctx,
                m: 0,
            },
            &st,
            a,
            None,
        )
        .value()
        .unwrap()
        .expect("swept");
        assert_eq!(f.cause, ForcedCause::Swept);
    }
}
