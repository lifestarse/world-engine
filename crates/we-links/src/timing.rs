//! The body timing port (requests/we-acts-social.md 6, DECISIONS 64): how long the short acts of the action
//! families take the body of a person as he is now, over the timing model of we-body (s06 3.23).

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_body::locomotion::MoveEnv;
use we_body::params::BodyParams;
use we_body::timing::{ActionKind, TimingView};
use we_checks::body_ref::REF_REACTION_MS;
use we_contracts::ports::{BodyTiming, TimedAct};
use we_contracts::scales::{PersonSlot, PlaceMedium};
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
    /// The ground under a person: a level floor in a building, the open ground and the light of his place
    /// outdoors, each with the flood that stands on it, or the ground of his site on the road. None = no
    /// whereabouts, a place no graph has, or a water place.
    fn ground(&self, who: PersonId) -> Option<MoveEnv> {
        let site = self.st.people.get(who)?.core.site;
        let row = self.st.whereabouts.where_is(ActorId::Person(who))?;
        if row.transit.is_none() {
            let here = we_sim::agents::where_at(self.st, who, self.at)?;
            let place = self.or.place_graph(site)?.place(here).ok()?;
            if place.medium == PlaceMedium::Water {
                return None;
            }
            if place.is_indoors() {
                let water = we_sim::flood::at(self.st, site, here, self.at);
                return Some(we_sim::flood::wet_ground(
                    MoveEnv::default().on_floor(),
                    water,
                ));
            }
            return Some(MoveEnv::from_body_env(&we_sim::sky::outside_body_env_at(
                self.st, self.or, site, here, self.at,
            )));
        }
        Some(MoveEnv::from_body_env(&we_sim::sky::outside_body_env(
            self.st, self.or, site, self.at,
        )))
    }
}

impl BodyTiming for WorldTiming<'_> {
    fn action_seconds(&self, who: ActorId, act: TimedAct) -> Option<f64> {
        let pid = who.person()?;
        let body = self.st.people.get(pid)?.body.as_ref()?;
        // Only a walk reads the ground: the hands do not ask what is under the feet.
        let ground = match act {
            TimedAct::Step { .. } => self.ground(pid)?,
            _ => MoveEnv::default(),
        };
        // No act of the port reads the reaction time; the view carries the body's own all the same.
        let reaction_ms = REF_REACTION_MS
            / body
                .caps(&self.st.step_ctx(pid, self.at), &self.or.body)
                .reaction
                .max(0.01);
        PersonTiming::new(self.st, self.or, who, self.at, &ground, reaction_ms)?
            .action_seconds(who, act)
    }
}

/// \[NEW\] Seconds a body needs to draw a thing from each carry slot and to stow one into it (w2 3.12,
/// s09 3.18 `draw:<slot>`, `stow:<slot>`). A slot nothing is drawn from (the hand, what is worn) has none.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct HandSeconds {
    pub draw: BTreeMap<PersonSlot, f64>,
    pub stow: BTreeMap<PersonSlot, f64>,
}

impl HandSeconds {
    pub fn of(view: &TimingView, params: &BodyParams) -> HandSeconds {
        let by_slot = |verb: &str| {
            PersonSlot::ALL
                .iter()
                .filter_map(|sl| {
                    Some((
                        *sl,
                        we_body::timing::item_seconds(&format!("{verb}:{sl}"), view, params)?,
                    ))
                })
                .collect()
        };
        HandSeconds {
            draw: by_slot("draw"),
            stow: by_slot("stow"),
        }
    }
}

/// The timing of one person at one moment on a ground the caller knows: the view of the body is built once,
/// with the carried gear.
#[derive(Clone, Debug)]
pub struct PersonTiming<'a> {
    who: ActorId,
    view: TimingView,
    conscious: bool,
    /// Hands that can grasp.
    hands: u8,
    params: &'a BodyParams,
}

impl<'a> PersonTiming<'a> {
    /// `ground` is what is under his feet, without a load (`MoveEnv::load_kg` 0): the gear is in the mover
    /// (`load_frac`), so it counts once. None = a creature, a person nobody knows, or one without a body.
    /// The load is what the registry and the counters say he carries (`we_sim::gear::gear_kg`); a scene that
    /// holds his things weighs them itself (`new_loaded`).
    pub fn new(
        st: &WorldState,
        or: &'a WorldOracles,
        who: ActorId,
        at: Instant,
        ground: &MoveEnv,
        reaction_ms: f64,
    ) -> Option<PersonTiming<'a>> {
        PersonTiming::new_loaded(
            st,
            or,
            who,
            at,
            ground,
            reaction_ms,
            we_sim::gear::gear_kg(st, who.person()?),
        )
    }

    /// The same with the load given, kg (in a scene `Scene::load_kg`).
    pub fn new_loaded(
        st: &WorldState,
        or: &'a WorldOracles,
        who: ActorId,
        at: Instant,
        ground: &MoveEnv,
        reaction_ms: f64,
        load_kg: f64,
    ) -> Option<PersonTiming<'a>> {
        let pid = who.person()?;
        let body = st.people.get(pid)?.body.as_ref()?;
        let (ctx, params) = (st.step_ctx(pid, at), &or.body);
        let g = or.gravity_ms2();
        Some(PersonTiming {
            who,
            view: body
                .timing_view(load_kg, ground, reaction_ms, &ctx, params)
                .with_g(g),
            conscious: body.vit.conscious(),
            hands: body.hold_limits(g, &ctx, params).hands,
            params,
        })
    }

    /// Seconds of any timed action by the table of we-body, whether or not he can do it now: infinite where
    /// he has no speed for it.
    pub fn kind_seconds(&self, kind: &ActionKind) -> f64 {
        we_body::timing::action_seconds(kind, &self.view, self.params)
    }

    /// The seconds of drawing and stowing with these hands.
    pub fn hand_seconds(&self) -> HandSeconds {
        HandSeconds::of(&self.view, self.params)
    }
}

impl BodyTiming for PersonTiming<'_> {
    fn action_seconds(&self, who: ActorId, act: TimedAct) -> Option<f64> {
        if who != self.who || !self.conscious {
            return None;
        }
        let by_hand = match act {
            TimedAct::Take
            | TimedAct::HandOver
            | TimedAct::DoorOpen
            | TimedAct::DoorClose
            | TimedAct::Bolt
            | TimedAct::KeyInLock => true,
            TimedAct::Round | TimedAct::Step { .. } => false,
        };
        if by_hand && self.hands == 0 {
            return None;
        }
        we_body::timing::timed_seconds(act, &self.view, self.params)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use we_body::locomotion::Ground;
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
    const BY_HAND: [TimedAct; 6] = [
        TimedAct::Take,
        TimedAct::HandOver,
        TimedAct::DoorOpen,
        TimedAct::DoorClose,
        TimedAct::Bolt,
        TimedAct::KeyInLock,
    ];
    const STEP: TimedAct = TimedAct::Step { n: 10 };

    /// Hard frost and heavy snowfall, always.
    struct Snowy;

    impl WeatherOracle for Snowy {
        fn at(&self, _lat: f64, _lon: f64, _at: Instant) -> Option<WeatherSample> {
            Some(WeatherSample {
                air_c: -10.0,
                rh: 0.6,
                wind_m_s: 1.0,
                cloud: 0.4,
                precip_mm_h: 2.0,
                snow_mm_h: 2.0,
                fog: false,
            })
        }
    }

    fn spot(id: PlaceId, kind: PlaceKind, light: Light, medium: PlaceMedium) -> Place {
        Place {
            id,
            key: format!("p{}", id.0),
            kind,
            name: None,
            capacity: None,
            light,
            medium,
            cell: None,
            hide_spots: None,
            cover: None,
            area_m2: None,
            parent: None,
            address: None,
            tags: Vec::new(),
            sky_light: None,
            biome: None,
            sight_path_m: None,
        }
    }

    /// A person of 30 in a room of a snowed-in settlement.
    fn town() -> (WorldState, WorldOracles, PersonId) {
        let (mut st, _) = crate::fixtures::world();
        let site = SiteId {
            cell: CellId(1),
            nth: 0,
        };
        st.add_site(SiteState::new(site, 50.0, 10.0, st.now, 1440));
        let mut or = WorldOracles::bare();
        let mut init = PersonInit::new("timing.me", site);
        init.age = Some(30.0);
        let (me, _) = st.add_person(&or, init).expect("person");
        st.whereabouts
            .place(ActorId::Person(me), ROOM, None, None)
            .expect("placed");
        let g = PlaceGraph {
            seed: crate::fixtures::SEED,
            settlement: site,
            places: vec![
                spot(ROOM, PlaceKind::Room, Light::Indoor, PlaceMedium::Land),
                spot(STREET, PlaceKind::Street, Light::Outdoor, PlaceMedium::Land),
                spot(RIVER, PlaceKind::Water, Light::Outdoor, PlaceMedium::Water),
            ],
            links: Vec::new(),
            doors: Vec::new(),
            home: None,
            work: None,
        };
        or.roads = Some(Arc::new(GraphRoads {
            graphs: [(site, g)].into_iter().collect(),
            opts: PathOpts::default(),
        }));
        or.weather = Some(Arc::new(Snowy));
        (st, or, me)
    }

    fn secs(st: &WorldState, or: &WorldOracles, who: PersonId, act: TimedAct) -> Option<f64> {
        WorldTiming { st, or, at: st.now }.action_seconds(ActorId::Person(who), act)
    }

    /// A mail shirt on him, a thing of the registry as in the world.
    fn wear_mail(st: &mut WorldState, who: PersonId) {
        let mail = we_contracts::keys::GoodId::new("mail").expect("a key");
        st.people.get_mut(who).unwrap().econ.stock.0.insert(mail, 1);
        assert_eq!(
            we_sim::gear::materialize_items(st, who).0,
            1,
            "one thing made of the count"
        );
    }

    /// REQ-SOC-6: cold hands slow the hand work and nothing else; a round lasts the same for everybody.
    #[test]
    fn the_seconds_are_those_of_this_body() {
        let (mut st, or, me) = town();
        st.people
            .get_mut(me)
            .unwrap()
            .body
            .as_mut()
            .unwrap()
            .thermal
            .hand_exposure = 0.0;
        let warm: Vec<f64> = BY_HAND
            .iter()
            .map(|a| secs(&st, &or, me, *a).expect("a hale body can"))
            .collect();
        let (step, round) = (
            secs(&st, &or, me, STEP).expect("he walks"),
            secs(&st, &or, me, TimedAct::Round),
        );
        assert_eq!(round, Some(we_contracts::fight::ROUND_S));
        st.people
            .get_mut(me)
            .unwrap()
            .body
            .as_mut()
            .unwrap()
            .thermal
            .hand_exposure = 1.0;
        for (act, warm) in BY_HAND.into_iter().zip(warm) {
            let numb = secs(&st, &or, me, act).unwrap();
            assert!(
                warm > 0.0 && numb > 1.5 * warm && numb.is_finite(),
                "{act:?}: {warm} -> {numb}"
            );
        }
        assert_eq!(
            (
                secs(&st, &or, me, STEP),
                secs(&st, &or, me, TimedAct::Round)
            ),
            (Some(step), round)
        );
    }

    /// REQ-SOC-6: a step is walked where the person stands and with what he carries.
    #[test]
    fn a_step_knows_the_ground_and_the_load() {
        let (mut st, or, me) = town();
        let who = ActorId::Person(me);
        let stand = |st: &mut WorldState, at: PlaceId| {
            let mut row = st.whereabouts.where_is(who).expect("placed").clone();
            row.place = at;
            st.whereabouts =
                we_space::whereabouts::WhereaboutsRegistry::from_rows([row]).expect("one row");
        };
        let floor = secs(&st, &or, me, STEP).expect("a floor");
        let door = secs(&st, &or, me, TimedAct::DoorOpen);
        wear_mail(&mut st, me);
        let loaded = secs(&st, &or, me, STEP).expect("a floor");
        assert!(
            we_sim::gear::gear_kg(&st, me) > 0.0 && loaded > floor,
            "{floor} -> {loaded}"
        );
        assert_eq!(
            secs(&st, &or, me, TimedAct::DoorOpen),
            door,
            "a load does not slow the hands"
        );
        stand(&mut st, STREET);
        let snow = secs(&st, &or, me, STEP).expect("a street");
        assert!(snow > loaded, "{loaded} -> {snow}");
        stand(&mut st, RIVER);
        assert_eq!(
            secs(&st, &or, me, STEP),
            None,
            "no steps in water of unknown depth"
        );
        stand(&mut st, PlaceId(99));
        assert_eq!(secs(&st, &or, me, STEP), None, "nobody knows this ground");
        assert_eq!(
            secs(&st, &or, me, TimedAct::DoorOpen),
            door,
            "the hands do not ask for it"
        );
    }

    /// REQ-SOC-6: what the body cannot do, and a body nobody knows, has no seconds: neither infinity nor
    /// those of a reference body.
    #[test]
    fn who_cannot_act_has_no_seconds() {
        let (mut st, or, me) = town();
        let all = || BY_HAND.into_iter().chain([TimedAct::Round, STEP]);
        let t = WorldTiming {
            st: &st,
            or: &or,
            at: st.now,
        };
        for who in [
            ActorId::Person(PersonId(me.0 ^ 1)),
            ActorId::Creature(CreatureId(me.0)),
        ] {
            for act in all() {
                assert_eq!(t.action_seconds(who, act), None, "{who:?} {act:?}");
            }
        }
        let whole = st.people.get(me).unwrap().body.clone();
        let now = st.now;
        for (k, arm) in [BodyPart::LeftArm, BodyPart::RightArm]
            .into_iter()
            .enumerate()
        {
            st.people
                .get_mut(me)
                .unwrap()
                .body
                .as_mut()
                .unwrap()
                .wounds
                .push(Wound::new(
                    WoundId(k as u64 + 1),
                    arm,
                    WoundKind::Cut,
                    5,
                    0.0,
                    now,
                ));
        }
        for act in BY_HAND {
            assert_eq!(secs(&st, &or, me, act), None, "no arm left: {act:?}");
        }
        assert!(secs(&st, &or, me, STEP).is_some(), "he still walks");
        st.people.get_mut(me).unwrap().body = whole;
        st.people
            .get_mut(me)
            .unwrap()
            .body
            .as_mut()
            .unwrap()
            .vit
            .loc_cause = Some(LocCause::Shock);
        assert!(
            all().all(|act| secs(&st, &or, me, act).is_none()),
            "unconscious"
        );
        st.people.get_mut(me).unwrap().body = None;
        assert!(
            all().all(|act| secs(&st, &or, me, act).is_none()),
            "no body"
        );
    }

    /// REQ-SOC-6: the port and `kind_seconds` read one view: this body, its gear and the ground given.
    #[test]
    fn a_person_is_timed_by_the_view_of_his_body() {
        let (mut st, or, me) = town();
        let who = ActorId::Person(me);
        wear_mail(&mut st, me);
        st.people
            .get_mut(me)
            .unwrap()
            .body
            .as_mut()
            .unwrap()
            .thermal
            .hand_exposure = 0.5;
        let floor = MoveEnv::default().on_floor();
        let snow = MoveEnv {
            ground: Ground::DeepSnow,
            ..MoveEnv::default()
        };
        let view = st
            .people
            .get(me)
            .unwrap()
            .body
            .as_ref()
            .unwrap()
            .timing_view(
                we_sim::gear::gear_kg(&st, me),
                &snow,
                240.0,
                &st.step_ctx(me, st.now),
                &or.body,
            );
        let t = PersonTiming::new(&st, &or, who, st.now, &snow, 240.0).expect("a body");
        let pairs = [
            (TimedAct::Take, ActionKind::Take),
            (TimedAct::HandOver, ActionKind::HandOver),
            (TimedAct::DoorOpen, ActionKind::DoorOpen),
            (TimedAct::DoorClose, ActionKind::DoorClose),
            (TimedAct::Bolt, ActionKind::Bolt),
            (TimedAct::KeyInLock, ActionKind::KeyInLock),
            (STEP, ActionKind::Step { n: 10 }),
        ];
        for (act, kind) in pairs {
            let s = we_body::timing::action_seconds(&kind, &view, &or.body);
            assert_eq!(
                (t.action_seconds(who, act), t.kind_seconds(&kind)),
                (Some(s), s),
                "{act:?}"
            );
        }
        let easy = PersonTiming::new(&st, &or, who, st.now, &floor, 240.0).expect("a body");
        assert!(
            t.action_seconds(who, STEP).expect("he walks")
                > easy.action_seconds(who, STEP).expect("he walks"),
            "deep snow slows the step"
        );
        assert_eq!(
            t.action_seconds(who, TimedAct::DoorOpen),
            easy.action_seconds(who, TimedAct::DoorOpen),
            "and not the hands"
        );
    }

    /// REQ-SOC-6: a view answers for its own person only, and a time that is not finite is no answer.
    #[test]
    fn a_person_is_not_timed_for_another_nor_for_ever() {
        let (mut st, or, me) = town();
        let (who, other) = (ActorId::Person(me), ActorId::Person(PersonId(me.0 ^ 1)));
        let ground = MoveEnv::default();
        assert!(
            PersonTiming::new(&st, &or, other, st.now, &ground, 240.0).is_none(),
            "nobody knows him"
        );
        assert!(
            PersonTiming::new(
                &st,
                &or,
                ActorId::Creature(CreatureId(me.0)),
                st.now,
                &ground,
                240.0
            )
            .is_none(),
            "a creature"
        );
        let now = st.now;
        st.people
            .get_mut(me)
            .unwrap()
            .body
            .as_mut()
            .unwrap()
            .wounds
            .push(Wound::new(
                WoundId(1),
                BodyPart::LeftLeg,
                WoundKind::Cut,
                5,
                0.0,
                now,
            ));
        let lame = PersonTiming::new(&st, &or, who, st.now, &ground, 240.0).expect("a body");
        assert_eq!(
            (
                lame.kind_seconds(&ActionKind::Step { n: 10 }),
                lame.action_seconds(who, STEP)
            ),
            (f64::INFINITY, None)
        );
        assert!(
            lame.action_seconds(who, TimedAct::DoorOpen).is_some(),
            "the hands are whole"
        );
        for act in BY_HAND.into_iter().chain([TimedAct::Round, STEP]) {
            assert_eq!(lame.action_seconds(other, act), None, "{act:?}");
        }
        st.people.get_mut(me).unwrap().body = None;
        assert!(
            PersonTiming::new(&st, &or, who, st.now, &ground, 240.0).is_none(),
            "no body"
        );
    }
}
