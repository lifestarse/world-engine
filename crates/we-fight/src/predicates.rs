//! Predicates and ordering (s10 5.1): alive, able, willing, sides, weapons, hands, reach, reaction time,
//! phase order, relative side, distances and positions.

use crate::ctx::Cx;
use crate::ops::cond;
use we_contracts::actions::TargetRef;
use we_contracts::fight::*;
use we_contracts::keys::{ItemId, SideId, WeaponKey};
use we_contracts::scales::{
    CombatantKind, FightItemKind, FightStatus, Posture, RelSide, VitalStatus,
};
use we_core::gap::{Gap, Known};
use we_core::geo::Xy;
use we_core::id::ActorId;
use we_core::math;

/// The bare-hand weapon row.
pub const FIST: &str = "fist";

pub fn fist_key() -> WeaponKey {
    WeaponKey::new(FIST).expect("fist is a valid key")
}

pub fn has_cond(s: &ActorSheet, c: &str) -> bool {
    s.conditions.keys().any(|k| k.as_str() == c)
}

pub fn prone(st: &FightState, a: ActorId) -> bool {
    st.bodies.get(&a).is_some_and(|s| has_cond(s, cond::PRONE))
}

pub fn fainted(st: &FightState, a: ActorId) -> bool {
    st.has_status(a, FightStatus::Fainted)
        || st
            .bodies
            .get(&a)
            .is_some_and(|s| has_cond(s, cond::FAINTED))
}

pub fn status(st: &FightState, a: ActorId, s: FightStatus) -> bool {
    st.has_status(a, s)
}

/// Vital status through the port; a gap reads as Ok (the body is not declared dead on missing data).
/// A fighter with `FightStatus::Dead` is Dead whatever the port says: every death in the fight but a drowning
/// sets it, and a body-port or shock death shows nowhere else.
pub fn vital(cx: &Cx, st: &FightState, a: ActorId) -> Option<VitalStatus> {
    let s = st.bodies.get(&a)?;
    if st.has_status(a, FightStatus::Dead) {
        return Some(VitalStatus::Dead);
    }
    Some(cx.p.vital_status(s).value().unwrap_or(VitalStatus::Ok))
}

/// The posture the body port sees: lying when prone or unconscious, also when only the status or the vital
/// state tells of it (a faint synced from the world body sets no `prone`); else standing.
pub fn posture_of(cx: &Cx, st: &FightState, a: ActorId) -> Posture {
    let unconscious = fainted(st, a)
        || st
            .bodies
            .get(&a)
            .is_some_and(|s| has_cond(s, cond::UNCONSCIOUS))
        || vital(cx, st, a) == Some(VitalStatus::Unconscious);
    if prone(st, a) || unconscious {
        Posture::LieDown
    } else {
        Posture::Stand
    }
}

/// Sheet exists, not dead, not drowned.
pub fn alive(cx: &Cx, st: &FightState, a: ActorId) -> bool {
    matches!(vital(cx, st, a), Some(v) if v != VitalStatus::Dead)
        && !status(st, a, FightStatus::Drowned)
}

/// Sheet exists, not dead or unconscious, no unconscious flag, not Out/Drowned/fainted.
pub fn able(cx: &Cx, st: &FightState, a: ActorId) -> bool {
    let Some(v) = vital(cx, st, a) else {
        return false;
    };
    if matches!(v, VitalStatus::Dead | VitalStatus::Unconscious) {
        return false;
    }
    let s = &st.bodies[&a];
    !has_cond(s, cond::UNCONSCIOUS)
        && !has_cond(s, cond::FAINTED)
        && !status(st, a, FightStatus::Fainted)
        && !status(st, a, FightStatus::Out)
        && !status(st, a, FightStatus::Drowned)
}

/// Able and not Fled, Captive, Surrendered, Out, Drowned. Panic alone is not an exit.
pub fn willing(cx: &Cx, st: &FightState, a: ActorId) -> bool {
    able(cx, st, a)
        && ![
            FightStatus::Fled,
            FightStatus::Captive,
            FightStatus::Surrendered,
            FightStatus::Out,
            FightStatus::Drowned,
        ]
        .iter()
        .any(|s| status(st, a, *s))
}

/// Gone from the fight for chase and free-strike purposes.
pub fn out_of_it(st: &FightState, a: ActorId) -> bool {
    [
        FightStatus::Fled,
        FightStatus::Captive,
        FightStatus::Surrendered,
    ]
    .iter()
    .any(|s| status(st, a, *s))
}

pub fn side(st: &FightState, a: ActorId) -> Option<SideId> {
    st.sides.get(&a).copied()
}

/// Ids with sheets on another side, sorted.
pub fn enemies(st: &FightState, a: ActorId) -> Vec<ActorId> {
    let my = side(st, a);
    st.bodies
        .keys()
        .copied()
        .filter(|x| *x != a && side(st, *x).is_some() && side(st, *x) != my)
        .collect()
}

/// Ids with sheets on the same side (self excluded), sorted.
pub fn allies(st: &FightState, a: ActorId) -> Vec<ActorId> {
    let my = side(st, a);
    st.bodies
        .keys()
        .copied()
        .filter(|x| *x != a && my.is_some() && side(st, *x) == my)
        .collect()
}

pub fn is_beast(st: &FightState, a: ActorId) -> bool {
    st.info
        .get(&a)
        .is_some_and(|i| i.kind == CombatantKind::Beast)
}

/// A hungry beast (s10 2.8 FighterInfo.hungry): it hunts, closing on its prey before it strikes (s10 5.11).
pub fn hunting(st: &FightState, a: ActorId) -> bool {
    st.info
        .get(&a)
        .is_some_and(|i| i.kind == CombatantKind::Beast && i.hungry)
}

/// Down: not able, prone, or Under (s10 5.2 'ally_down').
pub fn down(cx: &Cx, st: &FightState, a: ActorId) -> bool {
    !able(cx, st, a) || prone(st, a) || status(st, a, FightStatus::Under)
}

/// Strongest natural weapon (max mass * speed^2, ties by key). A natural weapon without a record is a gap:
/// the beast does not quietly fight on with the others.
pub fn best_natural(cx: &Cx, st: &FightState, a: ActorId) -> Known<WeaponRecord> {
    let none = || Gap::new("fight.beast.no_natural_weapon").about(a);
    let (Some(info), Some(s)) = (st.info.get(&a), st.bodies.get(&a)) else {
        return Known::Gap(none());
    };
    let mut ws = cx.p.natural_weapons(info, s);
    if ws.is_empty() {
        for k in &info.natural_weapons {
            match cx.p.weapon(k) {
                Known::Value(w) => ws.push(w),
                Known::Gap(g) => return Known::Gap(g),
            }
        }
    }
    let best = ws.into_iter().max_by(|x, y| {
        (x.mass_kg * x.speed_m_s * x.speed_m_s)
            .total_cmp(&(y.mass_kg * y.speed_m_s * y.speed_m_s))
            .then_with(|| y.key.cmp(&x.key))
    });
    Known::from_option(best, none)
}

/// What a blow with this weapon does to a body, to compare what one could strike with.
fn harm(w: &WeaponRecord) -> f64 {
    we_checks::combat::blow_harm(
        crate::kernel::dk(w.kind),
        w.mass_kg,
        w.speed_m_s,
        w.contact_cm2,
    )
}

/// The weapon used: of the things in the hands with a weapon record the one that harms most (ties: the first hand),
/// be it made for the fight or for work; with none of them a beast has its natural weapon and a person the fist.
pub fn wielded(cx: &Cx, st: &FightState, a: ActorId) -> Known<(WeaponRecord, Option<ItemId>)> {
    let mut best: Option<(WeaponRecord, ItemId)> = None;
    if let Some(g) = st.gear.get(&a) {
        for h in g.hands.iter().flatten() {
            let Some(k) = st.items.get(h).and_then(|i| i.weapon.as_ref()) else {
                continue;
            };
            match cx.p.weapon(k) {
                Known::Value(w) => {
                    if best.as_ref().is_none_or(|(b, _)| harm(&w) > harm(b)) {
                        best = Some((w, *h));
                    }
                }
                Known::Gap(g) => return Known::Gap(g),
            }
        }
    }
    if let Some((w, i)) = best {
        return Known::Value((w, Some(i)));
    }
    if is_beast(st, a) {
        return best_natural(cx, st, a).map(|w| (w, None));
    }
    cx.p.weapon(&fist_key()).map(|w| (w, None))
}

/// \[NEW\] The weapon used at a foe `d` metres away: a missile weapon needs room to be drawn and aimed, so within the
/// arm's reach the best other thing in the hands strikes, else the fist.
pub fn wielded_at(
    cx: &Cx,
    st: &FightState,
    a: ActorId,
    d: f64,
) -> Known<(WeaponRecord, Option<ItemId>)> {
    let (w, i) = match wielded(cx, st, a) {
        Known::Value(x) => x,
        Known::Gap(g) => return Known::Gap(g),
    };
    let near = arm_reach(cx, st, a).value().is_some_and(|r| d <= r + 1e-9);
    if !w.is_ranged() || !near || is_beast(st, a) {
        return Known::Value((w, i));
    }
    let mut best: Option<(WeaponRecord, ItemId)> = None;
    for h in st
        .gear
        .get(&a)
        .into_iter()
        .flat_map(|g| g.hands.iter().flatten())
    {
        let row = st
            .items
            .get(h)
            .and_then(|x| x.weapon.as_ref())
            .and_then(|k| cx.p.weapon(k).value())
            .filter(|w| !w.is_ranged());
        if let Some(w) = row {
            if best.as_ref().is_none_or(|(b, _)| harm(&w) > harm(b)) {
                best = Some((w, *h));
            }
        }
    }
    match best {
        Some((w, h)) => Known::Value((w, Some(h))),
        None => cx.p.weapon(&fist_key()).map(|w| (w, None)),
    }
}

/// \[NEW\] What the blow of this body with this weapon does to the trunk of a body of `mass_kg`, as an injury ratio
/// (`SEVERITY_LIMITS`). The arm drives the weapon as in `we_checks::combat::strike_speed`.
pub fn harm_by(cx: &Cx, by: &ActorSheet, w: &WeaponRecord, mass_kg: f64) -> Known<f64> {
    cx.p.capacities(by).map(|c| {
        let arm = if w.is_ranged() {
            1.0
        } else {
            math::sqrt(c.strength.clamp(0.0, 1.3))
        };
        let full = we_checks::combat::blow_harm(
            crate::kernel::dk(w.kind),
            w.mass_kg,
            w.speed_m_s * arm,
            w.contact_cm2,
        );
        full / we_checks::combat::size_factor(mass_kg)
    })
}

/// \[NEW\] The harm `b` can do to `a` with what he has in his hands (`harm_by`); unknown = that of a wound that lays
/// up, so nobody is taken for harmless on missing data.
pub fn threat_of(cx: &Cx, st: &FightState, b: ActorId, a: ActorId) -> f64 {
    let (Some(sb), Some(sa)) = (st.bodies.get(&b), st.bodies.get(&a)) else {
        return 0.0;
    };
    wielded(cx, st, b)
        .value()
        .and_then(|(w, _)| harm_by(cx, sb, &w, sa.mass_kg).value())
        .unwrap_or(1.0)
}

/// \[NEW\] `b` cannot even bruise `a`: his hardest blow stays below the first grade of an injury. So it is with a small
/// child against a grown body, whatever its age is called; a child with a knife is not harmless.
pub fn harmless(cx: &Cx, st: &FightState, b: ActorId, a: ActorId) -> bool {
    threat_of(cx, st, b, a) < we_checks::combat::SEVERITY_LIMITS[0]
}

/// \[NEW\] The legs do not carry him any more: what wounds and lost blood leave of his speed is no more than a wound
/// leaves under which a leg gives way (`we_checks::combat::knocks_down`, severity 3). A sheet the checks refuse tells
/// nothing.
pub fn legs_fail(st: &FightState, a: ActorId) -> bool {
    let Some(s) = st.bodies.get(&a) else {
        return false;
    };
    if s.wounds.is_empty() && s.blood_lost_l <= 0.0 {
        return false;
    }
    let mut whole = s.clone();
    whole.wounds.clear();
    whole.blood_lost_l = 0.0;
    match (crate::kernel::actor_of(s), crate::kernel::actor_of(&whole)) {
        (Ok(now), Ok(was)) => {
            let speed = |x: &we_checks::actor::Actor| we_checks::actor::capacities(x).speed;
            speed(&now) <= we_checks::actor::WOUND_FACTOR[3] * speed(&was) + 1e-9
        }
        _ => false,
    }
}

/// \[NEW\] Whether `e` can get at `a` within one moment: what he runs in it and what he reaches with. Unknown = he can.
pub fn can_get_at(cx: &Cx, st: &FightState, e: ActorId, a: ActorId) -> bool {
    let (Some(d), Some(s)) = (dist(cx, st, e, a).value(), st.bodies.get(&e)) else {
        return true;
    };
    let run =
        cx.p.move_speed_m_s(s, we_contracts::scales::MoveMode::Run)
            .value();
    let arm = wielded(cx, st, e)
        .value()
        .map(|(w, _)| w.range_m.unwrap_or(w.reach_m));
    match (run, arm) {
        (Some(v), Some(r)) => d <= v.max(0.0) * cx.ctx.step_s + r + 1e-9,
        _ => true,
    }
}

/// \[NEW\] `e` threatens `a` now: a foe who is awake, in the fight, not in panic himself, and can get at him.
pub fn menaces(cx: &Cx, st: &FightState, e: ActorId, a: ActorId) -> bool {
    e != a
        && cx.ctx.bonds.foe(st, a, e)
        && able(cx, st, e)
        && !out_of_it(st, e)
        && !st.has_status(e, FightStatus::Panic)
        && can_get_at(cx, st, e, a)
}

/// \[NEW\] Somebody threatens him now.
pub fn menaced(cx: &Cx, st: &FightState, a: ActorId) -> bool {
    st.bodies.keys().any(|e| menaces(cx, st, *e, a))
}

/// \[NEW\] `a` will not strike `e`: he is closer to him than the blow threatened is heavy, or the other cannot harm him
/// while he could harm the other.
pub fn spares(cx: &Cx, st: &FightState, a: ActorId, e: ActorId) -> bool {
    if is_beast(st, a) || is_beast(st, e) {
        return false;
    }
    let near = cx.ctx.bonds.closeness(a, e);
    (near > 0.0 && near > threat_of(cx, st, e, a))
        || (harmless(cx, st, e, a) && !harmless(cx, st, a, e))
}

/// Free hand slots; no gear record: 2 for a person, 0 for a beast.
pub fn free_hands(st: &FightState, a: ActorId) -> usize {
    match st.gear.get(&a) {
        Some(g) => g.free_hands(),
        None if is_beast(st, a) => 0,
        None => 2,
    }
}

/// Hands holding an item of a kind.
pub fn hands_with(st: &FightState, a: ActorId, kind: FightItemKind) -> usize {
    st.gear.get(&a).map_or(0, |g| {
        g.hands
            .iter()
            .flatten()
            .filter(|i| st.items.get(i).is_some_and(|x| x.kind == kind))
            .count()
    })
}

/// First item of a kind in hands, then carried.
pub fn item_of_kind(st: &FightState, a: ActorId, kind: FightItemKind) -> Option<ItemId> {
    let g = st.gear.get(&a)?;
    g.hands
        .iter()
        .flatten()
        .chain(g.carried.iter())
        .copied()
        .find(|i| st.items.get(i).is_some_and(|x| x.kind == kind))
}

/// Weapon reach.
pub fn reach(cx: &Cx, st: &FightState, a: ActorId) -> Known<f64> {
    wielded(cx, st, a).map(|(w, _)| w.reach_m)
}

/// \[NEW\] The wielded weapon is a missile weapon (WeaponRecord.range_m).
pub fn wields_ranged(cx: &Cx, st: &FightState, a: ActorId) -> bool {
    wielded(cx, st, a)
        .value()
        .is_some_and(|(w, _)| w.is_ranged())
}

/// \[NEW\] Engagement reach: weapon reach, or arm reach for a missile weapon (a bow does not threaten
/// the space around its holder).
pub fn melee_reach(cx: &Cx, st: &FightState, a: ActorId) -> Known<f64> {
    if wields_ranged(cx, st, a) {
        return arm_reach(cx, st, a);
    }
    reach(cx, st, a)
}

/// Arm reach: fist reach (beast: natural weapon reach).
pub fn arm_reach(cx: &Cx, st: &FightState, a: ActorId) -> Known<f64> {
    if is_beast(st, a) {
        return best_natural(cx, st, a).map(|w| w.reach_m);
    }
    cx.p.weapon(&fist_key()).map(|w| w.reach_m)
}

/// The same body healthy: wounds, conditions, blood loss and body state removed (s10 5.1 'healthy sheet').
pub fn healthy_sheet(s: &ActorSheet) -> ActorSheet {
    let mut h = s.clone();
    h.wounds.clear();
    h.conditions.clear();
    h.blood_lost_l = 0.0;
    h.state = None;
    h
}

/// reaction_ms = base * cap_reaction(healthy sheet) / max(cap_reaction(now), 1e-9) (s10 5.1); unknown =
/// infinity. A body is ranked by how impaired it is against its own healthy baseline.
pub fn reaction_ms(cx: &Cx, st: &FightState, a: ActorId) -> f64 {
    let Some(s) = st.bodies.get(&a) else {
        return f64::INFINITY;
    };
    match (
        cx.p.capacities(&healthy_sheet(s)).value(),
        cx.p.capacities(s).value(),
    ) {
        (Some(h), Some(c)) => cx.ctx.params.base_reaction_ms * h.reaction / c.reaction.max(1e-9),
        _ => f64::INFINITY,
    }
}

/// Phase order: (reaction_ms ascending, d100 roll ("fight","order",tag,m,who), id). Never input order.
pub fn order(
    cx: &Cx,
    st: &FightState,
    ids: impl IntoIterator<Item = ActorId>,
    tag: &str,
) -> Vec<ActorId> {
    let mut set: Vec<ActorId> = ids.into_iter().collect();
    set.sort();
    set.dedup();
    let mut rows: Vec<(f64, u32, ActorId)> = set
        .into_iter()
        .map(|w| (reaction_ms(cx, st, w), cx.d100(("order", tag, cx.m, w)), w))
        .collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    rows.into_iter().map(|r| r.2).collect()
}

/// Relative side of 'other' as seen by 'observer'; flanks fold to flank.
pub fn rel_side(cx: &Cx, st: &FightState, observer: ActorId, other: ActorId) -> Known<RelSide> {
    Known::from_option(
        cx.p.rel_angle(&st.arena, observer, other).map(|r| r.side()),
        || Gap::new("fight.rel_angle").about(observer),
    )
}

pub fn pos(st: &FightState, a: ActorId) -> Option<Xy> {
    st.arena.pos.get(&a).copied()
}

/// Where a target is: actor position, place centre, item position (or its holder's).
pub fn target_pos(st: &FightState, t: &TargetRef) -> Option<Xy> {
    match t {
        TargetRef::Actor(a) | TargetRef::Part(a, _) => pos(st, *a),
        TargetRef::Zone(z) => st.arena.places.get(z).map(|p| p.pos),
        TargetRef::Item(i) => st
            .items
            .get(i)
            .and_then(|x| x.pos)
            .or_else(|| holder_of(st, *i).and_then(|h| pos(st, h))),
        _ => None,
    }
}

/// Who holds an item in hand.
pub fn holder_of(st: &FightState, i: ItemId) -> Option<ActorId> {
    st.gear
        .iter()
        .find(|(_, g)| g.hands.contains(&Some(i)))
        .map(|(a, _)| *a)
}

/// Distance between two actors: the distance port, else plain geometry, else a gap.
pub fn dist(cx: &Cx, st: &FightState, a: ActorId, b: ActorId) -> Known<f64> {
    if let Some(d) = cx.p.distance(&st.arena, a, b) {
        return Known::Value(d);
    }
    match (pos(st, a), pos(st, b)) {
        (Some(x), Some(y)) => Known::Value(x.dist(y)),
        _ => Known::Gap(Gap::new("fight.distance").about(a)),
    }
}

/// Distance from an actor to any target.
pub fn dist_to(cx: &Cx, st: &FightState, a: ActorId, t: &TargetRef) -> Known<f64> {
    if let Some(b) = t.actor() {
        return dist(cx, st, a, b);
    }
    match (pos(st, a), target_pos(st, t)) {
        (Some(x), Some(y)) => Known::Value(x.dist(y)),
        _ => Known::Gap(Gap::new("fight.distance").about(a)),
    }
}

/// Unit vector from a to b; coincident points give +x.
pub fn unit(a: Xy, b: Xy) -> (f64, f64) {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let d = math::hypot(dx, dy);
    if d <= 1e-12 {
        (1.0, 0.0)
    } else {
        (dx / d, dy / d)
    }
}

/// Point moved toward 'to' by at most 'go' metres.
pub fn toward(from: Xy, to: Xy, go: f64) -> Xy {
    let d = from.dist(to);
    if d <= go || d <= 1e-12 {
        return to;
    }
    let (ux, uy) = unit(from, to);
    Xy::new(from.x + ux * go, from.y + uy * go)
}

/// Whether someone holds 'a' (status captive/surrendered/grabbed condition, or any grab on it).
pub fn held(st: &FightState, a: ActorId) -> bool {
    status(st, a, FightStatus::Captive)
        || status(st, a, FightStatus::Surrendered)
        || status(st, a, FightStatus::Grabbed)
        || st
            .bodies
            .get(&a)
            .is_some_and(|s| has_cond(s, cond::GRABBED))
        || st.grabbed.iter().any(|(h, g)| {
            *h != a && g.target == a && g.what == we_contracts::scales::GrabWhat::Body
        })
}

/// Facing as a compass, default north.
pub fn facing(st: &FightState, a: ActorId) -> we_core::units::Compass {
    st.arena
        .facing
        .get(&a)
        .copied()
        .unwrap_or_else(|| we_core::units::Compass::new(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ctx::FightCtx;
    use crate::kernel::KernelPorts;
    use crate::stub::fight_state;
    use we_core::id::{PersonId, WorldSeed};
    use we_core::rng::Stream;

    #[test]
    fn a_natural_weapon_without_a_record_is_a_gap_and_not_skipped() {
        let mut k = KernelPorts::new();
        let mut bad = k.catalog.weapon("club").unwrap().clone();
        bad.name = "Bad Club!".to_string();
        k.catalog
            .to_mut()
            .weapons
            .insert("bad_club".to_string(), bad);
        let ctx = FightCtx::new(Stream::root(WorldSeed(7)), 3.0);
        let cx = Cx {
            p: &k,
            ctx: &ctx,
            m: 0,
        };
        let a = ActorId::Person(PersonId(1));
        let beast = |weapons: &[&str]| {
            let mut st = fight_state(&[(a, Xy::new(0.0, 0.0), SideId(1))]);
            let info = st.info.get_mut(&a).unwrap();
            info.kind = CombatantKind::Beast;
            info.natural_weapons = weapons
                .iter()
                .map(|w| WeaponKey::new(*w).unwrap())
                .collect();
            st
        };
        let armed = beast(&["club"]);
        assert_eq!(
            wielded(&cx, &armed, a).map(|(w, i)| (w.key.as_str().to_string(), i)),
            Known::Value(("club".to_string(), None))
        );
        assert!(arm_reach(&cx, &armed, a).is_known());
        let half = beast(&["club", "bad_club"]);
        let gap = Gap::new("fight.weapon_key").about("Bad Club!");
        assert_eq!(wielded(&cx, &half, a).gap(), Some(&gap));
        assert_eq!(arm_reach(&cx, &half, a), Known::Gap(gap));
        let none = Gap::new("fight.beast.no_natural_weapon").about(a);
        assert_eq!(wielded(&cx, &beast(&[]), a).gap(), Some(&none));
    }
}
