//! Shove and formation press (s10 5.7): summed forces, force contest, physical displacement, landing
//! outcomes (edge fall, water, footing).

use crate::codes::{Code, Sound};
use crate::ctx::Cx;
use crate::defense::gap_ev;
use crate::ops::{ck, cond, Ev, Op};
use crate::options::water_here;
use crate::predicates::*;
use crate::turns::{budget, Budgets};
use serde_json::json;
use we_contracts::actions::TargetRef;
use we_contracts::fight::*;
use we_contracts::keys::DurationKey;
use we_contracts::scales::{Difficulty, FightPlaceKind, FightStatus, SkillId, Surface};
use we_contracts::simple::SimpleValue;
use we_core::gap::{Gap, Known};
use we_core::geo::Xy;
use we_core::id::ActorId;
use we_core::math;

/// Force ratio at or above which physics decides without dice (p6 force_vs_force).
pub const FORCE_AUTO_RATIO: f64 = 8.0;

/// Distance covered from rest under a constant net force: x = 0.5 F/M t^2 (0 for F <= 0 or M <= 0).
pub fn displacement(net_n: f64, mass_kg: f64, t_s: f64) -> f64 {
    if net_n <= 0.0 || mass_kg <= 0.0 {
        return 0.0;
    }
    0.5 * net_n / mass_kg * t_s * t_s
}

/// Force against force with given forces (p6 rule): either side down -> automatic; ratio >= 8:1 or a force
/// <= 0 -> the stronger wins without dice; else opposed wrestling checks with +-clamp(15 log2(Fa/Fb), -45, 45).
/// When both forces are the sheets' own effective forces the 'force_vs_force' port decides.
pub fn contest(
    cx: &Cx,
    st: &FightState,
    a: ActorId,
    fa: f64,
    b: ActorId,
    fb: f64,
    key: we_core::rng::Stream,
) -> Known<bool> {
    let (Some(sa), Some(sb)) = (st.bodies.get(&a), st.bodies.get(&b)) else {
        return Known::Gap(Gap::new("fight.no_sheet"));
    };
    // p6: either side down (unable, prone or Under) -> automatic; both down -> nobody gives way.
    let (da, db) = (down(cx, st, a), down(cx, st, b));
    if da || db {
        return Known::Value(!da && db);
    }
    let own = matches!((cx.p.effective_force_n(sa).value(), cx.p.effective_force_n(sb).value()), (Some(x), Some(y)) if (x - fa).abs() < 1e-9 && (y - fb).abs() < 1e-9);
    if own {
        return cx.p.force_vs_force(sa, sb, key).map(|r| r.a_wins);
    }
    if fa <= 0.0 || fb <= 0.0 || fa.max(fb) / fa.min(fb) >= FORCE_AUTO_RATIO {
        return Known::Value(fa > fb);
    }
    let shift = math::clamp(15.0 * math::log2(fa / fb), -45.0, 45.0);
    let shift_i = shift.round() as i32;
    let ca = cx.p.check(
        sa,
        SkillId::WRESTLING,
        key.sub("a"),
        Difficulty::Average,
        &SimpleValue::NULL,
        &st.env,
        0,
        0,
        shift_i,
    );
    let cb = cx.p.check(
        sb,
        SkillId::WRESTLING,
        key.sub("b"),
        Difficulty::Average,
        &SimpleValue::NULL,
        &st.env,
        0,
        0,
        -shift_i,
    );
    match ca.zip(cb) {
        Known::Value((x, y)) => cx.p.opposed(&x, &y).map(|o| o.active_won),
        Known::Gap(g) => Known::Gap(g),
    }
}

/// The push chain of a formation from a lead: the lead, then whoever is behind, until nobody (cycle-safe).
pub fn push_chain(cx: &Cx, f: &Formation, lead: ActorId) -> Vec<ActorId> {
    let mut out = vec![lead];
    let mut cur = lead;
    while let Some(next) = cx.p.push_chain(f, cur) {
        if out.contains(&next) {
            break;
        }
        out.push(next);
        cur = next;
    }
    out
}

fn force(cx: &Cx, st: &FightState, a: ActorId) -> Known<f64> {
    if !able(cx, st, a) {
        return Known::Value(0.0);
    }
    match st.bodies.get(&a) {
        Some(s) => cx.p.effective_force_n(s),
        None => Known::Value(0.0),
    }
}

fn row_force(cx: &Cx, st: &FightState, row: &[ActorId]) -> Known<f64> {
    let mut sum = 0.0;
    for a in row {
        match force(cx, st, *a) {
            Known::Value(f) => sum += f,
            Known::Gap(g) => return Known::Gap(g),
        }
    }
    Known::Value(sum)
}

fn centroid(st: &FightState, ids: &[ActorId]) -> Option<Xy> {
    let ps: Vec<Xy> = ids.iter().filter_map(|a| pos(st, *a)).collect();
    if ps.is_empty() {
        return None;
    }
    let n = ps.len() as f64;
    Some(Xy::new(
        ps.iter().map(|p| p.x).sum::<f64>() / n,
        ps.iter().map(|p| p.y).sum::<f64>() / n,
    ))
}

/// What happens where a pushed body lands (s10 5.7): over an edge, or into water, or on its feet. Water is
/// `water_here`, with or without a water place around the point (a scene in water has no places); a water
/// place only names the zone and says that an unknown depth there is a gap, not land. A body whose head the
/// water does not cover has ground under it and must keep its feet as on land.
pub fn landing(cx: &Cx, st: &FightState, who: ActorId, at: Xy) -> Vec<Ev> {
    let m = cx.m;
    let Some(s) = st.bodies.get(&who) else {
        return vec![];
    };
    let water = water_here(cx, st, at);
    let mut zone = None;
    for (z, pl) in &st.arena.places {
        if at.dist(pl.pos) > pl.r_m {
            continue;
        }
        if pl.kind == FightPlaceKind::Edge {
            let Some(h) = pl.drop_m else {
                return vec![gap_ev(
                    cx,
                    &Gap::new("fight.edge.drop_m").about(z),
                    Some(who),
                )];
            };
            let surface = pl.surface.unwrap_or(Surface::Dry);
            let mut e = Ev::new(Code::OffEdge, m)
                .actor(who)
                .target(Some(TargetRef::Zone(*z)))
                .forced()
                .sound(Some(Sound::Fall))
                .data(json!({"drop_m": h, "surface": surface.key()}));
            match cx
                .p
                .fall_wound(s, h, st.env.gravity, surface, cx.key(("fall", m, who)))
            {
                Known::Value(Some(w)) => e = e.op(Op::Wound(who, w)),
                Known::Value(None) => {}
                Known::Gap(g) => return vec![e, gap_ev(cx, &g, Some(who))],
            }
            e = e.op(Op::Cond(who, ck(cond::PRONE), true, None));
            if let Some(b) = pl.beyond {
                e = e.op(Op::Pos(who, b));
            }
            return vec![e];
        }
        if pl.kind == FightPlaceKind::Water {
            if water.is_some() {
                zone = Some(TargetRef::Zone(*z));
                break;
            }
            // No water here: either the depth is known to be 0 (a drained ditch, a dry ford), and the place is
            // ground, or nothing says how deep it is: the body is in it, and whether its head is under is unknown.
            if cx.p.water_at(&st.env, at).is_none() && st.env.body.depth_m.is_none() {
                let e = Ev::new(Code::IntoWater, m)
                    .actor(who)
                    .target(Some(TargetRef::Zone(*z)))
                    .forced()
                    .sound(Some(Sound::Splash));
                return vec![
                    e,
                    gap_ev(cx, &Gap::new("fight.water.depth_m").about(z), Some(who)),
                ];
            }
        }
    }
    let mut out = Vec::new();
    if let Some(w) = water {
        // a current that nobody knows the direction of has a speed and no vector (the forced phase tells the gap)
        let flow = w
            .undirected_ms
            .is_none()
            .then_some([w.flow_m_s.x, w.flow_m_s.y]);
        let flow_ms = w
            .undirected_ms
            .unwrap_or_else(|| math::hypot(w.flow_m_s.x, w.flow_m_s.y));
        let e = Ev::new(Code::IntoWater, m)
            .actor(who)
            .target(zone)
            .forced()
            .sound(Some(Sound::Splash))
            .data(json!({"depth_m": w.depth_m, "flow": flow, "flow_ms": flow_ms}));
        match cx.p.head_under(s, &w, posture_of(cx, st, who)) {
            Known::Value(true) => {
                return vec![
                    e.op(Op::Status(who, FightStatus::Under, true)),
                    Ev::new(Code::Under, m).actor(who).forced(),
                ]
            }
            Known::Value(false) => out.push(e),
            Known::Gap(g) => return vec![e, gap_ev(cx, &g, Some(who))],
        }
    }
    // Who lies already has no feet to lose.
    if prone(st, who) {
        return out;
    }
    // ground under the feet: keep them
    match cx.p.check(
        s,
        SkillId::ATHLETICS,
        cx.key(("footing", m, who)),
        Difficulty::Average,
        &SimpleValue::NULL,
        &st.env,
        0,
        0,
        0,
    ) {
        Known::Value(c) if !c.degree.is_success() => {
            out.push(
                Ev::new(Code::Fell, m)
                    .actor(who)
                    .forced()
                    .sound(Some(Sound::Fall))
                    .op(Op::Cond(who, ck(cond::PRONE), true, None)),
            );
        }
        Known::Value(_) => {}
        Known::Gap(g) => out.push(gap_ev(cx, &g, Some(who))),
    }
    out
}

/// Resolve one shove group (pushers on one target, plain or press) against the snapshot.
pub fn shove(
    cx: &Cx,
    st: &FightState,
    pushers: &[ActorId],
    target: ActorId,
    press: bool,
    b: &mut Budgets,
) -> Vec<Ev> {
    let m = cx.m;
    let mut ps: Vec<ActorId> = pushers
        .iter()
        .copied()
        .filter(|a| able(cx, st, *a))
        .collect();
    ps.sort();
    if ps.is_empty() || !st.bodies.contains_key(&target) {
        return vec![];
    }
    // rows
    let (mut row_a, mut row_t) = (ps.clone(), vec![target]);
    if press {
        let Some(f) = side(st, ps[0]).and_then(|s| st.formations.get(&s)) else {
            return vec![gap_ev(
                cx,
                &Gap::new("fight.press.no_formation").about(ps[0]),
                Some(ps[0]),
            )];
        };
        let mut u = Vec::new();
        for p in &ps {
            u.extend(push_chain(cx, f, *p));
        }
        u.sort();
        u.dedup();
        row_a = u;
        if let Some(ft) = side(st, target).and_then(|s| st.formations.get(&s)) {
            row_t = push_chain(cx, ft, target);
            row_t.sort();
            row_t.dedup();
        }
    }
    let (fa, ft) = match row_force(cx, st, &row_a).zip(row_force(cx, st, &row_t)) {
        Known::Value(x) => x,
        Known::Gap(g) => return vec![gap_ev(cx, &g, Some(ps[0]))],
    };
    // lead: strongest pusher, ties by dice
    let mut leads: Vec<(f64, u32, ActorId)> = ps
        .iter()
        .map(|a| {
            (
                force(cx, st, *a).value().unwrap_or(0.0),
                cx.d100(("lead", m, target, *a)),
                *a,
            )
        })
        .collect();
    leads.sort_by(|x, y| y.0.total_cmp(&x.0).then(x.1.cmp(&y.1)).then(x.2.cmp(&y.2)));
    let lead = leads[0].2;
    let won = match contest(
        cx,
        st,
        lead,
        fa,
        target,
        ft,
        cx.key(("shove", m, lead, target)),
    ) {
        Known::Value(w) => w,
        Known::Gap(g) => return vec![gap_ev(cx, &g, Some(lead))],
    };
    let snd = Some(Sound::Scuffle);
    if !won {
        // every pusher (the actor of the row) is told that the target stood firm; the target did nothing that failed
        return ps
            .iter()
            .map(|p| {
                Ev::new(Code::PushHeld, m)
                    .actor(*p)
                    .on(target)
                    .sound(snd)
                    .data(json!({"force_n": fa, "against_n": ft, "press": press}))
            })
            .collect();
    }
    let Some(sl) = st.bodies.get(&lead) else {
        return vec![];
    };
    let t =
        cx.p.duration_s(&DurationKey::new("shove").expect("valid"), sl)
            .value()
            .unwrap_or(1.0);
    let mass: f64 = row_t
        .iter()
        .filter_map(|a| st.bodies.get(a))
        .map(|s| s.mass_kg)
        .sum();
    let mut x = displacement(fa - ft, mass, t);
    if let Known::Value(tb) = budget(cx, st, b, lead) {
        x = x.min(tb.move_m.max(0.0));
    }
    let (Some(c), Some(pt)) = (centroid(st, &ps), pos(st, target)) else {
        return vec![gap_ev(
            cx,
            &Gap::new("fight.position").about(target),
            Some(lead),
        )];
    };
    let (ux, uy) = unit(c, pt);
    if let Some(side) = cx.ctx.walls_m {
        // \[NEW\] A wall stops who is pushed against it, and with him those who push.
        let room = |p: f64, u: f64| {
            if u > 1e-12 {
                (side - p) / u
            } else if u < -1e-12 {
                p / -u
            } else {
                f64::INFINITY
            }
        };
        for p in row_t.iter().filter_map(|a| pos(st, *a)) {
            x = x.min(room(p.x, ux).min(room(p.y, uy)).max(0.0));
        }
    }
    let mut out = Vec::new();
    let mut moved: Vec<ActorId> = row_t.clone();
    for a in &row_a {
        if !moved.contains(a) {
            moved.push(*a);
        }
    }
    for a in &moved {
        if let Some(p0) = pos(st, *a) {
            let np = Xy::new(p0.x + ux * x, p0.y + uy * x);
            let pushed = row_t.contains(a);
            let code = if pushed { Code::Pushed } else { Code::Step };
            let mut e = Ev::new(code, m).actor(*a).sound(snd).data(json!({"moved_m": x, "dir": [ux, uy], "force_n": fa, "against_n": ft, "press": press})).op(Op::Pos(*a, np));
            if pushed {
                e = e.forced().target(Some(TargetRef::Actor(lead)));
            } else {
                e = e.target(Some(TargetRef::Actor(target)));
            }
            out.push(e);
        }
    }
    // Landing for every pushed body that moved (s10 5.7): the target and the rest of its row.
    {
        for a in row_t.iter().filter(|a| **a == target || x > 0.0) {
            if let Some(p0) = pos(st, *a) {
                let np = Xy::new(p0.x + ux * x, p0.y + uy * x);
                out.extend(landing(cx, st, *a, np));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ctx::FightCtx;
    use crate::kernel::{KernelPorts, WaterZone};
    use crate::stub::{fight_state, StubPorts};
    use we_contracts::body::BodyEnv;
    use we_contracts::keys::{SideId, ZoneId};
    use we_core::id::{PersonId, WorldSeed};
    use we_core::rng::Stream;

    #[test]
    fn displacement_formula() {
        assert!((displacement(140.0, 70.0, 1.0) - 1.0).abs() < 1e-12);
        assert_eq!(displacement(-5.0, 70.0, 1.0), 0.0);
    }

    #[test]
    fn a_water_place_of_unknown_depth_is_a_gap_not_zero_metres() {
        let who = ActorId::Person(PersonId(1));
        let zone = ZoneId(7);
        let at = Xy::new(0.0, 0.0);
        let place = FightPlace {
            pos: at,
            r_m: 1.0,
            kind: FightPlaceKind::Water,
            beyond: None,
            drop_m: None,
            line: None,
            line_side: None,
            surface: None,
        };
        let mut st = fight_state(&[(who, at, SideId(1))]);
        st.arena.places.insert(zone, place);
        // a port that puts every head under: it must not be asked about a depth nobody knows
        let ports = StubPorts {
            head_under: true,
            ..StubPorts::default()
        };
        let ctx = FightCtx::new(Stream::root(WorldSeed(1)), 3.0);
        let cx = Cx {
            p: &ports,
            ctx: &ctx,
            m: 0,
        };
        let codes = |evs: &[Ev]| evs.iter().filter_map(Ev::code).collect::<Vec<_>>();

        let out = landing(&cx, &st, who, at);
        assert_eq!(codes(&out), vec![Code::IntoWater, Code::Gap]);
        assert_eq!(out[0].event.target, Some(TargetRef::Zone(zone)));
        assert!(
            out[0].ops.is_empty() && out[0].event.data.get().get("depth_m").is_none(),
            "{:?}",
            out[0]
        );
        assert_eq!(out[1].event.actor, Some(who));
        assert_eq!(
            out[1].event.data.get()["what"],
            json!("fight.water.depth_m")
        );
        assert_eq!(out[1].event.data.get()["about"], json!(zone.to_string()));

        // with a depth the same landing has its numbers and no gap
        st.env.body.depth_m = Some(2.5);
        let out = landing(&cx, &st, who, at);
        assert_eq!(codes(&out), vec![Code::IntoWater, Code::Under]);
        assert_eq!(out[0].event.data.get()["depth_m"], json!(2.5));
    }

    #[test]
    fn a_water_place_known_to_be_dry_is_ground() {
        let who = ActorId::Person(PersonId(1));
        let at = Xy::new(0.0, 0.0);
        let place = |kind| FightPlace {
            pos: at,
            r_m: 1.0,
            kind,
            beyond: None,
            drop_m: None,
            line: None,
            line_side: None,
            surface: None,
        };
        let mut st = fight_state(&[(who, at, SideId(1))]);
        st.arena
            .places
            .insert(ZoneId(7), place(FightPlaceKind::Water));
        st.env.body.depth_m = Some(0.0);
        let ctx = FightCtx::new(Stream::root(WorldSeed(1)), 3.0);
        let codes = |st: &FightState, roll| {
            let ports = StubPorts {
                fixed_roll: Some(roll),
                ..StubPorts::default()
            };
            landing(
                &Cx {
                    p: &ports,
                    ctx: &ctx,
                    m: 0,
                },
                st,
                who,
                at,
            )
            .iter()
            .filter_map(Ev::code)
            .collect::<Vec<_>>()
        };
        assert_eq!(
            codes(&st, 1),
            Vec::<Code>::new(),
            "no splash and no gap about a depth that was given"
        );
        assert_eq!(codes(&st, 100), vec![Code::Fell]);
        // the dry place hides no edge that holds the same point
        st.arena.places.insert(
            ZoneId(8),
            FightPlace {
                drop_m: Some(4.0),
                ..place(FightPlaceKind::Edge)
            },
        );
        assert_eq!(codes(&st, 1), vec![Code::OffEdge]);
    }

    #[test]
    fn water_without_a_water_place_takes_a_shoved_body_in() {
        let (who, by) = (ActorId::Person(PersonId(1)), ActorId::Person(PersonId(2)));
        let at = Xy::new(0.0, 0.0);
        let mut st = fight_state(&[(who, at, SideId(1)), (by, Xy::new(-0.5, 0.0), SideId(2))]);
        // a body that is down gives way without dice
        st.bodies.get_mut(&who).unwrap().conditions.insert(
            ck(cond::PRONE),
            SheetCondition {
                level: 1,
                until_s: None,
            },
        );
        let ctx = FightCtx::new(Stream::root(WorldSeed(7)), 3.0);
        // a scene in water: the port's map covers the arena and there are no places
        let ports = KernelPorts::new().with_water(WaterZone {
            center: at,
            r_m: 20.0,
            depth_m: 2.5,
            flow_m_s: Xy::new(0.0, 0.0),
            undirected_ms: None,
        });
        let cx = Cx {
            p: &ports,
            ctx: &ctx,
            m: 0,
        };
        let out = shove(&cx, &st, &[by], who, false, &mut Budgets::new());
        assert_eq!(
            out.iter()
                .filter(|e| e.event.actor == Some(who))
                .filter_map(Ev::code)
                .collect::<Vec<_>>(),
            vec![Code::Pushed, Code::IntoWater, Code::Under]
        );
        let into = out
            .iter()
            .find(|e| e.code() == Some(Code::IntoWater))
            .unwrap();
        assert_eq!(into.event.target, None, "no place, so no zone to name");
        assert_eq!(into.event.data.get()["depth_m"], json!(2.5));
        assert!(into
            .ops
            .contains(&Op::Status(who, FightStatus::Under, true)));
        // awake and on its feet it goes under there too
        st.bodies.get_mut(&who).unwrap().conditions.clear();
        assert_eq!(
            landing(&cx, &st, who, at)
                .iter()
                .filter_map(Ev::code)
                .collect::<Vec<_>>(),
            vec![Code::IntoWater, Code::Under]
        );
    }

    #[test]
    fn a_body_in_water_it_stands_in_must_keep_its_feet() {
        let who = ActorId::Person(PersonId(1));
        let at = Xy::new(0.0, 0.0);
        let mut st = fight_state(&[(who, at, SideId(1))]);
        st.env.body.depth_m = Some(0.3);
        let ctx = FightCtx::new(Stream::root(WorldSeed(1)), 3.0);
        for (roll, codes) in [
            (1, vec![Code::IntoWater]),
            (100, vec![Code::IntoWater, Code::Fell]),
        ] {
            let ports = StubPorts {
                head_under: false,
                fixed_roll: Some(roll),
                ..StubPorts::default()
            };
            let out = landing(
                &Cx {
                    p: &ports,
                    ctx: &ctx,
                    m: 0,
                },
                &st,
                who,
                at,
            );
            assert_eq!(
                out.iter().filter_map(Ev::code).collect::<Vec<_>>(),
                codes,
                "roll {roll}"
            );
        }
    }

    #[test]
    fn a_landing_in_a_current_without_a_direction_tells_no_vector() {
        let who = ActorId::Person(PersonId(1));
        let at = Xy::new(0.0, 0.0);
        let mut st = fight_state(&[(who, at, SideId(1))]);
        st.arena.places.insert(
            ZoneId(7),
            FightPlace {
                pos: at,
                r_m: 1.0,
                kind: FightPlaceKind::Water,
                beyond: None,
                drop_m: None,
                line: None,
                line_side: None,
                surface: None,
            },
        );
        let ports = StubPorts::default();
        let ctx = FightCtx::new(Stream::root(WorldSeed(1)), 3.0);
        for (flow_ms, told, speed) in [
            (Some(2.0), json!(null), 2.0),
            (None, json!([0.0, 0.0]), 0.0),
        ] {
            st.env.body = BodyEnv {
                depth_m: Some(1.5),
                flow_ms,
                ..BodyEnv::default()
            };
            let out = landing(
                &Cx {
                    p: &ports,
                    ctx: &ctx,
                    m: 0,
                },
                &st,
                who,
                at,
            );
            assert_eq!(out[0].code(), Some(Code::IntoWater));
            let data = out[0].event.data.get();
            assert_eq!(
                (&data["depth_m"], &data["flow"], &data["flow_ms"]),
                (&json!(1.5), &told, &json!(speed))
            );
        }
    }

    #[test]
    fn an_unconscious_body_shoved_into_shallows_goes_under_at_once() {
        let who = ActorId::Person(PersonId(1));
        let at = Xy::new(0.0, 0.0);
        let water = FightPlace {
            pos: at,
            r_m: 1.0,
            kind: FightPlaceKind::Water,
            beyond: None,
            drop_m: None,
            line: None,
            line_side: None,
            surface: None,
        };
        let mut st = fight_state(&[(who, at, SideId(1))]);
        st.arena.places.insert(ZoneId(1), water);
        st.env.body.depth_m = Some(0.5);
        let ports = KernelPorts::new();
        let ctx = FightCtx::new(Stream::root(WorldSeed(7)), 3.0);
        let cx = Cx {
            p: &ports,
            ctx: &ctx,
            m: 0,
        };
        // into the water; under as an event and as a status
        let lands = |st: &FightState| {
            let evs = landing(&cx, st, who, at);
            let told = |c: Code| evs.iter().any(|e| e.code() == Some(c));
            (
                told(Code::IntoWater),
                told(Code::Under),
                evs.iter()
                    .any(|e| e.ops.contains(&Op::Status(who, FightStatus::Under, true))),
            )
        };
        assert_eq!(
            lands(&st),
            (true, false, false),
            "awake, it stands in 0.5 m"
        );
        // a faint that is only a status, as from the world body
        let mut by_status = st.clone();
        by_status
            .status
            .entry(who)
            .or_default()
            .insert(FightStatus::Fainted);
        assert_eq!(lands(&by_status), (true, true, true));
        for c in [cond::FAINTED, cond::UNCONSCIOUS, cond::PRONE] {
            let mut lying = st.clone();
            lying.bodies.get_mut(&who).unwrap().conditions.insert(
                ck(c),
                SheetCondition {
                    level: 1,
                    until_s: None,
                },
            );
            assert_eq!(lands(&lying), (true, true, true), "{c}");
        }
    }
}
