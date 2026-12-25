//! Elements acts of a world outside its scenes: what they do reaches the store of act-made fires and water
//! and the things of the world (REQ-ACTS-MAT-ELEM, DECISIONS 31 and 34).
use super::elements::{ElementChange, WorldPorts};
use super::tests_typed::{frame, gaps, give, put_fire, with_nothing_at};
use super::*;
use we_acts_material::elements::{judge, outcome, ElFacts, ElFrame, ElItem, PortCall};
use we_contracts::control::Handle;
use we_contracts::items::ItemAt;
use we_contracts::scales::{ItemKind, PersonSlot, Role};
use we_core::record::MemStore;
use we_core::scale::Degree;

fn water(kg: f64) -> HeldWater {
    HeldWater { kg, temp_c: 15.0, boiled: false }
}

/// No fact was missing, and every port call was served.
fn assert_served(e: &Engine<MemStore>) {
    for code in ["world.acts.typed", "world.acts.stage", "world.acts.port", "world.dispatch.effects"] {
        assert!(gaps(e, code).is_empty(), "{:?}", e.st.gaps);
    }
}

/// The fire of a place is put out with the water of a pot. Neither the fire nor the water is a thing of
/// the facts, so only the elements engine can judge the act.
#[test]
fn water_from_a_pot_puts_out_the_fire_of_the_place() {
    let (mut e, c, who, street) = with_nothing_at(101, "street");
    let pot = give(&mut e, who, ItemKind::Container, "pot", 0.8, PersonSlot::Hand);
    let mut tries = 0;
    loop {
        put_fire(&mut e, who, street, true);
        e.acts_ext.elements.water.insert(pot, water(1.5));
        let r = e.dispatch_free_in(c, who, &frame("el.extinguish"), None);
        assert_served(&e);
        let log = e.st.acts.log.last().unwrap();
        assert!(log.refusal.is_none(), "{log:?}");
        if !e.acts_ext.elements.fires[&street].burning() {
            assert!(r.done, "{r:?}");
            break;
        }
        // A bad roll leaves embers or the fire, and a fumble may hurt him.
        e.st.people.get_mut(who).unwrap().body.as_mut().unwrap().wounds.clear();
        tries += 1;
        assert!(tries < 40, "the fire burns on: log {:?}", e.st.acts.log.last());
    }
    let left = e.acts_ext.elements.water.get(&pot).map_or(0.0, |w| w.kg);
    assert!(left < 1.5, "{left} kg left");
    assert!(!e.st.place_states.contains_key(&street), "the state of the fire is in the store only");
}

/// Water carried to another place stands there in its pot, and the port finds the pot where it was brought.
#[test]
fn a_pot_of_water_goes_where_it_is_carried() {
    let (mut e, c, who, _) = with_nothing_at(102, "street");
    let me = ActorId::Person(who);
    let home = e.graphs[&e.st.people.get(who).unwrap().core.site].home_of[&who];
    let pot = give(&mut e, who, ItemKind::Container, "pot", 0.8, PersonSlot::Hand);
    let mut carry = frame("el.carry_water");
    let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Place(home));
    carry.roles.insert(Role::Destination, EntityRef::Place(Handle(h)));
    let mut tries = 0;
    loop {
        e.st.items.get_mut(pot).unwrap().at = ItemAt::Person { slot: PersonSlot::Hand, holder: me };
        e.acts_ext.elements.water.insert(pot, water(1.0));
        let r = e.dispatch_free_in(c, who, &carry, None);
        assert_served(&e);
        // A lesser grade spills some of it.
        if r.done && e.acts_ext.elements.water.get(&pot) == Some(&water(1.0)) {
            break;
        }
        e.st.people.get_mut(who).unwrap().body.as_mut().unwrap().wounds.clear();
        tries += 1;
        assert!(tries < 40, "never carried: log {:?}", e.st.acts.log.last());
    }
    assert!(matches!(e.st.items.get(pot).unwrap().at, ItemAt::Place { holder, .. } if holder == home), "{:?}", e.st.items.get(pot));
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
        assert_eq!(gaps(&e, "world.acts.weather").len(), unknown, "{key}: {:?}", e.st.gaps);
        let fire = &e.acts_ext.elements.fires[&place];
        assert!(fire.burning() && fire.source.fuel_kg < 5.0, "{key}: {fire:?}");
        assert_eq!(e.acts_ext.elements.burnt_to, Some(now.minute().0 + 10));
    }
}

/// A change of a thing that is gone by the time it lands is late, like every other row on it.
#[test]
fn a_change_of_a_thing_that_is_gone_is_late() {
    let (mut e, _, who, _) = with_nothing_at(104, "street");
    let wood = give(&mut e, who, ItemKind::Misc, "firewood", 1.0, PersonSlot::Hand);
    e.st.remove_item(wood).unwrap();
    let ports = WorldPorts {
        store: ElementStore::default(),
        views: BTreeMap::new(),
        minute: e.st.now.minute().0,
        changes: vec![ElementChange::FuelUsed { item: wood, kg: 1.0 }],
    };
    let now = e.st.now;
    e.settle_elements(ports, &[], now);
    assert_eq!(gaps(&e, "world.acts.late"), ["fuel_used: the thing is gone"]);
    assert!(gaps(&e, "world.acts.element").is_empty(), "{:?}", e.st.gaps);
}

/// Acts of one person at two places that land in one pass: he has a view at each of them.
#[test]
fn acts_at_two_places_land_in_one_pass() {
    let (mut e, _, who, street) = with_nothing_at(105, "street");
    let me = ActorId::Person(who);
    let home = e.graphs[&e.st.people.get(who).unwrap().core.site].home_of[&who];
    let wood = give(&mut e, who, ItemKind::Misc, "firewood", 2.0, PersonSlot::Hand);
    let flint = give(&mut e, who, ItemKind::Tool, "flint_steel", 0.1, PersonSlot::Hand);
    let calls: Vec<PortCall> = [street, home]
        .into_iter()
        .flat_map(|place| {
            let mut f = ElFacts::human(me);
            f.at = Some(TargetRef::Place(place));
            f.held = vec![ElItem::of(TargetRef::Item(wood), "firewood", None, 2.0), ElItem::of(TargetRef::Item(flint), "flint_steel", None, 0.1)];
            let fr = ElFrame::new("kindle");
            outcome(&fr, &judge(&fr, &f).unwrap(), Some(Degree::Great), &f).unwrap().port_calls
        })
        .collect();
    let now = e.st.now;
    let ports = e.element_ports(&calls, now).unwrap();
    assert!(gaps(&e, "world.acts.port").is_empty(), "{:?}", e.st.gaps);
    let seen: BTreeMap<PlaceId, bool> = ports.views.values().map(|v| (v.place.unwrap(), v.indoors)).collect();
    assert_eq!(seen, BTreeMap::from([(street, false), (home, true)]));
}
