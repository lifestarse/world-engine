//! Elements acts of a world outside its scenes: what they do reaches the store of act-made fires and water
//! and the things of the world (REQ-ACTS-MAT-ELEM, DECISIONS 43, DECISIONS 46).
use super::elements::{ElementChange, WorldPorts};
use super::tests_typed::{
    elements_facts, elements_refusal, empty_hands, frame, frame_on, gaps, give, put_fire,
    with_nothing_at,
};
use super::*;
use crate::config::EngineConfig;
use crate::control::ControlMode;
use crate::scene::SceneRun;
use we_acts_material::elements::{judge, outcome, ElFacts, ElFrame, ElItem, ElementPort, PortCall};
use we_contracts::control::Handle;
use we_contracts::effect::OffenceKind;
use we_contracts::genesis::{GenesisSpec, PlanetPreset};
use we_contracts::items::ItemAt;
use we_contracts::keys::SceneKey;
use we_contracts::scales::{
    CastTier, ItemKind, ItemState, PersonSlot, PlaceKind, PlaceMedium, Role, SceneKind,
};
use we_contracts::scene::{CastRole, SceneSpec};
use we_core::id::WorldSeed;
use we_core::record::MemStore;
use we_core::scale::Degree;
use we_core::time::Span;

fn water(kg: f64) -> HeldWater {
    HeldWater {
        kg,
        temp_c: 15.0,
        boiled: false,
    }
}

/// No fact was missing, every port call was served, and no adapter keeps what a save would lose.
fn assert_served(e: &Engine<MemStore>) {
    for code in [
        "world.acts.typed",
        "world.acts.stage",
        "world.acts.unresolved",
        "world.acts.port",
        "world.dispatch.effects",
        "world.dispatch.held_state",
    ] {
        assert!(gaps(e, code).is_empty(), "{:?}", e.st.gaps);
    }
    // A call that no port serves comes back as a residue row.
    assert!(
        !gaps(e, "world.acts.residue")
            .iter()
            .any(|g| g == "port:port"),
        "{:?}",
        e.st.gaps
    );
}

/// The store with its fires burnt down to now.
fn burnt(e: &mut Engine<MemStore>) -> ElementStore {
    let now = e.now();
    e.burn_elements(now);
    e.acts_ext.elements.clone()
}

/// `who` kindles a fire at `place`, where he stands, with 2 kg of new wood in each try. A bad roll lays the
/// wood too, so all of it is in the stack that burns at last.
fn kindle(e: &mut Engine<MemStore>, c: ControllerId, who: PersonId, place: PlaceId) {
    for tries in 1..=40 {
        empty_hands(e, who);
        give(e, who, ItemKind::Tool, "flint_steel", 0.1, PersonSlot::Hand);
        let wood = give(e, who, ItemKind::Misc, "firewood", 2.0, PersonSlot::Hand);
        let r = e.dispatch_free_in(c, who, &frame("el.kindle"), None, None);
        assert_served(e);
        assert!(
            e.st.items.get(wood).is_none(),
            "the wood is in the stack: {:?}",
            e.st.acts.log.last()
        );
        let fire = &e.acts_ext.elements.fires[&place];
        assert_eq!(fire.source.fuel_kg, 2.0 * f64::from(tries), "{fire:?}");
        if fire.source.lit {
            assert!(r.done && fire.burning(), "{r:?} {fire:?}");
            return;
        }
        // A fumble may burn the hand.
        e.st.people
            .get_mut(who)
            .unwrap()
            .body
            .as_mut()
            .unwrap()
            .wounds
            .clear();
    }
    panic!("no fire was lit: log {:?}", e.st.acts.log.last());
}

/// A scene of `who` and one other at `place` with steps of 20 s, taken out of the engine: an act longer than
/// the step is a long one, and no moment of the scene comes in between.
fn scene_at(e: &mut Engine<MemStore>, who: PersonId, place: PlaceId) -> SceneRun {
    let other =
        e.st.people
            .iter()
            .find(|(p, x)| *p != who && x.core.alive && x.body.is_some())
            .unwrap()
            .0;
    assert!(crate::engine::put(&mut e.st, ActorId::Person(other), place));
    let role = |p: PersonId| CastRole {
        actor: ActorId::Person(p),
        tier: CastTier::Lead,
        side: None,
        group: None,
        at_m: None,
        face_deg: None,
    };
    let spec = SceneSpec {
        key: SceneKey::new("t.long_element_act").unwrap(),
        kind: SceneKind::Daily,
        place,
        start: e.st.now,
        step: Span::seconds(20),
        cast: vec![role(who), role(other)],
        ends: vec![],
        max_moments: 20,
        beats: vec![],
    };
    let id = e.open_scene(spec).unwrap();
    e.scenes.remove(&id).unwrap()
}

/// `who` begins to boil the kilogram of water in the pot in his hand, with a roll that will bring it to the
/// boil. The try of a lesser roll is broken off, and what it would have done never comes.
fn start_boiling(
    e: &mut Engine<MemStore>,
    c: ControllerId,
    who: PersonId,
    run: &SceneRun,
    pot: ItemId,
) {
    let me = ActorId::Person(who);
    e.acts_ext.elements.water.insert(pot, water(1.0));
    for _ in 0..40 {
        let r = e.dispatch_free_in(c, who, &frame("el.boil"), Some(run), None);
        assert_served(e);
        let log = e.st.acts.log.last().unwrap();
        assert!(r.going && log.refusal.is_none(), "{r:?} {log:?}");
        assert_eq!(
            e.acts_ext.router.pending(),
            1,
            "the heat waits for the end of the work"
        );
        assert_eq!(e.acts_ext.elements.water[&pot], water(1.0));
        if log.degree.is_some_and(|d| d.value() >= 1) {
            return;
        }
        let now = e.st.now;
        assert_eq!(e.interrupt_acts_of(me, None, now), 1);
        assert_eq!(e.acts_ext.router.pending(), 0, "he left the work");
        assert_eq!(e.acts_ext.elements.water[&pot], water(1.0));
    }
    panic!("no good roll: log {:?}", e.st.acts.log.last());
}

/// The fire of a place is put out with the water of a pot. Neither the fire nor the water is a thing of
/// the facts, so only the elements engine can judge the act.
#[test]
fn water_from_a_pot_puts_out_the_fire_of_the_place() {
    let (mut e, c, who, street) = with_nothing_at(101, "street");
    let pot = give(
        &mut e,
        who,
        ItemKind::Container,
        "pot",
        0.8,
        PersonSlot::Hand,
    );
    let mut tries = 0;
    loop {
        put_fire(&mut e, who, street, true);
        e.acts_ext.elements.water.insert(pot, water(1.5));
        let r = e.dispatch_free_in(c, who, &frame("el.extinguish"), None, None);
        assert_served(&e);
        let log = e.st.acts.log.last().unwrap();
        assert!(log.refusal.is_none(), "{log:?}");
        if !e.acts_ext.elements.fires[&street].burning() {
            assert!(r.done, "{r:?}");
            break;
        }
        // A bad roll leaves embers or the fire, and a fumble may hurt him.
        e.st.people
            .get_mut(who)
            .unwrap()
            .body
            .as_mut()
            .unwrap()
            .wounds
            .clear();
        tries += 1;
        assert!(
            tries < 40,
            "the fire burns on: log {:?}",
            e.st.acts.log.last()
        );
    }
    let left = e.acts_ext.elements.water.get(&pot).map_or(0.0, |w| w.kg);
    assert!(left < 1.5, "{left} kg left");
    assert!(
        !e.st.place_states.contains_key(&street),
        "the state of the fire is in the store only"
    );
}

/// Water carried to another place stands there in its pot, and the port finds the pot where it was brought.
#[test]
fn a_pot_of_water_goes_where_it_is_carried() {
    let (mut e, c, who, _) = with_nothing_at(102, "street");
    let me = ActorId::Person(who);
    let home = e.graphs[&e.st.people.get(who).unwrap().core.site].home_of[&who];
    let pot = give(
        &mut e,
        who,
        ItemKind::Container,
        "pot",
        0.8,
        PersonSlot::Hand,
    );
    let mut carry = frame("el.carry_water");
    let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Place(home));
    carry
        .roles
        .insert(Role::Destination, EntityRef::Place(Handle(h)));
    let mut tries = 0;
    loop {
        e.st.items.get_mut(pot).unwrap().at = ItemAt::Person {
            slot: PersonSlot::Hand,
            holder: me,
        };
        e.acts_ext.elements.water.insert(pot, water(1.0));
        let r = e.dispatch_free_in(c, who, &carry, None, None);
        assert_served(&e);
        // A lesser grade spills some of it.
        if r.done && e.acts_ext.elements.water.get(&pot) == Some(&water(1.0)) {
            break;
        }
        e.st.people
            .get_mut(who)
            .unwrap()
            .body
            .as_mut()
            .unwrap()
            .wounds
            .clear();
        tries += 1;
        assert!(tries < 40, "never carried: log {:?}", e.st.acts.log.last());
    }
    assert!(
        matches!(e.st.items.get(pot).unwrap().at, ItemAt::Place { holder, .. } if holder == home),
        "{:?}",
        e.st.items.get(pot)
    );
}

/// A fire in the open burns on when the weather is not known, and that is said; under a roof no rain is
/// missing.
#[test]
fn unknown_rain_on_a_fire_is_a_gap() {
    for (key, unknown) in [("street", 1), ("home", 0)] {
        let (mut e, _, who, place) = with_nothing_at(103, key);
        put_fire(&mut e, who, place, true);
        let now = e.st.now;
        e.burn_elements(now);
        assert!(gaps(&e, "world.acts.weather").is_empty(), "{:?}", e.st.gaps);
        e.or.weather = None;
        e.burn_elements(now.saturating_add(we_core::time::Span::minutes(10)));
        assert_eq!(
            gaps(&e, "world.acts.weather").len(),
            unknown,
            "{key}: {:?}",
            e.st.gaps
        );
        let fire = &e.acts_ext.elements.fires[&place];
        assert!(
            fire.burning() && fire.source.fuel_kg < 5.0,
            "{key}: {fire:?}"
        );
        assert_eq!(e.acts_ext.elements.burnt_to, Some(now.minute().0 + 10));
    }
}

/// A change of a thing that is gone by the time it lands is late, like every other row on it.
#[test]
fn a_change_of_a_thing_that_is_gone_is_late() {
    let (mut e, _, who, _) = with_nothing_at(104, "street");
    let wood = give(
        &mut e,
        who,
        ItemKind::Misc,
        "firewood",
        1.0,
        PersonSlot::Hand,
    );
    e.st.remove_item(wood).unwrap();
    let ports = WorldPorts {
        store: ElementStore::default(),
        features: BTreeMap::new(),
        views: BTreeMap::new(),
        minute: e.st.now.minute().0,
        changes: vec![ElementChange::FuelUsed {
            item: wood,
            kg: 1.0,
        }],
    };
    let now = e.st.now;
    e.settle_elements(ports, &[], now);
    assert_eq!(
        gaps(&e, "world.acts.late"),
        ["fuel_used: the thing is gone"]
    );
    assert!(gaps(&e, "world.acts.element").is_empty(), "{:?}", e.st.gaps);
}

/// Acts of one person at two places that land in one pass: he has a view at each of them.
#[test]
fn acts_at_two_places_land_in_one_pass() {
    let (mut e, _, who, street) = with_nothing_at(105, "street");
    let me = ActorId::Person(who);
    let home = e.graphs[&e.st.people.get(who).unwrap().core.site].home_of[&who];
    let wood = give(
        &mut e,
        who,
        ItemKind::Misc,
        "firewood",
        2.0,
        PersonSlot::Hand,
    );
    let flint = give(
        &mut e,
        who,
        ItemKind::Tool,
        "flint_steel",
        0.1,
        PersonSlot::Hand,
    );
    let calls: Vec<PortCall> = [street, home]
        .into_iter()
        .flat_map(|place| {
            let mut f = ElFacts::human(me);
            f.at = Some(TargetRef::Place(place));
            f.held = vec![
                ElItem::of(TargetRef::Item(wood), "firewood", None, 2.0),
                ElItem::of(TargetRef::Item(flint), "flint_steel", None, 0.1),
            ];
            let fr = ElFrame::new("kindle");
            outcome(&fr, &judge(&fr, &f).unwrap(), Some(Degree::Great), &f)
                .unwrap()
                .port_calls
        })
        .collect();
    let now = e.st.now;
    let ports = e.element_ports(&calls, now).unwrap();
    assert!(gaps(&e, "world.acts.port").is_empty(), "{:?}", e.st.gaps);
    let seen: BTreeMap<PlaceId, bool> = ports
        .views
        .values()
        .map(|v| (v.place.unwrap(), v.indoors))
        .collect();
    assert_eq!(seen, BTreeMap::from([(street, false), (home, true)]));
}

/// A kindle out of doors lights a fire at the place with the firewood, and it burns down as time passes: the
/// same in one advance as in many short ones. The day upkeep burns it out too, with no act to look at it.
#[test]
fn a_kindled_fire_burns_out_the_same_in_one_advance_and_in_many() {
    let lit = || {
        let (mut e, c, who, street) = with_nothing_at(106, "street");
        kindle(&mut e, c, who, street);
        assert_eq!(e.acts_ext.elements.fires[&street].by, ActorId::Person(who));
        e.detach(c).unwrap();
        (e, street)
    };
    let ((mut one, street), (mut many, _)) = (lit(), lit());
    let laid = one.acts_ext.elements.fires[&street].source.fuel_kg;
    // A stack of any size burns for about an hour.
    one.advance(Span::minutes(30)).unwrap();
    for _ in 0..10 {
        many.advance(Span::minutes(3)).unwrap();
        burnt(&mut many);
    }
    let half = burnt(&mut one);
    assert_eq!(half, burnt(&mut many));
    let fire = &half.fires[&street];
    assert!(
        fire.burning() && fire.source.fuel_kg < laid,
        "{fire:?} of {laid} kg"
    );

    // Two days: the first day boundary may come while the fire still burns.
    one.advance(Span::std_days(2)).unwrap();
    assert!(
        one.acts_ext.elements.is_empty(),
        "{:?}",
        one.acts_ext.elements
    );
    for _ in 0..8 {
        many.advance(Span::minutes(5)).unwrap();
        burnt(&mut many);
    }
    assert!(
        many.acts_ext.elements.is_empty(),
        "{:?}",
        many.acts_ext.elements
    );
}

/// Of two like fires that have burnt down to a quarter, the one that is fed outlasts the other, and goes out
/// in its turn.
#[test]
fn a_fed_fire_lasts_longer() {
    let burns_on = |fed: bool| {
        let (mut e, c, who, street) = with_nothing_at(107, "street");
        put_fire(&mut e, who, street, true);
        e.acts_ext
            .elements
            .fires
            .get_mut(&street)
            .unwrap()
            .source
            .fuel_kg = 1.25;
        burnt(&mut e);
        if fed {
            let wood = give(
                &mut e,
                who,
                ItemKind::Misc,
                "firewood",
                5.0,
                PersonSlot::Hand,
            );
            let r = e.dispatch_free_in(c, who, &frame("el.feed"), None, None);
            assert_served(&e);
            assert!(r.done, "{r:?} log {:?}", e.st.acts.log.last());
            assert!(e.st.items.get(wood).is_none(), "the wood is on the fire");
            assert_eq!(e.acts_ext.elements.fires[&street].source.fuel_kg, 6.25);
        }
        e.detach(c).unwrap();
        // The quarter is gone in half an hour, the fed fire in three quarters of an hour.
        e.advance(Span::minutes(35)).unwrap();
        let left = burnt(&mut e)
            .fires
            .get(&street)
            .is_some_and(ActFire::burning);
        e.advance(Span::minutes(25)).unwrap();
        assert!(burnt(&mut e).is_empty(), "{:?}", e.acts_ext.elements);
        left
    };
    assert!(!burns_on(false));
    assert!(burns_on(true));
}

/// Rain is drawn into a mug: what falls into its mouth in the minute of the step, and never more than the mug
/// holds. Poured out, it is empty. A draw into a full mug is a call that cannot be done.
#[test]
fn a_mug_is_filled_to_its_capacity_and_poured_empty() {
    const RAIN_MM_H: f64 = 40.0;
    let (mut e, c, who, _) = with_nothing_at(108, "street");
    let mut w = EngineConfig::bare().bare_weather.unwrap();
    w.precip_mm_h = RAIN_MM_H;
    e.or.weather = Some(Arc::new(crate::genesis::ConstWeather(w)));
    let mug = give(
        &mut e,
        who,
        ItemKind::Container,
        "mug",
        0.3,
        PersonSlot::Hand,
    );
    let cap = we_space::items::capacity_l("mug").unwrap();
    let act = |e: &mut Engine<MemStore>, class: &str| {
        let r = e.dispatch_free_in(c, who, &frame(class), None, None);
        let log = e.st.acts.log.last().unwrap();
        assert!(r.done && log.refusal.is_none(), "{class}: {r:?} {log:?}");
        e.acts_ext.elements.water.get(&mug).copied()
    };

    let drawn = act(&mut e, "el.draw_water").expect("rain in the mug");
    assert_served(&e);
    let minute = we_links::water::rain_kg(RAIN_MM_H, we_links::water::pot_area(cap / 1000.0), 60.0);
    assert!(
        (drawn.kg - minute).abs() < 1e-12 && drawn.kg < cap,
        "{drawn:?}, {minute} kg fell in"
    );
    assert!(!drawn.boiled && drawn.temp_c == w.air_c, "{drawn:?}");

    e.acts_ext.elements.water.insert(mug, water(cap - 0.001));
    let full = act(&mut e, "el.draw_water").unwrap();
    assert_served(&e);
    assert!((full.kg - cap).abs() < 1e-12, "{full:?}");

    assert_eq!(act(&mut e, "el.pour"), None, "poured out");
    assert_served(&e);
    assert!(e.acts_ext.elements.is_empty() && e.st.items.get(mug).is_some());

    e.acts_ext.elements.water.insert(mug, water(cap));
    assert_eq!(act(&mut e, "el.draw_water"), Some(water(cap)));
    assert_eq!(
        gaps(&e, "world.acts.port"),
        ["el.draw_water:water.draw:no_container"]
    );
}

/// Boiling over the fire of the place is long work: it takes the time the flame needs to heat the water, the
/// water is as it was until the work ends, and has boiled then.
#[test]
fn water_has_boiled_when_the_work_ends() {
    let (mut e, c, who, street) = with_nothing_at(109, "street");
    let run = scene_at(&mut e, who, street);
    put_fire(&mut e, who, street, true);
    let pot = give(
        &mut e,
        who,
        ItemKind::Container,
        "pot",
        0.8,
        PersonSlot::Hand,
    );
    start_boiling(&mut e, c, who, &run, pot);
    let wait_s = e.acts_ext.router.next_due().unwrap() - clock_s(e.st.now);
    // 1 kg from 15 to 100 C by the contact flux on one pot; a bare success is half as long again.
    let heat_s = 4186.0 * 85.0
        / (we_links::fire::FLAME_CONTACT_KW_M2 * 1000.0 * we_links::fire::acts::POT_AREA_M2);
    let log = e.st.acts.log.last().unwrap();
    let slow = if log.degree == Some(Degree::Success) {
        1.5
    } else {
        1.0
    };
    assert!(
        (wait_s - heat_s * slow).abs() < 0.01 && (log.seconds - wait_s).abs() < 0.01,
        "{wait_s} s of {heat_s} s, {log:?}"
    );
    // It lands at the first whole minute after its time.
    e.advance(Span::seconds(wait_s as i64 + 120)).unwrap();
    assert_eq!(e.acts_ext.router.pending(), 0);
    assert_served(&e);
    let w = e.acts_ext.elements.water[&pot];
    assert!(
        w.boiled && w.temp_c > 99.0 && (w.kg - 1.0).abs() < 1e-6,
        "{w:?}"
    );
    assert!(gaps(&e, "world.acts.element").is_empty(), "{:?}", e.st.gaps);
}

/// Who leaves the pot before the work ends has no boiled water: broken off, or left for another act, the heat
/// that waited for the end never lands.
#[test]
fn a_boiling_that_is_left_boils_nothing() {
    for other_act in [false, true] {
        let (mut e, c, who, street) = with_nothing_at(110, "street");
        let run = scene_at(&mut e, who, street);
        put_fire(&mut e, who, street, true);
        let pot = give(
            &mut e,
            who,
            ItemKind::Container,
            "pot",
            0.8,
            PersonSlot::Hand,
        );
        start_boiling(&mut e, c, who, &run, pot);
        if other_act {
            let r = e.dispatch_free_in(c, who, &frame("el.fan"), None, None);
            assert!(r.done, "{r:?} log {:?}", e.st.acts.log.last());
        } else {
            let now = e.st.now;
            assert_eq!(e.interrupt_acts_of(ActorId::Person(who), None, now), 1);
        }
        assert_served(&e);
        assert_eq!(e.acts_ext.router.pending(), 0, "other act {other_act}");
        e.advance(Span::minutes(10)).unwrap();
        assert_eq!(
            e.acts_ext.elements.water[&pot],
            water(1.0),
            "other act {other_act}"
        );
        assert!(
            burnt(&mut e).fires[&street].burning(),
            "the fire still burns"
        );
    }
}

/// A burning fire and a filled pot are in the save, and the reopened world goes on exactly as the one that was
/// not reopened: the fire burns down and out, the water stays in the pot.
#[test]
fn a_fire_and_a_filled_pot_go_on_in_a_reopened_world() {
    let world = || {
        let (mut e, c, who, street) = with_nothing_at(111, "street");
        kindle(&mut e, c, who, street);
        let pot = give(
            &mut e,
            who,
            ItemKind::Container,
            "pot",
            0.8,
            PersonSlot::Bag,
        );
        e.acts_ext.elements.water.insert(pot, water(1.2));
        e.detach(c).unwrap();
        (e, street, pot)
    };
    let ((mut kept, street, pot), (mut other, _, _)) = (world(), world());
    let saved = kept.acts_ext.elements.clone();
    other.close().unwrap();
    let mut reopened = Engine::open(other.into_store(), None).unwrap();
    assert_eq!(
        reopened.acts_ext.elements, saved,
        "the store is in the save"
    );

    for e in [&mut kept, &mut reopened] {
        e.advance(Span::minutes(20)).unwrap();
    }
    let later = burnt(&mut kept);
    assert_eq!(burnt(&mut reopened), later);
    let fire = &later.fires[&street];
    assert!(
        fire.burning() && fire.source.fuel_kg < saved.fires[&street].source.fuel_kg,
        "{fire:?}"
    );
    assert_eq!(later.water[&pot], water(1.2));

    for e in [&mut kept, &mut reopened] {
        e.advance(Span::std_days(2)).unwrap();
        assert!(
            e.acts_ext.elements.fires.is_empty(),
            "{:?}",
            e.acts_ext.elements
        );
        assert_eq!(
            e.acts_ext.elements.water,
            BTreeMap::from([(pot, water(1.2))])
        );
        assert_served(e);
    }
    assert_eq!(reopened.fingerprint().unwrap(), kept.fingerprint().unwrap());
}

/// Drawing water hangs on facts this world lacks: the supply of a building, and the depth and flow of open
/// water without a planet model. The act is not staged, the reason is said, and no water is made up.
#[test]
fn drawing_water_the_world_does_not_know_says_why() {
    for (key, why) in [
        ("home", "the water supply of a building is not modelled"),
        (
            "street",
            "the depth and flow of the water here are not known",
        ),
    ] {
        let (mut e, c, who, place) = with_nothing_at(112, key);
        if key == "street" {
            // A bare world has no water place: this one becomes it.
            let site = e.st.people.get(who).unwrap().core.site;
            let g = e.graphs.get_mut(&site).unwrap();
            let p = g.graph.places.iter_mut().find(|p| p.id == place).unwrap();
            (p.kind, p.medium) = (PlaceKind::Water, PlaceMedium::Water);
        }
        give(
            &mut e,
            who,
            ItemKind::Container,
            "pot",
            0.8,
            PersonSlot::Hand,
        );
        e.dispatch_free_in(c, who, &frame("el.draw_water"), None, None);
        assert_eq!(
            gaps(&e, "world.acts.typed"),
            [format!("elements.draw_water: {why}")]
        );
        assert!(
            gaps(&e, "world.dispatch.held_state").is_empty(),
            "{:?}",
            e.st.gaps
        );
        assert!(e.acts_ext.elements.is_empty(), "{:?}", e.acts_ext.elements);
    }
}

/// A place whose tags name water is a source for the ports as it is for the judge. The temperature of its water
/// is not known in a world without a planet model, and that is the reason given, not that there is no water.
#[test]
fn a_place_tagged_with_water_is_a_source_for_the_ports() {
    for (tag, source, why) in [
        ("well", true, "no_env"),
        ("stream", true, "no_env"),
        ("paved", false, "no_water"),
    ] {
        let (mut e, _, who, street) = with_nothing_at(113, "street");
        let site = e.st.people.get(who).unwrap().core.site;
        let places = &mut e.graphs.get_mut(&site).unwrap().graph.places;
        places
            .iter_mut()
            .find(|p| p.id == street)
            .unwrap()
            .tags
            .push(PropKey::new(tag).unwrap());
        let pot = give(
            &mut e,
            who,
            ItemKind::Container,
            "pot",
            0.8,
            PersonSlot::Hand,
        );
        let mut f = ElFacts::human(ActorId::Person(who));
        f.at = Some(TargetRef::Place(street));
        f.water_near = Some("well".into());
        f.held = vec![ElItem::of(
            TargetRef::Item(pot),
            "small_pot",
            Some("container"),
            0.8,
        )];
        let fr = ElFrame::new("draw_water");
        let calls = outcome(&fr, &judge(&fr, &f).unwrap(), Some(Degree::Great), &f)
            .unwrap()
            .port_calls;
        let now = e.st.now;
        let mut ports = e.element_ports(&calls, now).unwrap();
        assert!(
            ports
                .views
                .values()
                .all(|v| v.water_source == source && v.water_c.is_none()),
            "{tag}: {:?}",
            ports.views
        );
        let reasons: Vec<String> = calls.iter().filter_map(|c| ports.call(c).reason).collect();
        assert_eq!(reasons, [why], "{tag}");
    }
}

/// Water drawn from a river of the planet: the facts have the depth and flow a scene there would have at this
/// hour, and the pot is filled with water of the temperature the water model gives.
#[test]
fn a_pot_is_filled_from_a_river_with_water_of_its_temperature() {
    use we_environ::water::{Hydro, WaterKind};
    let spec = GenesisSpec {
        planet_preset: PlanetPreset::Earth,
        ..GenesisSpec::default()
    };
    let cfg = EngineConfig {
        cosmos_subdiv: 2,
        ..EngineConfig::default()
    };
    let mut e = Engine::genesis(WorldSeed(1), &spec, cfg, MemStore::new()).unwrap();
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let me = ActorId::Person(who);
    let site = e.st.people.get(who).unwrap().core.site;

    // The temperature of the sea is not modelled, so the site is moved to the middle of a river.
    let model = e.or.model.clone().unwrap();
    let planet = &model.planet;
    let (lat, lon) = planet
        .rivers()
        .iter()
        .flat_map(|r| &r.course)
        .map(|cell| {
            let line = planet.river_polyline(*cell);
            let [x, y, z, _] = line[line.len() / 2];
            we_planet::xyz_to_latlon([x, y, z])
        })
        .find(|(lat, lon)| {
            Hydro::from_sample(&planet.sample(*lat, *lon)).kind == Some(WaterKind::River)
        })
        .expect("a river on the Earth");
    let s = e.st.sites.get_mut(site).unwrap();
    (s.lat, s.lon) = (lat, lon);
    let graph = crate::places::site_graph(&e.st, site, true);
    let bank = graph.keys["water"];
    e.graphs.insert(site, graph);
    assert!(crate::engine::put(&mut e.st, me, bank));

    let carried: Vec<ItemId> = e.st.items.on(me).iter().map(|it| it.id).collect();
    for id in carried {
        e.st.remove_item(id).unwrap();
    }
    let pot = give(
        &mut e,
        who,
        ItemKind::Container,
        "pot",
        0.8,
        PersonSlot::Hand,
    );

    let now = e.st.now;
    let mut scene = we_links::scene::Scene::new(
        e.seed,
        "t.river",
        SceneKind::Water,
        bank,
        now,
        6.0,
        10.0,
        &e.or.bare.physics,
        e.or.bare.sun_w_m2,
    );
    e.refresh_env(
        &mut scene,
        site,
        true,
        &mut crate::upkeep::EnvCache::default(),
        now,
    );
    let river = scene
        .env
        .unwrap()
        .water
        .unwrap_or_else(|| panic!("no water: {:?}", e.st.gaps));
    let temp_c = river
        .temp_c
        .unwrap_or_else(|| panic!("{river:?}: {:?}", e.st.gaps));

    let (_, facts) = elements_facts(&mut e, who, "el.draw_water", &[]).unwrap();
    let seen = &facts.env.water;
    assert!(river.depth_m > 0.0 && river.flow_ms > 0.0, "{river:?}");
    assert_eq!(
        (seen.depth_m, seen.flow_ms, seen.kind.as_deref()),
        (river.depth_m, river.flow_ms, Some("river"))
    );

    let r = e.dispatch_free_in(c, who, &frame("el.draw_water"), None, None);
    assert_served(&e);
    let log = e.st.acts.log.last().unwrap();
    assert!(r.done && log.refusal.is_none(), "{r:?} {log:?}");
    let kg = we_space::items::capacity_l("pot").unwrap();
    assert_eq!(
        e.acts_ext.elements.water,
        BTreeMap::from([(
            pot,
            HeldWater {
                kg,
                temp_c,
                boiled: false
            }
        )])
    );
}

/// A bad roll may burn the hand, and a hurt hand does not work: the next try is made with whole hands.
fn heal(e: &mut Engine<MemStore>, who: PersonId) {
    e.st.people
        .get_mut(who)
        .unwrap()
        .body
        .as_mut()
        .unwrap()
        .wounds
        .clear();
}

/// A stack of 5 kg of wood that lies at `place` and does not burn.
fn put_cold_stack(e: &mut Engine<MemStore>, who: PersonId, place: PlaceId, moisture_pct: f64) {
    put_fire(e, who, place, false);
    let fire = e.acts_ext.elements.fires.get_mut(&place).unwrap();
    fire.smoulder = false;
    fire.source.moisture_pct = moisture_pct;
}

/// DECISIONS 45: a torch named is lit itself, and the firewood at hand stays as it is. The act is done on a
/// success alone. A plain failure is a partial grade, which may light the torch in an act that is not done: the
/// torch is put out again for the next try.
#[test]
fn a_named_torch_is_lit_and_the_wood_is_kept() {
    let (mut e, c, who, _) = with_nothing_at(126, "street");
    let torch = give(&mut e, who, ItemKind::Tool, "torch", 0.5, PersonSlot::Hand);
    give(
        &mut e,
        who,
        ItemKind::Tool,
        "flint_steel",
        0.1,
        PersonSlot::Hand,
    );
    let wood = give(
        &mut e,
        who,
        ItemKind::Misc,
        "firewood",
        2.0,
        PersonSlot::Bag,
    );
    let light = frame_on(&mut e, c, "el.kindle", &[(Role::Patient, torch)]);
    for tries in 0.. {
        assert!(
            tries < 40,
            "the torch does not burn: log {:?}",
            e.st.acts.log.last()
        );
        let r = e.dispatch_free_in(c, who, &light, None, None);
        assert_served(&e);
        let log = e.st.acts.log.last().unwrap();
        assert!(log.refusal.is_none(), "{log:?}");
        assert!(e.acts_ext.elements.is_empty(), "{:?}", e.acts_ext.elements);
        assert_eq!(e.st.items.get(wood).map(|it| it.mass_kg), Some(2.0));
        assert_eq!(
            r.done,
            log.degree.is_none_or(Degree::is_success),
            "{r:?} {log:?}"
        );
        let state = e.st.items.get(torch).unwrap().state;
        if r.done {
            assert_eq!(state, ItemState::Lit, "{log:?}");
            break;
        }
        let may_burn = log.degree == Some(Degree::Failure);
        assert!(
            state == ItemState::Whole || (may_burn && state == ItemState::Lit),
            "{state:?} {log:?}"
        );
        e.st.items.get_mut(torch).unwrap().state = ItemState::Whole;
        heal(&mut e, who);
    }
}

/// DECISIONS 46: the water out of a flask is boiled in the pot the act names, not in the mug that comes first.
#[test]
fn water_is_boiled_in_the_pot_the_act_names() {
    let (mut e, c, who, street) = with_nothing_at(127, "street");
    let mug = give(
        &mut e,
        who,
        ItemKind::Container,
        "mug",
        0.3,
        PersonSlot::Bag,
    );
    let flask = give(
        &mut e,
        who,
        ItemKind::Container,
        "flask",
        0.4,
        PersonSlot::Hand,
    );
    let pot = give(
        &mut e,
        who,
        ItemKind::Container,
        "pot",
        0.8,
        PersonSlot::Hand,
    );
    let boil = frame_on(&mut e, c, "el.boil", &[(Role::Instrument, pot)]);
    for tries in 0.. {
        assert!(
            tries < 40,
            "nothing boiled: log {:?} store {:?}",
            e.st.acts.log.last(),
            e.acts_ext.elements
        );
        put_fire(&mut e, who, street, true);
        e.acts_ext.elements.water = BTreeMap::from([(flask, water(0.7))]);
        e.dispatch_free_in(c, who, &boil, None, None);
        let log = e.st.acts.log.last().unwrap();
        assert!(log.refusal.is_none(), "{log:?}");
        if let Some(due) = e.acts_ext.router.next_due() {
            let wait_s = due - clock_s(e.st.now);
            e.advance(Span::seconds(wait_s as i64 + 120)).unwrap();
        }
        assert_eq!(e.acts_ext.router.pending(), 0);
        assert_served(&e);
        let held = &e.acts_ext.elements.water;
        assert!(!held.contains_key(&mug), "{held:?}");
        if let Some(w) = held.get(&pot).filter(|w| w.boiled) {
            assert!(
                (w.kg - 0.7).abs() < 1e-6 && !held.contains_key(&flask),
                "{held:?}"
            );
            break;
        }
        heal(&mut e, who);
    }
}

/// DECISIONS 43: when the fire is out the work over it stops at the next look at it, and the heat that waited
/// for its end never lands. A flint in the bag is no fire to boil on.
#[test]
fn a_boiling_stops_when_the_fire_goes_out() {
    use we_contracts::scales::RefuseReason;
    for flint in [false, true] {
        let (mut e, c, who, street) = with_nothing_at(128, "street");
        let run = scene_at(&mut e, who, street);
        put_fire(&mut e, who, street, true);
        let pot = give(
            &mut e,
            who,
            ItemKind::Container,
            "pot",
            0.8,
            PersonSlot::Hand,
        );
        if flint {
            give(
                &mut e,
                who,
                ItemKind::Tool,
                "flint_steel",
                0.1,
                PersonSlot::Bag,
            );
        }
        start_boiling(&mut e, c, who, &run, pot);
        let now = e.st.now;
        let going = e.advance_acts(&run, now);
        assert_eq!(
            going.iter().map(|r| r.state).collect::<Vec<_>>(),
            [ProcState::Going],
            "{going:?}"
        );

        e.acts_ext.elements.fires.clear();
        e.acts_ext.elements.burnt_to = None;
        let stopped = e.advance_acts(&run, now);
        assert_eq!(stopped.len(), 1, "{stopped:?}");
        assert_eq!(stopped[0].state, ProcState::Stopped);
        assert_eq!(
            stopped[0].refused.as_ref().map(|r| r.reason),
            Some(RefuseReason::PlaceNoFire),
            "flint {flint}"
        );
        assert_eq!(e.acts_ext.router.pending(), 0, "flint {flint}");
        assert_eq!(e.acts_ext.elements.water[&pot], water(1.0));
        assert_served(&e);
    }
}

/// DECISIONS 45: the stack of a kindle that did not catch is lit without new wood, out of doors and at home. One
/// too wet to burn is no fuel.
#[test]
fn a_spoiled_kindle_is_lit_again_without_new_wood() {
    for key in ["street", "home"] {
        let (mut e, c, who, place) = with_nothing_at(129, key);
        give(
            &mut e,
            who,
            ItemKind::Tool,
            "flint_steel",
            0.1,
            PersonSlot::Hand,
        );
        assert_eq!(
            elements_refusal(&mut e, who, "el.kindle").as_deref(),
            Some("no_fuel"),
            "{key}"
        );
        for tries in 0.. {
            assert!(tries < 40, "{key}: no fire: log {:?}", e.st.acts.log.last());
            put_cold_stack(&mut e, who, place, 15.0);
            let r = e.dispatch_free_in(c, who, &frame("el.kindle"), None, None);
            assert_served(&e);
            let log = e.st.acts.log.last().unwrap();
            assert!(log.refusal.is_none(), "{key}: {log:?}");
            let fire = &e.acts_ext.elements.fires[&place];
            assert_eq!(fire.source.fuel_kg, 5.0, "{key}: {fire:?}");
            if fire.source.lit {
                assert!(r.done && fire.burning(), "{key}: {r:?} {fire:?}");
                break;
            }
            heal(&mut e, who);
        }
        put_cold_stack(&mut e, who, place, 1000.0);
        assert!(!e.acts_ext.elements.fires[&place].source.can_burn());
        assert_eq!(
            elements_refusal(&mut e, who, "el.kindle").as_deref(),
            Some("no_fuel"),
            "{key}"
        );
    }
}

/// DECISIONS 43, 45: a named thing that will not do, or none where the actor must choose, refuses the act before it
/// starts. It takes no time and leaves no trace, no offence and no failed call, and no other thing is used.
#[test]
fn an_act_with_a_thing_that_will_not_do_leaves_the_world_as_it_was() {
    let (mut e, c, who, street) = with_nothing_at(130, "street");
    let stone = give(&mut e, who, ItemKind::Misc, "stone", 1.0, PersonSlot::Bag);
    let mug = give(
        &mut e,
        who,
        ItemKind::Container,
        "mug",
        0.3,
        PersonSlot::Bag,
    );
    give(
        &mut e,
        who,
        ItemKind::Misc,
        "firewood",
        2.0,
        PersonSlot::Bag,
    );
    let pot = give(
        &mut e,
        who,
        ItemKind::Container,
        "pot",
        0.8,
        PersonSlot::Hand,
    );
    give(
        &mut e,
        who,
        ItemKind::Tool,
        "flint_steel",
        0.1,
        PersonSlot::Hand,
    );
    e.acts_ext.elements.water.insert(pot, water(1.5));
    let kindle = frame_on(&mut e, c, "el.kindle", &[(Role::Patient, stone)]);
    let pour = frame_on(&mut e, c, "el.pour", &[(Role::Patient, mug)]);
    let set = frame("el.set_fire");
    for (act, stack) in [
        (&kindle, false),
        (&set, false),
        (&pour, false),
        (&set, true),
    ] {
        if stack {
            put_cold_stack(&mut e, who, street, 15.0);
        }
        let store = e.acts_ext.elements.clone();
        let things: Vec<_> = e.st.items.iter().cloned().collect();
        let traces = e.st.acts.traces.present(street, e.st.now).len();
        let r = e.dispatch_free_in(c, who, act, None, None);
        let log = e.st.acts.log.last().unwrap();
        assert!(
            !r.done && !log.ok && log.refusal.is_some() && log.seconds == 0.0,
            "{r:?} {log:?}"
        );
        assert_eq!(e.acts_ext.elements, store, "{log:?}");
        assert_eq!(
            e.st.items.iter().cloned().collect::<Vec<_>>(),
            things,
            "{log:?}"
        );
        assert_eq!(
            e.st.acts.traces.present(street, e.st.now).len(),
            traces,
            "{log:?}"
        );
        assert!(e.st.society.raw.is_empty(), "{:?}", e.st.society.raw);
        assert_served(&e);
    }
}

/// DECISIONS 43: the grass of the field allows a kindle and a feed (s12 3.5.2), but the port has no such fuel. The
/// act is not staged and the gap names the fact; no port call is made that could only fail.
#[test]
fn the_grass_of_the_field_is_no_fuel_for_the_port() {
    let why = |key: &str| format!("elements.{key}: the fuel of the place is not modelled");
    let (mut e, c, who, field) = with_nothing_at(140, "field");
    // Without a flame the refusal is certain, whatever lies there.
    assert_eq!(
        elements_refusal(&mut e, who, "el.kindle").as_deref(),
        Some("no_flame")
    );
    give(
        &mut e,
        who,
        ItemKind::Tool,
        "flint_steel",
        0.1,
        PersonSlot::Hand,
    );
    assert_eq!(
        elements_facts(&mut e, who, "el.kindle", &[]).unwrap_err(),
        why("kindle")
    );
    e.dispatch_free_in(c, who, &frame("el.kindle"), None, None);
    assert_eq!(gaps(&e, "world.acts.typed"), [why("kindle")]);
    assert!(gaps(&e, "world.acts.port").is_empty(), "{:?}", e.st.gaps);
    assert!(e.acts_ext.elements.fires.is_empty());

    let (mut e, c, who, field2) = with_nothing_at(140, "field");
    assert_eq!(field, field2);
    put_fire(&mut e, who, field, true);
    assert_eq!(
        elements_facts(&mut e, who, "el.feed", &[]).unwrap_err(),
        why("feed")
    );
    e.dispatch_free_in(c, who, &frame("el.feed"), None, None);
    assert_eq!(gaps(&e, "world.acts.typed"), [why("feed")]);
    assert!(gaps(&e, "world.acts.port").is_empty(), "{:?}", e.st.gaps);
    assert!(e.acts_ext.elements.fires[&field].source.fuel_kg <= 5.0);
    // With wood at hand both are staged and allowed.
    give(
        &mut e,
        who,
        ItemKind::Misc,
        "firewood",
        1.0,
        PersonSlot::Hand,
    );
    give(
        &mut e,
        who,
        ItemKind::Tool,
        "flint_steel",
        0.1,
        PersonSlot::Bag,
    );
    for class in ["el.feed", "el.kindle"] {
        assert_eq!(elements_refusal(&mut e, who, class), None, "{class}");
    }
}

/// The offences of the world so far, with their victims.
fn cases(e: &Engine<MemStore>) -> Vec<(OffenceKind, Option<PersonId>)> {
    e.st.society
        .raw
        .iter()
        .map(|r| (r.kind, r.victim))
        .collect()
}

/// DECISIONS 51: rain in the own mug and the own torch wrong nobody; who sets another's wood on fire has one
/// arson and one damage to answer for.
#[test]
fn only_what_is_anothers_makes_a_case() {
    let (mut e, c, who, _) = with_nothing_at(131, "street");
    let other = e.st.people.keys().find(|p| *p != who).unwrap();
    let mut w = EngineConfig::bare().bare_weather.unwrap();
    w.precip_mm_h = 40.0;
    e.or.weather = Some(Arc::new(crate::genesis::ConstWeather(w)));
    let mug = give(
        &mut e,
        who,
        ItemKind::Container,
        "mug",
        0.3,
        PersonSlot::Hand,
    );
    let r = e.dispatch_free_in(c, who, &frame("el.draw_water"), None, None);
    assert!(
        r.done && e.acts_ext.elements.water.contains_key(&mug),
        "{r:?} log {:?}",
        e.st.acts.log.last()
    );
    assert_eq!(cases(&e), vec![]);
    e.or.weather = Some(Arc::new(crate::genesis::ConstWeather(
        EngineConfig::bare().bare_weather.unwrap(),
    )));

    let set_fire = |e: &mut Engine<MemStore>, kind: ItemKind, spec: &str, owner: PersonId| {
        for _ in 0..40 {
            empty_hands(e, who);
            heal(e, who);
            give(e, who, ItemKind::Tool, "flint_steel", 0.1, PersonSlot::Hand);
            let thing = give(e, who, kind, spec, 1.0, PersonSlot::Hand);
            e.st.items.get_mut(thing).unwrap().owner = Some(ActorId::Person(owner));
            e.st.society.raw.clear();
            let act = frame_on(e, c, "el.set_fire", &[(Role::Patient, thing)]);
            let r = e.dispatch_free_in(c, who, &act, None, None);
            assert_served(e);
            let log = e.st.acts.log.last().unwrap();
            assert!(log.refusal.is_none(), "{log:?}");
            if r.done {
                return cases(e);
            }
        }
        panic!("nothing burns: log {:?}", e.st.acts.log.last());
    };
    assert_eq!(set_fire(&mut e, ItemKind::Tool, "torch", who), vec![]);
    let mut burnt = set_fire(&mut e, ItemKind::Misc, "firewood", other);
    burnt.sort_by_key(|(kind, _)| *kind != OffenceKind::Arson);
    assert_eq!(
        burnt,
        [
            (OffenceKind::Arson, Some(other)),
            (OffenceKind::Damaged, Some(other))
        ]
    );
}

/// DECISIONS 51: shelter in the home of another is a trespass against who lives there, in the own home none.
#[test]
fn shelter_in_anothers_home_is_a_trespass() {
    let (mut e, c, who, _) = with_nothing_at(132, "home");
    let shelter = |e: &mut Engine<MemStore>| {
        let r = e.dispatch_free_in(c, who, &frame("el.shelter"), None, None);
        assert_served(e);
        assert!(r.done, "{r:?} log {:?}", e.st.acts.log.last());
        cases(e)
    };
    assert_eq!(shelter(&mut e), vec![]);
    // The house changes hands.
    let other = e.st.people.keys().find(|p| *p != who).unwrap();
    let house = e.st.people.get(who).unwrap().ext.address;
    assert!(house.is_some());
    let elsewhere = Some(we_contracts::space::Address {
        street: 900,
        house: 1,
        flat: None,
    });
    let all: Vec<PersonId> = e.st.people.keys().collect();
    for p in all {
        e.st.people.get_mut(p).unwrap().ext.address = if p == other { house } else { elsewhere };
    }
    assert_eq!(shelter(&mut e), [(OffenceKind::Trespassed, Some(other))]);
}

/// The weather of the bare world with an air pressure, which a world with a planet needs.
struct WithPressure(f64);
impl we_sim::oracles::WeatherOracle for WithPressure {
    fn at(&self, _: f64, _: f64, _: we_core::time::Instant) -> Option<we_sim::WeatherSample> {
        crate::config::EngineConfig::bare().bare_weather
    }
    fn pressure_hpa(&self, _: f64, _: f64, _: we_core::time::Instant) -> Option<f64> {
        Some(self.0)
    }
}

/// A people that makes no fire lights none, whatever it holds; the same hands of a human do.
#[test]
fn a_people_without_fire_lights_none() {
    use we_contracts::keys::SpeciesId;
    let mut model = crate::dispatch::tests::native_model(&[(81, 1.0)]);
    Arc::get_mut(&mut model)
        .unwrap()
        .biosphere
        .as_mut()
        .unwrap()
        .species[0]
        .fire = false;
    let (mut e, c, who, street) = with_nothing_at(105, "street");
    let hpa = 1000.0 * model.conditions.sea_level().pressure_bar;
    e.or.model = Some(model);
    e.or.weather = Some(Arc::new(WithPressure(hpa)));
    e.st.people.get_mut(who).unwrap().core.species = Some(SpeciesId(81));
    give(
        &mut e,
        who,
        ItemKind::Tool,
        "flint_steel",
        0.1,
        PersonSlot::Hand,
    );
    let wood = give(
        &mut e,
        who,
        ItemKind::Misc,
        "firewood",
        2.0,
        PersonSlot::Hand,
    );
    for _ in 0..5 {
        let r = e.dispatch_free_in(c, who, &frame("el.kindle"), None, None);
        assert_eq!(
            (r.done, r.refusal),
            (false, Some(RefuseReason::SpeciesCannot)),
            "{r:?} gaps {:?}",
            e.st.gaps
        );
        assert_eq!(e.st.items.get(wood).map(|it| it.mass_kg), Some(2.0));
        assert!(e.acts_ext.elements.fires.is_empty());
    }
    e.st.people.get_mut(who).unwrap().core.species = None;
    e.st.remove_item(wood).unwrap();
    kindle(&mut e, c, who, street);
}
