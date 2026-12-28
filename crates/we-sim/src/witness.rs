//! \[NEW\] Who perceives a deed outside a scene. A scene has its own list, from its own percepts
//! (`law::how_witnessed`).
use crate::oracles::WorldOracles;
use crate::state::WorldState;
use we_contracts::effect::OffenceKind;
use we_contracts::scales::ForcedCause;
use we_core::id::{ActorId, PersonId};
use we_core::time::Instant;

/// The persons a deed has made its witnesses, and what its victim knows.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Perceivers {
    pub witnesses: Vec<PersonId>,
    /// The victim perceived who did it.
    pub victim: bool,
    /// False: nobody knows the light, so nobody is taken to have seen anything (the caller records the gap).
    pub light_known: bool,
}

/// Alive, awake and conscious (`contacts::awake_at`; an unconsciousness of the world's own marks counts too).
fn able(st: &WorldState, pid: PersonId, at: Instant) -> bool {
    st.people.get(pid).is_some_and(|p| p.core.alive)
        && crate::contacts::awake_at(st, pid, at)
        && st.marks.forced_of(ActorId::Person(pid), at) != Some(ForcedCause::Unconscious)
}

/// Deeds with a voice in them, the cry of the victim or the words of the offender. A voice makes a witness, a mere
/// noise does not (w1 3.24, `law::how_witnessed`), so a theft and a thing broken in the dark have none.
fn has_a_voice(k: OffenceKind) -> bool {
    use OffenceKind as K;
    matches!(
        k,
        K::Struck
            | K::Wounded
            | K::Killed
            | K::Tortured
            | K::Confined
            | K::Abducted
            | K::Robbed
            | K::Insulted
    )
}

/// Everybody awake at the place of the actor who can see him by the light there, or hears the voice of the deed. From
/// whom he is hidden, that one cannot tell who did it, whatever he hears.
/// The length of a room does not matter: at the weakest light in which an eye sees at all (0.0005 lx, 30') a
/// person of 1.7 m is a figure up to 24 m.
pub fn perceivers(
    st: &WorldState,
    or: &WorldOracles,
    kind: OffenceKind,
    actor: PersonId,
    victim: Option<PersonId>,
    at: Instant,
) -> Perceivers {
    let me = ActorId::Person(actor);
    let (Some(place), Some(site)) = (
        st.whereabouts.place_of(me),
        st.people.get(actor).map(|p| p.core.site),
    ) else {
        return Perceivers {
            light_known: true,
            ..Perceivers::default()
        };
    };
    let lux = crate::sky::lux_in(st, or, site, Some(place), at);
    let light = lux.is_some_and(|l| we_perception::senses::light::acuity(l, 1.0, 1.0).is_some());
    let perceives = |p: PersonId| {
        (light || has_a_voice(kind)) && able(st, p, at) && !st.hidden_from(me, ActorId::Person(p))
    };
    let here: Vec<PersonId> = st
        .whereabouts
        .who_at(place)
        .into_iter()
        .filter_map(|a| a.person())
        .filter(|p| *p != actor)
        .collect();
    Perceivers {
        witnesses: here
            .iter()
            .copied()
            .filter(|p| Some(*p) != victim && perceives(*p))
            .collect(),
        victim: victim.is_some_and(|v| here.contains(&v) && perceives(v)),
        light_known: lux.is_some(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::law::{deed_key, in_custody, step, take_new, RawCase};
    use crate::oracles::GraphRoads;
    use crate::tests::{oracles, site_a, spot, world};
    use std::sync::Arc;
    use we_body::needs::SleepAnchor;
    use we_contracts::keys::FactId;
    use we_contracts::scales::{Light, PlaceKind};
    use we_contracts::space::PlaceGraph;
    use we_core::id::{PlaceId, WorldSeed};

    const ROOM: PlaceId = PlaceId(900);

    #[derive(Copy, Clone, Debug, PartialEq)]
    enum Other {
        Awake,
        Asleep,
        Dead,
        Unconscious,
    }

    /// The offender (2), his victim (3) and one other (4) in a room under this outdoor light.
    fn room(lux: Option<f64>, other: Other) -> (WorldState, WorldOracles, Vec<PersonId>) {
        let mut or = oracles(false);
        or.bare_lux = lux;
        let places = vec![spot(ROOM, PlaceKind::Room, Light::Indoor)];
        let graph = PlaceGraph {
            seed: WorldSeed(1),
            settlement: site_a(),
            places,
            links: Vec::new(),
            doors: Vec::new(),
            home: None,
            work: None,
        };
        or.roads = Some(Arc::new(GraphRoads {
            graphs: [(site_a(), graph)].into_iter().collect(),
            opts: Default::default(),
        }));
        let (mut st, ids) = world(51, &or);
        let now = st.now;
        for who in [ids[2], ids[3], ids[4]] {
            st.whereabouts
                .relocate(ActorId::Person(who), ROOM, None, now);
            let p = st.people.get_mut(who).expect("person");
            let t = p.body_min(now).expect("body");
            let asleep = who == ids[4] && other == Other::Asleep;
            p.core.alive = who != ids[4] || other != Other::Dead;
            p.body.as_mut().expect("body").needs.sleep = if asleep {
                SleepAnchor {
                    asleep: true,
                    since: t - 60.0,
                    s0: 0.5,
                    until: t + 300.0,
                    q: None,
                }
            } else {
                SleepAnchor::awake(t - 60.0, 0.2)
            };
        }
        if other == Other::Unconscious {
            st.marks
                .forced
                .insert(ActorId::Person(ids[4]), (ForcedCause::Unconscious, now));
        }
        (st, or, ids)
    }

    #[test]
    fn only_who_can_perceive_is_a_witness() {
        use OffenceKind::{Stole, Struck};
        // Indoors the light is 0.002 of the light outside: 20 lx by day, 0.0004 lx (less than an eye needs) by 0.2 lx.
        let (day, dark) = (Some(10_000.0), Some(0.2));
        for (lux, other, kind, witness, victim) in [
            (day, Other::Awake, Stole, true, true),
            (day, Other::Asleep, Stole, false, true),
            (day, Other::Asleep, Struck, false, true),
            (day, Other::Dead, Struck, false, true),
            (day, Other::Unconscious, Struck, false, true),
            (dark, Other::Awake, Stole, false, false),
            (dark, Other::Awake, Struck, true, true),
            (dark, Other::Asleep, Struck, false, true),
            (None, Other::Awake, Stole, false, false),
            (None, Other::Awake, Struck, true, true),
        ] {
            let (st, or, ids) = room(lux, other);
            let got = perceivers(&st, &or, kind, ids[2], Some(ids[3]), st.now);
            let want = Perceivers {
                witnesses: if witness { vec![ids[4]] } else { Vec::new() },
                victim,
                light_known: lux.is_some(),
            };
            assert_eq!(
                got, want,
                "{lux:?} lx outside, the other {other:?}, {kind:?}"
            );
        }
    }

    #[test]
    fn who_is_elsewhere_or_hides_is_not_perceived() {
        let (mut st, or, ids) = room(Some(10_000.0), Other::Awake);
        let (me, now) = (ActorId::Person(ids[2]), st.now);
        let ask = |st: &WorldState, kind| perceivers(st, &or, kind, ids[2], Some(ids[3]), now);
        let nobody = Perceivers {
            light_known: true,
            ..Perceivers::default()
        };
        // Hidden from one: only the other can tell who it was.
        st.marks.set_hidden(me, Some(ActorId::Person(ids[3])), true);
        st.marks.hidden_since.insert(me, now);
        assert_eq!(
            ask(&st, OffenceKind::Struck),
            Perceivers {
                witnesses: vec![ids[4]],
                victim: false,
                light_known: true
            }
        );
        st.marks.set_hidden(me, None, true);
        st.marks.hidden_since.insert(me, now);
        assert_eq!(ask(&st, OffenceKind::Struck), nobody);
        st.marks.set_hidden(me, None, false);
        assert_eq!(ask(&st, OffenceKind::Stole).witnesses, [ids[4]]);
        // The victim and the other are in another room.
        for who in [ids[3], ids[4]] {
            st.whereabouts
                .relocate(ActorId::Person(who), PlaceId(901), None, now);
        }
        assert_eq!(ask(&st, OffenceKind::Struck), nobody);
    }

    /// To the end: a theft in the dark beside a sleeper has nobody to tell of it. No step, no arrest, no knowledge.
    #[test]
    fn a_theft_nobody_perceived_ends_unknown() {
        let (mut st, or, ids) = room(Some(0.2), Other::Asleep);
        let now = st.now;
        let got = perceivers(&st, &or, OffenceKind::Stole, ids[2], Some(ids[3]), now);
        let raw = RawCase {
            witnesses: got.witnesses,
            victim_perceived: got.victim,
            ..RawCase::new(now, OffenceKind::Stole, ids[2], Some(ids[3]), site_a())
        };
        let key = FactId::new(deed_key(&raw)).expect("key");
        crate::law::record_offence(&mut st, raw);
        take_new(&mut st);
        assert!(st.society.cases[0].steps.is_empty());
        let day = st.clock_of(ids[2]).local(now).day;
        step(&mut st, &or, site_a(), day, now);
        assert!(st.society.cases[0].closed && !in_custody(&st, ids[2]));
        for who in &ids {
            assert!(
                st.knowledge
                    .belief(ActorId::Person(*who), &key, now)
                    .is_none(),
                "{who:?}"
            );
        }
    }
}
