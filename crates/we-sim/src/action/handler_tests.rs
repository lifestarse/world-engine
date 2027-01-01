//! Who is allowed an act does it: what its handler would refuse the judge refuses, before he sets out and before the act
//! has a number.

use super::*;
use crate::oracles::GraphRoads;
use crate::ports::LocalExecutor;
use crate::tests::{empty_handed, oracles, req, site_a, spot, with_args, world};
use std::collections::BTreeMap;
use we_body::types::Wound;
use we_contracts::effect::Location;
use we_contracts::keys::ControllerId;
use we_contracts::scales::{DoorState, Light, LinkKind, WoundKind};
use we_contracts::space::{Link, PlaceGraph};
use we_core::id::WoundId;
use we_core::scale::BodyPart;

const HOME: PlaceId = PlaceId(91);
const STREET: PlaceId = PlaceId(92);
const YARD: PlaceId = PlaceId(93);

/// No way leads there.
const ISLAND: PlaceId = PlaceId(94);
const SHOP: PlaceId = PlaceId(95);

/// A home, a shop and a yard on one street.
fn town() -> GraphRoads {
    let link = |a, b, kind, door_id| Link {
        a,
        b,
        kind,
        length_m: Some(100.0),
        door_id,
    };
    let door = |p| Some(crate::marks::door_of(p));
    let graph = PlaceGraph {
        seed: we_core::id::WorldSeed(1),
        settlement: site_a(),
        places: vec![
            spot(HOME, PlaceKind::Room, Light::Indoor),
            spot(STREET, PlaceKind::Street, Light::Outdoor),
            spot(YARD, PlaceKind::Street, Light::Outdoor),
            spot(ISLAND, PlaceKind::Street, Light::Outdoor),
            spot(SHOP, PlaceKind::Shop, Light::Indoor),
        ],
        links: vec![
            link(STREET, HOME, LinkKind::Door, door(HOME)),
            link(STREET, SHOP, LinkKind::Door, door(SHOP)),
            link(STREET, YARD, LinkKind::Street, None),
        ],
        doors: Vec::new(),
        home: None,
        work: None,
    };
    GraphRoads {
        graphs: BTreeMap::from([(site_a(), graph)]),
        opts: Default::default(),
    }
}

fn stand(st: &mut WorldState, or: &WorldOracles, who: PersonId, place: PlaceId) {
    let to = Effect::Move {
        who: ActorId::Person(who),
        to: Location { place, pos: None },
    };
    let now = st.now;
    apply_effects(st, or, &[to], None, now).expect("move");
}

fn hurt(st: &mut WorldState, who: PersonId, part: BodyPart, severity: u8, bleed_ml_min: f64) {
    let (id, at) = (WoundId(500 + part as u64), st.now);
    let w = Wound::new(id, part, WoundKind::Cut, severity, bleed_ml_min, at);
    let b = st.people.get_mut(who).and_then(|p| p.body.as_mut());
    b.expect("a body").add_wound(w, &mut Vec::new());
}

type Case = (
    &'static str,
    fn(&mut WorldState, &WorldOracles, [PersonId; 2]),
);

/// What may stand between two people and what they want to do. `you` is a healer.
const CASES: &[Case] = &[
    ("well", |_, _, _| {}),
    ("a grudge", |st, _, [me, you]| {
        let now = st.now.minute().0;
        let tie = we_mind::person::ties::Tie::new(-40, 0, now);
        st.ties.insert(you, me, tie);
    }),
    ("sated", |st, or, [me, _]| {
        let room = crate::effects::meal_room_kcal(st, or, me, st.now).expect("a body");
        let b = st.people.get_mut(me).and_then(|p| p.body.as_mut());
        b.expect("a body").needs.reserves.gut_kcal += room;
    }),
    ("sated and away", |st, or, [me, _]| {
        stand(st, or, me, YARD);
        let room = crate::effects::meal_room_kcal(st, or, me, st.now).expect("a body");
        let b = st.people.get_mut(me).and_then(|p| p.body.as_mut());
        b.expect("a body").needs.reserves.gut_kcal += room;
    }),
    ("locked out", |st, or, [me, _]| {
        stand(st, or, me, YARD);
        // To his home he has the key.
        for door in [HOME, SHOP].map(crate::marks::door_of) {
            let (now, to) = (st.now, DoorState::Locked);
            apply_effects(st, or, &[Effect::Door { door, to }], None, now).expect("door");
        }
    }),
    ("apart", |st, or, [me, _]| stand(st, or, me, YARD)),
    ("hurt", |st, _, [me, _]| {
        hurt(st, me, BodyPart::LeftLeg, 2, 0.0)
    }),
    ("bleeding", |st, _, [me, _]| {
        hurt(st, me, BodyPart::LeftLeg, 2, 20.0)
    }),
    ("both bleed", |st, _, [me, you]| {
        hurt(st, me, BodyPart::LeftLeg, 2, 20.0);
        hurt(st, you, BodyPart::LeftLeg, 2, 20.0);
    }),
    ("no cloth", |st, _, [me, you]| {
        empty_handed(st, me);
        empty_handed(st, you);
        hurt(st, me, BodyPart::LeftLeg, 2, 20.0);
        hurt(st, you, BodyPart::LeftArm, 2, 0.0);
    }),
    ("a healer without hands", |st, _, [me, you]| {
        hurt(st, me, BodyPart::LeftLeg, 2, 0.0);
        hurt(st, you, BodyPart::LeftArm, 5, 0.0);
        hurt(st, you, BodyPart::RightArm, 5, 0.0);
    }),
    ("no hands", |st, _, [me, you]| {
        hurt(st, me, BodyPart::LeftArm, 5, 0.0);
        hurt(st, me, BodyPart::RightArm, 5, 0.0);
        hurt(st, you, BodyPart::LeftLeg, 2, 20.0);
    }),
    ("no legs", |st, _, [me, _]| {
        hurt(st, me, BodyPart::LeftLeg, 5, 0.0);
        hurt(st, me, BodyPart::RightLeg, 5, 0.0);
    }),
    ("a driven healer", |st, _, [me, you]| {
        hurt(st, me, BodyPart::LeftLeg, 2, 0.0);
        let by = ControlKind::External(ControllerId(7));
        st.set_control(you, by).expect("control");
    }),
    ("the other asleep", |st, or, [me, you]| {
        hurt(st, me, BodyPart::LeftLeg, 2, 0.0);
        let ctx = st.step_ctx(you, st.now);
        let b = st.people.get_mut(you).and_then(|p| p.body.as_mut());
        b.expect("a body")
            .fall_asleep(Some(300.0), None, &ctx, &mut Vec::new());
        assert!(!crate::contacts::awake_at(st, you, st.now) && or.roads.is_some());
    }),
    ("the other senseless", |st, _, [me, you]| {
        hurt(st, me, BodyPart::LeftLeg, 2, 0.0);
        let b = st.people.get_mut(you).and_then(|p| p.body.as_mut());
        b.expect("a body").vit.loc_cause = Some(we_body::types::LocCause::Alcohol);
    }),
    ("the other dead", |st, _, [me, you]| {
        hurt(st, me, BodyPart::LeftLeg, 2, 0.0);
        st.people.get_mut(you).expect("you").core.alive = false;
    }),
];

/// Two neighbours at the home of the first at noon: he has food, raw and ready, coins and a thing in his bag.
fn two() -> (WorldState, WorldOracles, [PersonId; 2]) {
    let mut or = oracles(false);
    or.roads = Some(std::sync::Arc::new(town()));
    let (mut st, ids) = world(91, &or);
    let two @ [me, you] = [ids[2], ids[3]];
    st.now = Instant::at_minute(10_000 + 720);
    for who in two {
        st.people.get_mut(who).expect("who").ext.home = Some(HOME);
        stand(&mut st, &or, who, HOME);
        let food = FoodAt::Of(Party::Person(who));
        crate::larder::stock(&mut st, food, &[("portion", 1.2), ("grain", 1.0)]);
    }
    for who in two {
        // The bodies live the morning first: what befalls them befalls them at noon.
        let now = st.now;
        crate::daily::catch_up_person(&mut st, &or, who, now);
    }
    st.people.get_mut(me).expect("me").econ.wallet.cash = Money(100_000);
    st.people.get_mut(you).expect("you").core.occupation = Some("healer".to_string());
    (st, or, two)
}

/// Every verb of the catalogue, about nothing, about the other, about each place, a door and a thing.
fn asks(st: &WorldState, [me, you]: [PersonId; 2]) -> Vec<ActionRequest> {
    let other = ActorId::Person(you);
    let thing = st.items.on(ActorId::Person(me)).first().map(|i| i.id);
    let mut about = vec![None, Some(TargetRef::Actor(other))];
    about.extend([HOME, STREET, YARD, ISLAND, SHOP].map(|p| Some(TargetRef::Place(p))));
    about.push(Some(TargetRef::Door(crate::marks::door_of(HOME))));
    about.extend(thing.map(|i| Some(TargetRef::Item(i))));
    let mut out = Vec::new();
    for row in CATALOG
        .iter()
        .filter(|e| e.handler != Handler::ContestAfter)
    {
        for target in &about {
            for args in [
                serde_json::json!({}),
                serde_json::json!({"minutes": 30}),
                serde_json::json!({"where": "out"}),
                serde_json::json!({"what": "money", "amount": 5}),
                serde_json::json!({"what": "money", "amount": 5_000_000}),
            ] {
                let mut r = with_args(req(me, row.verb), args);
                r.target.clone_from(target);
                out.push(r);
            }
        }
    }
    out
}

#[test]
fn who_is_allowed_an_act_does_it() {
    let (start, or, two) = two();
    let (mut asked, mut done, mut learnt) = (0, 0, 0);
    let mut faults: BTreeMap<String, u32> = BTreeMap::new();
    for (name, set) in CASES {
        let mut st = start.clone();
        set(&mut st, &or, two);
        let mut then = st.clone();
        for r in asks(&st, two) {
            let now = st.now;
            let (out, _) =
                run_after_road(&mut then, &or, &mut LocalExecutor, &r, Some(now), 0, true);
            let moved = then.whereabouts.bound_for(r.actor) != st.whereabouts.bound_for(r.actor);
            let why = out.verdict.reason.as_ref().map_or("", |c| c.as_str());
            // Nobody told him of the door: he goes there once, and not again at once.
            if moved && out.n == 0 && why == "door.locked" {
                let stands = then.whereabouts.bound_for(r.actor);
                let soon = now.saturating_add(Span::minutes(30));
                let mut exec = LocalExecutor;
                let (again, _) = run_after_road(&mut then, &or, &mut exec, &r, Some(soon), 0, true);
                let stays = then.whereabouts.bound_for(r.actor) == stands;
                assert!(!again.done && again.n == 0 && stays, "{name}: {r:?}");
                then = st.clone();
                learnt += 1;
                continue;
            }
            if out.n > 0 || moved {
                then = st.clone();
            }
            asked += 1;
            done += u32::from(out.done);
            // What a search finds nobody knows before, nor what somebody else says to it.
            let asks = refuse_reason(&out.verdict) == Ok(Some(RefuseReason::OtherRefused));
            if out.done || why == "search.nothing" || asks {
                continue;
            }
            if out.n > 0 || moved {
                *faults
                    .entry(format!("{name}: {}: {why}", r.verb.as_str()))
                    .or_default() += 1;
            }
        }
    }
    assert!(
        asked > 10_000 && done > 1000 && learnt > 0,
        "{asked} {done} {learnt}"
    );
    assert!(faults.is_empty(), "{} sorts: {faults:#?}", faults.len());
}

/// The settlement lives some days by itself, with a grudge, wounds and a healer among its people: nobody begins what he
/// cannot do.
#[test]
fn nobody_of_a_settlement_begins_what_he_cannot_do() {
    let (mut acts, mut faults) = (0, BTreeMap::<String, u32>::new());
    for seed in 44..50 {
        let mut or = oracles(true);
        or.roads = Some(std::sync::Arc::new(town()));
        let (mut st, ids) = world(seed, &or);
        for (i, who) in ids[..5].iter().enumerate() {
            st.people.get_mut(*who).expect("who").ext.home = Some(HOME);
            stand(&mut st, &or, *who, if i % 2 == 0 { HOME } else { STREET });
            let food = FoodAt::Of(Party::Person(*who));
            crate::larder::stock(&mut st, food, &[("portion", 1.0), ("grain", 4.0)]);
            for of in ids[..5].iter().filter(|o| *o != who) {
                let tie = we_mind::person::ties::Tie::new(if i == 3 { -40 } else { 30 }, 0, 10_000);
                st.ties.insert(*who, *of, tie);
            }
        }
        st.people.get_mut(ids[1]).expect("she").core.occupation = Some("healer".to_string());
        hurt(&mut st, ids[2], BodyPart::LeftLeg, 2, 8.0);
        hurt(&mut st, ids[0], BodyPart::LeftArm, 2, 0.0);
        let ev = crate::daily::advance_minutes(&mut st, &or, &mut LocalExecutor, 4 * 1440);
        for e in ev.expect("days") {
            let SimEvent::Action {
                verb, done, code, ..
            } = e
            else {
                continue;
            };
            acts += 1;
            if !done {
                let why = format!("{}: {}", verb.as_str(), code.unwrap_or_default());
                *faults.entry(why).or_default() += 1;
            }
        }
    }
    assert!(acts > 500, "{acts}");
    assert!(faults.is_empty(), "of {acts}: {faults:#?}");
}
