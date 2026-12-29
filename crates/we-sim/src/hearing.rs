//! \[NEW\] Whom a sound reaches in a settlement, and whom it wakes: the one hearing over places, for a word, a shout, a cry
//! for help and the noise of a scene. It goes from place to place over the links, loses by the way and by closed doors,
//! and ends where nothing is left above the quiet.
use crate::events::SimEvent;
use crate::oracles::WorldOracles;
use crate::state::WorldState;
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::keys::DoorId;
use we_contracts::scales::HearLevel;
use we_contracts::space::{Door, Link, PlaceGraph};
use we_core::id::{PersonId, PlaceId, SiteId};
use we_core::time::Instant;
use we_perception::senses::sound;
use we_space::graph::PathOpts;
use we_space::view::HALL_PERSONAL_M;

/// A sound at its source.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Sound {
    pub db_1m: f64,
    /// Words are in it.
    pub speech: bool,
    /// What the air of the place takes of it, dB per m (`sound::air_absorption_db_m`).
    pub absorption_db_m: f64,
}

/// Somebody a sound reaches.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Ear {
    pub who: PersonId,
    pub place: PlaceId,
    /// Level at his ear above his own loss, dB: the wake roll asks for it.
    pub db: f64,
    /// What it is to him when he is awake.
    pub level: HearLevel,
    /// The way of the sound, m.
    pub dist_m: f64,
    pub asleep: bool,
}

/// How the sound comes to a place: the way, m, and what doors took of it, dB.
type Way = (f64, f64);

/// The places the sound of `from` is above the quiet in, each by its loudest way: the loudest place is settled first, of
/// two as loud the lower id.
fn sweep(st: &WorldState, g: &PlaceGraph, from: PlaceId, sound: &Sound) -> BTreeMap<PlaceId, Way> {
    let opts = PathOpts::default();
    let level = |w: Way| sound::level_at(sound.db_1m, w.0.max(1.0), w.1, sound.absorption_db_m);
    let audible = |db: f64| {
        sound::hear_level(db, sound::AMBIENT_DEFAULT_DB, 0.0, sound.speech) > HearLevel::None
    };
    let doors: BTreeMap<DoorId, &Door> = g.doors.iter().map(|d| (d.id, d)).collect();
    let mut links: BTreeMap<PlaceId, Vec<(PlaceId, &Link)>> = BTreeMap::new();
    for l in &g.links {
        links.entry(l.a).or_default().push((l.b, l));
        links.entry(l.b).or_default().push((l.a, l));
    }
    // Loudness as an ordered key: the level in thousandths of a dB, the lower id last so that it is taken first.
    let key = |db: f64, p: PlaceId| ((db * 1000.0) as i64, std::cmp::Reverse(p));
    let mut open = BTreeSet::from([key(level((0.0, 0.0)), from)]);
    let mut best: BTreeMap<PlaceId, Way> = BTreeMap::from([(from, (0.0, 0.0))]);
    let mut done: BTreeMap<PlaceId, Way> = BTreeMap::new();
    while let Some((_, std::cmp::Reverse(p))) = open.pop_last() {
        let Some(way) = best.get(&p).copied().filter(|_| !done.contains_key(&p)) else {
            continue;
        };
        done.insert(p, way);
        for (n, l) in links.get(&p).into_iter().flatten() {
            // The graph knows how the door is built, the marks whether it stands open now.
            let door = l.door_id.and_then(|d| doors.get(&d)).map(|d| Door {
                state: st.marks.door_now(d.id),
                ..(*d).clone()
            });
            let loss = we_space::doors::sound_loss_db(l, door.as_ref(), false, None).0;
            let next = (way.0 + opts.weight(l), way.1 + loss.max(0.0));
            let db = level(next);
            if done.contains_key(n)
                || !audible(db)
                || best.get(n).is_some_and(|old| level(*old) >= db)
            {
                continue;
            }
            best.insert(*n, next);
            open.insert(key(db, *n));
        }
    }
    done
}

/// Everybody of the settlement whom a sound made at `place` reaches, in id order. A sleeper is listed with what reaches
/// him and is not woken (`wake_by`); the dead, the senseless and the deaf are not. `by`: who makes it. `near`: who is
/// spoken to by name stands within reach of a talk.
#[allow(clippy::too_many_arguments)]
pub fn ears(
    st: &WorldState,
    or: &WorldOracles,
    site: SiteId,
    place: PlaceId,
    by: Option<PersonId>,
    sound: &Sound,
    near: Option<PersonId>,
    at: Instant,
) -> Vec<Ear> {
    let g = or.place_graph(site);
    let ways = g.map_or_else(
        || BTreeMap::from([(place, (0.0, 0.0))]),
        |g| sweep(st, g, place, sound),
    );
    // Those of one place are as far apart as it is wide.
    let apart = g
        .and_then(|g| g.place(place).ok())
        .map_or(HALL_PERSONAL_M, crate::senses::apart_m);
    st.residents(site)
        .into_iter()
        .filter(|p| Some(*p) != by && crate::contacts::conscious(st, *p))
        .filter_map(|who| {
            let his = crate::agents::where_at(st, who, at)?;
            let (way_m, losses) = *ways.get(&his)?;
            let dist_m = match (his == place, near == Some(who)) {
                (true, true) => apart.min(HALL_PERSONAL_M),
                (true, false) => apart,
                (false, _) => way_m.max(1.0),
            };
            let loss = crate::senses::person_senses(st, or, who, at, true)?.hearing_loss_db?;
            let db = sound::level_at(sound.db_1m, dist_m, losses, sound.absorption_db_m);
            let level = sound::hear_level(db, sound::AMBIENT_DEFAULT_DB, loss, sound.speech);
            (level > HearLevel::None).then(|| Ear {
                who,
                place: his,
                db: db - loss.max(0.0),
                level,
                dist_m,
                asleep: !crate::contacts::awake_at(st, who, at),
            })
        })
        .collect()
}

/// Does the sound wake him at `at`: the wake roll of his body (`Body::hear_sound`), the only one outside a scene. Gives
/// whether he is awake now. Who wakes is free from this minute. The sleep of who is held by a scene is the scene's.
/// `speech`: words he can make out wake more easily than a noise.
pub fn wake_by(
    st: &mut WorldState,
    or: &WorldOracles,
    ear: &Ear,
    speech: bool,
    at: Instant,
    out: &mut Vec<SimEvent>,
) -> bool {
    let held = |p: &crate::state::Person| !p.core.alive || p.scene_held.is_some();
    if st.people.get(ear.who).is_none_or(held) {
        return false;
    }
    out.extend(crate::daily::catch_up_person(st, or, ear.who, at));
    let ctx = st.step_ctx(ear.who, at);
    let Some(p) = st.people.get_mut(ear.who).filter(|p| p.core.alive) else {
        return false;
    };
    let Some(b) = p.body.as_mut() else {
        return false;
    };
    if !b.asleep() {
        return b.vit.conscious();
    }
    // The event of the body is his own waking: nobody is told of it here.
    let quiet = Some(sound::AMBIENT_DEFAULT_DB);
    if !b.hear_sound(ear.db, speech, quiet, &ctx, &or.body, &mut Vec::new()) {
        return false;
    }
    let now = at.minute().0;
    let old = p.plan.busy_until;
    p.plan.busy_until = old.min(now);
    p.ext.woke = p.ext.woke.min(now);
    st.schedule_wake(ear.who, Some(old));
    true
}
