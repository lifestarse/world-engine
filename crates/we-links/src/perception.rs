//! The perception pass of the scene (w2 3.7, link_perception): what each actor sees and hears of the
//! others (sight by Johnson criteria, speech by SNR), with door width, barriers, battle noise,
//! gestures, recognition by face, attention carry, understood speech, and the crowd / NPC policy.

use crate::error::LinkResult;
use crate::geom;
use crate::ids::{ActionId, LinkId, Target};
use crate::registry::{ActionDecl, Link, LinkWorld};
use crate::scene::{
    ActionResult, Intent, Moves, Percepts, Scene, SceneActor, SceneEvent, SceneEventKind,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::perception::{Barrier, Percept, PerceptSource, WhatKey};
use we_contracts::scales::{
    BearingKey, Feel, HearLevel, Medium, PerceptFlag, PerceptLevel, Sense, SightLevel, SmellLevel,
    VibrationLevel, Volume,
};
use we_core::id::ActorId;
use we_perception::senses::channels;
use we_perception::senses::light::{self, GestureSize};
use we_perception::senses::sound;

/// Door width that lets sight through a doorway, m (a 0.8 m leaf, Neufert) // [unverified]
pub const DOOR_W_M: f64 = 0.8;
/// Path loss through a closed door, dB (STC ~ 20 for a light door) // [unverified]
pub const DOOR_LOSS_DB: f64 = 20.0;
/// Weapon clash at 1 m, dB(A) (perception WEAPON_CLASH_DB) // [unverified]
pub const CLASH_DB: f64 = sound::WEAPON_CLASH_DB;
/// Frequency the sounds of a scene are damped at, Hz: the main speech band, the one
/// [`sound::AIR_ABSORPTION_DB_M`] is given for.
pub const SOUND_HZ: f64 = 1000.0;
/// Quiet ambient floor, dB(A) (rural night ~ 30 dB, WHO 2009).
pub const AMBIENT_DB: f64 = 35.0;
/// Contrast of a person against the scene (no smoke) // [unverified]
pub const CONTRAST: f64 = 1.0;
/// Fallback sound loss through a wall, dB (a single masonry wall, STC about 45) // [unverified]
pub const WALL_LOSS_DB: f64 = 45.0;

/// The room barrier of the scene between two points (w2 3.8 `room_barriers(rect, door_xy, closed,
/// door_loss_db, wall_loss_db, width)`): only indoors and when a room rectangle is set; the door
/// state is read now (a door opened during the scene lets sight through). None = no barrier.
pub fn barrier(
    s: &Scene,
    a: we_core::geo::Xy,
    b: we_core::geo::Xy,
) -> Option<we_contracts::perception::Barrier> {
    use we_perception::senses::rooms::{room_barriers, Door};
    let room = s.perception.room?;
    let door = s.door_xy.map(|at| Door {
        at,
        width_m: Some(crate::attend::door_width_m(s)),
        closed: !s.door_open,
        loss_db: s.config.door_loss_db,
    });
    let wall = s.perception.wall_loss_db.unwrap_or(WALL_LOSS_DB);
    room_barriers(room, door, wall).ok()?.between(a, b)
}

/// Contrast of a figure at distance d through the smoke of the scene room (w2 3.8 smoke cap):
/// Koschmieder `exp(-k c d)`; None when d is beyond the smoke visibility (3 / (sigma c)), i.e.
/// hidden. Clear air: the plain contrast.
pub fn smoke_contrast(s: &Scene, d: f64) -> Option<f64> {
    let c = s.fire.smoke_g_m3;
    if !(c > 0.0) {
        return Some(CONTRAST);
    }
    if we_environ::fire::smoke::visibility_m(c).is_some_and(|v| d > v) {
        return None;
    }
    Some(CONTRAST * light::smoke_contrast(c, d))
}

/// The eyes of an observer as the optics take them.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Eye {
    /// Acuity, 1 = 20/20, 0 = blind.
    pub sight: f64,
    /// Share of the light his eyes make use of.
    pub lux_factor: f64,
}

/// Sight level of a figure of height h at distance d for these eyes: light, smoke cap, barrier, forest
/// path (w2 3.7 / 3.8). `lux` is the light that falls on the seen one (`fire::lux_at` where he is).
pub fn sight_of(
    s: &Scene,
    eye: Eye,
    from: we_core::geo::Xy,
    to: we_core::geo::Xy,
    h: f64,
    lux: f64,
    moving: bool,
    face: bool,
) -> SightLevel {
    let d = from.dist(to).max(0.1);
    if barrier(s, from, to).is_some_and(|b| b.sight_blocked) {
        return SightLevel::None;
    }
    let Some(contrast) = smoke_contrast(s, d) else {
        return SightLevel::None;
    };
    light::forest_level(
        light::sight_level(
            d,
            h,
            lux * eye.lux_factor,
            contrast,
            eye.sight,
            moving,
            face,
        ),
        d,
        s.config.sight_path_m,
        moving,
    )
}

/// Perception store of the scene.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct PerceptionState {
    /// Attention carried from the last moment: observer -> focus.
    #[serde(with = "we_contracts::validate::pairs")]
    pub focus: BTreeMap<ActorId, ActorId>,
    /// Speech of the last moment: speaker -> volume.
    #[serde(with = "we_contracts::validate::pairs")]
    pub spoke: BTreeMap<ActorId, Volume>,
    /// Who heard whom in words over the scene (the talk ties at its end). Rumours read
    /// `KnowledgeScene::telling` instead.
    #[serde(with = "we_contracts::validate::pairs")]
    pub heard: BTreeMap<ActorId, BTreeSet<ActorId>>,
    /// Gestures made this moment: (by, what, size).
    pub gestures: Vec<(ActorId, String, u8)>,
    /// Battle background of the moment, dB at the arena centre.
    pub battle_db: Option<f64>,
    /// Last percepts handed out (for the policies): the noticed ones.
    #[serde(with = "we_contracts::validate::pairs")]
    pub last: Percepts,
    /// Unnoticed percepts carried to the next moment with their age (attention, w2 3.8).
    #[serde(with = "we_contracts::validate::pairs")]
    pub carry: BTreeMap<ActorId, Vec<(Percept, u8)>>,
    /// Door width, m (None until measured at scene start; hosts may preset it).
    pub door_width_m: Option<f64>,
    /// Hearing levels recorded per moment: (speaker, listener) -> level (w2 2.9 'heard').
    #[serde(with = "we_contracts::validate::pairs")]
    pub levels: BTreeMap<(ActorId, ActorId), HearLevel>,
    /// The room rectangle of the barriers (w2 3.8); hosts may preset a room smaller than the arena
    /// (people outside it are behind its walls). Indoors without a preset: the whole arena.
    #[serde(default)]
    pub room: Option<we_perception::senses::rooms::Room>,
    /// Wall loss of the room, dB, set at scene start (config or the fallback with a gap).
    #[serde(default)]
    pub wall_loss_db: Option<f64>,
    /// Battle sound sources of the moment (w2 2.1 bg_sources): one weapon clash at the midpoint of
    /// every engaged pair, (position, dB at 1 m).
    #[serde(default)]
    pub bg_sources: Vec<(we_core::geo::Xy, f64)>,
    /// (who, observer): who is hidden from the eyes of the observer; the host's marks, taken at scene start.
    #[serde(default)]
    pub hidden: BTreeSet<(ActorId, ActorId)>,
}

/// Battle sources (w2 3.8 before_inputs / resolve): the midpoint of every opposite-side pair of
/// the fight within max(reach_a, reach_b) (the weapon in hand, else the fist 0.7 m; plus both body
/// radii, the reach being measured between body edges) is one weapon clash at 1 m.
pub fn battle_sources(s: &Scene) -> Vec<(we_core::geo::Xy, f64)> {
    let Some(f) = s.fight.as_ref() else {
        return vec![];
    };
    let reach = crate::formations::weapons(s);
    let reach_of = |a: &ActorId| {
        reach
            .get(a)
            .map_or(geom::FIST_REACH_M, |g| g.reach_m.max(geom::FIST_REACH_M))
    };
    let r_of = |a: &ActorId| {
        s.actor(*a)
            .map_or(geom::body_radius_m(geom::DEFAULT_HEIGHT_M), |x| x.r_body())
    };
    let act = f.active();
    let mut out = Vec::new();
    for (i, a) in act.iter().enumerate() {
        for b in act.iter().skip(i + 1) {
            if f.sides.get(a) == f.sides.get(b) {
                continue;
            }
            let (Some(p), Some(q)) = (f.arena.pos.get(a), f.arena.pos.get(b)) else {
                continue;
            };
            if p.dist(*q) <= reach_of(a).max(reach_of(b)) + r_of(a) + r_of(b) {
                out.push((
                    we_core::geo::Xy::new((p.x + q.x) / 2.0, (p.y + q.y) / 2.0),
                    CLASH_DB,
                ));
            }
        }
    }
    out
}

/// Sound the air of the scene absorbs, dB/m; None while its temperature, humidity or pressure is unknown.
pub fn air_absorption(s: &Scene) -> Option<f64> {
    let e = s.env.as_ref()?;
    Some(sound::air_absorption_db_m(
        SOUND_HZ,
        e.air_c,
        e.humidity?,
        s.air_bar.filter(|p| *p > 0.0)?,
    ))
}

/// [`air_absorption`], or the reference air of [`sound::AIR_ABSORPTION_DB_M`] while it is unknown ([`pass`]
/// records the gap `perception.air_absorption`).
pub fn absorption_db_m(s: &Scene) -> f64 {
    air_absorption(s).unwrap_or(sound::AIR_ABSORPTION_DB_M)
}

/// Battle noise (w2 3.7) at the arena centre: the battle sources summed by energy.
pub fn battle_db(s: &Scene) -> Option<f64> {
    let centre = we_core::geo::Xy::new(s.side_m / 2.0, s.side_m / 2.0);
    battle_db_at(&battle_sources(s), centre, absorption_db_m(s))
}

/// Battle noise at a point from a source list, dB, in air that absorbs `absorption_db_m` (None = no battle).
pub fn battle_db_at(
    src: &[(we_core::geo::Xy, f64)],
    at: we_core::geo::Xy,
    absorption_db_m: f64,
) -> Option<f64> {
    if src.is_empty() {
        return None;
    }
    let levels: Vec<f64> = src
        .iter()
        .map(|(p, db)| sound::level_at(*db, p.dist(at).max(1.0), 0.0, absorption_db_m))
        .collect();
    Some(sound::energy_sum(&levels))
}

/// Background at a point, dB: the ambient floor plus the battle sources of the moment heard there.
/// Without sources (a host that sets only the centre level) the centre level is used.
pub fn background_at(s: &Scene, at: we_core::geo::Xy) -> f64 {
    let battle = if s.perception.bg_sources.is_empty() {
        s.perception.battle_db
    } else {
        battle_db_at(&s.perception.bg_sources, at, absorption_db_m(s))
    };
    sound::energy_sum(&[AMBIENT_DB, battle.unwrap_or(f64::NEG_INFINITY)])
}

pub(crate) fn bearing(me: &SceneActor, other: we_core::geo::Xy) -> BearingKey {
    let Some(p) = me.pos else {
        return BearingKey::Near;
    };
    // "near" within Hall's personal distance (w2 3.8), else the Spector sector
    if p.dist(other) <= geom::HALL_PERSONAL_M {
        return BearingKey::Near;
    }
    geom::rel_deg(p, me.facing, other).map_or(BearingKey::Near, BearingKey::from_relative_deg)
}

/// \[NEW\] A body near an observer, as the senses beyond the human ones meet it.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct NearBody {
    pub dist_m: f64,
    /// What the head of the observer is in, and what the body is in.
    pub me_in: Medium,
    pub it_in: Medium,
    pub sight_blocked: bool,
    pub smell_blocked: bool,
    /// It lives: a dead body or a thing shakes no ground and has no field.
    pub lives: bool,
    /// It is warmer than what is round it.
    pub warm: bool,
}

/// \[NEW\] What the senses beyond the human ones tell an awake observer of a native species of a body near him: the one
/// rule of the scenes and of the daily mode. A nose counts only where it is keener than the human one (what a
/// human smells of a person is not modelled).
pub fn beyond_human(
    me: &we_contracts::world::SpeciesProfile,
    near: &NearBody,
) -> Vec<PerceptLevel> {
    let reach = |x: Sense| crate::attend::reach_between(x, me.reach_m(x), near.me_in, near.it_in);
    let within = |x: Sense| {
        let r = reach(x);
        r > 0.0 && near.dist_m <= r
    };
    let mut out = Vec::new();
    if (near.lives && within(Sense::Vibration))
        || (!near.sight_blocked
            && (within(Sense::Echolocation)
                || (near.lives && within(Sense::Electroreception))
                || (near.warm && within(Sense::Heat))))
    {
        out.push(PerceptLevel::Vibration(VibrationLevel::Felt));
    }
    let r = reach(Sense::Smell);
    if me.reach_m(Sense::Smell) > Sense::Smell.human_reach_m()
        && !near.smell_blocked
        && near.dist_m <= r
    {
        out.push(PerceptLevel::Smell(
            if near.dist_m <= r * channels::CLEAR_SHARE {
                SmellLevel::Clear
            } else {
                SmellLevel::Faint
            },
        ));
    }
    out
}

/// `beyond_human` between two actors of a scene. Who died in it is still warm.
pub(crate) fn near_percepts(
    s: &Scene,
    me: &SceneActor,
    o: &SceneActor,
    d: f64,
    wall: Option<&Barrier>,
) -> Vec<PerceptLevel> {
    let Some(x) = &me.species else {
        return Vec::new();
    };
    let near = NearBody {
        dist_m: d,
        me_in: crate::attend::head_medium(s, me.id),
        it_in: crate::attend::head_medium(s, o.id),
        sight_blocked: wall.is_some_and(|b| b.sight_blocked),
        smell_blocked: wall.is_some_and(|b| b.smell_blocked),
        lives: o.alive,
        warm: true,
    };
    beyond_human(&x.profile, &near)
}

/// The base pass: sight and speech of every other actor on the arena, for every awake observer.
///
/// A seen actor is at his true distance (the 0.1 m floor of the optics is not a distance) and in the
/// scene place. A voice alone gives neither: an ear does not measure metres, and a speaker behind the
/// wall of the room (see [`barrier`]) is heard like one inside it, so `place` would be a guess.
/// Sight goes by the light that falls on the seen one.
pub fn pass(s: &mut Scene) -> Percepts {
    let voiceless = s.perception.spoke.keys().all(|a| {
        s.actor(*a)
            .is_none_or(|x| x.signal().sense() != Sense::Hearing)
    });
    if air_absorption(s).is_none() && !(voiceless && s.perception.bg_sources.is_empty()) {
        s.gap(LinkId::Perception, "perception.air_absorption", s.place);
    }
    let light: BTreeMap<ActorId, f64> = s
        .actors
        .values()
        .filter_map(|a| Some((a.id, crate::fire::lux_at(s, a.pos?).unwrap_or(0.0))))
        .collect();
    let mut out: Percepts = BTreeMap::new();
    let mut heard: Vec<(ActorId, ActorId)> = Vec::new();
    let actors: Vec<SceneActor> = s.actors.values().cloned().collect();
    // sounds reaching sleepers: (sleeper, percept, level dB, background dB, words)
    let mut at_sleepers: Vec<(ActorId, Percept, f64, f64, bool)> = Vec::new();
    for me in actors.iter().filter(|a| a.alive && !a.unconscious) {
        let Some(p) = me.pos else { continue };
        let bg = background_at(s, p);
        let mut list = Vec::new();
        for o in actors.iter().filter(|o| o.id != me.id) {
            let Some(q) = o.pos else { continue };
            let d = p.dist(q).max(0.1);
            let b = bearing(me, q);
            let mut flags = Vec::new();
            if me.known.contains_key(&o.id) {
                flags.push(PerceptFlag::Familiar);
            }
            if s.perception.focus.get(&me.id) == Some(&o.id) {
                flags.push(PerceptFlag::Focus);
            }
            if o.beast.as_ref().is_some_and(|x| x.carnivore && !x.tame) {
                flags.push(PerceptFlag::Threat);
            }
            let wall = barrier(s, p, q);
            if !me.asleep && !s.perception.hidden.contains(&(o.id, me.id)) {
                let lux = light.get(&o.id).copied().unwrap_or(0.0);
                let sight = sight_of(
                    s,
                    me.eye(),
                    p,
                    q,
                    o.height_m(),
                    lux,
                    false,
                    o.beast.is_none(),
                );
                if sight != SightLevel::None {
                    let strength = light::sight_strength(
                        d,
                        o.height_m(),
                        me.eye_lux(lux),
                        smoke_contrast(s, d).unwrap_or(0.0),
                        me.sight,
                    );
                    let mut fl = flags.clone();
                    if !matches!(sight, SightLevel::Face | SightLevel::Detail) {
                        fl.retain(|f| *f != PerceptFlag::Familiar);
                    }
                    list.push(Percept {
                        src: PerceptSource::Actor(o.id),
                        level: PerceptLevel::Sight(sight),
                        bearing: b,
                        what: vec![],
                        traits: vec![],
                        flags: fl,
                        strength,
                        dist_m: Some(p.dist(q)),
                        place: Some(s.place),
                    });
                }
            }
            if !me.asleep {
                for level in near_percepts(s, me, o, p.dist(q), wall.as_ref()) {
                    let place = matches!(level, PerceptLevel::Vibration(_)).then_some(s.place);
                    list.push(Percept {
                        src: PerceptSource::Actor(o.id),
                        level,
                        bearing: b,
                        what: vec![],
                        traits: vec![],
                        flags: flags.clone(),
                        strength: 1.0,
                        dist_m: None,
                        place,
                    });
                }
            }
            if let Some(v) = s.perception.spoke.get(&o.id) {
                let Some(mut t) = crate::attend::words_reach(s, o, me, *v, bg) else {
                    continue;
                };
                if t.level == HearLevel::Words && crate::attend::foreign(&o.langs, &me.langs, s.rng)
                {
                    t.level = HearLevel::Voice;
                    if let PerceptLevel::Hearing(l) = &mut t.percept {
                        *l = HearLevel::Voice;
                    }
                }
                let by_eye = matches!(t.percept, PerceptLevel::Sight(_));
                let pc = Percept {
                    src: PerceptSource::Actor(o.id),
                    level: t.percept,
                    bearing: b,
                    what: vec![],
                    traits: vec![],
                    flags: flags.clone(),
                    strength: t.strength,
                    dist_m: by_eye.then(|| p.dist(q)),
                    place: by_eye.then_some(s.place),
                };
                if let (true, Some(db)) = (me.asleep, t.at_ear_db) {
                    // a sleeper hears only what wakes him (the wake roll of the body, w2 3.10)
                    at_sleepers.push((me.id, pc, db, bg, t.level == HearLevel::Words));
                    continue;
                }
                if t.level == HearLevel::Words {
                    heard.push((me.id, o.id));
                }
                list.push(pc);
            }
        }
        out.insert(me.id, list);
    }
    // The clash of a fight reaches a sleeper like any other sound.
    for me in actors
        .iter()
        .filter(|a| a.alive && a.asleep && !a.unconscious)
    {
        let Some(p) = me.pos else { continue };
        let Some(db) = battle_db_at(&s.perception.bg_sources, p, absorption_db_m(s)) else {
            continue;
        };
        let clash = Percept {
            src: PerceptSource::Transient(0),
            level: PerceptLevel::Hearing(sound::hear_level(db, AMBIENT_DB, 0.0, false)),
            bearing: we_contracts::scales::BearingKey::Near,
            what: vec![],
            traits: vec![],
            flags: vec![],
            strength: 1.0,
            dist_m: None,
            place: None,
        };
        at_sleepers.push((me.id, clash, db, AMBIENT_DB, false));
    }
    for (me, mut pc, level_db, bg, words) in at_sleepers {
        if !level_db.is_finite() || !crate::body::wake_check(s, me, level_db, Some(bg), words) {
            continue;
        }
        if words {
            if let PerceptSource::Actor(o) = pc.src {
                heard.push((me, o));
            }
        }
        pc.flags.push(PerceptFlag::Woke);
        out.entry(me).or_default().push(pc);
    }
    for (h, t) in heard {
        s.perception.heard.entry(h).or_default().insert(t);
    }
    gestures(s, &mut out);
    out
}

fn gesture_size(n: u8) -> GestureSize {
    match n {
        0 => GestureSize::Big,
        1 => GestureSize::Hand,
        _ => GestureSize::Finger,
    }
}

/// Field of view of the gesture test, degrees (w2 3.8: gesture_seen(big, .., 360, ..)).
pub const GESTURE_FOV_DEG: f64 = 360.0;

/// Gestures (w2 3.8 perceive (1)): every observer on the arena with the gesturer in view (line
/// clear, light, smoke) sees it, field 360 deg; a sight percept of level figure with the gesture as
/// 'what'. No light value: a gap and no gesture is seen.
fn gestures(s: &mut Scene, out: &mut Percepts) {
    if s.perception.gestures.is_empty() {
        return;
    }
    let Some(ambient) = s.lux() else {
        s.gap(LinkId::Perception, "perception.gesture_no_lux", s.place);
        s.perception.gestures.clear();
        return;
    };
    let g = std::mem::take(&mut s.perception.gestures);
    for (by, what, size) in g {
        let Some(q) = s.pos(by) else { continue };
        // the light that falls on the one who makes the gesture
        let lux = crate::fire::lux_at(s, q).unwrap_or(ambient);
        let Ok(w) = WhatKey::new(what.clone()) else {
            continue;
        };
        for me in s
            .actors
            .values()
            .filter(|a| a.id != by && a.alive && !a.asleep && !a.unconscious)
        {
            let Some(p) = me.pos else { continue };
            let rel = geom::rel_deg(p, me.facing, q).unwrap_or(0.0);
            let cone = we_perception::senses::bearing::in_cone(rel, GESTURE_FOV_DEG);
            let d = p.dist(q);
            let blocked = barrier(s, p, q).is_some_and(|b| b.sight_blocked);
            let contrast = smoke_contrast(s, d);
            if contrast.is_some_and(|c| {
                light::gesture_seen_in(
                    d,
                    gesture_size(size),
                    me.eye_lux(lux),
                    c,
                    me.sight,
                    blocked,
                    cone,
                )
            }) {
                out.entry(me.id).or_default().push(Percept {
                    src: PerceptSource::Actor(by),
                    level: PerceptLevel::Sight(SightLevel::Figure),
                    bearing: bearing(me, q),
                    what: vec![w.clone()],
                    traits: vec![],
                    flags: vec![],
                    strength: 1.0,
                    dist_m: Some(d),
                    place: Some(s.place),
                });
            }
        }
    }
}

fn offer_palm(s: &Scene, a: ActorId) -> Vec<Target> {
    if s.actor(a).is_some_and(|x| x.able() && x.free_hands() > 0) {
        vec![Target::None]
    } else {
        vec![]
    }
}

/// Show the open palm (a gesture of peace, made big with the whole arm, w2 3.8).
fn apply_palm(s: &mut Scene, a: ActorId, _i: &Intent) -> ActionResult {
    s.perception.gestures.push((a, "open_palm".into(), 0));
    ActionResult {
        done: true,
        feel: Some(Feel::Done),
        public: Some(SceneEventKind::Gesture),
        ..Default::default()
    }
}

/// The perception link.
pub struct PerceptionLink;

impl Link for PerceptionLink {
    fn id(&self) -> LinkId {
        LinkId::Perception
    }
    fn scene_start(&self, s: &mut Scene, w: &mut LinkWorld<'_>) -> LinkResult<()> {
        let preset = s.perception.door_width_m;
        let room = s.perception.room;
        s.perception = PerceptionState {
            door_width_m: preset,
            room,
            ..Default::default()
        };
        let ids: Vec<ActorId> = s.actors.keys().copied().collect();
        for who in &ids {
            for o in ids
                .iter()
                .filter(|o| *o != who && w.state.hidden_from(*who, **o))
            {
                s.perception.hidden.insert((*who, *o));
            }
        }
        crate::attend::measure_door(s);
        if s.indoors {
            if s.perception.room.is_none() {
                s.perception.room = Some(we_perception::senses::rooms::Room {
                    x0: 0.0,
                    y0: 0.0,
                    x1: s.side_m,
                    y1: s.side_m,
                });
            }
            s.perception.wall_loss_db = Some(match s.config.wall_loss_db {
                Some(w) => w,
                None => {
                    s.gap(LinkId::Perception, "perception.no_wall_loss", s.place);
                    WALL_LOSS_DB
                }
            });
        } else if s.perception.room.is_some() {
            s.perception.wall_loss_db = Some(s.config.wall_loss_db.unwrap_or(WALL_LOSS_DB));
        }
        Ok(())
    }
    fn before_inputs(&self, s: &mut Scene) -> LinkResult<()> {
        s.perception.bg_sources = battle_sources(s);
        s.perception.battle_db = battle_db(s);
        Ok(())
    }
    /// The base pass (sight, hearing with the sleepers' wake rolls, gestures) at the start of the
    /// perceive point.
    fn sense(&self, s: &mut Scene, p: &mut Percepts) -> LinkResult<()> {
        let base = pass(s);
        for (k, v) in base {
            p.entry(k).or_default().extend(v);
        }
        // crackle and smoke of the fires, before attention chooses
        crate::fire::percepts(s, p);
        Ok(())
    }
    /// Recognition and attention over everything sensed and added by the chain so far.
    fn perceive(&self, s: &mut Scene, p: &mut Percepts) -> LinkResult<()> {
        crate::attend::attend(s, p);
        s.perception.last = p.clone();
        let now = s.start + we_core::time::Span::seconds(s.seconds.floor() as i64);
        for (obs, list) in p.iter() {
            s.knowledge.noticed.note(*obs, list, now);
        }
        Ok(())
    }
    /// Speech and attention of the moment are kept for the next pass.
    fn resolve(&self, s: &mut Scene, moves: &Moves) -> LinkResult<Vec<SceneEvent>> {
        s.perception.spoke.clear();
        s.perception.bg_sources = battle_sources(s);
        s.perception.battle_db = battle_db(s);
        // hearing levels of the moment's speakers, the other simultaneous speakers as maskers (w2 3.8)
        let speakers: Vec<(ActorId, Volume)> = moves
            .iter()
            .filter_map(|(a, m)| m.speech.map(|v| (*a, v)))
            .collect();
        s.perception.levels.clear();
        for (a, v) in &speakers {
            for (l, lvl) in crate::attend::hears(s, *a, *v, &speakers) {
                s.perception.levels.insert((*a, l), lvl);
            }
        }
        for (a, m) in moves {
            if let Some(v) = m.speech {
                s.perception.spoke.insert(*a, v);
            }
            if let Some(t) = m.target.actor() {
                s.perception.focus.insert(*a, t);
            }
        }
        Ok(vec![])
    }
    fn actions(&self) -> Vec<ActionDecl> {
        vec![ActionDecl {
            id: ActionId::ShowPalm,
            offer: Some(offer_palm),
            apply: apply_palm,
            hidden: false,
        }]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closer_is_louder() {
        let near = sound::level_at(
            sound::voice_db(Volume::Normal),
            1.0,
            0.0,
            sound::AIR_ABSORPTION_DB_M,
        );
        let far = sound::level_at(
            sound::voice_db(Volume::Normal),
            20.0,
            0.0,
            sound::AIR_ABSORPTION_DB_M,
        );
        assert!(near > far);
    }

    /// Thin air damps sound more: the scene takes the pressure of its own planet.
    #[test]
    fn the_air_of_the_place_damps_the_sound() {
        let mut s = crate::fixtures::scene("thin-sound");
        let here = air_absorption(&s).expect("known air");
        s.air_bar = Some(0.1);
        let thin = air_absorption(&s).expect("known air");
        assert!(here > 0.0 && thin > here, "{here} {thin}");
        s.air_bar = None;
        assert_eq!(air_absorption(&s), None);
        crate::fixtures::add(&mut s, 1, 5.0, 5.0);
        pass(&mut s);
        assert!(!s.has_gap("perception.air_absorption"), "nothing sounds");
        s.perception.bg_sources = vec![(we_core::geo::Xy::new(6.0, 5.0), CLASH_DB)];
        pass(&mut s);
        assert!(s.has_gap("perception.air_absorption"));
    }
}
