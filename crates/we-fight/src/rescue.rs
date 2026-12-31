//! Rescue and aid (s10 5.10): dragging a body with summed carriers, bandage and tourniquet.

use crate::codes::{Code, Sound};
use crate::ctx::Cx;
use crate::defense::gap_ev;
use crate::ops::{Ev, Op};
use crate::options::{in_water, water_here};
use crate::predicates::*;
use crate::turns::{budget, Budgets};
use serde_json::json;
use we_contracts::actions::TargetRef;
use we_contracts::effect::Effect;
use we_contracts::fight::*;
use we_contracts::keys::{WoundId, ZoneId};
use we_contracts::scales::{
    AidKind, Degree, FightItemKind, FightPlaceKind, FightStatus, Medium, LIMBS,
};
use we_core::gap::{Gap, Known};
use we_core::geo::Xy;
use we_core::id::ActorId;

/// Where to drag a body: out of water to the nearest dry place that is not water or edge; on land to the
/// nearest exit (ties by dice).
pub fn drag_dest(cx: &Cx, st: &FightState, body: ActorId) -> Option<ZoneId> {
    let p0 = pos(st, body)?;
    let wet = in_water(cx, st, body).is_some();
    let mut rows: Vec<(f64, u32, ZoneId)> = st
        .arena
        .places
        .iter()
        .filter(|(_, pl)| {
            if wet {
                !matches!(pl.kind, FightPlaceKind::Water | FightPlaceKind::Edge)
                    && water_here(cx, st, pl.pos).is_none()
            } else {
                pl.kind == FightPlaceKind::Exit
            }
        })
        .map(|(z, pl)| (p0.dist(pl.pos), cx.d100(("dest", cx.m, body, *z)), *z))
        .collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    rows.first().map(|r| r.2)
}

/// Mass to drag: the body, what it holds and carries, and armour rows the weapon table knows.
pub fn load_of(cx: &Cx, st: &FightState, body: ActorId) -> DragLoad {
    let water = in_water(cx, st, body).is_some();
    let mut m = st.bodies.get(&body).map_or(0.0, |s| s.mass_kg);
    if let Some(g) = st.gear.get(&body) {
        for i in g.hands.iter().flatten().chain(g.carried.iter()) {
            let dry = st.items.get(i).map_or(0.0, |x| x.mass_kg);
            // Soaked gear weighs its wet mass while the body is in water (FightItem.wet_mass_kg).
            let wet = st.items.get(i).and_then(|x| x.wet_mass_kg);
            m += if water {
                wet.map_or(dry, |w| w.max(dry))
            } else {
                dry
            };
        }
        for k in &g.worn {
            if let Some(w) = cx.p.weapon(k).value() {
                m += w.mass_kg;
            }
        }
    }
    DragLoad {
        mass_kg: m,
        buoyancy_n: if water {
            st.info.get(&body).and_then(|i| i.buoyancy_n)
        } else {
            None
        },
        medium: if water { Medium::Water } else { Medium::Air },
    }
}

/// Drag a body toward a destination with every carrier at it.
pub fn drag(
    cx: &Cx,
    st: &FightState,
    carriers: &[ActorId],
    body: ActorId,
    dest: ZoneId,
    b: &mut Budgets,
) -> Vec<Ev> {
    let m = cx.m;
    let bt = Some(TargetRef::Actor(body));
    let mut out = Vec::new();
    let mut team = Vec::new();
    for c in carriers {
        let at = matches!((dist(cx, st, *c, body).value(), arm_reach(cx, st, *c).value()), (Some(d), Some(r)) if d <= r + 1e-9);
        if able(cx, st, *c) && at && free_hands(st, *c) >= 1 {
            team.push(*c);
        } else {
            out.push(
                Ev::new(Code::DragFailed, m)
                    .actor(*c)
                    .target(bt.clone())
                    .data(json!({"why": "not_at_body"})),
            );
        }
    }
    if team.is_empty() {
        return out;
    }
    let load = load_of(cx, st, body);
    // order by force, ties by dice
    let mut rows: Vec<(f64, u32, ActorId)> = team
        .iter()
        .map(|c| {
            (
                st.bodies
                    .get(c)
                    .and_then(|s| cx.p.effective_force_n(s).value())
                    .unwrap_or(0.0),
                cx.d100(("drag_order", m, body, *c)),
                *c,
            )
        })
        .collect();
    rows.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    let team: Vec<ActorId> = rows.into_iter().map(|r| r.2).collect();
    let mut prev = 0.0;
    let mut speed = 0.0;
    for k in 1..=team.len() {
        let sheets: Vec<ActorSheet> = team[..k]
            .iter()
            .filter_map(|c| st.bodies.get(c).cloned())
            .collect();
        let plan = match cx.p.drag_plan(&sheets, &load, &st.env) {
            Known::Value(p) => p,
            Known::Gap(g) => {
                out.push(gap_ev(cx, &g, Some(team[0])));
                return out;
            }
        };
        let code = if plan.speed_m_s > prev + 1e-12 {
            Code::DragAssist
        } else {
            Code::DragRedundant
        };
        out.push(Ev::new(code, m).actor(team[k - 1]).target(bt.clone()).data(json!({"speed_m_s": plan.speed_m_s, "carriers": k, "force_n": plan.force_n, "need_n": plan.need_n})));
        prev = prev.max(plan.speed_m_s);
        speed = plan.speed_m_s;
    }
    if speed <= 0.0 {
        for c in &team {
            out.push(
                Ev::new(Code::DragFailed, m)
                    .actor(*c)
                    .target(bt.clone())
                    .data(json!({"why": "too_heavy"})),
            );
        }
        return out;
    }
    let (Some(pb), Some(pl)) = (pos(st, body), st.arena.places.get(&dest)) else {
        out.push(gap_ev(
            cx,
            &Gap::new("fight.position").about(body),
            Some(team[0]),
        ));
        return out;
    };
    let left = team
        .iter()
        .map(|c| budget(cx, st, b, *c).value().map_or(0.0, |t| t.move_m))
        .fold(f64::INFINITY, f64::min);
    let step = left.min(speed * cx.ctx.step_s).max(0.0);
    let to = toward(pb, pl.pos, step);
    let (dx, dy) = (to.x - pb.x, to.y - pb.y);
    let moved = pb.dist(to);
    for c in &team {
        crate::turns::spend_move(cx, st, b, *c, moved);
    }
    let arrived = to.dist(pl.pos) <= pl.r_m.max(1e-9);
    let mut ops = vec![Op::Pos(body, to)];
    for c in &team {
        if let Some(pc) = pos(st, *c) {
            ops.push(Op::Pos(*c, Xy::new(pc.x + dx, pc.y + dy)));
        }
    }
    let dry = water_here(cx, st, to).is_none();
    // One of them has to be able to get the door open.
    let exit = pl.kind == FightPlaceKind::Exit;
    let shut = exit && team.iter().all(|c| cx.ctx.exit_cost(*c, dest).is_none());
    let exit = exit && !shut;
    if arrived && !shut && (dry || exit) {
        ops.push(Op::Status(body, FightStatus::Under, false));
        if exit {
            ops.push(Op::Status(body, FightStatus::Out, true));
            for c in &team {
                ops.push(Op::Status(*c, FightStatus::Out, true));
            }
        }
        for c in &team {
            ops.push(Op::Carried(*c, body));
        }
        out.push(
            Ev::new(Code::Dragged, m)
                .actor(team[0])
                .target(bt)
                .sound(Some(Sound::Drag))
                .data(json!({"moved_m": moved, "to": dest.0, "exit": exit, "carriers": team.len()}))
                .ops(ops),
        );
    } else {
        out.push(
            Ev::new(Code::DragMoved, m)
                .actor(team[0])
                .target(bt)
                .sound(Some(Sound::Drag))
                .data(json!({"moved_m": moved, "to": dest.0}))
                .ops(ops),
        );
    }
    out
}

/// \[NEW\] The wound an aid of this kind treats: the highest bleeding that is not under a tourniquet, on a limb for a
/// tourniquet, not dressed yet for a bandage; ties by the lower id (the rule of `we_body::Body::aid_target` on a sheet,
/// which does not tell how well a wound is dressed). None = nothing to treat. A sheet keeps the rate of a wound under a
/// tourniquet, so the rate alone does not tell that it bleeds. The one rule for the aid port (`KernelPorts::aid`, which the
/// scene's port uses) and for the default controller's choice.
pub fn aid_target(patient: &ActorSheet, kind: AidKind) -> Option<WoundId> {
    patient
        .wounds
        .iter()
        .filter(|w| kind != AidKind::Tourniquet || w.part.is_some_and(|p| LIMBS.contains(&p)))
        .filter(|w| kind != AidKind::Bandage || w.treated == we_contracts::scales::Treatment::None)
        .filter(|w| w.bleed_ml_min > 0.0 && w.tourniquet_s.is_none())
        .max_by(|a, b| {
            a.bleed_ml_min
                .total_cmp(&b.bleed_ml_min)
                .then(b.id.cmp(&a.id))
        })
        .map(|w| w.id)
}

/// Bandage or tourniquet: the item (hands or carried), a living patient and arm reach (unless self) are
/// needed. What the port did to the patient counts, not whether the check succeeded: its sheet replaces the
/// patient's, and an aid that treated a wound uses a consumed item up. The success of the check chooses
/// between the events aided and aid_failed. Returns events and Aid effects.
pub fn aid(
    cx: &Cx,
    st: &FightState,
    helper: ActorId,
    patient: ActorId,
    kind: AidKind,
) -> (Vec<Ev>, Vec<Effect>) {
    let m = cx.m;
    let pt = Some(TargetRef::Actor(patient));
    let item_kind = if kind == AidKind::Tourniquet {
        FightItemKind::Tourniquet
    } else {
        FightItemKind::Bandage
    };
    let Some(item) = item_of_kind(st, helper, item_kind) else {
        return (
            vec![Ev::new(Code::AidFailed, m)
                .actor(helper)
                .target(pt)
                .data(json!({"why": "no_item"}))],
            vec![],
        );
    };
    // The patient may have died since the move was chosen. A death can show in the status alone, which the
    // port does not see.
    if !alive(cx, st, patient) {
        return (
            vec![Ev::new(Code::AidFailed, m)
                .actor(helper)
                .target(pt)
                .data(json!({"why": "patient_dead"}))],
            vec![],
        );
    }
    if helper != patient {
        let near = matches!((dist(cx, st, helper, patient).value(), arm_reach(cx, st, helper).value()), (Some(d), Some(r)) if d <= r + 1e-9);
        if !near {
            return (
                vec![Ev::new(Code::AidFailed, m)
                    .actor(helper)
                    .target(pt)
                    .data(json!({"why": "too_far"}))],
                vec![],
            );
        }
    }
    let (Some(sh), Some(sp)) = (st.bodies.get(&helper), st.bodies.get(&patient)) else {
        return (vec![], vec![]);
    };
    let r = match cx.p.aid(sh, sp, kind, cx.key(("aid", m, helper, patient))) {
        Known::Value(r) => r,
        Known::Gap(g) => return (vec![gap_ev(cx, &g, Some(helper))], vec![]),
    };
    // The world's body gets the aid of exactly the wounds the port treated, with the degree of the check (a
    // failed bandage may still have slowed one: the body rule applies the factor of the degree either way).
    // An aid done without a check is a plain success. A wound struck earlier in this moment may be among them:
    // its Wound effect goes out first and gives the body the wound under the same id (WoundSpec.id).
    let treated = |w: &we_contracts::body::Wound| {
        r.sheet
            .wounds
            .iter()
            .find(|x| x.id == w.id)
            .is_some_and(|x| {
                x.bleed_ml_min != w.bleed_ml_min
                    || x.treated != w.treated
                    || x.tourniquet_s != w.tourniquet_s
            })
    };
    let wounds: Vec<WoundId> = sp
        .wounds
        .iter()
        .filter(|w| treated(w))
        .map(|w| w.id)
        .collect();
    // The dressing is on the wound, well or badly; a reusable item stays (s10 5.10, FightItem.consumed).
    let used_up = !wounds.is_empty() && st.items.get(&item).is_some_and(|x| x.consumed);
    let effects: Vec<Effect> = match r.degree.or(r.done.then_some(Degree::Success)) {
        Some(degree) => wounds
            .into_iter()
            .map(|wound| Effect::Aid {
                who: patient,
                wound,
                kind,
                degree,
            })
            .collect(),
        None if wounds.is_empty() => vec![],
        // A failed aid that changed a wound without a degree: the world's body could not follow the sheet.
        None => {
            return (
                vec![gap_ev(
                    cx,
                    &Gap::new("fight.aid.degree").about(patient),
                    Some(helper),
                )],
                vec![],
            )
        }
    };
    let (code, data) = if r.done {
        (Code::Aided, json!({"kind": kind.key(), "item": item.0}))
    } else {
        let why = r
            .reason
            .map(|c| c.as_str().to_string())
            .unwrap_or_else(|| "failed".into());
        (Code::AidFailed, json!({"why": why}))
    };
    let mut ops = Vec::new();
    if r.sheet != *sp {
        ops.push(Op::Sheet(patient, r.sheet));
    }
    if used_up {
        ops.push(Op::ItemGone(item));
    }
    (
        vec![Ev::new(code, m)
            .actor(helper)
            .target(pt)
            .data(data)
            .ops(ops)],
        effects,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::MoveKind;
    use crate::ctx::FightCtx;
    use crate::kernel::KernelPorts;
    use crate::ops::apply;
    use crate::resolve::resolve_moment;
    use crate::stub::{fight_state, StubPorts, ROUND_S};
    use we_contracts::body::Wound;
    use we_contracts::keys::{ItemId, SideId, WeaponKey};
    use we_contracts::scales::{TargetKind, WoundKind};
    use we_core::id::{PersonId, WorldSeed};
    use we_core::rng::Stream;
    use we_core::scale::{BodyPart, SkillId};
    use we_core::time::Instant;

    const BANDAGE: ItemId = ItemId(1);

    fn p(n: u64) -> ActorId {
        ActorId::Person(PersonId(n))
    }

    /// Person 1 carries a bandage beside person 2, who has a wound for each of these bleedings, ml/min.
    fn patient_with(bleeds: &[f64]) -> FightState {
        let mut st = fight_state(&[
            (p(1), Xy::new(0.0, 0.0), SideId(1)),
            (p(2), Xy::new(0.5, 0.0), SideId(1)),
        ]);
        st.items.insert(
            BANDAGE,
            FightItem {
                kind: FightItemKind::Bandage,
                weapon: None,
                mass_kg: 0.1,
                width_m: None,
                pos: None,
                wet_mass_kg: None,
                consumed: true,
                sharp: false,
                edge: 1.0,
            },
        );
        if let Some(g) = st.gear.get_mut(&p(1)) {
            g.carried.push(BANDAGE);
        }
        let wounds = (1u64..).zip(bleeds).map(|(id, bleed)| {
            let mut w = Wound::new(
                WoundId(id),
                Some(BodyPart::LeftArm),
                WoundKind::Cut,
                2,
                Instant::at_minute(0),
            );
            w.bleed_ml_min = *bleed;
            w
        });
        if let Some(s) = st.bodies.get_mut(&p(2)) {
            s.wounds.extend(wounds);
        }
        st
    }

    /// Person 1 bandages person 2: the event's code and data, the Aid effects (wound, degree), the state after.
    fn bandage(
        st: &FightState,
        ports: &StubPorts,
    ) -> (Code, serde_json::Value, Vec<(WoundId, Degree)>, FightState) {
        let ctx = FightCtx::new(Stream::root(WorldSeed(7)), ROUND_S);
        let (ev, effects) = aid(
            &Cx {
                p: ports,
                ctx: &ctx,
                m: 0,
            },
            st,
            p(1),
            p(2),
            AidKind::Bandage,
        );
        assert_eq!(ev.len(), 1, "one event for one aid");
        let aids = effects
            .iter()
            .map(|e| match e {
                Effect::Aid {
                    who,
                    wound,
                    kind: AidKind::Bandage,
                    degree,
                } if *who == p(2) => (*wound, *degree),
                other => panic!("not a bandage of the patient: {other:?}"),
            })
            .collect();
        let mut after = st.clone();
        apply(&mut after, &ev[0].ops, ports);
        (
            ev[0].code().expect("a known code"),
            ev[0].event.data.get().clone(),
            aids,
            after,
        )
    }

    fn holds_bandage(st: &FightState) -> bool {
        st.items.contains_key(&BANDAGE) && st.gear[&p(1)].carried.contains(&BANDAGE)
    }

    #[test]
    fn a_failed_bandage_that_slowed_a_wound_changes_the_sheet_and_is_used_up() {
        let st = patient_with(&[40.0, 0.0]);
        let (code, _, aids, after) = bandage(
            &st,
            &StubPorts {
                aid_check: Some((false, Some(Degree::Failure))),
                ..StubPorts::default()
            },
        );
        assert_eq!(code, Code::AidFailed);
        assert_eq!(
            aids,
            vec![(WoundId(1), Degree::Failure)],
            "only the wound the port treated"
        );
        let bleed = after.bodies[&p(2)].wounds[0].bleed_ml_min;
        assert!(bleed > 0.0 && bleed < 40.0, "{bleed}");
        assert_eq!(after.bodies[&p(2)].wounds[1], st.bodies[&p(2)].wounds[1]);
        assert!(
            !after.items.contains_key(&BANDAGE) && !after.gear[&p(1)].carried.contains(&BANDAGE),
            "the bandage is on the wound"
        );
    }

    /// REQ-BODY-10: a foe strikes the patient in the moment of the bandage. The world's body gets the new wound
    /// from the Wound effect, so that effect must come first and carry the id the Aid effect names.
    #[test]
    fn an_aid_of_a_wound_struck_in_the_same_moment_names_the_id_of_its_wound_effect() {
        // the old wound only seeps, so a cut of this moment is the worst bleeder and takes the bandage
        let mut st = patient_with(&[1.0]);
        let old = st.bodies[&p(2)].wounds[0].id;
        let foe = fight_state(&[(p(3), Xy::new(1.0, 0.0), SideId(2))]);
        st.bodies.extend(foe.bodies);
        st.info.extend(foe.info);
        st.sides.extend(foe.sides);
        st.gear.extend(foe.gear);
        st.arena.pos.extend(foe.arena.pos);
        st.arena.facing.extend(foe.arena.facing);
        let sword = ItemId(2);
        st.items.insert(
            sword,
            FightItem {
                kind: FightItemKind::Weapon,
                weapon: Some(WeaponKey::new("sword").expect("a key")),
                mass_kg: 1.2,
                width_m: None,
                pos: None,
                wet_mass_kg: None,
                consumed: false,
                sharp: false,
                edge: 1.0,
            },
        );
        st.gear.get_mut(&p(3)).expect("gear").hands[0] = Some(sword);
        st.bodies
            .get_mut(&p(1))
            .expect("a sheet")
            .skills
            .insert(SkillId::SURGERY, 90);
        let mv = |a: ActorId, k: MoveKind, target_kind: TargetKind| {
            (
                a,
                Move {
                    actor: a,
                    key: k.move_key(),
                    target: Some(TargetRef::Actor(p(2))),
                    target_kind,
                },
            )
        };
        let moves: std::collections::BTreeMap<ActorId, we_contracts::fight::Move> = [
            mv(p(1), MoveKind::Bandage, TargetKind::AllyUp),
            mv(p(3), MoveKind::Strike, TargetKind::Enemy),
        ]
        .into_iter()
        .collect();
        // Aids of a wound of the same moment, over the seeds: not every blow lands and not every check succeeds.
        let mut fresh = 0;
        let mut total_aids = 0usize;
        let mut dressed_old = 0usize;
        let mut wounds_ev = 0usize;
        for seed in 0..60 {
            let mut st_run = st.clone();
            // Move other combatants that could interrupt far after moment 0? Keep only moment-0 moves.
            let mut known = vec![old];
            for m in 0..25u32 {
                // Keep the helper at the patient for the full 60 s bandage; morale panic is not under test here.
                st_run.forced.clear();
                for a in [p(1), p(2)] {
                    st_run.status.remove(&a);
                    if let Some(s) = st_run.bodies.get_mut(&a) {
                        s.conditions
                            .remove(&we_contracts::keys::ConditionKey::new("fainted").unwrap());
                    }
                }
                st_run.arena.pos.insert(p(1), Xy::new(0.0, 0.0));
                st_run.arena.pos.insert(p(2), Xy::new(0.5, 0.0));
                let mv_in: std::collections::BTreeMap<ActorId, we_contracts::fight::Move> =
                    if m == 0 {
                        moves.clone()
                    } else {
                        std::collections::BTreeMap::new()
                    };
                let r = resolve_moment(
                    &st_run,
                    &mv_in,
                    &FightCtx::new(Stream::root(WorldSeed(seed)), ROUND_S),
                    &KernelPorts::new(),
                )
                .expect("resolves");
                let mut bandaged = false;
                for e in &r.effects {
                    match e {
                        Effect::Wound { who, wound } if *who == p(2) => {
                            wounds_ev += 1;
                            known.push(wound.id.expect("a wound of the fight has an id"));
                        }
                        Effect::Aid { who, wound, .. } => {
                            total_aids += 1;
                            if *wound == old {
                                dressed_old += 1;
                            }
                            assert_eq!(*who, p(2));
                            assert!(
                                known.contains(wound),
                                "seed {seed}: {wound:?} is none of {known:?}"
                            );
                            fresh += u32::from(*wound != old);
                            bandaged = true;
                        }
                        _ => {}
                    }
                }
                st_run = r.state;
                if bandaged {
                    break;
                }
            }
        }
        assert!(fresh > 0, "no seed had a hit and a bandage of its wound (total_aids={total_aids}, dressed_old={dressed_old}, wounds_ev={wounds_ev})");
    }

    #[test]
    fn a_reusable_item_stays_after_a_failed_try() {
        let mut st = patient_with(&[40.0]);
        if let Some(i) = st.items.get_mut(&BANDAGE) {
            i.consumed = false;
        }
        let (_, _, aids, after) = bandage(
            &st,
            &StubPorts {
                aid_check: Some((false, Some(Degree::Failure))),
                ..StubPorts::default()
            },
        );
        assert_eq!(aids.len(), 1);
        assert!(holds_bandage(&after));
    }

    #[test]
    fn an_aid_that_treated_no_wound_keeps_the_sheet_and_the_item() {
        // nothing bleeds: the stub changes nothing, whether it refuses the aid or calls it done
        let st = patient_with(&[0.0]);
        for (check, code) in [(Some((false, None)), Code::AidFailed), (None, Code::Aided)] {
            let (got, _, aids, after) = bandage(
                &st,
                &StubPorts {
                    aid_check: check,
                    ..StubPorts::default()
                },
            );
            assert_eq!(got, code);
            assert!(aids.is_empty(), "{aids:?}");
            assert_eq!(after.bodies[&p(2)], st.bodies[&p(2)]);
            assert!(holds_bandage(&after), "{code:?}");
        }
    }

    #[test]
    fn a_dead_patient_is_refused_and_the_item_kept() {
        let ports = StubPorts::default();
        let living = patient_with(&[40.0]);
        assert_eq!(
            bandage(&living, &ports).0,
            Code::Aided,
            "the port would treat the wound"
        );
        let mut cases = Vec::new();
        for status in [FightStatus::Dead, FightStatus::Drowned] {
            let mut st = living.clone();
            st.status.entry(p(2)).or_default().insert(status);
            cases.push(st);
        }
        let mut dead_sheet = living.clone();
        if let Some(s) = dead_sheet.bodies.get_mut(&p(2)) {
            s.wounds[0].severity = 5;
        }
        cases.push(dead_sheet);
        for st in cases {
            let (code, data, aids, after) = bandage(&st, &ports);
            assert_eq!(
                (code, &data["why"]),
                (Code::AidFailed, &json!("patient_dead"))
            );
            assert!(aids.is_empty(), "{aids:?}");
            assert_eq!(after.bodies[&p(2)], st.bodies[&p(2)]);
            assert!(holds_bandage(&after));
        }
    }
}
