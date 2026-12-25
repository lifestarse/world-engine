//! The body timing port (requests/we-acts-social.md 6, DECISIONS 35): how long the short acts of the action
//! families take the body of a person as he is now, over the timing model of we-body (s06 3.23).

use we_body::locomotion::MoveEnv;
use we_checks::body_ref::REF_REACTION_MS;
use we_contracts::ports::{BodyTiming, TimedAct};
use we_contracts::scales::PlaceMedium;
use we_core::id::{ActorId, PersonId};
use we_core::time::Instant;
use we_sim::{WorldOracles, WorldState};

/// `BodyTiming` over the people of the world at one moment.
///
/// None for a creature (no timing model of its body here), a person nobody knows, one without a body, the
/// dead and the unconscious; for hand work of a body with no usable hand; for steps where nobody can say
/// what he walks on, or where he cannot walk. Sleep is not checked: the judges of the families refuse who
/// is asleep.
pub struct WorldTiming<'a> {
    pub st: &'a WorldState,
    pub or: &'a WorldOracles,
    pub at: Instant,
}

impl WorldTiming<'_> {
    /// The ground under a person: a level dry floor in a building, the open ground and the light of his site
    /// at an outdoor place or on the road. None = no whereabouts, a place no graph has, or a water place.
    fn ground(&self, who: PersonId) -> Option<MoveEnv> {
        let site = self.st.people.get(who)?.core.site;
        let row = self.st.whereabouts.where_is(ActorId::Person(who))?;
        if row.transit.is_none() {
            let place = self.or.place_graph(site)?.place(row.place).ok()?;
            if place.medium == PlaceMedium::Water {
                return None;
            }
            if place.is_indoors() {
                return Some(MoveEnv::default().on_floor());
            }
        }
        Some(MoveEnv::from_body_env(&we_sim::sky::outside_body_env(self.st, self.or, site, self.at)))
    }
}

impl BodyTiming for WorldTiming<'_> {
    fn action_seconds(&self, who: ActorId, act: TimedAct) -> Option<f64> {
        let pid = who.person()?;
        let body = self.st.people.get(pid)?.body.as_ref()?;
        if !body.vit.conscious() {
            return None;
        }
        let (ctx, params) = (self.st.step_ctx(pid, self.at), &self.or.body);
        let ground = match act {
            TimedAct::Step { .. } => self.ground(pid)?,
            TimedAct::Take | TimedAct::HandOver | TimedAct::DoorOpen | TimedAct::DoorClose | TimedAct::Bolt | TimedAct::KeyInLock => {
                if body.hold_limits(&ctx, params).hands == 0 {
                    return None;
                }
                MoveEnv::default()
            }
            TimedAct::Round => MoveEnv::default(),
        };
        // No act of the port reads the reaction time; the view carries the body's own all the same.
        let reaction_ms = REF_REACTION_MS / body.caps(&ctx, params).reaction.max(0.01);
        // The gear is in the mover (`load_frac`), so it counts once.
        let view = body.timing_view(we_sim::gear::gear_kg(self.st, pid), &ground, reaction_ms, &ctx, params);
        we_body::timing::timed_seconds(act, &view, params)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use we_body::types::{LocCause, Wound};
    use we_contracts::keys::{PlaceId, WoundId};
    use we_contracts::scales::{Light, PlaceKind, WoundKind};
    use we_contracts::space::{Place, PlaceGraph};
    use we_core::id::{CellId, CreatureId, SiteId};
    use we_core::scale::BodyPart;
    use we_sim::oracles::GraphRoads;
    use we_sim::{PersonInit, SiteState, WeatherOracle, WeatherSample};
    use we_space::graph::PathOpts;

    const ROOM: PlaceId = PlaceId(1);
    const STREET: PlaceId = PlaceId(2);
    const RIVER: PlaceId = PlaceId(3);
    const BY_HAND: [TimedAct; 6] = [TimedAct::Take, TimedAct::HandOver, TimedAct::DoorOpen, TimedAct::DoorClose, TimedAct::Bolt, TimedAct::KeyInLock];
    const STEP: TimedAct = TimedAct::Step { n: 10 };

    /// Hard frost and heavy snowfall, always.
    struct Snowy;

    impl WeatherOracle for Snowy {
        fn at(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<WeatherSample> {
            Some(WeatherSample { air_c: -10.0, rh: 0.6, wind_m_s: 1.0, cloud: 0.4, precip_mm_h: 2.0, snow_mm_h: 2.0 })
        }
    }

    fn spot(id: PlaceId, kind: PlaceKind, light: Light, medium: PlaceMedium) -> Place {
        Place { id, key: format!("p{}", id.0), kind, name: None, capacity: None, light, medium, cell: None, hide_spots: None, cover: None, area_m2: None, parent: None, address: None, tags: Vec::new(), sky_light: None, biome: None, sight_path_m: None }
    }

    /// A person of 30 in a room of a snowed-in settlement.
    fn town() -> (WorldState, WorldOracles, PersonId) {
        let (mut st, _) = crate::fixtures::world();
        let site = SiteId { cell: CellId(1), nth: 0 };
        st.add_site(SiteState::new(site, 50.0, 10.0, st.now));
        let mut or = WorldOracles::bare();
        let mut init = PersonInit::new("timing.me", site);
        init.age = Some(30.0);
        let (me, _) = st.add_person(&or, init).expect("person");
        st.whereabouts.place(ActorId::Person(me), ROOM, None, None).expect("placed");
        let g = PlaceGraph {
            seed: crate::fixtures::SEED,
            settlement: site,
            places: vec![spot(ROOM, PlaceKind::Room, Light::Indoor, PlaceMedium::Land), spot(STREET, PlaceKind::Street, Light::Outdoor, PlaceMedium::Land), spot(RIVER, PlaceKind::Water, Light::Outdoor, PlaceMedium::Water)],
            links: Vec::new(),
            doors: Vec::new(),
            home: None,
            work: None,
        };
        or.roads = Some(Arc::new(GraphRoads { graphs: [(site, g)].into_iter().collect(), opts: PathOpts::default() }));
        or.weather = Some(Arc::new(Snowy));
        (st, or, me)
    }

    fn secs(st: &WorldState, or: &WorldOracles, who: PersonId, act: TimedAct) -> Option<f64> {
        WorldTiming { st, or, at: st.now }.action_seconds(ActorId::Person(who), act)
    }

    /// REQ-SOC-6: cold hands slow the hand work and nothing else; a round lasts the same for everybody.
    #[test]
    fn the_seconds_are_those_of_this_body() {
        let (mut st, or, me) = town();
        st.people.get_mut(me).unwrap().body.as_mut().unwrap().thermal.hand_exposure = 0.0;
        let warm: Vec<f64> = BY_HAND.iter().map(|a| secs(&st, &or, me, *a).expect("a hale body can")).collect();
        let (step, round) = (secs(&st, &or, me, STEP).expect("he walks"), secs(&st, &or, me, TimedAct::Round));
        assert_eq!(round, Some(we_contracts::fight::ROUND_S));
        st.people.get_mut(me).unwrap().body.as_mut().unwrap().thermal.hand_exposure = 1.0;
        for (act, warm) in BY_HAND.into_iter().zip(warm) {
            let numb = secs(&st, &or, me, act).unwrap();
            assert!(warm > 0.0 && numb > 1.5 * warm && numb.is_finite(), "{act:?}: {warm} -> {numb}");
        }
        assert_eq!((secs(&st, &or, me, STEP), secs(&st, &or, me, TimedAct::Round)), (Some(step), round));
    }

    /// REQ-SOC-6: a step is walked where the person stands and with what he carries.
    #[test]
    fn a_step_knows_the_ground_and_the_load() {
        let (mut st, or, me) = town();
        let who = ActorId::Person(me);
        let stand = |st: &mut WorldState, at: PlaceId| {
            let mut row = st.whereabouts.where_is(who).expect("placed").clone();
            row.place = at;
            st.whereabouts = we_space::whereabouts::WhereaboutsRegistry::from_rows([row]).expect("one row");
        };
        let floor = secs(&st, &or, me, STEP).expect("a floor");
        let door = secs(&st, &or, me, TimedAct::DoorOpen);
        st.people.get_mut(me).unwrap().ext.gear.insert("mail".into(), 1);
        let loaded = secs(&st, &or, me, STEP).expect("a floor");
        assert!(we_sim::gear::gear_kg(&st, me) > 0.0 && loaded > floor, "{floor} -> {loaded}");
        assert_eq!(secs(&st, &or, me, TimedAct::DoorOpen), door, "a load does not slow the hands");
        stand(&mut st, STREET);
        let snow = secs(&st, &or, me, STEP).expect("a street");
        assert!(snow > loaded, "{loaded} -> {snow}");
        stand(&mut st, RIVER);
        assert_eq!(secs(&st, &or, me, STEP), None, "no steps in water of unknown depth");
        stand(&mut st, PlaceId(99));
        assert_eq!(secs(&st, &or, me, STEP), None, "nobody knows this ground");
        assert_eq!(secs(&st, &or, me, TimedAct::DoorOpen), door, "the hands do not ask for it");
    }

    /// REQ-SOC-6: what the body cannot do, and a body nobody knows, has no seconds: neither infinity nor
    /// those of a reference body.
    #[test]
    fn who_cannot_act_has_no_seconds() {
        let (mut st, or, me) = town();
        let all = || BY_HAND.into_iter().chain([TimedAct::Round, STEP]);
        let t = WorldTiming { st: &st, or: &or, at: st.now };
        for who in [ActorId::Person(PersonId(me.0 ^ 1)), ActorId::Creature(CreatureId(me.0))] {
            for act in all() {
                assert_eq!(t.action_seconds(who, act), None, "{who:?} {act:?}");
            }
        }
        let whole = st.people.get(me).unwrap().body.clone();
        let now = st.now;
        for (k, arm) in [BodyPart::LeftArm, BodyPart::RightArm].into_iter().enumerate() {
            st.people.get_mut(me).unwrap().body.as_mut().unwrap().wounds.push(Wound::new(WoundId(k as u64 + 1), arm, WoundKind::Cut, 5, 0.0, now));
        }
        for act in BY_HAND {
            assert_eq!(secs(&st, &or, me, act), None, "no arm left: {act:?}");
        }
        assert!(secs(&st, &or, me, STEP).is_some(), "he still walks");
        st.people.get_mut(me).unwrap().body = whole;
        st.people.get_mut(me).unwrap().body.as_mut().unwrap().vit.loc_cause = Some(LocCause::Shock);
        assert!(all().all(|act| secs(&st, &or, me, act).is_none()), "unconscious");
        st.people.get_mut(me).unwrap().body = None;
        assert!(all().all(|act| secs(&st, &or, me, act).is_none()), "no body");
    }
}
