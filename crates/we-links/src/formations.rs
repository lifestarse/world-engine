//! Formations of a scene fight (w2 3.7): every real side forms up when the fight opens, ranks are
//! kept (holes filled from behind, the filler walks) before the inputs of each moment, and the
//! threats of the geometry (outnumbered, flank, rear) become morale events of the next fear check.

use crate::ids::LinkId;
use crate::scene::{Scene, SceneActor, SceneEvent, SceneEventKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::arena::{Arena, Pos, Rect};
use we_contracts::keys::SideId;
use we_contracts::scales::{ItemKind, ItemState};
use we_core::geo::Xy;
use we_core::id::ActorId;
use we_core::units::Compass;
use we_mind::mind::morale::MoraleEventKind;
use we_space::arena::{Heights, MoveGoal};
use we_space::formation::{self as sf, Formation, ThreatEvent, WeaponGeom};

/// Formation store of the scene (part of the space state).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct FormState {
    /// Formations by side (sides of two or more people; a lone fighter and a beast form nothing).
    #[serde(with = "we_contracts::validate::pairs")]
    pub forms: BTreeMap<SideId, Formation>,
    /// Built for the fight of this scene (once per fight).
    pub built: bool,
    /// Events of the upkeep, emitted first in resolve.
    pub pending: Vec<SceneEvent>,
    /// Morale events of the geometry for the coming fear check.
    #[serde(with = "we_contracts::validate::pairs")]
    pub threats: BTreeMap<ActorId, Vec<MoraleEventKind>>,
    /// \[NEW\] Fillers on the way to their new slot (no teleport): walked at the walking speed.
    #[serde(with = "we_contracts::validate::pairs")]
    pub goals: BTreeMap<ActorId, (f64, f64)>,
}

/// The scene as a we-space arena: the square 0..side, everybody with a position.
pub fn arena_of(s: &Scene) -> Arena {
    let side = s.side_m.max(0.0);
    Arena {
        place: s.place,
        bounds: Rect {
            x0: 0.0,
            y0: 0.0,
            x1: side,
            y1: side,
        },
        origin: Xy::new(0.0, 0.0),
        actors: s
            .actors
            .values()
            .filter_map(|a| {
                a.pos.map(|p| {
                    (
                        a.id,
                        Pos {
                            x: p.x,
                            y: p.y,
                            facing: a.facing,
                            posture: a.posture.arena(false),
                            place: None,
                        },
                    )
                })
            })
            .collect(),
        items: vec![],
        obstacles: s.space.obstacles.clone(),
        zones: s.space.water.clone(),
        exits: exits_of(s),
    }
}

/// Id of the scene door as an arena exit.
pub const DOOR_EXIT: we_contracts::keys::ExitId = we_contracts::keys::ExitId(1);

/// Exits of the scene arena (w2 3.7 chase): the scene door (open or shut as the scene says, to the
/// place behind it when known), then the host's extra exits (an extra exit that reuses the door id
/// is dropped so the ids stay unique).
pub fn exits_of(s: &Scene) -> Vec<we_contracts::arena::Exit> {
    let mut out = Vec::new();
    if let Some(d) = s.door_xy.filter(|d| d.x.is_finite() && d.y.is_finite()) {
        out.push(we_contracts::arena::Exit {
            id: DOOR_EXIT,
            x: d.x,
            y: d.y,
            to_place: s.space.door_to,
            open: s.door_open,
            kind: we_contracts::scales::LinkKind::Door,
        });
    }
    for e in &s.space.exits {
        if e.x.is_finite()
            && e.y.is_finite()
            && !out.iter().any(|x: &we_contracts::arena::Exit| x.id == e.id)
        {
            out.push(e.clone());
        }
    }
    out
}

/// Heights of the cast.
pub fn heights(s: &Scene) -> Heights {
    s.actors.values().map(|a| (a.id, a.height_m())).collect()
}

/// Weapon geometry of each person: the weapon in the hand (the item's key, else its spec, looked
/// up in the weapon catalogue), else the fist; a held shield widens the frontage by its length when
/// the item gives one. Natural weapons of a beast are not formation weapons.
pub fn weapons(s: &Scene) -> BTreeMap<ActorId, WeaponGeom> {
    let catalog = we_checks::combat::Catalog::standard();
    let mut out = BTreeMap::new();
    for a in s.actors.values().filter(|a| a.beast.is_none()) {
        let mut geom: Option<WeaponGeom> = None;
        let mut extra = 0.0;
        for i in a.hands.iter().flatten() {
            // what is broken reaches nowhere and covers nobody, as in the fight
            let Some(it) = s.items.get(i).filter(|it| it.state != ItemState::Broken) else {
                continue;
            };
            if it.kind == ItemKind::Shield {
                extra += it
                    .length_m
                    .filter(|l| l.is_finite() && *l > 0.0)
                    .unwrap_or(0.0);
            }
            let key = it
                .weapon
                .as_ref()
                .map(|k| k.as_str().to_string())
                .or_else(|| {
                    (it.kind == ItemKind::Weapon)
                        .then(|| we_checks::combat::weapon_row(&it.spec).to_string())
                });
            if geom.is_none() {
                geom = key.and_then(|k| catalog.weapon(&k).ok().map(WeaponGeom::of));
            }
        }
        let mut g = match geom.or_else(|| catalog.weapon("fist").ok().map(WeaponGeom::of)) {
            Some(g) => g,
            None => continue,
        };
        g.extra_m = extra;
        out.insert(a.id, g);
    }
    out
}

/// Sides of the people who can stand in a rank (alive, on the arena, not a beast).
fn sides(s: &Scene) -> BTreeMap<ActorId, SideId> {
    s.actors
        .values()
        .filter(|a| a.alive && a.pos.is_some() && a.beast.is_none())
        .filter_map(|a| a.side.map(|x| (a.id, x)))
        .filter(|(_, sd)| !s.space.solo_sides.contains(sd))
        .collect()
}

/// Clearance kept from an obstacle corner on a detour, m, beyond the body radius // [unverified]
pub const DETOUR_MARGIN_M: f64 = 0.1;

/// \[NEW\] Next waypoint of a walk from p to goal around the arena's obstacles: the goal when the
/// line is clear; else the obstacle corner (pushed out by the body radius and a margin) with a clear
/// line from p that makes the shortest p -> corner -> goal path, preferring corners that also see
/// the goal; the goal itself when no corner is reachable (the walker then stops at the obstacle).
pub fn waypoint(s: &Scene, p: Xy, goal: Xy, r: f64) -> Xy {
    if s.space.obstacles.is_empty() {
        return goal;
    }
    let arena = arena_of(s);
    let h = heights(s);
    let clear = |a: Xy, b: Xy| we_space::arena::line_clear(&arena, a, b, false, &[], &h);
    if clear(p, goal) {
        return goal;
    }
    let m = r + DETOUR_MARGIN_M;
    let mut best: Option<(bool, f64, Xy)> = None;
    for o in &s.space.obstacles {
        let (x0, x1) = (o.x0.min(o.x1) - m, o.x0.max(o.x1) + m);
        let (y0, y1) = (o.y0.min(o.y1) - m, o.y0.max(o.y1) + m);
        for c in [
            Xy::new(x0, y0),
            Xy::new(x1, y0),
            Xy::new(x1, y1),
            Xy::new(x0, y1),
        ] {
            let c = crate::geom::clamp_arena(c, s.side_m);
            if c.dist(p) < 1e-9 || !clear(p, c) {
                continue;
            }
            let sees_goal = clear(c, goal);
            let len = p.dist(c) + c.dist(goal);
            let better = match best {
                None => true,
                Some((bs, bl, bc)) => {
                    (sees_goal && !bs)
                        || (sees_goal == bs
                            && (len < bl || (len == bl && (c.x, c.y) < (bc.x, bc.y))))
                }
            };
            if better {
                best = Some((sees_goal, len, c));
            }
        }
    }
    best.map_or(goal, |(_, _, c)| c)
}

fn mirror_to_fight(s: &mut Scene) {
    let forms: Vec<(SideId, Vec<Vec<ActorId>>, f64)> = s
        .space
        .form
        .forms
        .iter()
        .map(|(k, f)| {
            (
                *k,
                f.ranks
                    .iter()
                    .map(|r| r.iter().flatten().copied().collect::<Vec<_>>())
                    .filter(|r: &Vec<ActorId>| !r.is_empty())
                    .collect(),
                f.facing,
            )
        })
        .collect();
    if let Some(fight) = s.fight.as_mut() {
        fight.formations.clear();
        for (side, ranks, facing) in forms {
            if !ranks.is_empty() {
                fight.formations.insert(
                    side,
                    we_contracts::fight::Formation {
                        ranks,
                        facing: Compass::new(facing),
                    },
                );
            }
        }
    }
}

/// Forms up the sides of the fight (w2 3.7 scene_start): we-space builds a formation for every side
/// of two or more facing the enemy, the members take their slots, the positions go to the fight and
/// the ranks to the fight state. Once per fight; false when there is no fight or it was done.
pub fn build(s: &mut Scene) -> bool {
    if s.fight.is_none() || s.space.form.built {
        return false;
    }
    s.space.form.built = true;
    let arena = arena_of(s);
    let forms = sf::form_sides(&arena, &sides(s), &heights(s), &weapons(s));
    let mut moved = Vec::new();
    for f in forms.values() {
        for (id, slot) in &f.slots {
            if let Some(a) = s.actors.get_mut(id) {
                a.pos = Some(Xy::new(slot.x, slot.y));
                a.facing = Compass::new(f.facing);
                moved.push(*id);
            }
        }
    }
    s.space.form.forms = forms;
    crate::space::push_fight_positions(s, &moved);
    if let Some(fight) = s.fight.as_mut() {
        for id in &moved {
            if let Some(a) = s.actors.get(id) {
                fight.arena.facing.insert(*id, a.facing);
            }
        }
    }
    mirror_to_fight(s);
    true
}

/// Who is out of the rank now (w2 3.7 before_inputs): off the arena, dead or senseless, lying, fled
/// in the last moment, or forced to flee by the fight.
pub fn out_of_rank(s: &Scene, a: ActorId) -> bool {
    let Some(x) = s.actors.get(&a) else {
        return true;
    };
    if x.pos.is_none() || !x.alive || x.unconscious || x.lying() || s.space.fled.contains(&a) {
        return true;
    }
    s.fight
        .as_ref()
        .and_then(|f| f.forced.get(&a))
        .is_some_and(|m| m.verb.as_str() == "flee")
}

/// Known not to walk: a speed of 0 (a leg that carries nobody, a tourniquet on a leg, water he cannot
/// swim). An unknown speed is not that: he is sent, and `walk` reports the missing figure.
fn cannot_walk(x: &SceneActor) -> bool {
    x.walk_ms.is_some_and(|v| v.is_finite() && v <= 0.0)
}

/// Upkeep before the inputs (w2 3.7): members out of rank leave (RankLeft), so does a filler who can
/// no longer walk to the slot he was sent to; every front gap is taken by the nearest capable member
/// from behind (GapFilled) who walks there, so nobody who cannot walk is sent; then the threats of the
/// geometry are turned into morale events per person.
pub fn upkeep(s: &mut Scene) {
    if s.fight.is_none() {
        return;
    }
    build(s);
    let h = heights(s);
    let mut forms = std::mem::take(&mut s.space.form.forms);
    let arena = arena_of(s);
    let mut events = Vec::new();
    for (side, f) in forms.iter_mut() {
        let stuck = |a: ActorId| {
            s.space.form.goals.contains_key(&a) && s.actors.get(&a).is_some_and(cannot_walk)
        };
        let out: Vec<ActorId> = f
            .slots
            .keys()
            .copied()
            .filter(|a| out_of_rank(s, *a) || stuck(*a))
            .collect();
        let capable = |a: ActorId| {
            !out_of_rank(s, a)
                && s.actors
                    .get(&a)
                    .is_some_and(|x| x.able() && !cannot_walk(x))
        };
        let m = sf::maintain(f, &arena, &out, &capable, &h);
        for l in &m.left {
            events.push(SceneEvent::new(
                SceneEventKind::RankLeft {
                    side: *side,
                    rank: l.rank,
                    file: l.file,
                },
                Some(l.person),
                s.moment,
            ));
        }
        for g in &m.filled {
            events.push(SceneEvent::new(
                SceneEventKind::GapFilled {
                    side: *side,
                    rank: g.rank,
                    file: g.file,
                },
                Some(g.person),
                s.moment,
            ));
        }
        for (who, goal) in m.goals {
            if let MoveGoal::To(p) = goal {
                s.space.form.goals.insert(who, (p.x, p.y));
            }
        }
    }
    forms.retain(|_, f| !f.slots.is_empty());
    s.space.form.forms = forms;
    s.space.form.pending.extend(events);
    walk(s);
    mirror_to_fight(s);
    threats(s);
}

/// \[NEW\] Fillers walk to their slots: walk speed x moment length per moment, the goal is dropped on
/// arrival, when the walker left the rank, when he cannot walk (a known speed of 0: no move), or when
/// the walking speed is unknown (a gap, no move).
fn walk(s: &mut Scene) {
    let goals: Vec<(ActorId, (f64, f64))> =
        s.space.form.goals.iter().map(|(a, g)| (*a, *g)).collect();
    let mut moved = Vec::new();
    for (a, (gx, gy)) in goals {
        let goal = Xy::new(gx, gy);
        let gone = out_of_rank(s, a);
        let Some(x) = s.actors.get_mut(&a) else {
            continue;
        };
        let (Some(p), false) = (x.pos, gone) else {
            s.space.form.goals.remove(&a);
            continue;
        };
        if cannot_walk(x) {
            s.space.form.goals.remove(&a);
            continue;
        }
        let Some(v) = x.walk_ms.filter(|v| v.is_finite()) else {
            s.space.form.goals.remove(&a);
            s.gap(LinkId::Space, "space.no_walk_speed", a);
            continue;
        };
        let r = x.r_body();
        let mut step = v * s.step_s.max(0.0);
        let mut at = p;
        // up to two legs a moment: to a detour corner, then on toward the slot
        for _ in 0..2 {
            let wp = waypoint(s, at, goal, r);
            let d = at.dist(wp);
            if d <= step || d <= 1e-9 {
                at = wp;
                step -= d;
                if wp == goal || step <= 1e-9 {
                    break;
                }
            } else {
                at = Xy::new(
                    at.x + (wp.x - at.x) * step / d,
                    at.y + (wp.y - at.y) * step / d,
                );
                break;
            }
        }
        if let Some(x) = s.actors.get_mut(&a) {
            x.pos = Some(at);
        }
        if at.dist(goal) <= 1e-9 {
            s.space.form.goals.remove(&a);
        }
        moved.push(a);
    }
    crate::space::push_fight_positions(s, &moved);
}

/// Threats of the formations (w2 3.7): outnumbered {enemies, own}, an enemy on an open flank, an
/// enemy in the rear; replaced every moment.
pub fn threats(s: &mut Scene) {
    let arena = arena_of(s);
    let w = weapons(s);
    let reaches: BTreeMap<ActorId, f64> = w.iter().map(|(a, g)| (*a, g.reach_m)).collect();
    let ev = sf::formation_threats(
        &arena,
        &s.space.form.forms,
        &sides(s),
        &reaches,
        &heights(s),
        &w,
    );
    let mut out: BTreeMap<ActorId, Vec<MoraleEventKind>> = BTreeMap::new();
    for e in ev {
        match e {
            ThreatEvent::Outnumber(o) => {
                out.entry(o.person)
                    .or_default()
                    .push(MoraleEventKind::EnemyOutnumber {
                        enemy: o.enemies.len() as u32,
                        own: o.own,
                    })
            }
            ThreatEvent::Flank(f) => out
                .entry(f.person)
                .or_default()
                .push(MoraleEventKind::EnemyFlank),
            ThreatEvent::Rear(r) => out
                .entry(r.person)
                .or_default()
                .push(MoraleEventKind::EnemyRear),
        }
    }
    s.space.form.threats = out;
}

/// The pending upkeep events (resolve step 1).
pub fn take_pending(s: &mut Scene) -> Vec<SceneEvent> {
    std::mem::take(&mut s.space.form.pending)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{add_side, give, scene};

    const SIDE: SideId = SideId(1);

    /// Two sides of six spearmen formed up in ranks in a 2 m lane; a man of the front rank of side 1
    /// has just fallen (the upkeep has not seen it yet). With the two nearest men behind his slot.
    fn front_man_falls(key: &str) -> (Scene, [ActorId; 2]) {
        let mut s = scene(key);
        s.side_m = 2.0;
        for i in 0..6u64 {
            let a = add_side(&mut s, i + 1, 0.2 + 0.3 * i as f64, 0.2, 1);
            let b = add_side(&mut s, i + 11, 0.2 + 0.3 * i as f64, 1.8, 2);
            give(&mut s, 100 + i, "spear", ItemKind::Weapon, 2.0, a);
            give(&mut s, 200 + i, "spear", ItemKind::Weapon, 2.0, b);
        }
        assert!(crate::fight::open_fight(&mut s));
        upkeep(&mut s);
        assert!(
            take_pending(&mut s).is_empty(),
            "everybody stands in his rank"
        );
        let f = &s.space.form.forms[&SIDE];
        let front = f.ranks[0].iter().flatten().copied().next().unwrap();
        let behind = f.fill_candidates(
            (0, f.slots[&front].file),
            Some(&arena_of(&s)),
            &heights(&s),
            &|_| true,
        );
        let two = [behind[0], behind[1]];
        s.actors.get_mut(&front).unwrap().alive = false;
        (s, two)
    }
    fn set_walk(s: &mut Scene, a: ActorId, v: Option<f64>) {
        s.actors.get_mut(&a).unwrap().walk_ms = v;
    }
    /// One upkeep: who left his rank besides the fallen man, who was sent into the front rank.
    fn step(s: &mut Scene) -> (Vec<ActorId>, Vec<ActorId>) {
        upkeep(s);
        let ev = take_pending(s);
        let who = |left: bool| {
            ev.iter()
                .filter(|e| {
                    if left {
                        matches!(e.kind, SceneEventKind::RankLeft { .. })
                    } else {
                        matches!(e.kind, SceneEventKind::GapFilled { .. })
                    }
                })
                .filter_map(|e| e.actor)
                .filter(|a| s.actors[a].alive)
                .collect()
        };
        (who(true), who(false))
    }

    #[test]
    fn who_cannot_walk_is_not_sent_into_a_gap() {
        let (mut s, [lame, next]) = front_man_falls("lame-filler");
        set_walk(&mut s, lame, Some(0.0));
        let (at, slot) = (s.pos(lame), s.space.form.forms[&SIDE].slots[&lame]);
        assert_eq!(
            step(&mut s),
            (vec![], vec![next]),
            "the next man fills the slot, the lame one keeps his"
        );
        let f = &s.space.form.forms[&SIDE];
        assert_eq!((f.slots[&lame], f.slots[&next].rank), (slot, 0));
        assert_eq!(s.pos(lame), at);
        assert!(
            !s.has_gap("space.no_walk_speed"),
            "a speed of 0 is known: {:?}",
            s.diag
        );
    }

    #[test]
    fn an_unknown_walking_speed_is_a_gap() {
        let (mut s, [nearest, _]) = front_man_falls("unknown-filler");
        set_walk(&mut s, nearest, None);
        let at = s.pos(nearest);
        assert_eq!(step(&mut s), (vec![], vec![nearest]));
        assert_eq!(s.pos(nearest), at, "no speed, no move");
        assert!(s.has_gap_for("space.no_walk_speed", nearest));
    }

    #[test]
    fn a_filler_lamed_on_the_way_gives_the_slot_up() {
        let (mut s, [first, next]) = front_man_falls("lamed-on-the-way");
        set_walk(&mut s, first, Some(0.001));
        assert_eq!(step(&mut s), (vec![], vec![first]));
        assert!(s.space.form.goals.contains_key(&first), "still on the way");
        set_walk(&mut s, first, Some(0.0));
        let at = s.pos(first);
        assert_eq!(step(&mut s), (vec![first], vec![next]));
        assert_eq!(s.pos(first), at);
        assert!(!s.space.form.goals.contains_key(&first));
        assert!(
            !s.has_gap("space.no_walk_speed"),
            "a speed of 0 is known: {:?}",
            s.diag
        );
    }
}
