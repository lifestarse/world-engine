use super::super::tests_typed::{
    elements_facts, frame, frame_on, gaps, give, put_fire, with_nothing_at,
};
use super::*;
use crate::control::HKey;
use we_acts_material::elements::ElFire;
use we_contracts::control::{EntityRef, Handle};
use we_contracts::keys::SceneKey;
use we_contracts::scales::{CastTier, ItemKind, Role, SceneKind};
use we_contracts::scene::{CastRole, SceneSpec};
use we_core::id::{PersonId, SceneId};
use we_core::record::MemStore;
use we_core::time::Span;

const HOME: PlaceId = PlaceId(7);
const WOOD: ItemId = ItemId(1);
const POT: ItemId = ItemId(2);
const MUG: ItemId = ItemId(3);
const TORCH: ItemId = ItemId(4);
const SHIRT: ItemId = ItemId(5);
const FLASK: ItemId = ItemId(6);
const KETTLE: ItemId = ItemId(8);
const COVER: ItemId = ItemId(9);

fn me() -> ActorId {
    ActorId::Person(PersonId(1))
}

fn at_home() -> ViewKey {
    (me(), Some(HOME))
}

fn thing(spec: &str, kg: f64) -> PortItem {
    PortItem {
        spec: spec.into(),
        kg,
        cap_kg: None,
        lit: false,
        wet_kg: Some(0.0),
        soak_share: 0.0,
        fuel: false,
        worn: false,
        broken: false,
    }
}

fn vessel(spec: &str, cap: f64) -> PortItem {
    PortItem {
        cap_kg: Some(cap),
        ..thing(spec, 0.5)
    }
}

fn view() -> PortView {
    let items = [
        (
            WOOD,
            PortItem {
                fuel: true,
                ..thing("firewood", 6.0)
            },
        ),
        (POT, vessel("pot", 1.5)),
        (MUG, vessel("mug", 0.3)),
        (TORCH, thing("torch", 0.5)),
        (
            SHIRT,
            PortItem {
                wet_kg: Some(0.2),
                soak_share: CLOTH_SOAK,
                ..thing("shirt", 0.3)
            },
        ),
        (FLASK, vessel("flask", 0.75)),
    ];
    PortView {
        place: Some(HOME),
        indoors: false,
        air_c: 15.0,
        humidity: 0.5,
        rain_mm_h: 0.0,
        boil_c: 100.0,
        water_c: Some(8.0),
        water_source: true,
        items: items.into_iter().collect(),
    }
}

fn ports() -> WorldPorts {
    WorldPorts {
        store: ElementStore::default(),
        features: BTreeMap::new(),
        views: [(at_home(), view())].into_iter().collect(),
        minute: 100,
        changes: Vec::new(),
    }
}

/// The call of the key step of a class.
fn call(port: &str, cls: &str, roles: &[(&str, TargetRef)]) -> PortCall {
    PortCall {
        family: "elements".into(),
        port: port.into(),
        cls: cls.into(),
        actor: me(),
        place: Some(TargetRef::Place(HOME)),
        n: 0,
        primitive: key_primitive(port, cls).unwrap().into(),
        roles: roles
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect(),
        manner: None,
        amount: None,
        topic: None,
        check: None,
        degree: None,
        grade: Some(ElGrade::Full),
        seconds: None,
        open: false,
        method: None,
        tool: None,
        met: "stand".into(),
        met_detail: None,
        physics: data().world.physics.clone(),
    }
}

fn kindle(kg: f64) -> PortCall {
    PortCall {
        amount: Some(kg),
        ..call(
            "fire.kindle",
            "el.kindle",
            &[("patient", TargetRef::Item(WOOD))],
        )
    }
}

fn lit(kg: f64) -> WorldPorts {
    let mut p = ports();
    let r = p.call(&kindle(kg));
    assert!(r.ok, "{r:?}");
    p.changes.clear();
    p
}

fn give_water(p: &mut WorldPorts, id: ItemId, kg: f64) {
    p.store.water.insert(
        id,
        HeldWater {
            kg,
            temp_c: 15.0,
            boiled: false,
        },
    );
}

fn dry_sky(_: PlaceId, _: i64) -> Option<f64> {
    None
}

fn reason(r: &PortReply) -> Option<&str> {
    assert!(!r.ok, "{r:?}");
    r.reason.as_deref()
}

#[test]
fn kindle_uses_the_fuel_and_lights_a_fire() {
    let mut p = ports();
    let r = p.call(&kindle(2.0));
    assert!(r.ok, "{r:?}");
    let f = &p.store.fires[&HOME];
    assert!(f.source.lit && !f.smoulder && f.by == me());
    assert_eq!(
        (f.source.kind, f.source.fuel_kg),
        (SourceKind::Campfire, 2.0)
    );
    assert_eq!(p.store.burnt_to, Some(100));
    assert_eq!(
        p.changes,
        [ElementChange::FuelUsed {
            item: WOOD,
            kg: 2.0
        }]
    );
    assert_eq!(
        p.views[&at_home()].items[&WOOD].kg,
        4.0,
        "the next call sees what is left"
    );

    let feed = call(
        "fire.feed",
        "el.feed",
        &[
            ("patient", TargetRef::Item(WOOD)),
            ("destination", TargetRef::Place(HOME)),
        ],
    );
    assert!(p.call(&feed).ok);
    assert_eq!(p.store.fires[&HOME].source.fuel_kg, 6.0);
    assert!(!p.views[&at_home()].items.contains_key(&WOOD));
    assert_eq!(reason(&p.call(&feed)), Some(NO_ITEM));
}

/// Acts of one person at two places that land in one pass: each call is served from the view of its own
/// place, and what one uses up is gone from the other.
#[test]
fn the_calls_of_one_actor_from_two_places_have_a_view_each() {
    let yard = PlaceId(8);
    let mut p = ports();
    p.views.insert(
        (me(), Some(yard)),
        PortView {
            place: Some(yard),
            ..view()
        },
    );
    assert!(p.call(&kindle(2.0)).ok);
    let there = PortCall {
        place: Some(TargetRef::Place(yard)),
        ..kindle(6.0)
    };
    assert!(p.call(&there).ok);
    assert_eq!(p.store.fires[&HOME].source.fuel_kg, 2.0);
    assert_eq!(
        p.store.fires[&yard].source.fuel_kg, 4.0,
        "what the first left"
    );
    assert_eq!(reason(&p.call(&kindle(1.0))), Some(NO_ITEM));
    let nowhere = PortCall {
        place: Some(TargetRef::Place(PlaceId(9))),
        ..kindle(1.0)
    };
    assert_eq!(reason(&p.call(&nowhere)), Some(NO_ENV));
}

#[test]
fn the_grade_decides_what_a_kindle_leaves() {
    let mut p = ports();
    assert!(
        p.call(&PortCall {
            grade: Some(ElGrade::Partial),
            ..kindle(2.0)
        })
        .ok
    );
    assert!(p.store.fires[&HOME].smoulder && !p.store.fires[&HOME].source.lit);
    // fanned embers flame up
    assert!(
        p.call(&call(
            "fire.fan",
            "el.fan",
            &[("patient", TargetRef::Place(HOME))]
        ))
        .ok
    );
    assert!(p.store.fires[&HOME].source.lit && !p.store.fires[&HOME].smoulder);

    // a spoiled kindle leaves a cold stack, and the next one lights it without more wood
    let mut p = ports();
    let r = p.call(&PortCall {
        grade: Some(ElGrade::Spoil),
        ..kindle(2.0)
    });
    assert_eq!((r.ok, r.state.as_deref()), (true, Some("spoiled")));
    assert!(!p.store.fires[&HOME].burning() && p.store.burnt_to.is_none());
    assert!(p.call(&call("fire.kindle", "el.kindle", &[])).ok);
    assert_eq!(
        (
            p.store.fires[&HOME].source.lit,
            p.store.fires[&HOME].source.fuel_kg
        ),
        (true, 2.0)
    );
    assert_eq!(p.changes.len(), 1);

    // the degree stands in for a missing grade, and the degree of a refusal is no outcome
    let mut p = ports();
    assert!(
        p.call(&PortCall {
            grade: None,
            degree: Some(-1),
            ..kindle(2.0)
        })
        .ok
    );
    assert!(p.store.fires[&HOME].smoulder);
    assert_eq!(
        reason(&p.call(&PortCall {
            grade: None,
            degree: Some(-4),
            ..kindle(2.0)
        })),
        Some(BAD_DEGREE)
    );
}

#[test]
fn fuel_that_cannot_burn_is_no_fuel() {
    let mut p = ports();
    p.views
        .get_mut(&at_home())
        .unwrap()
        .items
        .get_mut(&WOOD)
        .unwrap()
        .wet_kg = Some(48.0); // 800 % of the dry mass
    assert_eq!(reason(&p.call(&kindle(2.0))), Some(NO_FUEL));
    assert_eq!(
        reason(&p.call(&call(
            "fire.set",
            "el.set_fire",
            &[("patient", TargetRef::Item(SHIRT))]
        ))),
        Some(NO_FUEL)
    );
    assert_eq!(
        reason(&p.call(&call(
            "fire.set",
            "el.set_fire",
            &[("patient", TargetRef::Place(HOME))]
        ))),
        Some(NO_FUEL)
    );
    assert!(p.store.is_empty() && p.changes.is_empty());
}

#[test]
fn a_torch_is_lit_and_put_out_as_a_thing() {
    let mut p = ports();
    assert!(
        p.call(&call(
            "fire.set",
            "el.set_fire",
            &[("patient", TargetRef::Item(TORCH))]
        ))
        .ok
    );
    assert!(
        p.call(&call(
            "fire.light",
            "el.light",
            &[("patient", TargetRef::Item(TORCH))]
        ))
        .ok
    );
    assert!(
        p.call(&call(
            "fire.quench",
            "el.extinguish",
            &[("patient", TargetRef::Item(TORCH))]
        ))
        .ok
    );
    assert_eq!(
        p.changes,
        [
            ElementChange::Lit {
                item: TORCH,
                on: true
            },
            ElementChange::Lit {
                item: TORCH,
                on: false
            }
        ]
    );
    assert!(p.store.is_empty());
    assert_eq!(
        reason(&p.call(&call(
            "fire.light",
            "el.light",
            &[("patient", TargetRef::Item(TORCH))]
        ))),
        Some(NO_FIRE)
    );
}

#[test]
fn burning_in_one_pass_equals_many_small_passes() {
    let start = lit(5.0).store;
    let mut one = start.clone();
    one.burn_to(130, &mut dry_sky);
    let mut many = start.clone();
    for m in 101..=130 {
        many.burn_to(m, &mut dry_sky);
        many.burn_to(m, &mut dry_sky); // the same minute again burns nothing
    }
    assert_eq!(one, many);
    let left = one.fires[&HOME].source.fuel_kg;
    assert!(left > 0.0 && left < 5.0, "{left}");

    // to the end, past the minute the fuel ran out
    one.burn_to(1000, &mut dry_sky);
    for m in (131..=1000).step_by(7) {
        many.burn_to(m, &mut dry_sky);
    }
    assert_eq!(one, many);
    assert!(one.is_empty(), "a burnt-out fire is dropped: {one:?}");
}

#[test]
fn rain_puts_a_fire_out_and_leaves_the_stack() {
    let mut s = lit(5.0).store;
    s.burn_to(110, &mut |_, _| Some(RAIN_OUT_MM_H / 2.0));
    assert!(s.fires[&HOME].source.lit, "a light rain does not");
    s.burn_to(120, &mut |p, m| {
        (p == HOME && m == 115).then_some(RAIN_OUT_MM_H)
    });
    let f = &s.fires[&HOME];
    assert!(!f.burning() && f.source.fuel_kg > 0.0);
    assert_eq!(s.burnt_to, None);
    let cold = s.clone();
    s.burn_to(500, &mut |_, _| {
        panic!("no fire burns, so nobody asks for the rain")
    });
    assert_eq!(s, cold);
}

#[test]
fn quenching_takes_enough_water() {
    let quench = call(
        "fire.quench",
        "el.extinguish",
        &[("patient", TargetRef::Place(HOME))],
    );
    let mut p = lit(5.0);
    assert_eq!(reason(&p.call(&quench)), Some(NO_WATER), "none at hand");
    give_water(&mut p, POT, 0.1);
    assert_eq!(reason(&p.call(&quench)), Some(NO_WATER), "too little");
    assert!(p.store.fires[&HOME].source.lit);
    assert_eq!(p.store.water[&POT].kg, 0.1);

    give_water(&mut p, POT, 1.5);
    let need = quench_kg(&p.store.fires[&HOME], 15.0, 100.0).unwrap();
    assert!(need > 0.1 && need < 1.5, "{need}");
    assert!(p.call(&quench).ok);
    assert!(!p.store.fires[&HOME].burning() && p.store.burnt_to.is_none());
    assert!((p.store.water[&POT].kg - (1.5 - need)).abs() < 1e-12);
    assert_eq!(reason(&p.call(&quench)), Some(NO_FIRE), "it is out");
}

#[test]
fn a_cover_smothers_and_a_partial_quench_leaves_embers() {
    let quench = call(
        "fire.quench",
        "el.extinguish",
        &[("cover", TargetRef::Item(COVER))],
    );
    let mut p = lit(5.0);
    p.views
        .get_mut(&at_home())
        .unwrap()
        .items
        .insert(COVER, thing("blanket", 1.5));
    assert!(
        p.call(&PortCall {
            grade: Some(ElGrade::Partial),
            ..quench.clone()
        })
        .ok
    );
    assert!(p.store.fires[&HOME].smoulder && p.store.burnt_to == Some(100));
    assert!(p.call(&quench).ok);
    assert!(!p.store.fires[&HOME].burning());
}

/// The call names the flask as the thing in the hand. Its water is too little, and the blanket beside it
/// does the work; a cloak on the back does not.
#[test]
fn a_blanket_at_hand_helps_out_when_the_water_is_too_little() {
    for (cover, out) in [
        (thing("blanket", 1.5), true),
        (
            PortItem {
                worn: true,
                ..thing("cloak", 1.5)
            },
            false,
        ),
    ] {
        let mut p = lit(5.0);
        give_water(&mut p, FLASK, 0.1);
        p.views
            .get_mut(&at_home())
            .unwrap()
            .items
            .insert(COVER, cover);
        let calls = act_calls("el.extinguish", &[], vec![el(FLASK, "flask", 0.1)]);
        assert_eq!(
            run(&mut p, &calls),
            if out {
                vec![]
            } else {
                vec![NO_WATER.to_string()]
            }
        );
        assert_eq!(p.store.fires[&HOME].burning(), !out);
        assert_eq!(p.store.water[&FLASK].kg, 0.1, "not spent in vain");
    }
}

#[test]
fn drawing_and_pouring_conserve_water() {
    let mut p = ports();
    let draw = PortCall {
        amount: Some(1.0),
        ..call(
            "water.draw",
            "el.draw_water",
            &[("destination", TargetRef::Item(POT))],
        )
    };
    assert!(p.call(&draw).ok);
    assert_eq!(
        p.store.water[&POT],
        HeldWater {
            kg: 1.0,
            temp_c: 8.0,
            boiled: false
        }
    );
    assert!(p.call(&draw).ok);
    assert_eq!(p.store.water[&POT].kg, 1.5, "no more than the pot holds");
    assert_eq!(reason(&p.call(&draw)), Some(NO_CONTAINER), "it is full");

    let pour = |to: TargetRef| {
        call(
            "water.pour",
            "el.pour",
            &[("source", TargetRef::Item(POT)), ("destination", to)],
        )
    };
    assert!(p.call(&pour(TargetRef::Item(MUG))).ok);
    assert_eq!(p.store.water[&MUG].kg, 0.3);
    assert!((p.store.water[&POT].kg - 1.2).abs() < 1e-12);
    assert_eq!(
        reason(&p.call(&pour(TargetRef::Item(MUG)))),
        Some(NO_CONTAINER)
    );

    let some = |to: TargetRef| PortCall {
        amount: Some(0.2),
        ..pour(to)
    };
    assert!(p.call(&some(TargetRef::Item(SHIRT))).ok);
    assert!(p.call(&some(TargetRef::Actor(me()))).ok);
    assert_eq!(
        p.changes,
        [
            ElementChange::Wet {
                item: SHIRT,
                soak_kg: 0.2
            },
            ElementChange::WetBody { who: me(), kg: 0.2 }
        ]
    );
    assert!((p.store.water[&POT].kg - 0.8).abs() < 1e-12);
    assert!(p.call(&pour(TargetRef::Place(HOME))).ok);
    assert!(!p.store.water.contains_key(&POT), "an empty pot has no row");
    assert_eq!(
        reason(&p.call(&pour(TargetRef::Place(HOME)))),
        Some(NO_WATER)
    );
}

fn pour_over_the_shirt(kg: f64) -> PortCall {
    PortCall {
        amount: Some(kg),
        ..call(
            "water.pour",
            "el.pour",
            &[
                ("source", TargetRef::Item(POT)),
                ("destination", TargetRef::Item(SHIRT)),
            ],
        )
    }
}

#[test]
fn a_thing_soaks_up_no_more_than_it_holds() {
    let mut p = ports();
    give_water(&mut p, POT, 1.5);
    assert!(p.call(&pour_over_the_shirt(0.05)).ok);
    assert!((p.views[&at_home()].items[&SHIRT].wet_kg.unwrap() - 0.25).abs() < 1e-12);
    assert!(p.call(&pour_over_the_shirt(1.0)).ok);
    assert_eq!(
        p.views[&at_home()].items[&SHIRT].wet_kg,
        Some(0.3),
        "its own mass"
    );
    assert!(
        (p.store.water[&POT].kg - 0.45).abs() < 1e-12,
        "the rest ran off"
    );
    // No water wets nothing.
    p.changes.clear();
    assert!(p.call(&pour_over_the_shirt(0.0)).ok);
    assert!(p.changes.is_empty(), "{:?}", p.changes);
}

/// Lands changes of the ports on the things of the world.
fn land(e: &mut Engine<MemStore>, changes: Vec<ElementChange>) {
    let ports = WorldPorts {
        store: std::mem::take(&mut e.acts_ext.elements),
        features: std::mem::take(&mut e.link.features),
        views: BTreeMap::new(),
        minute: 0,
        changes,
    };
    let now = e.st.now;
    e.settle_elements(ports, &[], now);
}

/// What a thing keeps of the water poured over it hangs on the thing, not on the first splash.
#[test]
fn the_record_keeps_the_water_a_thing_can_hold() {
    let (mut e, _, who, _) = with_nothing_at(114, "street");
    let shirt = give(
        &mut e,
        who,
        ItemKind::Clothing,
        "shirt",
        0.3,
        PersonSlot::Bag,
    );
    let wood = give(
        &mut e,
        who,
        ItemKind::Misc,
        "firewood",
        2.0,
        PersonSlot::Bag,
    );
    let knife = give(&mut e, who, ItemKind::Tool, "knife", 0.2, PersonSlot::Bag);
    let wet = |item: ItemId, soak_kg: f64| ElementChange::Wet { item, soak_kg };
    let record = |e: &Engine<MemStore>, id: ItemId| {
        e.st.items.get(id).map(|it| (it.state, it.soak)).unwrap()
    };

    land(&mut e, vec![wet(shirt, 0.01)]);
    assert_eq!(record(&e, shirt), (ItemState::Wet, Some(0.01)));
    land(
        &mut e,
        vec![ElementChange::Dried {
            item: shirt,
            kg: 0.01,
        }],
    );
    assert_eq!(record(&e, shirt), (ItemState::Whole, None));
    land(
        &mut e,
        vec![wet(shirt, 8.0), wet(wood, 5.0), wet(knife, 5.0)],
    );
    assert_eq!(record(&e, shirt), (ItemState::Wet, Some(0.3)));
    for (id, hold) in [
        (wood, 2.0 * WOOD_FSP_PCT / 100.0),
        (knife, 0.2 * SURFACE_SOAK),
    ] {
        let (state, soak) = record(&e, id);
        assert!(
            state == ItemState::Wet && (soak.unwrap() - hold).abs() < 1e-12,
            "{soak:?} of {hold} kg"
        );
    }
    assert!(gaps(&e, "world.acts.element").is_empty(), "{:?}", e.st.gaps);

    // Wet by an act that does not say how much: a splash leaves that unknown, a bucket does not.
    e.st.items.get_mut(shirt).unwrap().soak = None;
    land(&mut e, vec![wet(shirt, 0.1)]);
    assert_eq!(record(&e, shirt), (ItemState::Wet, None));
    land(&mut e, vec![wet(shirt, 8.0)]);
    assert_eq!(record(&e, shirt), (ItemState::Wet, Some(0.3)));
}

/// Snowfall is no rain: it does not put out a fire in the open that a rain of the same strength puts out,
/// and nobody sees rain in it.
#[test]
fn snow_does_not_put_a_fire_out() {
    for (air_c, snow_mm_h, rain) in [(-5.0, 4.0, 0.0), (-5.0, 0.0, 0.0), (8.0, 0.0, 4.0)] {
        let (mut e, _, who, street) = with_nothing_at(125, "street");
        let mut w = crate::config::EngineConfig::bare().bare_weather.unwrap();
        (w.air_c, w.precip_mm_h, w.snow_mm_h) = (air_c, 4.0, snow_mm_h);
        e.or.weather = Some(std::sync::Arc::new(crate::genesis::ConstWeather(w)));
        put_fire(&mut e, who, street, true);
        let now = e.st.now;
        e.burn_elements(now);
        e.burn_elements(now.saturating_add(we_core::time::Span::minutes(5)));
        assert_eq!(
            e.acts_ext.elements.fires[&street].burning(),
            rain == 0.0,
            "{air_c} C"
        );
        let v = e
            .port_view((ActorId::Person(who), Some(street)), &[], now)
            .unwrap();
        assert_eq!(v.rain_mm_h, rain, "{air_c} C");
    }
}

/// Everybody dies on the day a fire was lit. The place graph of the site is gone from midnight on, and the
/// fire still burns down, the same in the running world and in a reopened one.
#[test]
fn a_fire_whose_people_died_burns_the_same_after_a_reopen() {
    for key in ["home", "street"] {
        let left = || {
            let (mut e, c, who, place) = with_nothing_at(117, key);
            put_fire(&mut e, who, place, true);
            e.detach(c).unwrap();
            let now = e.st.now;
            e.burn_elements(now);
            let all: Vec<(PersonId, String)> =
                e.st.people.keys().map(|p| (p, "t".to_string())).collect();
            we_sim::life::apply_deaths(&mut e.st, &e.or, &all, now);
            e
        };
        let (mut kept, mut other) = (left(), left());
        assert!(kept.acts_ext.elements.burnt_to.is_some());
        other.close().unwrap();
        let mut reopened = Engine::open(other.into_store(), None).unwrap();
        assert!(
            !kept.graphs.is_empty() && reopened.graphs == kept.graphs,
            "both have the graph until midnight"
        );
        for e in [&mut kept, &mut reopened] {
            e.advance(we_core::time::Span::std_days(2)).unwrap();
            assert!(e.graphs.is_empty(), "nobody lives there any more");
            assert!(
                gaps(e, "world.acts.weather").is_empty(),
                "{key}: {:?}",
                e.st.gaps
            );
            assert!(
                e.acts_ext.elements.is_empty(),
                "{key}: {:?}",
                e.acts_ext.elements
            );
        }
        assert_eq!(
            reopened.fingerprint().unwrap(),
            kept.fingerprint().unwrap(),
            "{key}"
        );
    }
}

#[test]
fn water_poured_on_a_fire_puts_it_out_when_it_is_enough() {
    let mut p = lit(5.0);
    give_water(&mut p, POT, 1.0);
    let pour = |kg: f64| PortCall {
        amount: Some(kg),
        ..call(
            "water.pour",
            "el.pour",
            &[
                ("source", TargetRef::Item(POT)),
                ("destination", TargetRef::Place(HOME)),
            ],
        )
    };
    assert!(p.call(&pour(0.1)).ok);
    assert!(p.store.fires[&HOME].source.lit);
    assert!(p.call(&pour(0.9)).ok);
    assert!(!p.store.fires[&HOME].burning());
    assert!(p.store.water.is_empty());
}

#[test]
fn boiling_keeps_the_water_and_takes_the_time_of_the_energy() {
    let boil = call("fire.heat", "el.boil", &[("patient", TargetRef::Item(POT))]);
    let mut p = lit(5.0);
    give_water(&mut p, POT, 1.0);
    let r = p.call(&boil);
    assert_eq!((r.ok, r.state.as_deref()), (true, Some("boiling")));
    let w = p.store.water[&POT];
    assert!((w.kg - 1.0).abs() < 1e-9 && w.temp_c == 100.0 && w.boiled);
    // 1 kg from 15 to 100 C by the contact flux on one pot
    let secs = 4186.0 * 85.0 / (FLAME_CONTACT_KW_M2 * 1000.0 * POT_AREA_M2);
    assert!((r.seconds.unwrap() - secs).abs() < 1e-6, "{r:?}");

    // half the energy does not boil it; more time than it needs makes steam
    give_water(&mut p, POT, 1.0);
    assert!(
        p.call(&PortCall {
            grade: Some(ElGrade::Partial),
            ..boil.clone()
        })
        .ok
    );
    let w = p.store.water[&POT];
    assert!(
        (w.temp_c - 57.5).abs() < 1e-6 && !w.boiled && w.kg == 1.0,
        "{w:?}"
    );
    give_water(&mut p, POT, 1.0);
    assert!(
        p.call(&PortCall {
            seconds: Some(secs + 600.0),
            ..boil.clone()
        })
        .ok
    );
    let w = p.store.water[&POT];
    assert!(w.boiled && w.kg < 1.0 && w.kg > 0.0, "{w:?}");

    // the seconds of a call have passed when it lands: a fire that will not last as long again takes
    // none of them back
    let left_s = p.store.fires[&HOME].lasts_s().unwrap();
    give_water(&mut p, POT, 1.5);
    assert_eq!(
        p.call(&PortCall {
            seconds: Some(left_s + 60.0),
            ..boil.clone()
        })
        .seconds,
        Some(left_s + 60.0)
    );
    // without them the heating is no longer than the fire
    p.store.fires.get_mut(&HOME).unwrap().source.burn_kg_h = Some(5.0 * 36.0);
    let left_s = p.store.fires[&HOME].lasts_s().unwrap();
    give_water(&mut p, POT, 1.5);
    assert!(left_s < secs, "{left_s} s");
    assert_eq!(p.call(&boil).seconds, Some(left_s));
    p.store.fires.get_mut(&HOME).unwrap().source.burn_kg_h = None;

    // water of a flask goes into the pot, and an empty pot is filled at the source
    p.store.water.clear();
    give_water(&mut p, FLASK, 0.5);
    assert!(
        p.call(&call(
            "fire.heat",
            "el.boil",
            &[
                ("patient", TargetRef::Item(FLASK)),
                ("vessel", TargetRef::Item(POT))
            ]
        ))
        .ok
    );
    assert!(
        !p.store.water.contains_key(&FLASK)
            && (p.store.water[&POT].kg - 0.5).abs() < 1e-9
            && p.store.water[&POT].boiled
    );
    p.store.water.clear();
    assert!(p.call(&boil).ok);
    assert!((p.store.water[&POT].kg - 1.5).abs() < 1e-9);
}

/// An empty pot in the rain: the seconds of the trial (`Engine::heating_time`) are those of the rain of one
/// step, and the call that lands with them boils that same water and not the drops of its own seconds.
#[test]
fn rain_boils_in_the_time_reckoned_for_it() {
    let mut p = lit(5.0);
    let v = p.views.get_mut(&at_home()).unwrap();
    (v.water_source, v.water_c, v.rain_mm_h) = (false, None, 2.0);
    let boil = call("fire.heat", "el.boil", &[("patient", TargetRef::Item(POT))]);
    let secs = p.clone().call(&boil).seconds.unwrap();
    assert!(secs > 0.0 && secs < STEP_S, "{secs} s");

    let r = p.call(&PortCall {
        seconds: Some(secs),
        ..boil
    });
    assert_eq!((r.ok, r.state.as_deref()), (true, Some("boiling")), "{r:?}");
    let w = p.store.water.get(&POT).expect("the pot is not dry");
    let rain = rain_kg(2.0, pot_area(1.5 / 1000.0), STEP_S);
    assert!(
        (w.kg - rain).abs() < 1e-9 && w.temp_c == 100.0 && w.boiled,
        "{w:?} of {rain} kg"
    );

    // Water drawn from the rain is what falls in the time of the draw.
    p.store.water.clear();
    let draw = PortCall {
        seconds: Some(600.0),
        ..call(
            "water.draw",
            "el.draw_water",
            &[("destination", TargetRef::Item(POT))],
        )
    };
    assert!(p.call(&draw).ok);
    assert!(
        (p.store.water[&POT].kg - 10.0 * rain).abs() < 1e-9,
        "{:?}",
        p.store.water
    );
}

#[test]
fn snow_melts_into_the_pot() {
    let mut p = lit(5.0);
    let r = p.call(&PortCall {
        amount: Some(1.0),
        ..call(
            "fire.heat",
            "el.melt_snow",
            &[("vessel", TargetRef::Item(POT))],
        )
    });
    assert_eq!(r.state.as_deref(), Some("melted"), "{r:?}");
    let w = p.store.water[&POT];
    assert!((w.kg - 1.0).abs() < 1e-9 && w.temp_c == 0.0 && !w.boiled);
    assert!(
        (r.seconds.unwrap() - 334_000.0 / (FLAME_CONTACT_KW_M2 * 1000.0 * POT_AREA_M2)).abs()
            < 1e-6
    );
}

/// The calls the family sends for an act that succeeds with these things in the hands, at home by a fire.
fn act_calls(cls: &str, roles: &[(&str, ItemId)], held: Vec<ElItem>) -> Vec<PortCall> {
    let mut f = ElFacts::human(me());
    f.at = Some(TargetRef::Place(HOME));
    f.fires = vec![ElFire {
        id: TargetRef::Place(HOME),
        lit: true,
        smoulder: false,
        dist_m: Some(0.0),
    }];
    f.held = held;
    let mut fr = ElFrame::new(cls);
    fr.roles.extend(
        roles
            .iter()
            .map(|(r, i)| (r.to_string(), TargetRef::Item(*i))),
    );
    outcome(&fr, &judge(&fr, &f).unwrap(), Some(Degree::Great), &f)
        .unwrap()
        .port_calls
}

fn el(id: ItemId, spec: &str, water_kg: f64) -> ElItem {
    let mut x = ElItem::of(TargetRef::Item(id), spec, None, 0.5);
    x.cap_kg = we_space::items::capacity_l(spec);
    x.fill_water_kg = (water_kg > 0.0).then_some(water_kg);
    x
}

/// The reasons of the calls that failed.
fn run(p: &mut WorldPorts, calls: &[PortCall]) -> Vec<String> {
    calls.iter().filter_map(|c| p.call(c).reason).collect()
}

/// DECISIONS 45: a role the frame names is never replaced. The kettle named has a higher id than the pot
/// and the mug, and the mug has water of its own.
#[test]
fn water_is_boiled_in_the_vessel_the_act_names() {
    let with_kettle = |flask_kg: f64| {
        let mut p = lit(5.0);
        p.views
            .get_mut(&at_home())
            .unwrap()
            .items
            .insert(KETTLE, vessel("kettle", 1.5));
        give_water(&mut p, FLASK, flask_kg);
        give_water(&mut p, MUG, 0.2);
        p
    };
    let mug = HeldWater {
        kg: 0.2,
        temp_c: 15.0,
        boiled: false,
    };
    let calls = act_calls(
        "el.boil",
        &[("instrument", KETTLE)],
        vec![el(FLASK, "flask", 0.5), el(KETTLE, "kettle", 0.0)],
    );
    let mut p = with_kettle(0.5);
    assert_eq!(run(&mut p, &calls), [""; 0]);
    let w = p.store.water[&KETTLE];
    assert!((w.kg - 0.5).abs() < 1e-9 && w.boiled, "{w:?}");
    assert_eq!(
        p.store.water.keys().copied().collect::<Vec<_>>(),
        [MUG, KETTLE],
        "the flask is empty"
    );
    assert_eq!(p.store.water[&MUG], mug);

    // The named water joins what is in the vessel already.
    let boil = |vessel: ItemId| {
        call(
            "fire.heat",
            "el.boil",
            &[
                ("patient", TargetRef::Item(FLASK)),
                ("vessel", TargetRef::Item(vessel)),
            ],
        )
    };
    let mut p = with_kettle(0.5);
    give_water(&mut p, KETTLE, 0.7);
    assert!(p.call(&boil(KETTLE)).ok);
    assert!(
        (p.store.water[&KETTLE].kg - 1.2).abs() < 1e-9 && !p.store.water.contains_key(&FLASK),
        "{:?}",
        p.store.water
    );

    // A vessel that will not do is not replaced either, and nothing is poured.
    let mut p = with_kettle(0.5);
    give_water(&mut p, KETTLE, 1.5);
    let before = p.store.clone();
    assert_eq!(
        reason(&p.call(&boil(KETTLE))),
        Some(NO_CONTAINER),
        "it is full"
    );
    assert_eq!(
        reason(&p.call(&boil(FLASK))),
        Some(NO_CONTAINER),
        "it cannot stand the fire"
    );
    assert_eq!(reason(&p.call(&boil(ItemId(77)))), Some(NO_ITEM));
    p.store.water.remove(&FLASK);
    assert_eq!(
        reason(&p.call(&boil(KETTLE))),
        Some(NO_WATER),
        "the flask named is empty"
    );
    give_water(&mut p, FLASK, 0.5);
    assert_eq!(p.store, before);
}

#[test]
fn snow_is_melted_in_the_vessel_the_act_names() {
    let mut p = lit(5.0);
    let snow = ItemId(10);
    let items = &mut p.views.get_mut(&at_home()).unwrap().items;
    items.insert(KETTLE, vessel("kettle", 1.5));
    items.insert(snow, thing("snow", 0.4));
    let calls = act_calls(
        "el.melt_snow",
        &[("instrument", KETTLE)],
        vec![el(snow, "snow", 0.0), el(KETTLE, "kettle", 0.0)],
    );
    assert_eq!(run(&mut p, &calls), [""; 0]);
    assert_eq!(p.store.water.keys().copied().collect::<Vec<_>>(), [KETTLE]);
    assert!((p.store.water[&KETTLE].kg - 0.4).abs() < 1e-9);
    assert_eq!(
        reason(&p.call(&call("fire.heat", "el.melt_snow", &[]))),
        Some(NO_CONTAINER),
        "no vessel is named"
    );
}

/// DECISIONS 45 and 40: the cloak on the back is not taken for it, and a broken spade throws no
/// earth. A blanket in the hand is taken.
#[test]
fn a_worn_cloak_and_a_broken_spade_put_no_fire_out() {
    let mut worn = el(COVER, "cloak", 0.0);
    worn.worn = true;
    // The facts give a broken thing no tag of a tool.
    let mut broken = el(COVER, "spade", 0.0);
    broken.tags.clear();
    for (held, seen) in [
        (
            worn,
            PortItem {
                worn: true,
                ..thing("cloak", 1.5)
            },
        ),
        (
            broken,
            PortItem {
                broken: true,
                ..thing("spade", 1.5)
            },
        ),
    ] {
        let mut p = lit(5.0);
        p.views
            .get_mut(&at_home())
            .unwrap()
            .items
            .insert(COVER, seen.clone());
        assert_eq!(
            run(&mut p, &act_calls("el.extinguish", &[], vec![held])),
            [NO_WATER],
            "{seen:?}"
        );
        // Not when the call names it either.
        assert_eq!(
            reason(&p.call(&call(
                "fire.quench",
                "el.extinguish",
                &[("cover", TargetRef::Item(COVER))]
            ))),
            Some(NO_WATER),
            "{seen:?}"
        );
        assert!(p.store.fires[&HOME].source.lit, "{seen:?}");
    }
    let mut p = lit(5.0);
    p.views
        .get_mut(&at_home())
        .unwrap()
        .items
        .insert(COVER, thing("blanket", 1.5));
    assert_eq!(
        run(
            &mut p,
            &act_calls("el.extinguish", &[], vec![el(COVER, "blanket", 0.0)])
        ),
        [""; 0]
    );
    assert!(!p.store.fires[&HOME].burning());
}

/// A wet thing whose water nobody knows is neither dry wood nor soon dry: nothing is made up.
#[test]
fn a_wet_thing_with_unknown_water_neither_burns_nor_dries() {
    let mut p = lit(5.0);
    for v in p.views.values_mut() {
        for i in [WOOD, SHIRT] {
            v.items.get_mut(&i).unwrap().wet_kg = None;
        }
    }
    let before = p.store.clone();
    assert_eq!(reason(&p.call(&kindle(1.0))), Some(NO_ENV));
    assert_eq!(
        reason(&p.call(&call(
            "fire.feed",
            "el.feed",
            &[("patient", TargetRef::Item(WOOD))]
        ))),
        Some(NO_ENV)
    );
    for port in ["fire.dry", "water.dry"] {
        for roles in [vec![], vec![("patient", TargetRef::Item(SHIRT))]] {
            assert_eq!(
                reason(&p.call(&PortCall {
                    seconds: Some(1e6),
                    ..call(port, "el.dry", &roles)
                })),
                Some(NO_ENV),
                "{port} {roles:?}"
            );
        }
    }
    assert_eq!(p.store, before);
    assert!(p.changes.is_empty());

    // A splash does not make the amount known; water enough to soak it through does.
    give_water(&mut p, POT, 0.5);
    assert!(p.call(&pour_over_the_shirt(0.1)).ok);
    assert_eq!(p.views[&at_home()].items[&SHIRT].wet_kg, None);
    assert!(p.call(&pour_over_the_shirt(0.4)).ok);
    assert_eq!(p.views[&at_home()].items[&SHIRT].wet_kg, Some(0.3));
}

/// The same down to the records of the world: a thing made wet by an ordinary act has no soak.
#[test]
fn a_record_that_is_wet_without_a_soak_stays_so() {
    let (mut e, _, who, street) = with_nothing_at(121, "street");
    let shirt = give(
        &mut e,
        who,
        ItemKind::Clothing,
        "shirt",
        0.3,
        PersonSlot::Hand,
    );
    let now = e.st.now;
    e.apply_one(
        Effect::ItemState {
            item: shirt,
            from: Some(ItemState::Whole),
            to: ItemState::Wet,
        },
        now,
    );
    put_fire(&mut e, who, street, true);
    let dry = PortCall {
        actor: ActorId::Person(who),
        place: Some(TargetRef::Place(street)),
        seconds: Some(1e6),
        ..call("fire.dry", "el.dry", &[("patient", TargetRef::Item(shirt))])
    };
    let mut ports = e.element_ports(std::slice::from_ref(&dry), now).unwrap();
    let r = ports.call(&dry);
    assert_eq!(reason(&r), Some(NO_ENV));
    ports.changes.push(ElementChange::Wet {
        item: shirt,
        soak_kg: 0.1,
    });
    e.settle_elements(ports, &[(dry, r)], now);
    assert_eq!(gaps(&e, "world.acts.port"), ["el.dry:fire.dry:no_env"]);
    assert!(gaps(&e, "world.acts.element").is_empty(), "{:?}", e.st.gaps);
    let it = e.st.items.get(shirt).unwrap();
    assert_eq!((it.state, it.soak), (ItemState::Wet, None));
}

#[test]
fn a_walk_takes_the_length_of_the_way_at_the_speed_of_the_walker() {
    let (mut e, _, who, street) = with_nothing_at(122, "street");
    let site = e.st.people.get(who).unwrap().core.site;
    let (home, field) = (e.graphs[&site].home_of[&who], e.graphs[&site].keys["field"]);
    let road = crate::places::FIELD_ROAD_M;
    assert_eq!(e.walk_s(site, street, field, Some(1.5)), Ok(road / 1.5));
    // Through the door of the house first.
    assert_eq!(e.walk_s(site, home, field, Some(1.0)), Ok(road + 10.0));
    assert_eq!(e.walk_s(site, street, street, Some(1.0)), Ok(0.0));
    assert!(
        e.walk_s(site, street, PlaceId(u64::MAX), Some(1.0))
            .is_err(),
        "no way there"
    );
    for speed in [None, Some(0.0), Some(f64::NAN)] {
        assert!(e.walk_s(site, street, field, speed).is_err(), "{speed:?}");
    }
    let links = &mut e.graphs.get_mut(&site).unwrap().graph.links;
    links
        .iter_mut()
        .find(|l| l.a == field || l.b == field)
        .unwrap()
        .length_m = None;
    assert!(
        e.walk_s(site, street, field, Some(1.0)).is_err(),
        "a way of unknown length"
    );
}

/// s12 3.5.2: water and coals brought to another place take the walk there, whatever the roll.
#[test]
fn carrying_to_the_field_takes_the_walk() {
    for (seed, class, handling_s) in [(123, "el.carry_water", 0.0), (124, "el.carry_fire", 20.0)] {
        let (mut e, c, who, street) = with_nothing_at(seed, "street");
        let pot = give(
            &mut e,
            who,
            ItemKind::Container,
            "pot",
            0.8,
            PersonSlot::Hand,
        );
        e.acts_ext.elements.water.insert(
            pot,
            HeldWater {
                kg: 1.0,
                temp_c: 15.0,
                boiled: false,
            },
        );
        put_fire(&mut e, who, street, true);
        let site = e.st.people.get(who).unwrap().core.site;
        let field = e.graphs[&site].keys["field"];
        let acts = std::sync::Arc::clone(&e.acts);
        let speed = e.act_facts(who, &acts.catalog).speed();
        let walk = e.walk_s(site, street, field, speed).unwrap();
        assert!(walk > 100.0, "{walk} s");
        let mut carry = frame(class);
        let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Place(field));
        carry
            .roles
            .insert(Role::Destination, EntityRef::Place(Handle(h)));
        e.dispatch_free_in(c, who, &carry, None, None);
        assert!(
            gaps(&e, "world.acts.typed").is_empty(),
            "{class}: {:?}",
            e.st.gaps
        );
        let log = e.st.acts.log.last().unwrap();
        assert!(
            log.refusal.is_none() && log.seconds >= walk + handling_s - 1e-6,
            "{class}: a walk of {walk} s, {log:?}"
        );
    }
}

#[test]
fn a_fire_dries_a_thing_by_the_water_it_evaporates() {
    let dry = PortCall {
        seconds: Some(120.0),
        ..call("fire.dry", "el.dry", &[("patient", TargetRef::Item(SHIRT))])
    };
    let mut p = ports();
    assert_eq!(reason(&p.call(&dry)), Some(NO_FIRE));
    let mut p = lit(5.0);
    assert!(p.call(&dry).ok);
    let [ElementChange::Dried { item, kg }] = p.changes[..] else {
        panic!("{:?}", p.changes)
    };
    assert_eq!(item, SHIRT);
    // the safe flux on the 0.6 m2 of a 0.3 kg thing
    let want = CONTINUOUS_SAFE_KW_M2 * 1000.0 * 0.6 * 120.0 / 2_257_000.0;
    assert!((kg - want).abs() < 1e-9, "{kg} {want}");
    assert!((p.views[&at_home()].items[&SHIRT].wet_kg.unwrap() - (0.2 - kg)).abs() < 1e-12);
}

#[test]
fn coals_carried_to_another_place_smoulder_there() {
    let to = PlaceId(8);
    let mut p = lit(5.0);
    let carry = call(
        "fire.carry",
        "el.carry_fire",
        &[
            ("patient", TargetRef::Item(POT)),
            ("destination", TargetRef::Place(to)),
        ],
    );
    assert!(p.call(&carry).ok);
    assert!(p.store.fires[&to].smoulder);
    let sum = p.store.fires[&to].source.fuel_kg + p.store.fires[&HOME].source.fuel_kg;
    assert!((sum - 5.0).abs() < 1e-12, "{sum}");
    assert_eq!(p.store.burnt_to, Some(100));
}

fn feature(kind: &str, by: ActorId, frac: f64, minute: i64) -> Feature {
    Feature {
        kind: kind.into(),
        by,
        frac,
        minute,
    }
}

#[test]
fn works_add_up_to_the_whole_job() {
    let mut p = ports();
    let dig = PortCall {
        grade: Some(ElGrade::Partial),
        ..call(
            "water.dig",
            "el.dig_ditch",
            &[("patient", TargetRef::Place(HOME))],
        )
    };
    assert_eq!(p.call(&dig).state.as_deref(), Some("partial"));
    assert_eq!(p.call(&dig).state.as_deref(), Some("finished"));
    assert!(p.call(&dig).ok);
    // a drain without a vessel digs a channel
    assert!(
        p.call(&PortCall {
            primitive: "dig".into(),
            ..call("water.drain", "el.drain", &[])
        })
        .ok
    );
    let build = PortCall {
        grade: Some(ElGrade::Partial),
        ..call("hazard.shelter", "el.build_shelter", &[])
    };
    assert_eq!(p.call(&build).state.as_deref(), Some("partial"));
    assert_eq!(shelter_share(&p.features, HOME), 0.5);
    let want = [
        feature("ditch", me(), 1.0, 100),
        feature("drained", me(), 1.0, 100),
        feature(SHELTER, me(), 0.5, 100),
    ];
    assert_eq!(p.features[&HOME], want);
    // Work that came to nothing leaves nothing.
    assert!(
        p.call(&PortCall {
            grade: Some(ElGrade::Spoil),
            ..call("water.dig", "el.dig_pit", &[])
        })
        .ok
    );
    assert_eq!(p.features[&HOME].len(), 3);
}

/// An act goes on with a work its doer began, then with what another left unfinished. What another has
/// finished stays the other's, and the doer makes his own.
#[test]
fn an_unfinished_work_is_gone_on_with() {
    let other = ActorId::Person(PersonId(2));
    let hole = PortCall {
        grade: Some(ElGrade::Partial),
        ..call("water.break_ice", "el.break_ice", &[])
    };
    let mut p = ports();
    p.features.insert(
        HOME,
        vec![
            feature("ice_hole", other, 0.5, 1),
            feature("ice_hole", me(), 0.25, 1),
            feature("ice_hole", other, 1.0, 1),
        ],
    );
    assert!(p.call(&hole).ok);
    assert_eq!(p.features[&HOME][1], feature("ice_hole", me(), 0.75, 100));
    assert!(p.call(&hole).ok);
    assert!(p.call(&hole).ok);
    let done = feature("ice_hole", me(), 1.0, 100);
    assert_eq!(
        p.features[&HOME],
        [
            done.clone(),
            done.clone(),
            feature("ice_hole", other, 1.0, 1)
        ]
    );

    p.features
        .insert(HOME, vec![feature("ice_hole", other, 1.0, 1)]);
    assert!(
        p.call(&PortCall {
            grade: Some(ElGrade::Full),
            ..hole
        })
        .ok
    );
    assert_eq!(
        p.features[&HOME],
        [feature("ice_hole", other, 1.0, 1), done]
    );
}

/// Opens a scene of `who` and one other at `place` with steps of 20 s.
fn open_scene(e: &mut Engine<MemStore>, who: PersonId, place: PlaceId, key: &str) -> SceneId {
    let other =
        e.st.people
            .iter()
            .find(|(p, x)| *p != who && x.core.alive && x.body.is_some())
            .unwrap()
            .0;
    for p in [who, other] {
        assert!(crate::engine::put(&mut e.st, ActorId::Person(p), place));
    }
    let role = |p: PersonId| CastRole {
        actor: ActorId::Person(p),
        tier: CastTier::Lead,
        side: None,
        group: None,
        at_m: None,
        face_deg: None,
    };
    let spec = SceneSpec {
        key: SceneKey::new(key).unwrap(),
        kind: SceneKind::Daily,
        place,
        start: e.st.now,
        step: Span::seconds(20),
        cast: vec![role(who), role(other)],
        ends: vec![],
        max_moments: 20,
        beats: vec![],
    };
    e.open_scene(spec).unwrap()
}

/// The key step of a work of `who` at `place`, served and taken into the world.
fn work_at(
    e: &mut Engine<MemStore>,
    who: PersonId,
    place: PlaceId,
    port: &str,
    cls: &str,
    g: ElGrade,
) -> Option<String> {
    let c = PortCall {
        actor: ActorId::Person(who),
        place: Some(TargetRef::Place(place)),
        grade: Some(g),
        ..call(port, cls, &[])
    };
    let now = e.st.now;
    let mut ports = e.element_ports(std::slice::from_ref(&c), now).unwrap();
    let r = ports.call(&c);
    assert!(r.ok, "{r:?}");
    let state = r.state.clone();
    e.settle_elements(ports, &[(c, r)], now);
    state
}

/// Scenes and acts work on the same features: a shelter begun in a scene is finished by an act, and the
/// next scene has it, with the ice hole its maker can draw from.
#[test]
fn a_work_begun_in_a_scene_is_finished_by_an_act_and_seen_by_the_next_scene() {
    let (mut e, _, who, field) = with_nothing_at(136, "field");
    let me = ActorId::Person(who);
    let first = open_scene(&mut e, who, field, "t.work_first");
    let scene = &mut e.scenes.get_mut(&first).unwrap().scene;
    assert!(!we_links::water::open_water(scene, me));
    let job = we_links::PortCall {
        method: Some("build".into()),
        seconds: Some(40.0),
        ..Default::default()
    };
    let r =
        we_links::registry::standard().call_port(scene, me, we_links::PortId::HazardShelter, &job);
    assert!(r.ok && !r.finished, "one step of two: {r:?}");
    e.close_scene(first, "test", None).unwrap();
    let works = |e: &Engine<MemStore>| -> Vec<(String, ActorId, f64)> {
        e.link.features[&field]
            .iter()
            .map(|f| (f.kind.clone(), f.by, f.frac))
            .collect()
    };
    assert_eq!(works(&e), [(SHELTER.to_string(), me, 0.5)]);

    assert_eq!(
        work_at(
            &mut e,
            who,
            field,
            "hazard.shelter",
            "el.build_shelter",
            ElGrade::Partial
        )
        .as_deref(),
        Some("finished")
    );
    assert_eq!(
        work_at(
            &mut e,
            who,
            field,
            "water.break_ice",
            "el.break_ice",
            ElGrade::Full
        )
        .as_deref(),
        Some("finished")
    );
    assert_eq!(
        works(&e),
        [
            (SHELTER.to_string(), me, 1.0),
            ("ice_hole".to_string(), me, 1.0)
        ]
    );

    let next = open_scene(&mut e, who, field, "t.work_next");
    let scene = &e.scenes[&next].scene;
    assert_eq!(scene.water.features, e.link.features[&field]);
    assert!(we_links::water::open_water(scene, me), "his own ice hole");
}

/// The blanket a shelter is built of is part of it: it leaves the hands of the builder with the first work
/// done, lies at the place when the work goes on, and without it the work does not go on.
#[test]
fn the_sheet_of_a_shelter_stays_at_the_place() {
    let (mut e, _, who, field) = with_nothing_at(139, "field");
    let me = ActorId::Person(who);
    let home = e.graphs[&e.st.people.get(who).unwrap().core.site].home_of[&who];
    let blanket = give(
        &mut e,
        who,
        ItemKind::Misc,
        "blanket",
        1.5,
        PersonSlot::Hand,
    );
    let hand = ItemAt::Person {
        slot: PersonSlot::Hand,
        holder: me,
    };
    let lying = |holder: PlaceId| ItemAt::Place {
        slot: PlaceSlot::Place,
        holder,
        pos: None,
    };
    let build = |e: &mut Engine<MemStore>, g: ElGrade| {
        let roles = [
            ("material", TargetRef::Item(blanket)),
            ("destination", TargetRef::Place(field)),
        ];
        let c = PortCall {
            actor: me,
            place: Some(TargetRef::Place(field)),
            grade: Some(g),
            method: Some("sheet_tarp".into()),
            ..call("hazard.shelter", "el.build_shelter", &roles)
        };
        let now = e.st.now;
        let mut ports = e.element_ports(std::slice::from_ref(&c), now).unwrap();
        let r = ports.call(&c);
        e.settle_elements(ports, &[(c, r.clone())], now);
        (
            r,
            e.st.items.get(blanket).unwrap().at.clone(),
            shelter_share(&e.link.features, field),
        )
    };
    let (r, at, built) = build(&mut e, ElGrade::Spoil);
    assert_eq!(
        (r.state.as_deref(), at, built),
        (Some("spoiled"), hand, 0.0)
    );
    let (r, at, built) = build(&mut e, ElGrade::Partial);
    assert_eq!(
        (r.state.as_deref(), at, built),
        (Some("partial"), lying(field), 0.5)
    );
    assert!(e.st.items.on(me).is_empty(), "he has it no more");

    // Somebody took it away.
    e.st.items.get_mut(blanket).unwrap().at = lying(home);
    let (r, at, built) = build(&mut e, ElGrade::Partial);
    assert_eq!((reason(&r), at, built), (Some(NO_ITEM), lying(home), 0.5));
    e.st.items.get_mut(blanket).unwrap().at = lying(field);
    let (r, at, built) = build(&mut e, ElGrade::Partial);
    assert_eq!(
        (r.state.as_deref(), at, built),
        (Some("finished"), lying(field), 1.0)
    );
    for code in [
        "world.acts.element",
        "world.acts.late",
        "world.acts.residue.apply",
    ] {
        assert!(gaps(&e, code).is_empty(), "{:?}", e.st.gaps);
    }
}

/// Calls of one pass cannot use the sheet twice: once it is built in here, it is not at hand elsewhere.
#[test]
fn a_sheet_built_in_at_one_place_is_not_at_hand_at_another() {
    let yard = PlaceId(8);
    let mut p = ports();
    p.views
        .get_mut(&at_home())
        .unwrap()
        .items
        .insert(COVER, thing("blanket", 1.5));
    let there = PortView {
        place: Some(yard),
        ..p.views[&at_home()].clone()
    };
    p.views.insert((me(), Some(yard)), there);
    let build = call(
        "hazard.shelter",
        "el.build_shelter",
        &[("material", TargetRef::Item(COVER))],
    );
    assert!(p.call(&build).ok);
    assert_eq!(
        p.changes,
        [ElementChange::BuiltIn {
            item: COVER,
            place: HOME
        }]
    );
    assert_eq!(
        reason(&p.call(&PortCall {
            place: Some(TargetRef::Place(yard)),
            ..build
        })),
        Some(NO_ITEM)
    );
    assert!(!p.features.contains_key(&yard));
}

/// A finished shelter is cover: `el.shelter` in the field, taken there or gone to from home, is staged and
/// has no cap. Without one, or with half of one, the cover of the field is not known.
#[test]
fn a_built_shelter_is_cover_for_the_judge() {
    let (mut e, _, who, field) = with_nothing_at(137, "field");
    let home = e.graphs[&e.st.people.get(who).unwrap().core.site].home_of[&who];
    let cap = |e: &mut Engine<MemStore>, from: PlaceId| {
        assert!(crate::engine::put(&mut e.st, ActorId::Person(who), from));
        let (frame, facts) = elements_facts(
            e,
            who,
            "el.shelter",
            &[(Role::Destination, TargetRef::Place(field))],
        )?;
        Ok::<_, String>(judge(&frame, &facts).unwrap().cap)
    };
    for state in [None, Some("partial")] {
        if let Some(want) = state {
            assert_eq!(
                work_at(
                    &mut e,
                    who,
                    field,
                    "hazard.shelter",
                    "el.build_shelter",
                    ElGrade::Partial
                )
                .as_deref(),
                Some(want)
            );
        }
        assert!(
            cap(&mut e, home).is_err() && cap(&mut e, field).is_err(),
            "{state:?}"
        );
    }
    assert_eq!(
        work_at(
            &mut e,
            who,
            field,
            "hazard.shelter",
            "el.build_shelter",
            ElGrade::Partial
        )
        .as_deref(),
        Some("finished")
    );
    assert_eq!(cap(&mut e, home), Ok(None));
    assert_eq!(cap(&mut e, field), Ok(None));
}

/// One minute by the fire takes only a part of the water out of a soaked shirt. The rest is on the record,
/// so the shirt is dry after enough of them.
#[test]
fn a_soaked_shirt_dries_by_the_fire_act_by_act() {
    let (mut e, c, who, street) = with_nothing_at(138, "street");
    let shirt = give(
        &mut e,
        who,
        ItemKind::Clothing,
        "shirt",
        0.3,
        PersonSlot::Hand,
    );
    land(
        &mut e,
        vec![ElementChange::Wet {
            item: shirt,
            soak_kg: 8.0,
        }],
    );
    put_fire(&mut e, who, street, true);
    let dry = frame_on(&mut e, c, "el.dry", &[(Role::Patient, shirt)]);
    let mut soak = 0.3;
    for acts in 1..=40 {
        e.dispatch_free_in(c, who, &dry, None, None);
        for code in ["world.acts.typed", "world.acts.port", "world.acts.element"] {
            assert!(gaps(&e, code).is_empty(), "{:?}", e.st.gaps);
        }
        let log = e.st.acts.log.last().unwrap();
        assert!(log.refusal.is_none(), "{log:?}");
        let it = e.st.items.get(shirt).unwrap();
        if it.state != ItemState::Wet {
            assert_eq!((it.state, it.soak), (ItemState::Whole, None));
            assert!(acts > 1, "a soaked shirt is not dry in a minute");
            return;
        }
        let left = it.soak.expect("the water left in it is known");
        assert!(
            left > DRY_KG && left < soak,
            "act {acts}: {left} of {soak} kg"
        );
        soak = left;
    }
    panic!("never dry: {soak} kg left");
}

#[test]
fn a_step_that_is_not_the_key_changes_nothing() {
    let mut p = lit(5.0);
    give_water(&mut p, POT, 1.0);
    let before = p.store.clone();
    for (port, cls) in [
        ("fire.kindle", "el.kindle"),
        ("fire.quench", "el.extinguish"),
        ("fire.heat", "el.boil"),
        ("water.pour", "el.pour"),
        ("water.dig", "el.dig_pit"),
    ] {
        let r = p.call(&PortCall {
            primitive: "grasp".into(),
            ..call(port, cls, &[])
        });
        assert_eq!(
            r,
            PortReply {
                ok: true,
                ..PortReply::default()
            },
            "{port}"
        );
    }
    assert_eq!(p.store, before);
    assert!(p.changes.is_empty());
}

#[test]
fn what_is_not_there_fails_with_its_reason() {
    let mut p = ports();
    for (port, cls) in [
        ("fire.feed", "el.feed"),
        ("fire.fan", "el.fan"),
        ("fire.carry", "el.carry_fire"),
        ("fire.quench", "el.extinguish"),
        ("fire.warm", "el.warm_self"),
        ("fire.heat", "el.boil"),
    ] {
        assert_eq!(
            reason(&p.call(&call(port, cls, &[]))),
            Some(NO_FIRE),
            "{port}"
        );
    }
    assert_eq!(
        reason(&p.call(&call("water.carry", "el.carry_water", &[]))),
        Some(NO_WATER)
    );
    let mut dig = call("water.dig", "el.dig_pit", &[]);
    dig.place = None;
    p.views.insert(
        (me(), None),
        PortView {
            place: None,
            ..view()
        },
    );
    assert_eq!(reason(&p.call(&dig)), Some(NO_PLACE));
    // a source whose temperature nobody knows is not given one
    p.views.get_mut(&at_home()).unwrap().water_c = None;
    assert_eq!(
        reason(&p.call(&call("water.draw", "el.draw_water", &[]))),
        Some(NO_ENV)
    );
    assert_eq!(
        reason(&p.call(&PortCall {
            actor: ActorId::Person(PersonId(2)),
            ..kindle(1.0)
        })),
        Some(NO_ENV)
    );
    assert!(p.store.is_empty() && p.features.is_empty() && p.changes.is_empty());

    assert!(p.serves("fire.kindle") && p.serves("water.drain") && p.serves("hazard.shelter"));
    assert!(!p.serves("fire.nothing") && !p.serves("body.wash"));
}

#[test]
fn the_store_round_trips_and_an_empty_one_has_no_maps() {
    assert_eq!(
        serde_json::to_string(&ElementStore::default()).unwrap(),
        "{}"
    );
    let mut p = lit(5.0);
    give_water(&mut p, POT, 0.7);
    give_water(&mut p, MUG, 0.2);
    p.store.burn_to(117, &mut dry_sky);
    let s = p.store;
    let j = serde_json::to_string(&s).unwrap();
    assert_eq!(serde_json::from_str::<ElementStore>(&j).unwrap(), s);

    let mut s = s;
    s.retain_items(|i| i == POT);
    assert_eq!(s.water.keys().copied().collect::<Vec<_>>(), [POT]);
}
