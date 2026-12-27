use super::*;
use crate::ports::LocalExecutor;
use crate::state::{PersonInit, SiteState};
use std::sync::Arc;
use we_contracts::genesis::GenesisSpec;
use we_contracts::keys::SpeciesId;
use we_contracts::world::{Biosphere, CosmicYear};
use we_core::id::{CellId, WorldSeed};
use we_cosmos::service::{CosmosConfig, PlanetCosmosService};

/// A world with one adult, on a planet with two native species: 78 just grips, 79 does not.
fn native_world() -> (WorldState, WorldOracles, PersonId) {
    let mut or = WorldOracles::bare();
    let now = Instant::at_minute(10_000);
    let mut st = WorldState::new(WorldSeed(3), now);
    let site = SiteId {
        cell: CellId(9),
        nth: 1,
    };
    st.add_site(SiteState::new(site, 45.0, 10.0, now));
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
        ],
        shares: vec![0.5, 0.5],
        genesis: true,
    });
    or.model = Some(Arc::new(model));
    (st, or, who)
}

/// The person becomes one of `species` with `gear` as the only gear.
fn become_native(
    st: &mut WorldState,
    who: PersonId,
    species: Option<SpeciesId>,
    gear: Option<&str>,
) {
    let p = st.people.get_mut(who).unwrap();
    p.core.species = species;
    p.ext.gear = gear.map(|g| (g.to_string(), 1)).into_iter().collect();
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
