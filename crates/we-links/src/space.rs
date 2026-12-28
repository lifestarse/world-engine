//! Space in the scene (w2 3.8, link_space): crowd density and crush, the exit plan through the door,
//! chase, flight contagion, formations and backs exposed, zones held.

use crate::error::LinkResult;
use crate::geom;
use crate::ids::{ActionId, LinkId, PortFail, Target};
use crate::registry::{ActionDecl, Link, LinkWorld};
use crate::scene::{ActionResult, Intent, Moves, Scene, SceneEvent, SceneEventKind};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::keys::{SideId, ZoneId};
use we_contracts::scales::{Feel, FightStatus, Posture, SceneKind};
use we_core::geo::Xy;
use we_core::id::ActorId;
use we_space::crowd::{self, CrowdEvent};

/// Door width, m (a 0.8 m leaf, Neufert) // [unverified]
pub const DOOR_W_M: f64 = 0.8;
/// Share of a side's visible members panicking that spreads panic (flight contagion) // [unverified]
pub const CONTAGION_SHARE: f64 = 0.3;
/// Distance at which a pursuer catches, m: arm reach.
pub const CATCH_M: f64 = geom::FIST_REACH_M;
/// Zone radius, m (one arena place) // [unverified]
pub const ZONE_R_M: f64 = 3.0;
/// People per m2 from which a zone is packed (Still danger density).
pub const ZONE_PACKED: f64 = crowd::STILL_DANGER;

/// Space store of the scene.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct SpaceState {
    /// Formations of the fight (w2 3.7).
    pub form: crate::formations::FormState,
    /// Pursuer -> quarry.
    #[serde(with = "we_contracts::validate::pairs")]
    pub chases: BTreeMap<ActorId, ActorId>,
    /// Actors that left the arena by the door.
    pub exited: BTreeSet<ActorId>,
    /// Holder of each zone at the last moment.
    pub zones: BTreeMap<ZoneId, Option<SideId>>,
    /// Backs already reported exposed.
    pub exposed: BTreeSet<ActorId>,
    /// Unused door capacity carried to the next moment, persons (w2 2.8 exit_carry).
    pub exit_carry: f64,
    /// The door plan of the current moment.
    pub exit_plan: Option<ExitPlan>,
    /// Leavers held at the door this moment.
    pub held_at_exit: Vec<ActorId>,
    /// Flight seen last moment per observer: (own runners seen, visible own) -> morale
    /// 'neighbors_fleeing' of the next moment (w2 3.7 flight contagion).
    #[serde(with = "we_contracts::validate::pairs")]
    pub fleeing_seen: BTreeMap<ActorId, (u32, u32)>,
    /// Who fled last moment.
    pub fled: BTreeSet<ActorId>,
    /// Scene metres of everybody at the end (for the world fold-back).
    #[serde(with = "we_contracts::validate::pairs")]
    pub scene_xy: BTreeMap<ActorId, (f64, f64)>,
    /// Water zones of the arena (fords, streams, ponds) with their depth and crossing length; set
    /// by the host from the place (w2 3.7 chase speed in water zones). Empty = dry ground.
    #[serde(default)]
    pub water: Vec<we_contracts::arena::Zone>,
    /// Obstacles of the arena (walls, carts, trees), arena metres: they block lines of sight in the
    /// chase and fillers walk around them.
    #[serde(default)]
    pub obstacles: Vec<we_contracts::arena::Rect>,
    /// Sides that are not real sides (the Python "solo.*" sides: lone fighters, bystanders drawn
    /// in): they form no formation (w2 3.7 scene_start).
    #[serde(default)]
    pub solo_sides: BTreeSet<SideId>,
    /// Who was moved by the chase this moment (the flight step does not move them again).
    #[serde(default)]
    pub chase_moved: BTreeSet<ActorId>,
    /// Exits of the arena besides the scene door (gates, gaps in a hedge, a ford's far bank), arena
    /// metres; set by the host from the place graph (w2 3.7 chase "exited").
    #[serde(default)]
    pub exits: Vec<we_contracts::arena::Exit>,
    /// The place behind the scene door (None = unknown: a quarry that leaves by it is off the scene).
    #[serde(default)]
    pub door_to: Option<we_contracts::keys::PlaceId>,
    /// Where each quarry that got away through an exit went: (exit, place behind it).
    #[serde(default, with = "we_contracts::validate::pairs")]
    pub exited_to: BTreeMap<
        ActorId,
        (
            we_contracts::keys::ExitId,
            Option<we_contracts::keys::PlaceId>,
        ),
    >,
    /// Zones contested now (ZoneContested is sent once, when a zone joins this set, w2 2.8).
    #[serde(default)]
    pub contested: BTreeSet<ZoneId>,
    /// The side that took the objective zone (w2 2.8 objective_done; the first ZoneTaken).
    #[serde(default)]
    pub objective_done: Option<SideId>,
}

impl SpaceState {
    /// A fresh per-scene store that keeps what the host set up for the scene: water zones,
    /// obstacles, solo sides, exits and the place behind the door (w2 3.7 scene_start resets only
    /// the runtime fields: formations, chases, exposed backs, the door plan, zones).
    pub fn reset_keeping_host(&self) -> SpaceState {
        SpaceState {
            water: self.water.clone(),
            obstacles: self.obstacles.clone(),
            solo_sides: self.solo_sides.clone(),
            exits: self.exits.clone(),
            door_to: self.door_to,
            ..SpaceState::default()
        }
    }
}

/// The door plan of one moment (w2 3.7.4).
#[derive(Clone, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct ExitPlan {
    pub moment: u32,
    /// The leaving set the plan is bound to.
    pub leaving: Vec<ActorId>,
    pub held: Vec<ActorId>,
    /// Persons already let through this moment.
    pub passed: f64,
    /// Capacity of this moment, persons (carry + flow x step).
    pub avail: f64,
}

/// Density on the arena, persons / m2 (people on the arena over its area).
pub fn density(s: &Scene) -> f64 {
    let n = s
        .actors
        .values()
        .filter(|a| a.alive && a.pos.is_some() && a.beast.is_none())
        .count() as f64;
    let area = (s.side_m * s.side_m).max(1.0);
    n / area
}

/// Local density around an actor: people within the Still disc (1 m) / its area.
pub fn local_density(s: &Scene, a: ActorId) -> Option<f64> {
    let p = s.pos(a)?;
    let n = s
        .actors
        .values()
        .filter(|x| x.alive && x.pos.is_some_and(|q| q.dist(p) <= crowd::LOCAL_R_M))
        .count() as f64;
    Some(n / (we_core::math::PI * crowd::LOCAL_R_M * crowd::LOCAL_R_M))
}

/// Crush (w2 3.8): bodies at a local density at or above the Still danger level get compression and
/// knock-down events; depth is the crowd depth toward the door.
pub fn crush(s: &mut Scene) -> Vec<SceneEvent> {
    let mut out = Vec::new();
    let ids: Vec<ActorId> = s
        .actors
        .values()
        .filter(|a| a.alive && a.pos.is_some() && a.beast.is_none())
        .map(|a| a.id)
        .collect();
    for a in ids {
        let Some(rho) = local_density(s, a) else {
            continue;
        };
        if rho < crowd::STILL_DANGER {
            continue;
        }
        let depth = match (s.pos(a), s.door_xy) {
            (Some(p), Some(d)) => p.dist(d),
            _ => s.side_m / 2.0,
        };
        let h = s.actor(a).map_or(geom::DEFAULT_HEIGHT_M, |x| x.height_m());
        let rng = s.key_stream("space.crush").sub((a, s.moment as u64));
        for e in crowd::crush_events_g(rho, s.step_s, depth, rng, h, s.gravity) {
            match e {
                CrowdEvent::ChestCompression {
                    ventilation,
                    seconds,
                    ..
                } => {
                    out.push(SceneEvent::new(
                        SceneEventKind::ChestCompression {
                            ventilation,
                            seconds,
                        },
                        Some(a),
                        s.moment,
                    ));
                }
                CrowdEvent::KnockedDown { .. } => {
                    if let Some(x) = s.actor_mut(a) {
                        x.posture = Posture::LieDown;
                    }
                    out.push(SceneEvent::new(
                        SceneEventKind::KnockedDown,
                        Some(a),
                        s.moment,
                    ));
                }
            }
        }
    }
    out
}

/// Door throughput, two-phase (w2 3.7.4). May be called by the host before departures and again in
/// resolve; the plan is computed once per moment for a leaving set:
/// avail = exit_carry + flow_rate(rho_arena, door_width) x step_s (the carry is counted once per
/// moment); if ahead + n <= avail nobody is held; else the leavers are sorted by distance to the
/// door (then id) and those after index floor(avail) - ahead are held. A single leaver is never
/// held. Late leavers (fight flight after the planned ones) use the remaining capacity.
/// carry = max(avail - passed, 0) only while someone is held, else 0 (zero capacity never accumulates
/// beyond what is unused, an idle door carries nothing).
pub fn exit_held(s: &mut Scene, leaving: &[ActorId]) -> BTreeSet<ActorId> {
    let mut set: Vec<ActorId> = leaving.to_vec();
    set.sort();
    set.dedup();
    if set.is_empty() {
        return BTreeSet::new();
    }
    if let Some(p) = s.space.exit_plan.as_ref() {
        if p.moment == s.moment && p.leaving == set {
            return p.held.iter().copied().collect();
        }
    }
    let (ahead, avail, known) = match s.space.exit_plan.as_ref() {
        Some(p) if p.moment == s.moment => (p.passed, p.avail, p.leaving.clone()),
        _ => {
            let width = crate::attend::door_width_m(s);
            let rho = density(s);
            (
                0.0,
                s.space.exit_carry
                    + crowd::flow_rate(rho, width, crowd::WEIDMANN_V0).max(0.0) * s.step_s,
                vec![],
            )
        }
    };
    let prev_held: Vec<ActorId> = s
        .space
        .exit_plan
        .as_ref()
        .filter(|p| p.moment == s.moment)
        .map(|p| p.held.clone())
        .unwrap_or_default();
    let fresh: Vec<ActorId> = set.iter().copied().filter(|a| !known.contains(a)).collect();
    let n = fresh.len() as f64;
    let mut held: Vec<ActorId> = prev_held;
    let mut passed = ahead;
    let alone = ahead == 0.0 && set.len() == 1;
    if alone || ahead + n <= avail {
        passed += n;
    } else {
        let door = s.door_xy.unwrap_or(Xy::new(s.side_m, s.side_m / 2.0));
        let mut order: Vec<(f64, ActorId)> = fresh
            .iter()
            .map(|a| (s.pos(*a).map_or(f64::MAX, |p| p.dist(door)), *a))
            .collect();
        order.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)));
        let room = (avail.floor() - ahead).max(0.0) as usize;
        for (i, (_, a)) in order.iter().enumerate() {
            if i < room {
                passed += 1.0;
            } else {
                held.push(*a);
            }
        }
    }
    held.sort();
    held.dedup();
    let mut all = known;
    all.extend(fresh);
    all.sort();
    all.dedup();
    s.space.exit_plan = Some(ExitPlan {
        moment: s.moment,
        leaving: all,
        held: held.clone(),
        passed,
        avail,
    });
    held.into_iter().collect()
}

/// Brings back who went out in this moment and turned out not to have got away: the world bodies are
/// stepped after the links, and he fainted or fell asleep on the way. He is on the arena again, where he
/// set out, and has not fled his fight. No effect on who did not go out.
pub fn exit_undo(s: &mut Scene, a: ActorId) {
    if !s.space.exited.remove(&a) {
        return;
    }
    s.space.exited_to.remove(&a);
    if let Some((x, y)) = s.space.scene_xy.remove(&a) {
        s.set_pos(a, Xy::new(x, y));
        if let Some(st) = s.fight.as_mut().and_then(|f| f.status.get_mut(&a)) {
            st.remove(&FightStatus::Fled);
        }
    }
}

/// Who is off the arena has fled the fight, however he went: through the door, through an exit of the arena
/// or over its edge. The fight is told in that very moment, so that the end rules of the moment see it
/// without him. The fight's own escape rule marks only who got out of his enemies' sight.
fn flee_the_fight(s: &mut Scene) {
    let Some(f) = s.fight.as_mut() else { return };
    for a in s.actors.values().filter(|x| x.pos.is_none()).map(|x| x.id) {
        if f.sides.contains_key(&a) {
            f.status.entry(a).or_default().insert(FightStatus::Fled);
        }
    }
}

/// Commits the door plan of the moment (resolve): those let through leave the arena, the held get
/// DoorJam events; the carry for the next moment is settled.
pub fn exit_commit(s: &mut Scene, leaving: &[ActorId]) -> Vec<SceneEvent> {
    let mut out = Vec::new();
    s.space.held_at_exit.clear();
    if leaving.is_empty() || s.door_xy.is_none() || !s.door_open {
        if s.space
            .exit_plan
            .as_ref()
            .is_none_or(|p| p.moment != s.moment)
        {
            s.space.exit_carry = 0.0;
        }
        return out;
    }
    let held = exit_held(s, leaving);
    for a in leaving {
        if held.contains(a) {
            out.push(SceneEvent::new(SceneEventKind::DoorJam, Some(*a), s.moment));
            continue;
        }
        if s.space.exited.insert(*a) {
            if let Some(p) = s.pos(*a) {
                s.space.scene_xy.insert(*a, (p.x, p.y));
            }
            if let Some(x) = s.actor_mut(*a) {
                x.pos = None;
            }
            if let Some(f) = s.fight.as_mut() {
                f.arena.pos.remove(a);
            }
        }
    }
    s.space.held_at_exit = held.iter().copied().collect();
    if let Some(p) = s.space.exit_plan.as_ref() {
        s.space.exit_carry = if held.is_empty() {
            0.0
        } else {
            (p.avail - p.passed).max(0.0)
        };
    }
    out
}

/// Is the exit blocked for 'a': an able enemy stands within reach of the door.
pub fn exit_blocked(s: &Scene, a: ActorId) -> bool {
    let Some(door) = s.door_xy else { return false };
    let side = s.actor(a).and_then(|x| x.side);
    s.actors.values().any(|o| {
        o.id != a
            && o.able()
            && o.side.is_some()
            && o.side != side
            && o.pos
                .is_some_and(|p| p.dist(door) <= geom::FIST_REACH_M + o.r_body())
    })
}

/// Pushes the scene positions of the given actors into the fight arena (w2 4).
pub fn push_fight_positions(s: &mut Scene, who: &[ActorId]) {
    let pos: Vec<(ActorId, Xy)> = who
        .iter()
        .filter_map(|a| s.pos(*a).map(|p| (*a, p)))
        .collect();
    if let Some(f) = s.fight.as_mut() {
        for (a, p) in pos {
            if f.sides.contains_key(&a) {
                f.arena.pos.insert(a, p);
            }
        }
    }
}

/// The deepest water zone of the scene holding a point (None = dry ground).
pub fn water_at(s: &Scene, p: Xy) -> Option<&we_contracts::arena::Zone> {
    deepest_zone(&s.space.water, p)
}

/// The deepest water zone of `zones` holding a point (None = dry ground); of equal depths the lowest id.
pub fn deepest_zone(
    zones: &[we_contracts::arena::Zone],
    p: Xy,
) -> Option<&we_contracts::arena::Zone> {
    zones
        .iter()
        .filter(|z| z.depth_m > 0.0 && we_space::zones::in_zone(z, p))
        .max_by(|a, b| a.depth_m.total_cmp(&b.depth_m).then(b.id.cmp(&a.id)))
}

/// Chase speed of an actor, m/s (w2 3.7): the run speed on dry ground; in a water zone
/// crossing_m / crossing_time_s (a ford is waded at the run speed times the wading factor,
/// deeper than the shoulders is swum at the swim speed; no swim speed = stuck). None = unknown.
pub fn chase_speed(s: &Scene, a: ActorId) -> Option<f64> {
    let x = s.actor(a)?;
    let run = x.run_ms.filter(|v| v.is_finite() && *v >= 0.0)?;
    let Some(z) = x.pos.and_then(|p| water_at(s, p)) else {
        return Some(run);
    };
    let t = we_space::zones::crossing_time_s(z, run, x.height_m(), x.swim_ms);
    let l = z.crossing();
    Some(if t.is_finite() && t > 0.0 && l > 0.0 {
        l / t
    } else {
        0.0
    })
}

/// Run speed of an actor who can run, m/s. None = he does not run a step: the speed is unknown (no
/// body) or 0 (a leg that carries nobody, DECISIONS.md 54), or he is dead, or the fight of this moment
/// left him senseless before he got away. Wherever he stands, at the edge of the arena or in the doorway
/// too, his flight takes him nowhere.
fn run_speed(s: &Scene, a: ActorId) -> Option<f64> {
    s.actor(a)
        .filter(|x| x.alive)?
        .run_ms
        .filter(|v| v.is_finite() && *v > 0.0 && !crate::fight::senseless(s, a))
}

/// The gap of who has to run now while nobody knows how fast: he stays, and the missing figure is
/// told. A known 0 is an answer, not a gap.
fn tell_unknown_run(s: &mut Scene, a: ActorId) {
    if !s
        .actor(a)
        .and_then(|x| x.run_ms)
        .is_some_and(|v| v.is_finite() && v >= 0.0)
    {
        s.gap(LinkId::Space, "space.no_run_speed", a);
    }
}

/// The quarry "stays" this moment (w2 3.7 chase): lying, held by the body, or fleeing by a fight
/// move (the fight resolver moves it then, not the chase).
pub fn quarry_stays(s: &Scene, q: ActorId, moves: &Moves) -> bool {
    let lying = s.actor(q).is_some_and(|x| x.lying());
    let held = s.fight.as_ref().is_some_and(|f| {
        f.grabbed
            .values()
            .any(|g| g.target == q && g.what == we_contracts::scales::GrabWhat::Body)
    });
    let fight_flee = moves
        .get(&q)
        .is_some_and(|m| m.fight.as_deref() == Some("flee"));
    lying || held || fight_flee
}

/// How far the pursuer can move this moment, m: its fight move budget when it fights, else its
/// chase speed x the moment.
pub fn move_budget_m(s: &Scene, p: ActorId) -> f64 {
    if let Some(t) = s.fight.as_ref().and_then(|f| f.turns.get(&p)) {
        return t.move_m.max(0.0);
    }
    chase_speed(s, p).unwrap_or(0.0) * s.step_s.max(0.0)
}

/// Enemies behind someone who turns to run (w2 3.7 `disengage_exposed`): able enemies (other
/// side, or a beast) within their reach (fist 0.7 m) in the runner's rear sector, sorted.
pub fn disengage_exposed(s: &Scene, who: ActorId) -> Vec<ActorId> {
    let arena = crate::formations::arena_of(s);
    let side = s.actor(who).and_then(|x| x.side);
    let enemies: Vec<ActorId> = s
        .actors
        .values()
        .filter(|o| o.id != who && o.able() && (o.side != side || o.beast.is_some()))
        .map(|o| o.id)
        .collect();
    let reach = crate::formations::weapons(s);
    let h = crate::formations::heights(s);
    let mut out: Vec<ActorId> = enemies
        .into_iter()
        .filter(|e| {
            we_space::pursuit::back_exposed(
                &arena,
                who,
                *e,
                Some(reach.get(e).map_or(geom::FIST_REACH_M, |g| g.reach_m)),
                &h,
            )
        })
        .collect();
    out.sort();
    out
}

/// Chase step (w2 3.7.3): for each chaser (by id) and its quarry:
/// * quarry gone from the arena -> GotAway;
/// * \[NEW\] the chaser cannot act (dead, senseless, asleep or bound) -> he stays where he is and his
///   chase is over, with no event: the quarry neither was caught nor got away by running;
/// * quarry stays and the chaser's move budget reaches it (distance - catch) -> the chaser closes
///   in and Caught;
/// * quarry not staying -> enemies behind its back get BackExposed events (once per pair), then
///   one we-space chase step over the moment (sub-steps, no tunnelling; speeds per water zone; a
///   quarry that runs by a flight verb flees along its flight route, else, or when it is dead or
///   senseless by now, it stays where it is);
/// * caught -> Caught; else escaped (the chaser neither sees nor hears it) -> GotAway.
pub fn chase_step(s: &mut Scene, moves: &Moves) -> Vec<SceneEvent> {
    let mut out = Vec::new();
    s.space.chase_moved.clear();
    let pairs: Vec<(ActorId, ActorId)> = s.space.chases.iter().map(|(a, b)| (*a, *b)).collect();
    for (p, q) in pairs {
        let (Some(pp), Some(qq)) = (s.pos(p), s.pos(q)) else {
            if s.pos(q).is_none() {
                out.push(
                    SceneEvent::new(SceneEventKind::GotAway, Some(q), s.moment)
                        .on(Target::Actor(p)),
                );
            }
            s.space.chases.remove(&p);
            continue;
        };
        // the fight is resolved before: whom it knocked out in this moment only the sheet and the fight tell
        if !s.actor(p).is_some_and(|x| x.able() && !x.bound) || crate::fight::senseless(s, p) {
            s.space.chases.remove(&p);
            continue;
        }
        let hp = s.actor(p).map_or(geom::DEFAULT_HEIGHT_M, |x| x.height_m());
        let catch = we_space::pursuit::catch_m(hp);
        if quarry_stays(s, q, moves) {
            let d = pp.dist(qq);
            if move_budget_m(s, p) >= (d - catch).max(0.0) {
                let np = geom::toward(pp, qq, (d - catch).max(0.0));
                s.set_pos(p, np);
                s.space.chase_moved.insert(p);
                s.space.chases.remove(&p);
                out.push(
                    SceneEvent::new(SceneEventKind::Caught, Some(p), s.moment).on(Target::Actor(q)),
                );
                continue;
            }
        } else {
            let behind = disengage_exposed(s, q);
            if !behind.is_empty() && !s.space.exposed.contains(&q) {
                for e in &behind {
                    out.push(
                        SceneEvent::new(SceneEventKind::BackExposed, Some(q), s.moment)
                            .on(Target::Actor(*e)),
                    );
                }
                s.space.exposed.insert(q);
            }
        }
        let up = s.actor(q).is_some_and(|x| x.alive) && !crate::fight::senseless(s, q);
        let runs = up
            && !quarry_stays(s, q, moves)
            && !crate::society::holds_ground(s, q)
            && moves.get(&q).is_some_and(|m| {
                matches!(
                    m.verb.as_deref(),
                    Some("flee") | Some("run") | Some("run_away")
                )
            });
        tell_unknown_run(s, p);
        if runs {
            tell_unknown_run(s, q);
        }
        let mut arena = crate::formations::arena_of(s);
        let h = crate::formations::heights(s);
        let speeds: BTreeMap<ActorId, f64> = [p, q]
            .iter()
            .map(|a| (*a, chase_speed(s, *a).unwrap_or(0.0)))
            .collect();
        let speed_of = |a: ActorId, _t: f64| speeds.get(&a).copied();
        let goal = if runs {
            None
        } else {
            Some(we_space::pursuit::FleeTarget::Stay)
        };
        let r = we_space::pursuit::chase_step(
            &mut arena,
            q,
            &[p],
            s.step_s,
            &speed_of,
            goal,
            f64::from(s.moment) * s.step_s,
            &h,
        );
        for (a, pos) in &arena.actors {
            if (*a == p || (*a == q && runs)) && s.pos(*a).is_some() {
                s.set_pos(*a, Xy::new(pos.x, pos.y));
                if let Some(x) = s.actor_mut(*a) {
                    x.facing = pos.facing;
                }
                s.space.chase_moved.insert(*a);
            }
        }
        // off the edge goes only who moves: a quarry with no speed may have stood there all along
        if runs && speeds.get(&q).is_some_and(|v| *v > 0.0) {
            let np = s.pos(q).unwrap_or(qq);
            if np.x <= 0.0 || np.y <= 0.0 || np.x >= s.side_m || np.y >= s.side_m {
                if let Some(x) = s.actor_mut(q) {
                    x.pos = None;
                }
                s.space.chases.remove(&p);
                out.push(
                    SceneEvent::new(SceneEventKind::GotAway, Some(q), s.moment)
                        .on(Target::Actor(p)),
                );
                continue;
            }
        }
        if r.caught_by == Some(p) {
            s.space.chases.remove(&p);
            out.push(
                SceneEvent::new(SceneEventKind::Caught, Some(p), s.moment).on(Target::Actor(q)),
            );
        } else if let Some((ex, to)) = r.exited {
            // through an exit of the arena: off the scene (to the place behind it, when known)
            if let Some(x) = s.actor_mut(q) {
                x.pos = None;
            }
            s.space.exited.insert(q);
            s.space.exited_to.insert(q, (ex, to));
            s.space.chases.retain(|_, t| *t != q);
            out.push(
                SceneEvent::new(SceneEventKind::GotAway, Some(q), s.moment).on(Target::Actor(p)),
            );
        } else if escaped(s, p, q) {
            s.space.chases.remove(&p);
            out.push(
                SceneEvent::new(SceneEventKind::GotAway, Some(q), s.moment).on(Target::Actor(p)),
            );
        }
    }
    out
}

/// Does the pursuer still see the quarry (w2 3.7 chase): a moving figure at least as a silhouette in
/// the light that falls on it (a torch in its hand gives it away), through the place's forest sight
/// path when it has one; or a figure the pursuer feels with a sense beyond the human ones. Unknown
/// light: a gap, and the pursuer is taken to see (the chase is not lost on missing data).
pub fn chase_sees(s: &mut Scene, pursuer: ActorId, quarry: ActorId) -> bool {
    let (Some(a), Some(b), Some(h), human) = (
        s.pos(pursuer),
        s.pos(quarry),
        s.actor(quarry).map(|x| x.height_m()),
        s.actor(quarry).is_some_and(|x| x.beast.is_none()),
    ) else {
        return false;
    };
    // the line must be clear of the arena's obstacles (w2 3.7 'line clear')
    if !s.space.obstacles.is_empty()
        && !we_space::arena::line_clear(
            &crate::formations::arena_of(s),
            a,
            b,
            false,
            &[],
            &crate::formations::heights(s),
        )
    {
        return false;
    }
    let Some(lux) = crate::fire::lux_at(s, b) else {
        s.gap(LinkId::Space, "space.chase_no_lux", pursuer);
        return true;
    };
    let (Some(me), Some(other)) = (s.actor(pursuer), s.actor(quarry)) else {
        return false;
    };
    let near = || {
        let wall = crate::perception::barrier(s, a, b);
        crate::perception::near_percepts(s, me, other, a.dist(b), wall.as_ref())
            .iter()
            .any(|l| matches!(l, we_contracts::scales::PerceptLevel::Vibration(_)))
    };
    crate::perception::sight_of(s, me.eye(), a, b, h, lux, true, human)
        >= we_contracts::scales::SightLevel::Silhouette
        || near()
}

/// Does the pursuer still hear the quarry run (w2 3.7): d <= max_range(run sound, background
/// (ambient + battle), noise, the pursuer's hearing loss, the loss through the room barriers); a
/// deaf pursuer (infinite loss) hears nothing.
pub fn chase_hears(s: &Scene, pursuer: ActorId, quarry: ActorId) -> bool {
    use we_perception::senses::sound;
    let (Some(a), Some(b)) = (s.pos(pursuer), s.pos(quarry)) else {
        return false;
    };
    let Some(loss) = s.actor(pursuer).and_then(|x| x.ear_loss_db()) else {
        return false;
    };
    let walls = crate::perception::barrier(s, a, b).map_or(0.0, |x| x.sound_loss_db);
    let bg = crate::perception::background_at(s, a);
    a.dist(b)
        <= sound::max_range(
            sound::SoundEvent::Running.db_1m(),
            bg,
            we_contracts::scales::HearLevel::Noise,
            loss.max(0.0),
            walls,
            false,
            crate::perception::absorption_db_m(s),
        )
}

/// The quarry got away: the pursuer neither sees nor hears it (w2 3.7 'escaped').
pub fn escaped(s: &mut Scene, pursuer: ActorId, quarry: ActorId) -> bool {
    !chase_sees(s, pursuer, quarry) && !chase_hears(s, pursuer, quarry)
}

/// Fleeing actors run away from the nearest enemy; off the arena they are gone. Who cannot run stays
/// where he is, at the edge of the arena too; an unknown run speed is a gap.
pub fn flee_step(s: &mut Scene, moves: &Moves) -> Vec<SceneEvent> {
    let mut out = Vec::new();
    for (a, m) in moves {
        if m.verb.as_deref() != Some("flee")
            || s.space.chase_moved.contains(a)
            || crate::society::holds_ground(s, *a)
        {
            continue;
        }
        let Some(p) = s.pos(*a) else { continue };
        tell_unknown_run(s, *a);
        let Some(v) = run_speed(s, *a) else { continue };
        let side = s.actor(*a).and_then(|x| x.side);
        let threat = s.nearest_where(*a, |o| o.able() && (o.side != side || o.beast.is_some()));
        let src = threat
            .and_then(|(o, _)| s.pos(o))
            .unwrap_or(Xy::new(s.side_m / 2.0, s.side_m / 2.0));
        let np = geom::away(p, src, v * s.step_s);
        s.set_pos(*a, np);
        if np.x <= 0.0 || np.y <= 0.0 || np.x >= s.side_m || np.y >= s.side_m {
            if let Some(x) = s.actor_mut(*a) {
                x.pos = None;
            }
            out.push(SceneEvent::new(SceneEventKind::GotAway, Some(*a), s.moment));
        }
    }
    out
}

/// Who is fleeing this moment: a fight move "flee", a flight verb, or fleeing a fire (which is offered to
/// nobody who cannot run).
pub fn fleeing(s: &Scene, moves: &Moves) -> BTreeSet<ActorId> {
    moves
        .iter()
        .filter(|(a, _)| !crate::society::holds_ground(s, **a))
        .filter(|(a, m)| {
            m.fight.as_deref() == Some("flee")
                || matches!(
                    m.verb.as_deref(),
                    Some("flee") | Some("run") | Some("run_away")
                )
                || m.action == Some(crate::ids::ActionId::FireFlee) && run_speed(s, **a).is_some()
        })
        .map(|(a, _)| *a)
        .collect()
}

/// Flight contagion (w2 3.7.5): each observer that sees own-side actors fleeing records
/// {count = own runners seen, of = max(visible own, count)}; the next moment's morale gets it as
/// 'neighbors_fleeing'. "Sees" = a sight percept of silhouette level or better in the observer's
/// last noticed percepts (so forest, darkness and facing limit the contagion); without a
/// perception pass the plain arena view is used. Outside a fight the fear check is made here
/// \[NEW\]: intensity 100 x contagion(count, conformity 50, of) (we-mind).
pub fn contagion(s: &mut Scene, moves: &Moves) -> Vec<SceneEvent> {
    let mut out = Vec::new();
    let running = fleeing(s, moves);
    s.space.fled = running.clone();
    s.space.fleeing_seen.clear();
    if running.is_empty() {
        return out;
    }
    let sees = |s: &Scene, obs: ActorId, o: ActorId| -> bool {
        match s.perception.last.get(&obs) {
            Some(list) => list.iter().any(|p| p.src == we_contracts::perception::PerceptSource::Actor(o) && matches!(p.level, we_contracts::scales::PerceptLevel::Sight(l) if l >= we_contracts::scales::SightLevel::Silhouette)),
            None => s.pos(obs).is_some() && s.pos(o).is_some(),
        }
    };
    let ids: Vec<ActorId> = s
        .actors
        .values()
        .filter(|a| a.able() && a.side.is_some() && !running.contains(&a.id))
        .map(|a| a.id)
        .collect();
    for obs in ids {
        let side = s.actor(obs).and_then(|x| x.side);
        let own: Vec<ActorId> = s
            .actors
            .values()
            .filter(|o| o.id != obs && o.side == side && sees(s, obs, o.id))
            .map(|o| o.id)
            .collect();
        let count = own.iter().filter(|o| running.contains(o)).count() as u32;
        if count == 0 {
            continue;
        }
        let of = (own.len() as u32).max(count);
        s.space.fleeing_seen.insert(obs, (count, of));
        if !s.fight_live() {
            let x = 100.0 * we_mind::mind::morale::contagion(count, 50, Some(of));
            if let Some(e) = crate::fear::check(
                s,
                obs,
                &crate::fear::Threat::Raw(x),
                0.0,
                ("space", "contagion", obs, u64::from(s.moment)),
            ) {
                out.push(e);
            }
        }
    }
    out
}

/// Rear by bearing alone: the relative bearing is at least 135 degrees off the facing (the Spector
/// rear sector), however close (the Near band of 'geom::sector' does not hide a foe right behind).
pub fn behind(me: Xy, facing: we_core::units::Compass, other: Xy) -> bool {
    if me.dist(other) < 1e-9 {
        return false;
    }
    geom::rel_deg(me, facing, other).is_some_and(|a| a.abs() >= 135.0)
}

/// Backs exposed: an able enemy in the rear sector inside reach (formations broken).
pub fn backs(s: &mut Scene) -> Vec<SceneEvent> {
    let mut out = Vec::new();
    let actors: Vec<_> = s
        .actors
        .values()
        .filter(|a| a.able() && a.side.is_some())
        .map(|a| (a.id, a.pos, a.facing, a.side))
        .collect();
    for (a, p, f, side) in &actors {
        let Some(p) = p else { continue };
        let exposed = actors.iter().any(|(b, q, _, sb)| {
            b != a
                && sb != side
                && q.is_some_and(|q| q.dist(*p) <= 2.0 * geom::FIST_REACH_M && behind(*p, *f, q))
        });
        if exposed && s.space.exposed.insert(*a) {
            out.push(SceneEvent::new(
                SceneEventKind::BackExposed,
                Some(*a),
                s.moment,
            ));
        } else if !exposed {
            s.space.exposed.remove(a);
        }
    }
    out
}

/// Zones of the fight: holder = the only side with able members inside the zone radius; packed above
/// the Still danger density; contested with several sides.
pub fn zones(s: &mut Scene) -> Vec<SceneEvent> {
    let mut out = Vec::new();
    let Some(f) = s.fight.as_ref() else {
        return out;
    };
    let places: Vec<(ZoneId, Xy, f64)> = f
        .arena
        .places
        .iter()
        .map(|(z, p)| (*z, p.pos, if p.r_m > 0.0 { p.r_m } else { ZONE_R_M }))
        .collect();
    for (z, c, r) in places {
        let inside: Vec<&crate::scene::SceneActor> = s
            .actors
            .values()
            .filter(|a| a.able() && a.pos.is_some_and(|p| p.dist(c) <= r))
            .collect();
        let sides: BTreeSet<SideId> = inside.iter().filter_map(|a| a.side).collect();
        let rho = inside.len() as f64 / (we_core::math::PI * r * r);
        if rho >= ZONE_PACKED {
            out.push(SceneEvent::new(
                SceneEventKind::ZonePacked { zone: z },
                None,
                s.moment,
            ));
        }
        let holder = if sides.len() == 1 {
            sides.iter().next().copied()
        } else {
            None
        };
        if sides.len() > 1 {
            if s.space.contested.insert(z) {
                out.push(SceneEvent::new(
                    SceneEventKind::ZoneContested { zone: z },
                    None,
                    s.moment,
                ));
            }
        } else {
            s.space.contested.remove(&z);
        }
        let before = s.space.zones.get(&z).copied().flatten();
        if let Some(h) = holder {
            if before != Some(h) {
                out.push(
                    SceneEvent::new(SceneEventKind::ZoneTaken { side: h }, None, s.moment)
                        .on(Target::Zone(z)),
                );
                if s.space.objective_done.is_none() {
                    s.space.objective_done = Some(h);
                }
            }
        }
        s.space.zones.insert(z, holder);
    }
    out
}

fn offer_chase(s: &Scene, a: ActorId) -> Vec<Target> {
    let Some(me) = s.actor(a) else { return vec![] };
    // offered only in fight scenes or in a chase scene (w2 3.7), and to who gets on where he stands
    let runs = chase_speed(s, a).is_some_and(|v| v > 0.0);
    if !me.able() || !runs || me.bound || (s.fight.is_none() && s.kind != SceneKind::Chase) {
        return vec![];
    }
    s.actors
        .values()
        .filter(|o| o.id != a && o.alive && o.pos.is_some())
        .map(|o| Target::Actor(o.id))
        .collect()
}

fn apply_chase(s: &mut Scene, a: ActorId, i: &Intent) -> ActionResult {
    let Some(t) = i
        .target
        .actor()
        .filter(|t| offer_chase(s, a).contains(&Target::Actor(*t)))
    else {
        return ActionResult::refused(PortFail::NoReach);
    };
    s.space.chases.insert(a, t);
    ActionResult {
        done: false,
        feel: Some(Feel::Going),
        target: Target::Actor(t),
        ..Default::default()
    }
}

/// The space link.
pub struct SpaceLink;

impl Link for SpaceLink {
    fn id(&self) -> LinkId {
        LinkId::Space
    }
    fn scene_start(&self, s: &mut Scene, _w: &mut LinkWorld<'_>) -> LinkResult<()> {
        s.space = s.space.reset_keeping_host();
        crate::formations::build(s);
        Ok(())
    }
    fn before_inputs(&self, s: &mut Scene) -> LinkResult<()> {
        crate::formations::upkeep(s);
        let ev = backs(s);
        s.events.extend(ev);
        Ok(())
    }
    fn resolve(&self, s: &mut Scene, moves: &Moves) -> LinkResult<Vec<SceneEvent>> {
        if !(s.step_s > 0.0) {
            return Err("space.resolve needs step_s > 0".to_string());
        }
        // who goes after the fight is over has not fled it (`fight::leave` asks for it)
        let live = s.fight_live();
        // the planned leavers first, then the fight's fleers near the door (late leavers: they use
        // what capacity is left of the moment's plan, w2 3.7.4); who a link before this one killed or
        // knocked senseless in this moment does neither
        let mut leavers: Vec<ActorId> = moves
            .iter()
            .filter(|(a, m)| {
                matches!(m.verb.as_deref(), Some("leave") | Some("exit"))
                    && s.actor(**a).is_some_and(|x| x.alive && x.pos.is_some())
                    && !crate::fight::senseless(s, **a)
            })
            .map(|(a, _)| *a)
            .collect();
        let mut late: Vec<ActorId> = Vec::new();
        for (a, m) in moves {
            if m.fight.as_deref() != Some("flee")
                || !s.actor(*a).is_some_and(|x| x.alive)
                || leavers.contains(a)
                || crate::society::holds_ground(s, *a)
            {
                continue;
            }
            let (Some(p), Some(d)) = (s.pos(*a), s.door_xy) else {
                continue;
            };
            tell_unknown_run(s, *a);
            let Some(v) = run_speed(s, *a) else { continue };
            if p.dist(d)
                <= geom::FIST_REACH_M + s.actor(*a).map_or(0.2, |x| x.r_body()) + v * s.step_s
            {
                late.push(*a);
            }
        }
        if !leavers.is_empty() {
            let _ = exit_held(s, &leavers);
        }
        leavers.extend(late);
        let mut out = crate::formations::take_pending(s);
        out.extend(crush(s));
        out.extend(chase_step(s, moves));
        out.extend(flee_step(s, moves));
        out.extend(exit_commit(s, &leavers));
        out.extend(contagion(s, moves));
        out.extend(zones(s));
        if live {
            flee_the_fight(s);
        }
        Ok(out)
    }
    /// Scene metres of everybody still on the arena (the world folds them back).
    fn scene_end(
        &self,
        s: &mut Scene,
        _w: &mut LinkWorld<'_>,
        _l: Option<&we_contracts::scene::SceneLog>,
    ) -> LinkResult<()> {
        let xy: Vec<(ActorId, (f64, f64))> = s
            .actors
            .values()
            .filter_map(|a| a.pos.map(|p| (a.id, (p.x, p.y))))
            .collect();
        s.space.scene_xy.extend(xy);
        Ok(())
    }
    fn actions(&self) -> Vec<ActionDecl> {
        vec![ActionDecl {
            id: ActionId::Chase,
            offer: Some(offer_chase),
            apply: apply_chase,
            hidden: false,
        }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{add_side, scene};
    use crate::scene::MoveRec;

    #[test]
    fn door_flow_positive() {
        assert!(crowd::flow_rate(2.0, DOOR_W_M, crowd::WEIDMANN_V0) > 0.0);
    }

    /// An enemy (person 1, in the middle) and a person with the given run speed at 'at', near the door
    /// in the middle of the east wall (20, 10).
    fn at_the_wall(at: Xy, run_ms: Option<f64>) -> (Scene, ActorId, ActorId) {
        let mut s = scene("at-the-wall");
        assert_eq!(s.door_xy, Some(Xy::new(20.0, 10.0)), "the set-up");
        let foe = add_side(&mut s, 1, 10.0, 10.0, 1);
        let me = add_side(&mut s, 2, at.x, at.y, 2);
        s.actors.get_mut(&me).unwrap().run_ms = run_ms;
        (s, foe, me)
    }

    fn got_away(ev: &[SceneEvent], a: ActorId) -> bool {
        ev.iter()
            .any(|e| e.kind == SceneEventKind::GotAway && e.actor == Some(a))
    }

    /// Knocked out by the fight of this moment: the sheet has it, the world body does not know yet.
    fn knock_out(s: &mut Scene, a: ActorId) {
        let key = we_contracts::keys::ConditionKey::new(we_fight::ops::cond::FAINTED).unwrap();
        let x = s.actors.get_mut(&a).unwrap();
        x.sheet.conditions.insert(
            key,
            we_contracts::fight::SheetCondition {
                level: 1,
                until_s: None,
            },
        );
        assert!(x.able(), "the set-up");
    }

    #[test]
    fn who_cannot_run_does_not_get_away_from_the_edge_he_stands_on() {
        let wall = Xy::new(20.0, 10.0);
        for (run_ms, gone) in [(Some(0.0), false), (None, false), (Some(1.0), true)] {
            let (mut s, _, me) = at_the_wall(wall, run_ms);
            let moves = Moves::from([(
                me,
                MoveRec {
                    verb: Some("flee".into()),
                    ..Default::default()
                },
            )]);
            let ev = SpaceLink.resolve(&mut s, &moves).unwrap();
            assert_eq!(got_away(&ev, me), gone, "run {run_ms:?}: {ev:?}");
            assert_eq!(s.pos(me), (!gone).then_some(wall), "run {run_ms:?}");
            assert_eq!(
                s.has_gap_for("space.no_run_speed", me),
                run_ms.is_none(),
                "run {run_ms:?}: {:?}",
                s.diag
            );
        }
    }

    #[test]
    fn a_fighter_who_cannot_run_does_not_flee_through_the_door_beside_him() {
        let beside = Xy::new(19.8, 10.0);
        for (run_ms, gone) in [(Some(0.0), false), (None, false), (Some(1.0), true)] {
            let (mut s, _, me) = at_the_wall(beside, run_ms);
            let moves = Moves::from([(
                me,
                MoveRec {
                    fight: Some("flee".into()),
                    ..Default::default()
                },
            )]);
            SpaceLink.resolve(&mut s, &moves).unwrap();
            assert_eq!(s.space.exited.contains(&me), gone, "run {run_ms:?}");
            assert_eq!(s.pos(me), (!gone).then_some(beside), "run {run_ms:?}");
            assert_eq!(
                s.has_gap_for("space.no_run_speed", me),
                run_ms.is_none(),
                "run {run_ms:?}: {:?}",
                s.diag
            );
        }
    }

    /// Links are resolved in order, the fight before the space: whom the fight of this moment left fainted
    /// goes nowhere, neither by the door he had chosen nor by flight through it.
    #[test]
    fn who_faints_before_he_gets_away_stays() {
        let beside = Xy::new(19.8, 10.0);
        let leave = MoveRec {
            verb: Some("leave".into()),
            ..Default::default()
        };
        let run = MoveRec {
            verb: Some("flee".into()),
            ..Default::default()
        };
        let flee = MoveRec {
            fight: Some("flee".into()),
            ..Default::default()
        };
        for mv in [leave, run, flee] {
            for fainted in [false, true] {
                let (mut s, _, me) = at_the_wall(beside, Some(3.0));
                if fainted {
                    knock_out(&mut s, me);
                }
                let ev = SpaceLink
                    .resolve(&mut s, &Moves::from([(me, mv.clone())]))
                    .unwrap();
                assert_eq!(
                    s.pos(me),
                    fainted.then_some(beside),
                    "{mv:?}, fainted {fainted}: {ev:?}"
                );
                assert!(
                    !fainted || (!s.space.exited.contains(&me) && !got_away(&ev, me)),
                    "{mv:?}: {ev:?}"
                );
            }
        }
    }

    /// Who was let through the door and did not get away after all is back where he set out; nobody else is
    /// moved.
    #[test]
    fn who_did_not_get_out_after_all_is_back_on_the_arena() {
        let beside = Xy::new(19.8, 10.0);
        let (mut s, foe, me) = at_the_wall(beside, Some(3.0));
        exit_commit(&mut s, &[me]);
        assert!(
            s.space.exited.contains(&me) && s.pos(me).is_none(),
            "the set-up"
        );
        let there = s.pos(foe);
        for a in [me, foe] {
            exit_undo(&mut s, a);
        }
        assert_eq!((s.pos(me), s.pos(foe)), (Some(beside), there));
        assert!(s.space.exited.is_empty() && s.space.scene_xy.is_empty());
    }

    /// The last of a side goes off the arena in his enemy's sight: by the fight move `flee` or by his own
    /// choice through the door, or over the edge. The fight is over in flight in that very moment. Who goes
    /// when it was over before has not fled it.
    #[test]
    fn who_goes_off_the_arena_has_fled_a_live_fight_in_that_moment() {
        use we_contracts::fight::FightOutcome;
        use we_contracts::scales::FightEndReason;
        let by_fight = MoveRec {
            fight: Some("flee".into()),
            ..Default::default()
        };
        let by_door = MoveRec {
            verb: Some("leave".into()),
            ..Default::default()
        };
        let over_the_edge = MoveRec {
            verb: Some("flee".into()),
            ..Default::default()
        };
        for mv in [by_fight, by_door, over_the_edge] {
            for over in [false, true] {
                let (mut s, foe, me) = at_the_wall(Xy::new(19.8, 10.0), Some(3.0));
                assert!(crate::fight::open_fight(&mut s), "the set-up");
                if over {
                    s.fight
                        .as_mut()
                        .unwrap()
                        .status
                        .entry(foe)
                        .or_default()
                        .insert(FightStatus::Surrendered);
                }
                assert_eq!(s.fight_live(), !over, "the set-up");
                SpaceLink
                    .resolve(&mut s, &Moves::from([(me, mv.clone())]))
                    .unwrap();
                assert_eq!(s.pos(me), None, "{mv:?}");
                let f = s.fight.as_ref().unwrap();
                assert_eq!(
                    (
                        f.has_status(me, FightStatus::Fled),
                        f.has_status(foe, FightStatus::Fled)
                    ),
                    (!over, false),
                    "{mv:?}, over {over}"
                );
                assert!(!s.fight_live(), "{mv:?}, over {over}");
                if !over {
                    let Some(FightOutcome::End(end)) = crate::fight::outcome_of(&s, Some(0)) else {
                        panic!("{mv:?}: no end")
                    };
                    assert_eq!(
                        (end.reason, end.losses.fled),
                        (FightEndReason::Fled, vec![me]),
                        "{mv:?}"
                    );
                }
            }
        }
    }

    /// Who did not get out after all is still in his fight.
    #[test]
    fn who_did_not_get_out_after_all_has_not_fled_the_fight() {
        let (mut s, _, me) = at_the_wall(Xy::new(19.8, 10.0), Some(3.0));
        assert!(crate::fight::open_fight(&mut s), "the set-up");
        let leave = MoveRec {
            verb: Some("leave".into()),
            ..Default::default()
        };
        SpaceLink
            .resolve(&mut s, &Moves::from([(me, leave)]))
            .unwrap();
        assert!(!s.fight_live(), "the set-up");
        exit_undo(&mut s, me);
        assert!(!s.fight.as_ref().unwrap().has_status(me, FightStatus::Fled));
        assert!(s.fight_live());
    }

    /// In a chase the pursuer runs, and the quarry only when he flees: whose speed is unknown then is
    /// told, and a quarry who stands needs none.
    #[test]
    fn an_unknown_run_speed_in_a_chase_is_a_gap() {
        for (flees, foe_ms, me_ms) in [
            (true, Some(4.0), None),
            (false, Some(4.0), None),
            (false, None, Some(4.0)),
            (true, Some(0.0), Some(0.0)),
        ] {
            let (mut s, foe, me) = at_the_wall(Xy::new(15.0, 10.0), me_ms);
            s.actors.get_mut(&foe).unwrap().run_ms = foe_ms;
            s.space.chases.insert(foe, me);
            let moves = Moves::from([(
                me,
                MoveRec {
                    verb: flees.then(|| "flee".into()),
                    ..Default::default()
                },
            )]);
            chase_step(&mut s, &moves);
            let told = (
                s.has_gap_for("space.no_run_speed", foe),
                s.has_gap_for("space.no_run_speed", me),
            );
            assert_eq!(
                told,
                (foe_ms.is_none(), flees && me_ms.is_none()),
                "flees {flees}, {foe_ms:?} after {me_ms:?}: {:?}",
                s.diag
            );
        }
    }

    /// A good runner in water over his shoulders gets on only by swimming: without that he is offered
    /// no chase.
    #[test]
    fn who_is_stuck_in_deep_water_is_offered_no_chase() {
        use we_contracts::arena::{Rect, Zone};
        use we_contracts::scales::ZoneKind;
        let (mut s, foe, me) = at_the_wall(Xy::new(2.0, 10.0), Some(4.0));
        s.kind = SceneKind::Chase;
        s.space.water.push(Zone {
            id: ZoneId(1),
            kind: ZoneKind::Ford,
            rect: Some(Rect {
                x0: 0.0,
                y0: 0.0,
                x1: 4.0,
                y1: 20.0,
            }),
            polygon: vec![],
            crossing_m: 4.0,
            depth_m: 1.6,
            beyond: None,
        });
        let reg = crate::registry::standard();
        for (swim_ms, offered) in [(Some(0.8), true), (Some(0.0), false), (None, false)] {
            s.actors.get_mut(&me).unwrap().swim_ms = swim_ms;
            assert_eq!(
                reg.offers(&s, me)
                    .iter()
                    .any(|r| r.action == ActionId::Chase),
                offered,
                "swim {swim_ms:?}"
            );
        }
        assert!(
            reg.offers(&s, foe)
                .iter()
                .any(|r| r.action == ActionId::Chase),
            "the bank is dry"
        );
    }

    #[test]
    fn a_chased_man_who_cannot_run_is_caught_at_the_edge() {
        let wall = Xy::new(20.0, 10.0);
        let (mut s, foe, me) = at_the_wall(wall, Some(0.0));
        s.space.chases.insert(foe, me);
        let moves = Moves::from([(
            me,
            MoveRec {
                verb: Some("flee".into()),
                ..Default::default()
            },
        )]);
        let ev = SpaceLink.resolve(&mut s, &moves).unwrap();
        assert!(!got_away(&ev, me), "{ev:?}");
        assert!(
            ev.iter().any(|e| e.kind == SceneEventKind::Caught
                && e.actor == Some(foe)
                && e.target == Target::Actor(me)),
            "{ev:?}"
        );
        assert_eq!(s.pos(me), Some(wall));
    }

    /// A chaser knocked out by the fight of the same moment does not run on: he catches nobody and his
    /// chase is over, whether the quarry stands or flees.
    #[test]
    fn a_chaser_knocked_out_in_this_moment_neither_runs_nor_catches() {
        for flees in [false, true] {
            for fainted in [false, true] {
                let (mut s, foe, me) = at_the_wall(Xy::new(13.0, 10.0), Some(3.0));
                s.actors.get_mut(&foe).unwrap().run_ms = Some(4.0);
                s.space.chases.insert(foe, me);
                let from = s.pos(foe);
                if fainted {
                    knock_out(&mut s, foe);
                }
                let moves = Moves::from([(
                    me,
                    MoveRec {
                        verb: flees.then(|| "flee".into()),
                        ..Default::default()
                    },
                )]);
                let ev = SpaceLink.resolve(&mut s, &moves).unwrap();
                assert_eq!(
                    s.pos(foe) == from,
                    fainted,
                    "flees {flees}, fainted {fainted}: {ev:?}"
                );
                if fainted {
                    assert!(
                        s.space.chases.is_empty() && !s.space.chase_moved.contains(&foe),
                        "flees {flees}"
                    );
                    assert!(
                        !ev.iter().any(|e| e.kind == SceneEventKind::Caught),
                        "flees {flees}: {ev:?}"
                    );
                }
            }
        }
    }

    /// A chased man who chose to flee and was killed or knocked out before he ran stays where he fell,
    /// even beside the door.
    #[test]
    fn a_quarry_struck_down_in_this_moment_does_not_get_away() {
        let beside = Xy::new(19.8, 10.0);
        let struck: [(&str, fn(&mut Scene, ActorId)); 3] = [
            ("up", |_, _| {}),
            ("fainted", knock_out),
            ("dead", |s, a| s.actors.get_mut(&a).unwrap().alive = false),
        ];
        for (name, strike) in struck {
            let (mut s, foe, me) = at_the_wall(beside, Some(3.0));
            s.space.chases.insert(foe, me);
            strike(&mut s, me);
            let moves = Moves::from([(
                me,
                MoveRec {
                    verb: Some("flee".into()),
                    ..Default::default()
                },
            )]);
            let ev = SpaceLink.resolve(&mut s, &moves).unwrap();
            let gone = name == "up";
            assert_eq!(got_away(&ev, me), gone, "{name}: {ev:?}");
            assert_eq!(s.pos(me), (!gone).then_some(beside), "{name}");
            assert_eq!(s.space.chase_moved.contains(&me), gone, "{name}");
        }
    }
}
