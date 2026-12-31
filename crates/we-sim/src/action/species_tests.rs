//! Tests of how the hands of a native species gate the hand verbs, and of a species the biosphere does not list.

use super::*;
use crate::ports::LocalExecutor;
use crate::state::{PersonInit, SiteState};
use std::sync::Arc;
use we_contracts::genesis::GenesisSpec;
use we_contracts::keys::{SpeciesId, HUMAN_SPECIES};
use we_contracts::world::{Biosphere, CosmicYear};
use we_core::id::{CellId, WorldSeed};
use we_cosmos::service::{CosmosConfig, PlanetCosmosService};

/// A world with one adult, on a planet with native species: 78 just grips, 79 does not, 80 is as slow as a slug,
/// 81 has no fine grip and 82 just has it.
fn native_world() -> (WorldState, WorldOracles, PersonId) {
    let mut or = WorldOracles::bare();
    let now = Instant::at_minute(10_000);
    let mut st = WorldState::new(WorldSeed(3), now);
    let site = SiteId {
        cell: CellId(9),
        nth: 1,
    };
    st.add_site(SiteState::new(site, 45.0, 10.0, now, 1440));
    let init = PersonInit {
        age: Some(30.0),
        occupation: Some("cook".into()),
        ..PersonInit::new("action.native", site)
    };
    let who = st.add_person(&or, init).unwrap().0;
    let cosmos = PlanetCosmosService::new(CosmosConfig {
        subdiv: 2,
        ..CosmosConfig::default()
    })
    .unwrap();
    let planet = cosmos
        .try_genesis_world(WorldSeed(1), &GenesisSpec::default())
        .unwrap();
    let mut model = we_cosmos::assemble(&cosmos, &planet).unwrap();
    let native = |id, manipulator| SpeciesProfile {
        species_id: SpeciesId(id),
        is_human: false,
        manipulator,
        ..we_cosmos::life::species::human_profile()
    };
    model.biosphere = Some(Biosphere {
        planet: model.refs.clone(),
        epoch: 0,
        year: CosmicYear(0.0),
        species: vec![
            native(78, we_contracts::acts::SpeciesCaps::GRIP_MIN),
            native(79, 0.12),
            SpeciesProfile {
                pace: 0.015,
                run: false,
                ..native(80, we_cosmos::life::species::human_profile().manipulator)
            },
            native(81, 0.55),
            native(82, we_contracts::world::FINE_GRIP),
        ],
        shares: vec![0.2; 5],
        genesis: true,
    });
    or.model = Some(Arc::new(model));
    (st, or, who)
}

/// The person becomes one of `species` with `gear` as the only gear, in his hand.
fn become_native(
    st: &mut WorldState,
    who: PersonId,
    species: Option<SpeciesId>,
    gear: Option<&str>,
) {
    let p = st.people.get_mut(who).unwrap();
    p.core.species = species;
    p.econ
        .stock
        .0
        .retain(|g, _| crate::gear::spec(g.as_str()).is_none());
    if let Some(g) = gear {
        p.econ.stock.0.insert(GoodId::new(g).unwrap(), 1);
    }
    // The items follow the counters; the weapon is drawn.
    crate::gear::materialize_items(st, who);
    let me = ActorId::Person(who);
    let drawn: Vec<ItemId> = st
        .items
        .on(me)
        .into_iter()
        .filter(|i| gear == Some(i.spec.as_str()))
        .map(|i| i.id)
        .collect();
    for item in drawn {
        st.items.get_mut(item).unwrap().at = ItemAt::Person {
            slot: PersonSlot::Hand,
            holder: me,
        };
    }
}

fn req(who: PersonId, verb: &str) -> ActionRequest {
    ActionRequest::new(ActorId::Person(who), VerbKey::new(verb).unwrap())
}

/// w1 3.7.2 `needs_ok`: the hands are those of the species, less the busy ones. With the human
/// two for everybody species 79 bandages, drinks and climbs.
#[test]
fn the_hands_of_the_species_gate_the_hand_verbs() {
    let (mut st, mut or, who) = native_world();
    let needs = Some(RefusalCode::BodyNeeds.code().to_string());
    let mut refusal = |or: &WorldOracles, species: Option<u64>, gear: Option<&str>, verb: &str| {
        become_native(&mut st, who, species.map(SpeciesId), gear);
        let v = judge(&st, or, &req(who, verb));
        v.code.filter(|_| !v.ok).map(|c| c.as_str().to_string())
    };
    // One-handed and two-handed verbs of a species that grips, then of the human card.
    for species in [Some(78), Some(HUMAN_SPECIES.0), None, Some(99)] {
        assert_eq!(refusal(&or, species, None, "bandage"), None, "{species:?}");
        assert_eq!(
            refusal(&or, species, None, "climb_over"),
            None,
            "{species:?}"
        );
        assert_eq!(
            refusal(&or, species, Some("sword"), "bandage"),
            None,
            "{species:?}: one hand is free"
        );
        assert_eq!(
            refusal(&or, species, Some("sword"), "climb_over"),
            needs,
            "{species:?}: a sword in one hand"
        );
        assert_eq!(
            refusal(&or, species, Some("bow"), "bandage"),
            needs,
            "{species:?}: a bow in both"
        );
    }
    for verb in ["bandage", "tourniquet", "drink_alcohol", "climb_over"] {
        assert_eq!(
            refusal(&or, Some(79), None, verb),
            needs,
            "{verb} without hands"
        );
    }
    assert_eq!(
        refusal(&or, Some(79), None, "kneel"),
        None,
        "no hands needed"
    );
    // A bare world has no biosphere to read: the human card.
    or.model = None;
    assert_eq!(refusal(&or, Some(79), None, "bandage"), None);
}

#[test]
fn a_body_without_hands_is_offered_no_hand_verb_and_runs_none() {
    let (mut st, or, who) = native_world();
    st.items.create(
        &mut st.ids,
        we_contracts::scales::ItemKind::Food,
        we_contracts::keys::SpecKey::new("mead").unwrap(),
        1.0,
        we_contracts::scales::ItemSize::Medium,
        we_contracts::items::ItemAt::Person {
            slot: we_contracts::scales::PersonSlot::Bag,
            holder: ActorId::Person(who),
        },
        Some(ActorId::Person(who)),
    );
    become_native(&mut st, who, Some(SpeciesId(79)), None);
    for (verb, v) in menu(&st, &or, who) {
        assert!(
            !v.ok || entry(verb).unwrap().hands == 0,
            "{verb} is on the menu of a body without hands"
        );
    }
    let body = |st: &WorldState| {
        serde_json::to_string(st.people.get(who).unwrap().body.as_ref().unwrap()).unwrap()
    };
    let before = body(&st);
    let (out, _) = run(
        &mut st,
        &or,
        &mut LocalExecutor,
        &req(who, "drink_alcohol"),
        None,
    );
    assert!(!out.done, "{:?}", out.verdict);
    assert_eq!(body(&st), before);
    become_native(&mut st, who, Some(SpeciesId(78)), None);
    let (out, _) = run(
        &mut st,
        &or,
        &mut LocalExecutor,
        &req(who, "drink_alcohol"),
        None,
    );
    assert!(out.done, "{:?}", out.verdict);
    assert_ne!(body(&st), before);
    assert!(
        st.gaps
            .seen()
            .all(|(c, _)| c.as_str() != "world.dispatch.species"),
        "both species are listed: {:?}",
        st.gaps
    );
}

/// A species the biosphere does not list has human hands and is reported once, by `run`, and
/// only for a verb that needs hands; a refused run reports it too.
#[test]
fn a_species_missing_from_the_biosphere_is_a_gap() {
    let gaps = |ev: &[SimEvent]| {
        ev.iter().filter(|e| matches!(e, SimEvent::Gap { code } if code.starts_with("world.dispatch.species"))).count()
    };
    for (gear, done) in [(None, true), (Some("bow"), false)] {
        let (mut st, or, who) = native_world();
        st.items.create(
            &mut st.ids,
            we_contracts::scales::ItemKind::Food,
            we_contracts::keys::SpecKey::new("mead").unwrap(),
            1.0,
            we_contracts::scales::ItemSize::Medium,
            we_contracts::items::ItemAt::Person {
                slot: we_contracts::scales::PersonSlot::Bag,
                holder: ActorId::Person(who),
            },
            Some(ActorId::Person(who)),
        );
        become_native(&mut st, who, Some(SpeciesId(99)), gear);
        let (_, ev) = run(&mut st, &or, &mut LocalExecutor, &req(who, "kneel"), None);
        assert_eq!(gaps(&ev), 0);
        let (out, ev) = run(
            &mut st,
            &or,
            &mut LocalExecutor,
            &req(who, "drink_alcohol"),
            None,
        );
        assert_eq!((out.done, gaps(&ev)), (done, 1), "{:?}", out.verdict);
        let (_, ev) = run(
            &mut st,
            &or,
            &mut LocalExecutor,
            &req(who, "drink_alcohol"),
            None,
        );
        assert_eq!(gaps(&ev), 0, "once");
    }
}

/// Writing asks for a fine grip, a cup does not.
#[test]
fn writing_needs_a_fine_grip() {
    let (mut st, or, who) = native_world();
    let me = ActorId::Person(who);
    let bag = we_contracts::items::ItemAt::Person {
        slot: we_contracts::scales::PersonSlot::Bag,
        holder: me,
    };
    let (kind, size) = (
        we_contracts::scales::ItemKind::Text,
        we_contracts::scales::ItemSize::Small,
    );
    let letter = we_contracts::keys::SpecKey::new("letter").unwrap();
    let letter = st
        .items
        .create(&mut st.ids, kind, letter, 0.01, size, bag, Some(me));
    let write = ActionRequest {
        target: Some(TargetRef::Item(letter)),
        ..req(who, "write")
    };
    for (species, writes) in [(81, false), (82, true)] {
        become_native(&mut st, who, Some(SpeciesId(species)), None);
        let v = judge(&st, &or, &write);
        assert_eq!(v.ok, writes, "{species}: {v:?}");
        if !writes {
            assert_eq!(
                v.code.as_ref().map(|c| c.as_str()),
                Some(RefusalCode::BodyNeeds.code())
            );
        }
        assert!(
            judge(&st, &or, &req(who, "drink_alcohol")).ok,
            "{species} drinks"
        );
    }
}

/// The road of a slow species is long: its pace comes from the planet, into the body, into the journey.
#[test]
fn the_road_of_a_slow_species_is_long() {
    let (mut st, or, who) = native_world();
    let (site, now) = (st.people.get(who).unwrap().core.site, st.now);
    let init = |name: &str, species: Option<SpeciesId>| PersonInit {
        age: Some(30.0),
        occupation: Some("cook".into()),
        species,
        ..PersonInit::new(name, site)
    };
    let human = st
        .add_person_at(&or, init("action.human", None), now)
        .unwrap()
        .0;
    let slow = st
        .add_person_at(&or, init("action.slow", Some(SpeciesId(80))), now)
        .unwrap()
        .0;
    let profile = |st: &WorldState, p: PersonId| {
        st.people
            .get(p)
            .unwrap()
            .body
            .as_ref()
            .unwrap()
            .profile
            .clone()
    };
    assert_eq!(profile(&st, slow).pace, 0.015);
    // The same body but for the pace, as thirsty as the other.
    let mut same = profile(&st, human);
    same.pace = 0.015;
    let needs = st
        .people
        .get(human)
        .unwrap()
        .body
        .as_ref()
        .unwrap()
        .needs
        .clone();
    let b = st.people.get_mut(slow).unwrap().body.as_mut().unwrap();
    (b.profile, b.needs) = (same, needs);
    let [a, b] = [human, slow].map(|p| level_ms(&st, &or, p, now).unwrap());
    assert!((b / a - 0.015).abs() < 1e-12, "{b} / {a}");
    let minutes = (1000.0 / (b * 60.0 * TRAVEL_DAY_SHARE)).ceil();
    assert_eq!(trip_minutes(1.0, b), minutes as i64);
    let times = trip_minutes(1.0, b) as f64 / (1000.0 / (a * 60.0 * TRAVEL_DAY_SHARE));
    assert!((66.0..67.0).contains(&times), "{times}");
}
