//! Strikes (s10 5.5), free strikes at leavers (5.8) and beast attacks (5.11).
//!
//! Hits come from the 'strike_wound' port (the we-checks combat kernel behind it in 'KernelPorts'). The
//! resolver only orchestrates: cover interception, side, awareness, defense choice and reaction budget.

use crate::codes::{Code, Sound};
use crate::ctx::Cx;
use crate::defense::{body_width, gap_ev, intercept_share};
use crate::ops::{apply, Ev, Op};
use crate::predicates::*;
use crate::turns::{budget, move_budget, Budgets};
use serde_json::json;
use we_contracts::actions::TargetRef;
use we_contracts::body::Wound;
use we_contracts::fight::*;
use we_contracts::keys::ItemId;
use we_contracts::scales::{
    CombatantKind, Defense, FightItemKind, FightStatus, GrabWhat, MoveMode, RelSide,
};
use we_core::gap::{Gap, Known};
use we_core::id::ActorId;

/// How far from the middle of the holder to that of the held one a hold reaches, m: the arm and the bodies of both.
fn hold_span(cx: &Cx, st: &FightState, holder: ActorId, target: ActorId) -> Option<f64> {
    let half = |a: ActorId| {
        let width = st.info.get(&a).and_then(|i| i.width_m);
        width.map_or(st.arena.body_r_m.unwrap_or(0.0), |w| w / 2.0)
    };
    Some(arm_reach(cx, st, holder).value()? + half(holder) + half(target))
}

/// The distance between a holder and its target when it is more than the hold spans (`hold_span`); None = the hold
/// stands, also when the distance or the reach is unknown.
pub fn pulled_apart(cx: &Cx, st: &FightState, holder: ActorId, target: ActorId) -> Option<f64> {
    let d = dist(cx, st, holder, target).value()?;
    let span = hold_span(cx, st, holder, target)?;
    (d > span + 1e-9).then_some(d)
}

/// Does the observer notice 'other' (s10 5.5 step 4)? One who is not able (fainted, dead, out) notices nobody,
/// not even who holds him; for the others see 'able_notices'.
pub fn noticed(
    cx: &Cx,
    st: &FightState,
    observer: ActorId,
    other: ActorId,
    rear: bool,
    source_db: Option<f64>,
) -> Known<bool> {
    if !able(cx, st, observer) {
        return Known::Value(false);
    }
    able_notices(cx, st, observer, other, rear, source_db)
}

/// 'noticed' for a caller that has already found the observer 'able' in the same 'st' ('able' builds the
/// observer's kernel body, so it is not asked twice). Percepts override; else a body hold between the two,
/// either way, is touch contact and gives the other away whatever the eyes see, unless movement has pulled
/// them apart in 'st' (the hold itself is dropped at the end of the moment); else passive attention on the
/// signal {distance, size = other's height, occluded = rear, source_db, ambient_db = env}: a rear
/// attacker is out of sight, but a loud enough sound still gives it away. 'source_db' None = silent: only a
/// melee strike has a level in the contract (`FightEnv.blow_db`), shots and steps have none.
pub fn able_notices(
    cx: &Cx,
    st: &FightState,
    observer: ActorId,
    other: ActorId,
    rear: bool,
    source_db: Option<f64>,
) -> Known<bool> {
    if let Some(f) = cx.ctx.percepts {
        return Known::Value(f(observer, other));
    }
    let holds = |h: ActorId, t: ActorId| {
        st.grabbed
            .get(&h)
            .is_some_and(|g| g.target == t && g.what == GrabWhat::Body)
            && pulled_apart(cx, st, h, t).is_none()
    };
    if holds(other, observer) || holds(observer, other) {
        return Known::Value(true);
    }
    let Some(s) = st.bodies.get(&observer) else {
        return Known::Value(false);
    };
    let Some(o) = st.bodies.get(&other) else {
        return Known::Gap(Gap::new("fight.no_sheet").about(other));
    };
    let d = match dist(cx, st, observer, other) {
        Known::Value(d) => d,
        Known::Gap(g) => return Known::Gap(g),
    };
    let sig = FightSignal {
        distance_m: d,
        size_m: o.height_m,
        occluded: rear,
        source_db,
        ambient_db: st.env.ambient_db,
    };
    cx.p.passive_attention(s, &sig, &st.env).map(|r| r.possible)
}

/// Whether a thing in the hand turns a blow aside: on the way along its own length the blow must be pushed off by half
/// the width of the body behind it, so the thing must carry that share of the blow's momentum. A width nobody knows
/// asks nothing.
fn turns_blow(st: &FightState, a: ActorId, thing: &WeaponRecord, blow: &WeaponRecord) -> bool {
    let half = body_width(st, a).value().map_or(0.0, |w| w / 2.0);
    let share = if thing.reach_m > 0.0 {
        (half / thing.reach_m).min(1.0)
    } else {
        1.0
    };
    thing.mass_kg * thing.speed_m_s >= share * blow.mass_kg * blow.speed_m_s
}

/// What a fighter parries this blow with: a shield, else of the things in his hands that can turn it the one with the
/// most momentum (ties: the first hand).
fn defense_item(cx: &Cx, st: &FightState, a: ActorId, blow: &WeaponRecord) -> Option<ItemId> {
    let g = st.gear.get(&a)?;
    let hands = || g.hands.iter().flatten().copied();
    let shield = hands().find(|i| {
        st.items
            .get(i)
            .is_some_and(|x| x.kind == FightItemKind::Shield)
    });
    if shield.is_some() {
        return shield;
    }
    let mut best: Option<(f64, ItemId)> = None;
    for i in hands() {
        let Some(w) = st
            .items
            .get(&i)
            .and_then(|x| x.weapon.as_ref())
            .and_then(|k| cx.p.weapon(k).value())
        else {
            continue;
        };
        // the row of a missile weapon is that of its missile, and nobody parries with an arrow
        if w.is_ranged() || !turns_blow(st, a, &w, blow) {
            continue;
        }
        let p = w.mass_kg * w.speed_m_s;
        if best.is_none_or(|(b, _)| p > b) {
            best = Some((p, i));
        }
    }
    best.map(|(_, i)| i)
}

/// One strike of 'att' at 'def' against the snapshot 'st'. 'free' = a free strike at a leaver (rear, no
/// defense).
pub fn strike(
    cx: &Cx,
    st: &FightState,
    att: ActorId,
    def: ActorId,
    b: &mut Budgets,
    free: bool,
) -> Vec<Ev> {
    let m = cx.m;
    // A free strike is a blow of its own: its dice never repeat the attacker's strike of the same moment
    // at the same foe (two blows, two exchanges in the attack ledger).
    let tag = if free { "free_strike" } else { "strike" };
    let tgt = Some(TargetRef::Actor(def));
    if !able(cx, st, att) {
        return vec![Ev::new(Code::NoOption, m)
            .actor(att)
            .target(tgt)
            .data(json!({"key": "strike", "why": "not_able"}))];
    }
    if !st.bodies.contains_key(&def) {
        return vec![Ev::new(Code::NoOption, m)
            .actor(att)
            .target(tgt)
            .data(json!({"key": "strike", "why": "no_target"}))];
    }
    let apart = dist(cx, st, att, def).value().unwrap_or(f64::INFINITY);
    let (w, item) = match wielded_at(cx, st, att, apart) {
        Known::Value(x) => x,
        Known::Gap(g) => {
            return vec![
                Ev::new(Code::NoWeapon, m)
                    .actor(att)
                    .target(tgt.clone())
                    .data(json!({"why": g.code.as_str()})),
                gap_ev(cx, &g, Some(att)),
            ]
        }
    };
    let mut d = match dist(cx, st, att, def) {
        Known::Value(d) => d,
        Known::Gap(g) => return vec![gap_ev(cx, &g, Some(att))],
    };
    if d > w.reach_m + 1e-9 {
        return vec![Ev::new(Code::OutOfReach, m)
            .actor(att)
            .target(tgt)
            .data(json!({"distance_m": d, "reach_m": w.reach_m, "weapon": w.key.as_str()}))];
    }
    let ranged = w.range_m;
    let mut out = Vec::new();
    // 2. cover
    let mut defender = def;
    if let Some(&c) = st.covers.get(&def) {
        if c != att && able(cx, st, c) {
            match (
                body_width(st, def).zip(body_width(st, c)),
                pos(st, att),
                pos(st, def),
                pos(st, c),
            ) {
                (Known::Value((ww, wc)), Some(pa), Some(pw), Some(pc)) => {
                    let share = intercept_share(pa, pw, pc, ww, wc);
                    if share > 0.0
                        && f64::from(cx.d100(("cover", m, att, def, c))) <= (100.0 * share).round()
                    {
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
        || st.rear.get(&att).is_some_and(|r| {
            r.of.contains(&defender)
                && r.facing
                    .get(&defender)
                    .is_some_and(|f| (f.deg() - facing(st, defender).deg()).abs() < 1e-9)
        }) {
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
    // 4. awareness ('blow_db' is the level of a melee blow; a shot has none in the contract)
    let blow_db = if ranged.is_some() {
        None
    } else {
        st.env.blow_db
    };
    let aware = if free {
        false
    } else {
        match noticed(cx, st, defender, att, side == RelSide::Rear, blow_db) {
            Known::Value(x) => x,
            Known::Gap(g) => {
                out.push(gap_ev(cx, &g, Some(defender)));
                false
            }
        }
    };
    // 5. defense (one who is aware is able, see 'noticed')
    let mut defense = None;
    let parry_kit = defense_item(cx, st, defender, &w);
    if aware && !st.has_status(defender, FightStatus::Frozen) {
        let kind = if parry_kit.is_some() && side != RelSide::Rear {
            Defense::Parry
        } else {
            Defense::Dodge
        };
        if let Known::Value(t) = budget(cx, st, b, defender) {
            if cx.p.spend(t, TurnSpend::Reaction, 1.0) {
                defense = Some(kind);
            }
        }
    }
    let def_item = if defense == Some(Defense::Parry) {
        parry_kit
    } else {
        None
    };
    // 6. physics
    let (Some(sa), Some(sd)) = (st.bodies.get(&att), st.bodies.get(&defender)) else {
        return out;
    };
    let armor = st
        .gear
        .get(&defender)
        .map(|g| g.worn.clone())
        .unwrap_or_default();
    let with = item.and_then(|i| st.items.get(&i));
    let spec = StrikeSpec {
        weapon: w.key.clone(),
        defense,
        anticipated: aware,
        advantage: 0,
        disadvantage: 0,
        defense_disadvantage: u32::from(side == RelSide::Flank && defense.is_some()),
        armor,
        // who stands at the very end of his reach is within it (the bound above)
        distance_m: d.min(w.reach_m),
        sharp: with.is_some_and(|x| x.sharp),
        edge: with.map_or(1.0, |x| x.edge),
    };
    let r = match cx
        .p
        .strike_wound(sa, sd, &spec, cx.key((tag, m, att, defender)), &st.env)
    {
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
        "ranged": ranged.map(|r| json!({"range_m": r, "max_range_m": w.reach_m})),
    });
    let dt = Some(TargetRef::Actor(defender));
    if r.hit {
        let mut ops = Vec::new();
        // A wound id comes from the dice key of its blow. When the sheet held the id before the blow, an earlier
        // blow had the same key (a scene key used twice): the sheet cannot take this wound, and a gap tells it.
        let refused = |who: ActorId, w: &Wound| {
            gap_ev(
                cx,
                &Gap::new("fight.wound_id").about(format!("{who} {}", w.id)),
                Some(who),
            )
        };
        let held = |s: &ActorSheet, w: &Wound| s.wounds.iter().any(|x| x.id == w.id);
        let mut new_wounds: Vec<Wound> = Vec::new();
        for wd in r.sheet.wounds.iter().chain(r.wound.iter()) {
            if !held(sd, wd) && !new_wounds.iter().any(|x| x.id == wd.id) {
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
            if !held(sa, sw) {
                ops.push(Op::Wound(att, sw.clone()));
            }
        }
        let code = if free { Code::FreeStrike } else { Code::Hit };
        out.push(
            Ev::new(code, m)
                .actor(att)
                .target(dt.clone())
                .part(r.part)
                .sound(Some(Sound::Blow))
                .data(data)
                .ops(ops),
        );
        for wd in &new_wounds {
            out.push(Ev::new(Code::Wound, m).actor(defender).target(Some(TargetRef::Actor(att))).part(wd.part).data(json!({"kind": wd.kind.key(), "severity": wd.severity, "bleed_ml_min": wd.bleed_ml_min, "id": wd.id.0})));
        }
        if let Some(wd) = r.wound.as_ref().filter(|w| held(sd, w)) {
            out.push(refused(defender, wd));
        }
        if let Some(sw) = &r.striker_wound {
            out.push(if held(sa, sw) {
                refused(att, sw)
            } else {
                Ev::new(Code::Wound, m).actor(att).target(dt).part(sw.part).data(json!({"kind": sw.kind.key(), "severity": sw.severity, "striker": true, "id": sw.id.0}))
            });
        }
    } else {
        let code = match defense {
            Some(Defense::Parry) if r.attack.degree.is_success() => Code::Parried,
            Some(Defense::Dodge) if r.attack.degree.is_success() => Code::Dodged,
            _ => Code::Miss,
        };
        out.push(
            Ev::new(code, m)
                .actor(att)
                .target(dt)
                .sound(Some(Sound::Blow))
                .data(data),
        );
    }
    out
}

/// Free strikes at a leaver on his way to `to` (None = he is gone): every able enemy not panicking, fled, captive or surrendered with the leaver in
/// its reach, by (reaction, dice), each spending one reaction. An enemy whose reach or turn budget is unknown is
/// a gap event and does not strike; one with no distance to the leaver is not on the arena. \[NEW\] Only those strike whose
/// reach he leaves: who stays within it has not turned away from them.
pub fn free_strikes_on_way(
    cx: &Cx,
    st: &FightState,
    leaver: ActorId,
    to: Option<we_core::geo::Xy>,
    b: &mut Budgets,
) -> Vec<Ev> {
    let gone = |e: ActorId, r: f64| match (to, pos(st, e)) {
        (Some(to), Some(q)) => to.dist(q) > r + 1e-9,
        _ => true,
    };
    let mut out = Vec::new();
    let mut who = Vec::new();
    for e in enemies(st, leaver) {
        if !able(cx, st, e) || out_of_it(st, e) || st.has_status(e, FightStatus::Panic) {
            continue;
        }
        // Who has no quarrel with him, or would not strike him to his face, does not strike him in the back.
        if !cx.ctx.bonds.foe(st, e, leaver) || spares(cx, st, e, leaver) {
            continue;
        }
        let Some(d) = dist(cx, st, e, leaver).value() else {
            continue;
        };
        match melee_reach(cx, st, e) {
            Known::Value(r) if d <= r + 1e-9 && gone(e, r) => who.push(e),
            Known::Value(_) => {}
            Known::Gap(g) => out.push(gap_ev(cx, &g, Some(e))),
        }
    }
    let mut cur = st.clone();
    for e in order(cx, st, who, "free_strike") {
        let ok = match budget(cx, st, b, e) {
            // A blow takes the arm: the moment has time for one, chosen or free. Who stood on his guard has kept it
            // for this (`defense::hold`).
            Known::Value(t) => {
                cx.p.spend(t, TurnSpend::Action, 1.0)
                    || (st.has_status(e, FightStatus::Holding)
                        && cx.p.spend(t, TurnSpend::Reaction, 1.0))
            }
            Known::Gap(g) => {
                out.push(gap_ev(cx, &g, Some(e)));
                false
            }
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
fn prey_kind(st: &FightState, prey: ActorId) -> Option<DietItem> {
    let info = st.info.get(&prey);
    match info.map(|i| i.kind) {
        Some(CombatantKind::Beast) => info.and_then(|i| i.species).map(DietItem::Species),
        _ => Some(DietItem::Sapient),
    }
}

/// Hungry, both able, prey in the diet, prey noticed (s10 5.11; hunger and diet are FighterInfo's).
pub fn wants_to_attack(cx: &Cx, st: &FightState, beast: ActorId, prey: ActorId) -> Known<bool> {
    let Some(info) = st.info.get(&beast) else {
        return Known::Value(false);
    };
    if !hunting(st, beast) || !able(cx, st, beast) || !able(cx, st, prey) {
        return Known::Value(false);
    }
    if !prey_kind(st, prey).is_some_and(|k| info.eats.contains(&k)) {
        return Known::Value(false);
    }
    able_notices(cx, st, beast, prey, false, None)
}

/// Nearest wanting prey of another side (ties by dice).
pub fn choose_prey(cx: &Cx, st: &FightState, beast: ActorId) -> Option<ActorId> {
    let mut rows: Vec<(f64, u32, ActorId)> = st
        .bodies
        .keys()
        .copied()
        .filter(|x| *x != beast && side(st, *x) != side(st, beast))
        .filter(|x| wants_to_attack(cx, st, beast, *x).value().unwrap_or(false))
        .filter_map(|x| {
            dist(cx, st, beast, x)
                .value()
                .map(|d| (d, cx.d100(("prey", cx.m, beast, x)), x))
        })
        .collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    rows.first().map(|r| r.2)
}

/// A beast attack: event, closing in up to its run budget if beyond reach, then a strike if in reach.
pub fn beast_attack(
    cx: &Cx,
    st: &FightState,
    beast: ActorId,
    prey: ActorId,
    b: &mut Budgets,
) -> Vec<Ev> {
    let m = cx.m;
    let mut out = vec![Ev::new(Code::BeastAttack, m)
        .actor(beast)
        .on(prey)
        .sound(Some(Sound::Growl))];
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
            out.push(gap_ev(
                cx,
                &Gap::new("fight.position").about(beast),
                Some(beast),
            ));
            return out;
        };
        let go = limit.min(d - r);
        let point = toward(pb, pp, go);
        crate::turns::spend_move(cx, st, b, beast, go);
        let e = Ev::new(Code::Step, m)
            .actor(beast)
            .on(prey)
            .sound(Some(Sound::Steps))
            .data(json!({"moved_m": go}))
            .op(Op::Pos(beast, point));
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
    use crate::grapple::release_far;
    use crate::kernel::KernelPorts;
    use crate::movement::{escaped, retreat};
    use crate::stub::{fight_state, StubPorts};
    use we_contracts::keys::{SideId, WeaponKey, WoundId};
    use we_core::geo::Xy;
    use we_core::id::{PersonId, WorldSeed};
    use we_core::rng::Stream;

    fn p(n: u64) -> ActorId {
        ActorId::Person(PersonId(n))
    }

    /// Fighter 2 at the origin facing north (+y), fighter 1 of another side 'y' metres north of it, in
    /// daylight where a blow is loud.
    fn state(y: f64) -> FightState {
        let mut st = fight_state(&[
            (p(1), Xy::new(0.0, y), SideId(1)),
            (p(2), Xy::new(0.0, 0.0), SideId(2)),
        ]);
        st.env.blow_db = Some(80.0);
        st
    }

    /// Put a weapon of this key in the first hand.
    fn arm(st: &mut FightState, n: u64, key: &str) {
        let item = FightItem {
            kind: FightItemKind::Weapon,
            weapon: Some(WeaponKey::new(key).unwrap()),
            mass_kg: 1.0,
            width_m: None,
            pos: None,
            wet_mass_kg: None,
            consumed: false,
            sharp: false,
            edge: 1.0,
        };
        st.items.insert(ItemId(n), item);
        st.gear.insert(
            p(n),
            Gear {
                hands: vec![Some(ItemId(n)), None],
                worn: vec![],
                carried: vec![],
            },
        );
    }

    /// Whether fighter 2 is aware of the one strike of fighter 1.
    fn aware(cx: &Cx, st: &FightState) -> bool {
        // each call is a world of its own: the ledger refuses another strike under the same key
        let k = KernelPorts::new();
        let cx = Cx {
            p: &k,
            ctx: cx.ctx,
            m: cx.m,
        };
        let out = strike(&cx, st, p(1), p(2), &mut Budgets::new(), false);
        let told: Vec<_> = out
            .iter()
            .filter_map(|e| e.event.data.get().get("aware").and_then(|v| v.as_bool()))
            .collect();
        assert_eq!(told.len(), 1, "one strike");
        told[0]
    }

    #[test]
    fn a_hold_gives_a_silent_rear_attacker_away() {
        let k = KernelPorts::new();
        let ctx = FightCtx::new(Stream::root(WorldSeed(7)), 3.0);
        let cx = Cx {
            p: &k,
            ctx: &ctx,
            m: 0,
        };
        let aware = |hold: Option<(ActorId, ActorId, GrabWhat)>| {
            let mut st = state(-0.5);
            st.env.blow_db = None;
            if let Some((h, target, what)) = hold {
                st.grabbed.insert(
                    h,
                    Grab {
                        target,
                        what,
                        item: None,
                    },
                );
            }
            aware(&cx, &st)
        };
        assert!(!aware(None), "behind the back, silent, not touching");
        assert!(
            aware(Some((p(1), p(2), GrabWhat::Body))),
            "held by the attacker"
        );
        assert!(
            aware(Some((p(2), p(1), GrabWhat::Body))),
            "holding the attacker"
        );
        assert!(
            !aware(Some((p(1), p(2), GrabWhat::Item))),
            "a grip on a thing is no touch of the body"
        );
    }

    #[test]
    fn a_fainted_body_notices_nobody_not_even_its_holder() {
        let k = KernelPorts::new();
        let ctx = FightCtx::new(Stream::root(WorldSeed(7)), 3.0);
        let cx = Cx {
            p: &k,
            ctx: &ctx,
            m: 0,
        };
        let mut st = state(0.5);
        st.grabbed.insert(
            p(1),
            Grab {
                target: p(2),
                what: GrabWhat::Body,
                item: None,
            },
        );
        assert!(aware(&cx, &st), "awake, held and struck from the front");
        st.status
            .entry(p(2))
            .or_default()
            .insert(FightStatus::Fainted);
        assert!(!aware(&cx, &st));
    }

    #[test]
    fn a_holder_who_walks_out_of_the_hold_unseen_is_gone_in_the_same_moment() {
        let k = KernelPorts::new();
        let ctx = FightCtx::new(Stream::root(WorldSeed(7)), 3.0);
        let cx = Cx {
            p: &k,
            ctx: &ctx,
            m: 0,
        };
        let mut st = state(-0.5);
        st.grabbed.insert(
            p(1),
            Grab {
                target: p(2),
                what: GrabWhat::Body,
                item: None,
            },
        );
        // the held one has no reaction left for a free strike
        st.turns.insert(
            p(2),
            TurnBudget {
                action: 0,
                reaction: 0,
                move_m: 0.0,
            },
        );
        assert_eq!(
            escaped(&cx, &st, p(1), &[], 1.0).value(),
            Some(false),
            "within the hold it is touched"
        );
        assert!(release_far(&cx, &st).is_empty());

        let evs = retreat(&cx, &st, p(1), p(2), &mut Budgets::new(), &[]);
        assert_eq!(
            evs.iter().map(|e| e.code().unwrap()).collect::<Vec<_>>(),
            vec![Code::Retreat, Code::Fled]
        );
        // the end of the same moment drops the hold for the same reason
        for e in &evs {
            apply(&mut st, &e.ops, &k);
        }
        assert_eq!(
            release_far(&cx, &st)
                .iter()
                .map(|e| e.code().unwrap())
                .collect::<Vec<_>>(),
            vec![Code::Released]
        );
    }

    #[test]
    fn a_shot_from_behind_does_not_sound_like_a_melee_blow() {
        let k = KernelPorts::new();
        let ctx = FightCtx::new(Stream::root(WorldSeed(7)), 3.0);
        let cx = Cx {
            p: &k,
            ctx: &ctx,
            m: 0,
        };
        // at 60 m the level of a melee blow would still be over the background ...
        let mut far = state(-60.0);
        arm(&mut far, 1, "longbow_arrow");
        assert_eq!(
            noticed(&cx, &far, p(2), p(1), true, far.env.blow_db).value(),
            Some(true)
        );
        // ... but the arrow is no such blow, from there or from right behind
        assert!(!aware(&cx, &far));
        let mut near = state(-2.0);
        arm(&mut near, 1, "longbow_arrow");
        assert!(!aware(&cx, &near));
        assert!(
            aware(&cx, &state(-0.5)),
            "the fist from right behind is heard"
        );
        // Within the arm's reach nobody draws a bow: he strikes, and that is a blow (`wielded_at`).
        let mut touching = state(-0.5);
        arm(&mut touching, 1, "longbow_arrow");
        assert!(aware(&cx, &touching));
    }

    #[test]
    fn an_unknown_reach_of_an_enemy_is_a_gap_at_a_free_strike() {
        let ports = StubPorts::default();
        let ctx = FightCtx::new(Stream::root(WorldSeed(7)), 3.0);
        let cx = Cx {
            p: &ports,
            ctx: &ctx,
            m: 0,
        };
        // the enemies 2 and 3 stand half a metre from the leaver 1
        let mut st = fight_state(&[
            (p(1), Xy::new(0.0, 0.0), SideId(1)),
            (p(2), Xy::new(0.0, 0.5), SideId(2)),
            (p(3), Xy::new(0.5, 0.0), SideId(2)),
        ]);
        let told = |st: &FightState, code: Code| -> Vec<ActorId> {
            free_strikes_on_way(&cx, st, p(1), None, &mut Budgets::new())
                .iter()
                .filter(|e| e.code() == Some(code))
                .filter_map(|e| e.event.actor)
                .collect()
        };
        assert_eq!(told(&st, Code::Gap), vec![]);
        assert_eq!(told(&st, Code::FreeStrike).len(), 2);
        arm(&mut st, 2, "no_such_weapon");
        assert_eq!(
            told(&st, Code::Gap),
            vec![p(2)],
            "nobody knows whether it reaches the leaver"
        );
        assert_eq!(told(&st, Code::FreeStrike), vec![p(3)]);
    }

    #[test]
    fn an_unknown_turn_budget_of_an_enemy_is_a_gap_at_a_free_strike() {
        let k = KernelPorts::new();
        let ctx = FightCtx::new(Stream::root(WorldSeed(7)), 3.0);
        let cx = Cx {
            p: &k,
            ctx: &ctx,
            m: 0,
        };
        let codes = |st: &FightState| -> Vec<(Code, ActorId)> {
            free_strikes_on_way(&cx, st, p(2), None, &mut Budgets::new())
                .iter()
                .filter_map(|e| Some((e.code()?, e.event.actor?)))
                .collect()
        };
        let mut st = state(0.5);
        assert!(!codes(&st).iter().any(|(c, _)| *c == Code::Gap));
        // a reaction already spent is known: no strike and no gap
        st.turns.insert(
            p(1),
            TurnBudget {
                action: 0,
                reaction: 0,
                move_m: 0.0,
            },
        );
        assert_eq!(codes(&st), vec![]);
        // the kernel refuses a body without mass, so nobody knows whether a reaction is left
        st.turns.clear();
        st.bodies.get_mut(&p(1)).unwrap().mass_kg = f64::NAN;
        assert!(k.start_turn(&st.bodies[&p(1)], 3.0).value().is_none());
        assert_eq!(codes(&st), vec![(Code::Gap, p(1))]);
    }

    /// A free strike of fighter 1 at fighter 2 in the moment 'm' of the fight 'ctx'; 'st' takes its ops.
    fn blow(ports: &dyn FightPorts, ctx: &FightCtx, m: u32, st: &mut FightState) -> Vec<Ev> {
        let evs = strike(
            &Cx { p: ports, ctx, m },
            st,
            p(1),
            p(2),
            &mut Budgets::new(),
            true,
        );
        for e in &evs {
            apply(st, &e.ops, ports);
        }
        evs
    }

    /// The wounds that go on the sheets.
    fn wounds(evs: &[Ev]) -> Vec<(ActorId, WoundId)> {
        let wound = |o: &Op| match o {
            Op::Wound(a, w) => Some((*a, w.id)),
            _ => None,
        };
        evs.iter().flat_map(|e| &e.ops).filter_map(wound).collect()
    }

    /// The fighters of the events with this code.
    fn told(evs: &[Ev], code: Code) -> Vec<ActorId> {
        evs.iter()
            .filter(|e| e.code() == Some(code))
            .filter_map(|e| e.event.actor)
            .collect()
    }

    /// Whether the events tell the gap of this refused wound.
    fn refused(evs: &[Ev], who: ActorId, id: WoundId) -> bool {
        let data = json!({"what": "fight.wound_id", "about": format!("{who} {id}")});
        evs.iter().any(|e| {
            e.code() == Some(Code::Gap) && e.event.actor == Some(who) && *e.event.data.get() == data
        })
    }

    /// Two fights of the same people under one key: the second repeats the wound ids of the first, and a wound
    /// that the sheet cannot take is told, not lost.
    #[test]
    fn a_wound_under_an_id_the_sheet_already_holds_is_a_gap() {
        let used = FightCtx::new(Stream::root(WorldSeed(7)), 3.0);

        // the wound of the struck one (the stub always hits one who does not defend himself)
        let stub = StubPorts::default();
        let mut st = state(-0.5);
        let first = blow(&stub, &used, 0, &mut st);
        let new = wounds(&first);
        assert_eq!(new.iter().map(|x| x.0).collect::<Vec<_>>(), vec![p(2)]);
        assert_eq!(
            (told(&first, Code::Wound), told(&first, Code::Gap)),
            (vec![p(2)], vec![])
        );
        let again = blow(&stub, &used, 0, &mut st);
        assert_eq!(
            told(&again, Code::FreeStrike),
            vec![p(1)],
            "the blow still lands"
        );
        assert_eq!(
            (
                wounds(&again),
                told(&again, Code::Wound),
                told(&again, Code::Gap)
            ),
            (vec![], vec![], vec![p(2)])
        );
        assert!(refused(&again, p(2), new[0].1));
        // under a key of its own the second fight wounds him again
        let other = blow(
            &stub,
            &FightCtx::new(Stream::root(WorldSeed(8)), 3.0),
            0,
            &mut st,
        );
        assert_eq!((wounds(&other).len(), told(&other, Code::Gap)), (1, vec![]));
        assert_eq!(st.bodies[&p(2)].wounds.len(), 2);

        // the striker's own wound: a bare fist on mail
        let mut seen = 0;
        for m in 0..200 {
            let mut st = state(-0.5);
            st.gear.get_mut(&p(2)).unwrap().worn = vec![WeaponKey::new("mail").unwrap()];
            let first = blow(&KernelPorts::new(), &used, m, &mut st);
            assert_eq!(told(&first, Code::Gap), vec![], "moment {m}");
            let Some((_, hand)) = wounds(&first).into_iter().find(|(a, _)| *a == p(1)) else {
                continue;
            };
            // each fight has ports of its own, so their ledger does not refuse the repeated blow
            let again = blow(&KernelPorts::new(), &used, m, &mut st);
            assert!(
                !told(&again, Code::Wound).contains(&p(1)),
                "moment {m}: the hand has no second wound to tell"
            );
            seen += usize::from(refused(&again, p(1), hand));
        }
        assert!(seen > 0, "no blow hurt the hand in both fights");
    }

    #[test]
    fn the_blow_level_does_not_give_a_leaver_away() {
        let k = KernelPorts::new();
        let ctx = FightCtx::new(Stream::root(WorldSeed(7)), 3.0);
        let cx = Cx {
            p: &k,
            ctx: &ctx,
            m: 0,
        };
        let behind = state(-5.0);
        // the same signal with the blow's sound would be heard at that distance ...
        assert_eq!(
            noticed(&cx, &behind, p(2), p(1), true, behind.env.blow_db).value(),
            Some(true)
        );
        // ... but leaving is not a blow: out of sight, the leaver is gone
        assert_eq!(escaped(&cx, &behind, p(1), &[], 1.0).value(), Some(true));
        // in plain sight it is not
        assert_eq!(
            escaped(&cx, &state(5.0), p(1), &[], 1.0).value(),
            Some(false)
        );
    }
}
