//! Space in the scene (w2 3.8, link_space): crowd density and crush, the exit plan through the door,
//! the way out of the scene, flight contagion, formations and backs exposed, zones held.

use crate::error::LinkResult;
use crate::geom;
use crate::ids::{LinkId, Target};
use crate::registry::{Link, LinkWorld};
use crate::scene::{Moves, Scene, SceneEvent, SceneEventKind};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::keys::{ExitId, PlaceId, SideId, ZoneId};
use we_contracts::scales::{FightPlaceKind, FightStatus, Posture};
use we_core::geo::Xy;
use we_core::id::ActorId;
use we_space::crowd::{self, CrowdEvent};

/// Door width, m (a 0.8 m leaf, Neufert) // [unverified]
pub const DOOR_W_M: f64 = 0.8;
/// Share of a side's visible members panicking that spreads panic (flight contagion) // [unverified]
pub const CONTAGION_SHARE: f64 = 0.3;
/// Zone radius, m (one arena place) // [unverified]
pub const ZONE_R_M: f64 = 3.0;
/// People per m2 from which a zone is packed (Still danger density).
pub const ZONE_PACKED: f64 = crowd::STILL_DANGER;

/// Space store of the scene.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct SpaceState {
    /// Formations of the fight (w2 3.7).
    pub form: crate::formations::FormState,
    /// Actors that left the arena by an exit.
    pub exited: BTreeSet<ActorId>,
    /// \[NEW\] Those of them who did in the present moment.
    #[serde(default)]
    pub out_now: BTreeSet<ActorId>,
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
    /// by the host from the place (w2 3.7 speed in water zones). Empty = dry ground.
    #[serde(default)]
    pub water: Vec<we_contracts::arena::Zone>,
    /// Obstacles of the arena (walls, carts, trees), arena metres: fillers walk around them.
    #[serde(default)]
    pub obstacles: Vec<we_contracts::arena::Rect>,
    /// Sides that are not real sides (the Python "solo.*" sides: lone fighters, bystanders drawn
    /// in): they form no formation (w2 3.7 scene_start).
    #[serde(default)]
    pub solo_sides: BTreeSet<SideId>,
    /// Exits of the arena besides the scene door (gates, gaps in a hedge, a ford's far bank), arena
    /// metres; set by the host from the place graph.
    #[serde(default)]
    pub exits: Vec<we_contracts::arena::Exit>,
    /// \[NEW\] Seconds a person needs to get a shut exit open, by the host from the state of the door and his hands and
    /// keys. No entry or None = it stays shut to him.
    #[serde(default, with = "we_contracts::validate::pairs")]
    pub exit_s: BTreeMap<(ActorId, ExitId), Option<f64>>,
    /// The place behind the scene door (None = unknown: who leaves by it is off the scene).
    #[serde(default)]
    pub door_to: Option<PlaceId>,
    /// Where each of those who left went: (exit, place behind it).
    #[serde(default, with = "we_contracts::validate::pairs")]
    pub exited_to: BTreeMap<ActorId, (ExitId, Option<PlaceId>)>,
    /// Zones contested now (ZoneContested is sent once, when a zone joins this set, w2 2.8).
    #[serde(default)]
    pub contested: BTreeSet<ZoneId>,
    /// The side that took the objective zone (w2 2.8 objective_done; the first ZoneTaken).
    #[serde(default)]
    pub objective_done: Option<SideId>,
}

impl SpaceState {
    /// A fresh per-scene store that keeps what the host set up for the scene: water zones,
    /// obstacles, solo sides, exits, what each needs to open them and the place behind the door (w2 3.7 scene_start
    /// resets only the runtime fields: formations, exposed backs, the door plan, zones).
    pub fn reset_keeping_host(&self) -> SpaceState {
        SpaceState {
            water: self.water.clone(),
            obstacles: self.obstacles.clone(),
            solo_sides: self.solo_sides.clone(),
            exits: self.exits.clone(),
            exit_s: self.exit_s.clone(),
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
    s.space.out_now.remove(&a);
    s.space.exited_to.remove(&a);
    if let Some((x, y)) = s.space.scene_xy.remove(&a) {
        s.set_pos(a, Xy::new(x, y));
        if let Some(st) = s.fight.as_mut().and_then(|f| f.status.get_mut(&a)) {
            st.remove(&FightStatus::Fled);
            st.remove(&FightStatus::Out);
        }
        if let Some(f) = s.fight.as_mut().filter(|f| f.sides.contains_key(&a)) {
            f.arena.pos.insert(a, Xy::new(x, y));
        }
    }
}

/// \[NEW\] Takes an actor off the arena: he went out by an exit in this moment, from where he stands.
pub(crate) fn go_out(s: &mut Scene, a: ActorId) {
    if !s.space.exited.insert(a) {
        return;
    }
    s.space.out_now.insert(a);
    if let Some(p) = s.pos(a) {
        s.space.scene_xy.insert(a, (p.x, p.y));
    }
    if let Some(x) = s.actor_mut(a) {
        x.pos = None;
    }
    if let Some(f) = s.fight.as_mut() {
        f.arena.pos.remove(&a);
    }
}

/// Who is off the arena has fled the fight, however he went. The fight is told in that very moment, so that the end rules of the moment see it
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
        go_out(s, *a);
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

/// Run speed of an actor on the ground he stands on, m/s (w2 3.7): in a water zone
/// crossing_m / crossing_time_s (a ford is waded at the run speed times the wading factor,
/// deeper than the shoulders is swum at the swim speed; no swim speed = stuck). None = unknown.
pub fn ground_speed(s: &Scene, a: ActorId) -> Option<f64> {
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

/// Who runs by the free act of flight (outside a fight; a fighter runs by the fight) gets away from the nearest foe as
/// far as his legs carry him in the moment, to the edge of the arena at most: out of the scene only an exit lets him.
/// Who cannot run stays where he is; an unknown run speed is a gap.
pub fn flee_step(s: &mut Scene, moves: &Moves) -> Vec<SceneEvent> {
    let mut out = Vec::new();
    for (a, m) in moves {
        if m.verb.as_deref() != Some("flee") || crate::society::holds_ground(s, *a) {
            continue;
        }
        let Some(p) = s.pos(*a) else { continue };
        tell_unknown_run(s, *a);
        if run_speed(s, *a).is_none() {
            continue;
        }
        let v = ground_speed(s, *a).unwrap_or(0.0);
        let side = s.actor(*a).and_then(|x| x.side);
        let threat = s.nearest_where(*a, |o| o.able() && (o.side != side || o.beast.is_some()));
        let src = threat
            .and_then(|(o, _)| s.pos(o))
            .unwrap_or(Xy::new(s.side_m / 2.0, s.side_m / 2.0));
        let run_m = v * s.step_s;
        s.set_pos(*a, geom::away(p, src, run_m));
        if falls_running(s, *a, run_m) {
            if let Some(x) = s.actor_mut(*a) {
                x.posture = Posture::LieDown;
            }
            out.push(SceneEvent::new(
                SceneEventKind::KnockedDown,
                Some(*a),
                s.moment,
            ));
        }
    }
    out
}

/// \[NEW\] Whether a run of `run_m` over the ground of the scene throws the runner down: the chance of a fall at every
/// step of it (`we_body::locomotion::fall_chance`: the hold the ground gives against the hold a run on that slope asks
/// for, eased by his own quickness), rolled once for the whole run (`roll_fall`). Ice, snow, mud and the water on the
/// ground are those of the place; without a known place nobody slips.
fn falls_running(s: &mut Scene, a: ActorId, run_m: f64) -> bool {
    use we_body::locomotion::{fall_chance, roll_fall, step_length, Gait, MoveEnv};
    let Some(env) = s.env.as_ref().map(|e| MoveEnv::from_body_env(&e.body_env(None))) else {
        return false;
    };
    let Some(x) = s.actor(a) else { return false };
    let step = step_length(x.height_m());
    if !(step > 0.0) || !(run_m > 0.0) {
        return false;
    }
    let p = crate::body::params();
    // No world body behind the sheet (a beast, a hand-built actor): it is as quick as a whole grown body.
    let agility = x.sheet.state.map_or(1.0, |st| st.agility);
    let chance = fall_chance(&env, Gait::Run, agility, p);
    if !(chance > 0.0) {
        return false;
    }
    let steps = (run_m / step).round().clamp(1.0, f64::from(u32::MAX)) as u32;
    let dice = we_checks::dice::DiceSource::from_root(s.rng, we_checks::dice::DiceScope::Scene);
    let key = we_checks::dice::RollKey::new(("fall", s.seconds.floor() as i64, a));
    roll_fall(chance, steps, &dice, &key)
}

/// \[NEW\] Seconds `a` needs to get an exit open: none when it stands open; None = it is shut to him.
pub fn exit_cost(s: &Scene, a: ActorId, e: &we_contracts::arena::Exit) -> Option<f64> {
    if e.open {
        return Some(0.0);
    }
    s.space.exit_s.get(&(a, e.id)).copied().flatten()
}

/// \[NEW\] One who goes out of the scene to `to` gets there on his feet: to the exit that leads there (else to the
/// door), at his walking pace, and with the time its door needs. The exit he went out by in this moment, or None: he
/// stands where his legs brought him and goes on in the next moment. Open ground has no wall to get through.
pub fn walk_out(
    s: &mut Scene,
    a: ActorId,
    to: Option<PlaceId>,
) -> Option<(ExitId, Option<PlaceId>)> {
    let p = s.pos(a)?;
    if !s.indoors {
        return Some((crate::formations::DOOR_EXIT, to));
    }
    let exits = crate::formations::exits_of(s);
    let Some(e) = exits
        .iter()
        .find(|e| to.is_some() && e.to_place == to)
        .or(exits.first())
    else {
        return Some((crate::formations::DOOR_EXIT, to));
    };
    let cost_s = exit_cost(s, a, e)?;
    let Some(v) = s.actor(a)?.walk_ms.filter(|v| v.is_finite()) else {
        s.gap(LinkId::Space, "space.no_walk_speed", a);
        return None;
    };
    let rim = s.actor(a).map_or(0.0, |x| x.r_body());
    let at = Xy::new(e.x, e.y);
    let way = (p.dist(at) - rim).max(0.0);
    let step_s = s.step_s;
    if way > v * step_s {
        s.set_pos(a, geom::toward(p, at, v * step_s));
        return None;
    }
    // Who stood at it already has the whole moment for the door.
    let left_s = if way > 0.0 { step_s - way / v } else { step_s };
    if way > 0.0 {
        s.set_pos(a, geom::toward(p, at, way));
    }
    if left_s + 1e-9 < cost_s.min(step_s) {
        return None;
    }
    if e.id == crate::formations::DOOR_EXIT {
        s.door_open = true;
    }
    Some((e.id, e.to_place.or(to)))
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
        .filter(|(_, p)| p.kind != FightPlaceKind::Exit)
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
        s.space.out_now.clear();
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
        // Who goes out on his feet; whom a link before this one killed or knocked senseless in this moment does not. A
        // fighter who runs is moved by the fight.
        let goers: Vec<(ActorId, Option<PlaceId>)> = moves
            .iter()
            .filter(|(a, m)| {
                matches!(m.verb.as_deref(), Some("leave") | Some("exit"))
                    && s.actor(**a).is_some_and(|x| x.alive && x.pos.is_some())
                    && !crate::fight::senseless(s, **a)
            })
            .map(|(a, m)| {
                let to = match m.target {
                    Target::Place(p) => Some(p),
                    _ => None,
                };
                (*a, to)
            })
            .collect();
        let mut out = crate::formations::take_pending(s);
        out.extend(crush(s));
        out.extend(flee_step(s, moves));
        // Those at the door in this moment pass it as many as it lets through; any other exit is wide enough.
        let mut at_door: Vec<ActorId> = Vec::new();
        for (a, to) in goers {
            let Some(way) = walk_out(s, a, to) else {
                continue;
            };
            s.space.exited_to.insert(a, way);
            if s.indoors && way.0 == crate::formations::DOOR_EXIT {
                at_door.push(a);
            } else {
                go_out(s, a);
            }
        }
        out.extend(exit_commit(s, &at_door));
        for a in s.space.held_at_exit.clone() {
            s.space.exited_to.remove(&a);
        }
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

    /// Links are resolved in order, the fight before the space: whom the fight of this moment left fainted
    /// does not go out by the way he had chosen.
    #[test]
    fn who_faints_before_he_gets_away_stays() {
        let beside = Xy::new(19.8, 10.0);
        let leave = MoveRec {
            verb: Some("leave".into()),
            ..Default::default()
        };
        for fainted in [false, true] {
            let (mut s, _, me) = at_the_wall(beside, Some(3.0));
            if fainted {
                knock_out(&mut s, me);
            }
            SpaceLink
                .resolve(&mut s, &Moves::from([(me, leave.clone())]))
                .unwrap();
            assert_eq!(s.pos(me), fainted.then_some(beside), "fainted {fainted}");
            assert_eq!(s.space.out_now.contains(&me), !fainted);
        }
    }

    /// The free act of flight takes nobody out of the scene: he gets as far as his legs carry him, and stays on the
    /// arena. Who cannot run does not move; an unknown speed is a gap.
    #[test]
    fn who_runs_by_the_free_act_stays_on_the_arena() {
        let at = Xy::new(15.0, 10.0);
        let flee = MoveRec {
            verb: Some("flee".into()),
            ..Default::default()
        };
        for (run_ms, x) in [
            (Some(0.0), 15.0),
            (None, 15.0),
            (Some(0.5), 18.0),
            (Some(4.0), 20.0),
        ] {
            let (mut s, _, me) = at_the_wall(at, run_ms);
            flee_step(&mut s, &Moves::from([(me, flee.clone())]));
            assert!((s.pos(me).unwrap().x - x).abs() < 1e-9, "run {run_ms:?}");
            let told = s.has_gap_for("space.no_run_speed", me);
            assert_eq!(told, run_ms.is_none(), "run {run_ms:?}: {:?}", s.diag);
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

    /// The last of a side goes off the arena in his enemy's sight. The fight is over in flight in that very moment.
    /// Who goes when it was over before has not fled it.
    #[test]
    fn who_goes_off_the_arena_has_fled_a_live_fight_in_that_moment() {
        use we_contracts::fight::FightOutcome;
        use we_contracts::scales::FightEndReason;
        let mv = MoveRec {
            verb: Some("leave".into()),
            ..Default::default()
        };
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
}
