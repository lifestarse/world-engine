//! Strikes (s10 5.5), free strikes at leavers (5.8) and beast attacks (5.11).
//!
//! Hits come from the 'strike_wound' port (the we-checks combat kernel behind it in 'KernelPorts'). The
//! resolver only orchestrates: cover interception, side, awareness, defense choice and reaction budget.

use crate::codes::{Code, Sound};
use crate::ctx::{Cx, Prey};
use crate::defense::{body_width, gap_ev, intercept_share};
use crate::ops::{apply, Ev, Op};
use crate::predicates::*;
use crate::turns::{budget, move_budget, Budgets};
use serde_json::json;
use we_contracts::actions::TargetRef;
use we_contracts::fight::*;
use we_contracts::keys::ItemId;
use we_contracts::scales::{CombatantKind, Defense, FightItemKind, FightStatus, GrabWhat, MoveMode, RelSide};
use we_core::gap::{Gap, Known};
use we_core::id::ActorId;

/// Does the observer notice 'other' (s10 5.5 step 4)? Percepts override; else a body hold between the two,
/// either way, is touch contact and gives the other away whatever the eyes see; else passive attention on the
/// signal {distance, size = other's height, occluded = rear, source_db, ambient_db = env}: a rear
/// attacker is out of sight, but a loud enough sound still gives it away. 'source_db' None = silent: only a
/// strike has a level in the contract (`FightEnv.blow_db`), steps have none.
pub fn noticed(cx: &Cx, st: &FightState, observer: ActorId, other: ActorId, rear: bool, source_db: Option<f64>) -> Known<bool> {
    if let Some(f) = cx.ctx.percepts {
        return Known::Value(f(observer, other));
    }
    let holds = |h: ActorId, t: ActorId| st.grabbed.get(&h).is_some_and(|g| g.target == t && g.what == GrabWhat::Body);
    if holds(other, observer) || holds(observer, other) {
        return Known::Value(true);
    }
    let Some(s) = st.bodies.get(&observer) else { return Known::Value(false) };
    let Some(o) = st.bodies.get(&other) else { return Known::Gap(Gap::new("fight.no_sheet").about(other)) };
    let d = match dist(cx, st, observer, other) {
        Known::Value(d) => d,
        Known::Gap(g) => return Known::Gap(g),
    };
    let sig = FightSignal { distance_m: d, size_m: o.height_m, occluded: rear, source_db, ambient_db: st.env.ambient_db };
    cx.p.passive_attention(s, &sig, &st.env).map(|r| r.possible)
}

fn defense_item(st: &FightState, a: ActorId) -> Option<ItemId> {
    let g = st.gear.get(&a)?;
    let hands: Vec<ItemId> = g.hands.iter().flatten().copied().collect();
    hands
        .iter()
        .copied()
        .find(|i| st.items.get(i).is_some_and(|x| x.kind == FightItemKind::Shield))
        .or_else(|| hands.iter().copied().find(|i| st.items.get(i).is_some_and(|x| x.weapon.is_some())))
}

/// One strike of 'att' at 'def' against the snapshot 'st'. 'free' = a free strike at a leaver (rear, no
/// defense).
pub fn strike(cx: &Cx, st: &FightState, att: ActorId, def: ActorId, b: &mut Budgets, free: bool) -> Vec<Ev> {
    let m = cx.m;
    let tgt = Some(TargetRef::Actor(def));
    if !able(cx, st, att) {
        return vec![Ev::new(Code::NoOption, m).actor(att).target(tgt).data(json!({"key": "strike", "why": "not_able"}))];
    }
    if !st.bodies.contains_key(&def) {
        return vec![Ev::new(Code::NoOption, m).actor(att).target(tgt).data(json!({"key": "strike", "why": "no_target"}))];
    }
    let (w, item) = match wielded(cx, st, att) {
        Known::Value(x) => x,
        Known::Gap(g) => return vec![Ev::new(Code::NoWeapon, m).actor(att).target(tgt.clone()).data(json!({"why": g.code.as_str()})), gap_ev(cx, &g, Some(att))],
    };
    let mut d = match dist(cx, st, att, def) {
        Known::Value(d) => d,
        Known::Gap(g) => return vec![gap_ev(cx, &g, Some(att))],
    };
    if d > w.reach_m + 1e-9 {
        return vec![Ev::new(Code::OutOfReach, m).actor(att).target(tgt).data(json!({"distance_m": d, "reach_m": w.reach_m, "weapon": w.key.as_str()}))];
    }
    // \[NEW\] A missile shot at a foe within arm reach is awkward (FightParams.point_blank_disadvantage).
    let ranged = cx.ctx.ranged.get(&w.key).copied();
    let point_blank = ranged.is_some() && arm_reach(cx, st, att).value().is_some_and(|r| d <= r + 1e-9);
    let mut out = Vec::new();
    // 2. cover
    let mut defender = def;
    if let Some(&c) = st.covers.get(&def) {
        if c != att && able(cx, st, c) {
            match (body_width(st, def).zip(body_width(st, c)), pos(st, att), pos(st, def), pos(st, c)) {
                (Known::Value((ww, wc)), Some(pa), Some(pw), Some(pc)) => {
                    let share = intercept_share(pa, pw, pc, ww, wc);
                    if share > 0.0 && f64::from(cx.d100(("cover", m, att, def, c))) <= (100.0 * share).round() {
                        defender = c;
                        out.push(Ev::new(Code::CoverTaken, m).actor(c).target(Some(TargetRef::Actor(def))).data(json!({"share": share, "attacker": serde_json::to_value(att).unwrap_or_default()})));
                        if let Known::Value(nd) = dist(cx, st, att, c) {
                            d = nd;
                        }
                    }
                }
                (Known::Gap(g), ..) => out.push(gap_ev(cx, &g, Some(c))),
                _ => {}
            }
        }
    }
    // 3. side
    let side = if free
        || st.rear.get(&att).is_some_and(|r| r.of.contains(&defender) && r.facing.get(&defender).is_some_and(|f| (f.deg() - facing(st, defender).deg()).abs() < 1e-9)) {
        RelSide::Rear
    } else {
        match rel_side(cx, st, defender, att) {
            Known::Value(s) => s,
            Known::Gap(g) => {
                out.push(gap_ev(cx, &g, Some(att)));
                RelSide::Front
            }
        }
    };
    // 4. awareness
    let aware = if free {
        false
    } else {
        match noticed(cx, st, defender, att, side == RelSide::Rear, st.env.blow_db) {
            Known::Value(x) => x,
            Known::Gap(g) => {
                out.push(gap_ev(cx, &g, Some(defender)));
                false
            }
        }
    };
    // 5. defense
    let mut defense = None;
    if aware && able(cx, st, defender) && !st.has_status(defender, FightStatus::Frozen) {
        let parry_kit = defense_item(st, defender).is_some();
        let kind = if parry_kit && side != RelSide::Rear { Defense::Parry } else { Defense::Dodge };
        if let Known::Value(t) = budget(cx, st, b, defender) {
            if cx.p.spend(t, TurnSpend::Reaction, 1.0) {
                defense = Some(kind);
            }
        }
    }
    let def_item = if defense == Some(Defense::Parry) { defense_item(st, defender) } else { None };
    // 6. physics
    let (Some(sa), Some(sd)) = (st.bodies.get(&att), st.bodies.get(&defender)) else { return out };
    let armor = st.gear.get(&defender).map(|g| g.worn.clone()).unwrap_or_default();
    let spec = StrikeSpec {
        weapon: w.key.clone(),
        defense,
        anticipated: aware,
        advantage: 0,
        disadvantage: if point_blank { cx.ctx.params.point_blank_disadvantage } else { 0 },
        defense_disadvantage: u32::from(side == RelSide::Flank && defense.is_some()),
        armor,
        distance_m: d,
    };
    let r = match cx.p.strike_wound(sa, sd, &spec, cx.key(("strike", m, att, defender)), &st.env) {
        Known::Value(r) => r,
        Known::Gap(g) => {
            out.push(gap_ev(cx, &g, Some(att)));
            return out;
        }
    };
    let data = json!({
        "weapon": w.key.as_str(), "item": item.map(|i| i.0), "side": side.key(), "aware": aware,
        "defense": defense.map(|x| x.key()), "defense_item": def_item.map(|i| i.0),
        "p_hit": f64::from(r.attack.target) / 100.0, "mass_kg": w.mass_kg, "speed_m_s": w.speed_m_s, "reach_m": w.reach_m,
        "distance_m": d, "free": free,
        "ranged": ranged.map(|r| json!({"range_m": r.range_m, "max_range_m": r.max_range_m})), "point_blank": point_blank,
    });
    let dt = Some(TargetRef::Actor(defender));
    if r.hit {
        let mut ops = Vec::new();
        let mut new_wounds = Vec::new();
        for wd in r.sheet.wounds.iter().chain(r.wound.iter()) {
            if !sd.wounds.iter().any(|x| x.id == wd.id) && !new_wounds.iter().any(|x: &we_contracts::body::Wound| x.id == wd.id) {
                new_wounds.push(wd.clone());
            }
        }
        for wd in &new_wounds {
            ops.push(Op::Wound(defender, wd.clone()));
        }
        for (k, c) in &r.sheet.conditions {
            if !sd.conditions.contains_key(k) {
                ops.push(Op::Cond(defender, k.clone(), true, c.until_s));
            }
        }
        for k in sd.conditions.keys() {
            if !r.sheet.conditions.contains_key(k) {
                ops.push(Op::Cond(defender, k.clone(), false, None));
            }
        }
        if let Some(sw) = &r.striker_wound {
            if !sa.wounds.iter().any(|x| x.id == sw.id) {
                ops.push(Op::Wound(att, sw.clone()));
            }
        }
        let code = if free { Code::FreeStrike } else { Code::Hit };
        out.push(Ev::new(code, m).actor(att).target(dt.clone()).part(r.part).sound(Some(Sound::Blow)).data(data).ops(ops));
        for wd in &new_wounds {
            out.push(Ev::new(Code::Wound, m).actor(defender).target(Some(TargetRef::Actor(att))).part(wd.part).data(json!({"kind": wd.kind.key(), "severity": wd.severity, "bleed_ml_min": wd.bleed_ml_min, "id": wd.id.0})));
        }
        if let Some(sw) = &r.striker_wound {
            out.push(Ev::new(Code::Wound, m).actor(att).target(dt).part(sw.part).data(json!({"kind": sw.kind.key(), "severity": sw.severity, "striker": true, "id": sw.id.0})));
        }
    } else {
        let code = match defense {
            Some(Defense::Parry) if r.attack.degree.is_success() => Code::Parried,
            Some(Defense::Dodge) if r.attack.degree.is_success() => Code::Dodged,
            _ => Code::Miss,
        };
        out.push(Ev::new(code, m).actor(att).target(dt).sound(Some(Sound::Blow)).data(data));
    }
    out
}

/// Free strikes at a leaver: every able enemy not panicking, fled, captive or surrendered with the leaver in
/// its reach, by (reaction, dice), each spending one reaction.
pub fn free_strikes(cx: &Cx, st: &FightState, leaver: ActorId, b: &mut Budgets) -> Vec<Ev> {
    let mut out = Vec::new();
    let who: Vec<ActorId> = enemies(st, leaver)
        .into_iter()
        .filter(|e| able(cx, st, *e) && !out_of_it(st, *e) && !st.has_status(*e, FightStatus::Panic))
        .filter(|e| matches!((dist(cx, st, *e, leaver).value(), melee_reach(cx, st, *e).value()), (Some(d), Some(r)) if d <= r + 1e-9))
        .collect();
    let mut cur = st.clone();
    for e in order(cx, st, who, "free_strike") {
        let ok = match budget(cx, st, b, e) {
            Known::Value(t) => cx.p.spend(t, TurnSpend::Reaction, 1.0),
            Known::Gap(_) => false,
        };
        if !ok {
            continue;
        }
        let evs = strike(cx, &cur, e, leaver, b, true);
        for x in &evs {
            apply(&mut cur, &x.ops, cx.p);
        }
        out.extend(evs);
    }
    out
}

/// The diet kind of a prey.
fn prey_kind(st: &FightState, prey: ActorId) -> Option<Prey> {
    let info = st.info.get(&prey);
    match info.map(|i| i.kind) {
        Some(CombatantKind::Beast) => info.and_then(|i| i.species).map(Prey::Species),
        _ => Some(Prey::Sapient),
    }
}

/// Hungry, both able, prey in the diet, prey noticed (s10 5.11).
pub fn wants_to_attack(cx: &Cx, st: &FightState, beast: ActorId, prey: ActorId) -> Known<bool> {
    let Some(drive) = cx.ctx.beasts.get(&beast) else { return Known::Value(false) };
    if !drive.hungry || !able(cx, st, beast) || !able(cx, st, prey) {
        return Known::Value(false);
    }
    if !prey_kind(st, prey).is_some_and(|k| drive.eats.contains(&k)) {
        return Known::Value(false);
    }
    noticed(cx, st, beast, prey, false, None)
}

/// Nearest wanting prey of another side (ties by dice).
pub fn choose_prey(cx: &Cx, st: &FightState, beast: ActorId) -> Option<ActorId> {
    let mut rows: Vec<(f64, u32, ActorId)> = st
        .bodies
        .keys()
        .copied()
        .filter(|x| *x != beast && side(st, *x) != side(st, beast))
        .filter(|x| wants_to_attack(cx, st, beast, *x).value().unwrap_or(false))
        .filter_map(|x| dist(cx, st, beast, x).value().map(|d| (d, cx.d100(("prey", cx.m, beast, x)), x)))
        .collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    rows.first().map(|r| r.2)
}

/// A beast attack: event, closing in up to its run budget if beyond reach, then a strike if in reach.
pub fn beast_attack(cx: &Cx, st: &FightState, beast: ActorId, prey: ActorId, b: &mut Budgets) -> Vec<Ev> {
    let m = cx.m;
    let mut out = vec![Ev::new(Code::BeastAttack, m).actor(beast).on(prey).sound(Some(Sound::Growl))];
    let (r, d) = match reach(cx, st, beast).zip(dist(cx, st, beast, prey)) {
        Known::Value(x) => x,
        Known::Gap(g) => {
            out.push(gap_ev(cx, &g, Some(beast)));
            return out;
        }
    };
    let mut cur = st.clone();
    if d > r {
        let limit = match move_budget(cx, st, b, beast, MoveMode::Run) {
            Known::Value(l) => l,
            Known::Gap(g) => {
                out.push(gap_ev(cx, &g, Some(beast)));
                return out;
            }
        };
        let (Some(pb), Some(pp)) = (pos(st, beast), pos(st, prey)) else {
            out.push(gap_ev(cx, &Gap::new("fight.position").about(beast), Some(beast)));
            return out;
        };
        let go = limit.min(d - r);
        let point = toward(pb, pp, go);
        crate::turns::spend_move(cx, st, b, beast, go);
        let e = Ev::new(Code::Step, m).actor(beast).on(prey).sound(Some(Sound::Steps)).data(json!({"moved_m": go})).op(Op::Pos(beast, point));
        apply(&mut cur, &e.ops, cx.p);
        out.push(e);
        if point.dist(pp) > r + 1e-9 {
            return out;
        }
    }
    out.extend(strike(cx, &cur, beast, prey, b, false));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ctx::FightCtx;
    use crate::kernel::KernelPorts;
    use crate::movement::escaped;
    use crate::stub::sheet;
    use std::collections::BTreeMap;
    use we_contracts::body::BodyEnv;
    use we_contracts::keys::SideId;
    use we_contracts::scales::Footing;
    use we_core::geo::Xy;
    use we_core::id::{PersonId, WorldSeed};
    use we_core::rng::Stream;

    fn p(n: u64) -> ActorId {
        ActorId::Person(PersonId(n))
    }

    /// Fighter 2 at the origin facing north (+y), fighter 1 of another side 'y' metres north of it, in
    /// daylight where a blow is loud.
    fn state(y: f64) -> FightState {
        let at = [(p(1), Xy::new(0.0, y)), (p(2), Xy::new(0.0, 0.0))];
        FightState {
            arena: FightArena { pos: BTreeMap::from(at), ..FightArena::default() },
            bodies: at.iter().map(|(a, _)| (*a, sheet(*a))).collect(),
            info: BTreeMap::new(),
            sides: BTreeMap::from([(p(1), SideId(1)), (p(2), SideId(2))]),
            gear: BTreeMap::new(),
            items: BTreeMap::new(),
            grabbed: BTreeMap::new(),
            covers: BTreeMap::new(),
            formations: BTreeMap::new(),
            zones: BTreeMap::new(),
            env: FightEnv { lux: 500.0, footing: Footing::Good, situation: None, body: BodyEnv::default(), blow_db: Some(80.0), ambient_db: None },
            status: BTreeMap::new(),
            forced: BTreeMap::new(),
            turns: BTreeMap::new(),
            rear: BTreeMap::new(),
            carried: vec![],
            moment: 0,
            time_s: 0.0,
        }
    }

    #[test]
    fn a_hold_gives_a_silent_rear_attacker_away() {
        let k = KernelPorts::new();
        let ctx = FightCtx::new(Stream::root(WorldSeed(7)), 3.0);
        let cx = Cx { p: &k, ctx: &ctx, m: 0 };
        let aware = |hold: Option<(ActorId, ActorId, GrabWhat)>| {
            let mut st = state(-0.5);
            st.env.blow_db = None;
            if let Some((h, target, what)) = hold {
                st.grabbed.insert(h, Grab { target, what, item: None });
            }
            let out = strike(&cx, &st, p(1), p(2), &mut Budgets::new(), false);
            let told: Vec<_> = out.iter().filter_map(|e| e.event.data.get().get("aware").and_then(|v| v.as_bool())).collect();
            assert_eq!(told.len(), 1, "one strike");
            told[0]
        };
        assert!(!aware(None), "behind the back, silent, not touching");
        assert!(aware(Some((p(1), p(2), GrabWhat::Body))), "held by the attacker");
        assert!(aware(Some((p(2), p(1), GrabWhat::Body))), "holding the attacker");
        assert!(!aware(Some((p(1), p(2), GrabWhat::Item))), "a grip on a thing is no touch of the body");
    }

    #[test]
    fn the_blow_level_does_not_give_a_leaver_away() {
        let k = KernelPorts::new();
        let ctx = FightCtx::new(Stream::root(WorldSeed(7)), 3.0);
        let cx = Cx { p: &k, ctx: &ctx, m: 0 };
        let behind = state(-5.0);
        // the same signal with the blow's sound would be heard at that distance ...
        assert_eq!(noticed(&cx, &behind, p(2), p(1), true, behind.env.blow_db).value(), Some(true));
        // ... but leaving is not a blow: out of sight, the leaver is gone
        assert_eq!(escaped(&cx, &behind, p(1), &[]).value(), Some(true));
        // in plain sight it is not
        assert_eq!(escaped(&cx, &state(5.0), p(1), &[]).value(), Some(false));
    }
}
