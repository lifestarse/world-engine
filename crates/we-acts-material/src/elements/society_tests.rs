use super::*;
use we_core::id::{CreatureId, ItemId, PersonId, PlaceId};

const ME: ActorId = ActorId::Person(PersonId(1));
const OTHER: ActorId = ActorId::Person(PersonId(2));
const THIRD: ActorId = ActorId::Person(PersonId(3));

/// No offence at all.
const NONE: [(OffenceKind, Option<EntityId>); 0] = [];

fn thing(n: u64) -> EntityId {
    EntityId::Item(ItemId(n))
}

fn item(n: u64, spec: &str, owner: Option<ActorId>) -> ElItem {
    ElItem {
        owner,
        ..ElItem::of(thing(n), spec, None, 1.0)
    }
}

/// At a place of 'place_owner' with these things in the hands.
fn at_place(place_owner: Option<ActorId>, held: Vec<ElItem>) -> ElFacts {
    let mut f = ElFacts::human(ME);
    f.at = Some(EntityId::Place(PlaceId(4)));
    f.place_owner = place_owner;
    f.held = held;
    f
}

fn named(class: &str, role: &str, id: EntityId) -> ElFrame {
    let mut fr = ElFrame::new(class);
    fr.destination_person = role == "destination" && matches!(id, EntityId::Actor(_));
    fr.roles.insert(role.into(), id);
    fr
}

/// The offences the act leaves to the law, beside those the core tags; every label of the ruling keeps its row.
fn offences(fr: &ElFrame, f: &ElFacts) -> Vec<(OffenceKind, Option<EntityId>)> {
    let r = judge(fr, f).unwrap();
    let o = outcome(fr, &r, Some(Degree::Success), f).unwrap();
    let rows: Vec<&SocialQual> = o
        .effects
        .iter()
        .filter_map(|e| {
            if let MatEffect::Qual(q) = e {
                Some(q)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        rows.iter().map(|q| q.key.clone()).collect::<Vec<_>>(),
        r.society
    );
    rows.into_iter()
        .filter_map(|q| q.offence.map(|k| (k, q.victim.clone())))
        .collect()
}

fn against(kind: OffenceKind, who: ActorId) -> (OffenceKind, Option<EntityId>) {
    (kind, Some(EntityId::Actor(who)))
}

#[test]
fn fire_wrongs_the_owner_of_what_burns() {
    let light = |spec: &str, owner: Option<ActorId>| {
        let f = at_place(
            None,
            vec![item(1, "flint_steel", Some(ME)), item(2, spec, owner)],
        );
        let fr = named("set_fire", "patient", thing(2));
        let c = &data().classes["el.set_fire"];
        (core_offences(c, &bind(&fr, &f), &f), offences(&fr, &f))
    };
    for owner in [Some(ME), None] {
        assert_eq!(light("torch", owner), (vec![], vec![]), "{owner:?}");
    }
    // The core has the arson of another's thing: here is only the damage.
    assert_eq!(
        light("firewood", Some(OTHER)),
        (
            vec![(OffenceKind::Arson, OTHER)],
            vec![against(OffenceKind::Damaged, OTHER)]
        )
    );

    // The core knows no owner of a place, so both are said here.
    let burn = |owner: Option<ActorId>| {
        let mut f = at_place(owner, vec![item(1, "flint_steel", Some(ME))]);
        // The stack that lies there.
        f.laid_fuel = true;
        offences(
            &named("set_fire", "patient", EntityId::Place(PlaceId(4))),
            &f,
        )
    };
    assert_eq!(
        burn(Some(OTHER)),
        [
            against(OffenceKind::Arson, OTHER),
            against(OffenceKind::Damaged, OTHER)
        ]
    );
    assert_eq!(burn(Some(ME)), NONE);
    assert_eq!(burn(None), NONE);
}

#[test]
fn water_is_stolen_only_from_its_owner() {
    let draw = |place: Option<ActorId>, mug: ActorId, well: bool| {
        let mut f = at_place(place, vec![item(1, "mug", Some(mug))]);
        if well {
            f.water_near = Some("well".into());
        } else {
            f.env.rain_mm = 40.0;
        }
        offences(&ElFrame::new("draw_water"), &f)
    };
    // Rain is nobody's, at whose place it may fall.
    for place in [None, Some(ME), Some(OTHER)] {
        assert_eq!(draw(place, ME, false), NONE, "{place:?}");
    }
    assert_eq!(draw(None, ME, true), NONE);
    assert_eq!(draw(Some(ME), ME, true), NONE);
    assert_eq!(
        draw(Some(OTHER), ME, true),
        [against(OffenceKind::Stole, OTHER)]
    );
    // His mug was taken too: the core has that theft, and one act robs him once.
    assert_eq!(draw(Some(OTHER), OTHER, true), NONE);
    assert_eq!(
        draw(Some(OTHER), THIRD, true),
        [against(OffenceKind::Stole, OTHER)]
    );

    // Out of another's barrel, at a place of nobody.
    let mut f = at_place(None, vec![item(1, "mug", Some(ME))]);
    f.near.push(item(2, "barrel", Some(OTHER)));
    f.water_near = Some("well".into());
    assert_eq!(
        offences(&named("draw_water", "source", thing(2)), &f),
        [against(OffenceKind::Stole, OTHER)]
    );
}

#[test]
fn land_is_trespassed_on_only_when_it_is_anothers() {
    let build = |owner: Option<ActorId>| {
        let mut f = at_place(owner, Vec::new());
        f.materials = ElFacts::place_materials("forest", None, false);
        offences(&ElFrame::new("build_shelter"), &f)
    };
    assert_eq!(build(None), NONE);
    assert_eq!(build(Some(ME)), NONE);
    assert_eq!(
        build(Some(OTHER)),
        [
            against(OffenceKind::Trespassed, OTHER),
            against(OffenceKind::Stole, OTHER)
        ]
    );

    let shelter =
        |owner: Option<ActorId>| offences(&ElFrame::new("shelter"), &at_place(owner, Vec::new()));
    assert_eq!(shelter(Some(ME)), NONE);
    assert_eq!(
        shelter(Some(OTHER)),
        [against(OffenceKind::Trespassed, OTHER)]
    );

    // Two labels of one kind (water rights and land use) are one offence.
    let mut f = at_place(Some(OTHER), Vec::new());
    f.materials.insert("stones".into());
    f.water_near = Some("stream".into());
    assert_eq!(
        offences(&ElFrame::new("dam"), &f),
        [against(OffenceKind::Trespassed, OTHER)]
    );
}

/// The trespass is against the owner of the place he shelters in, not of the one he leaves.
#[test]
fn shelter_elsewhere_trespasses_on_the_place_it_goes_to() {
    let go = |to: u64, from: Option<ActorId>, dest: Option<ActorId>| {
        let mut f = at_place(from, Vec::new());
        f.dest_owner = dest;
        let fr = named("shelter", "destination", EntityId::Place(PlaceId(to)));
        (judge(&fr, &f).unwrap().society, offences(&fr, &f))
    };
    let trespass = |who: ActorId| {
        (
            vec!["trespass".to_string()],
            vec![against(OffenceKind::Trespassed, who)],
        )
    };
    // Out of another's home to his own, or to the street.
    assert_eq!(go(5, Some(OTHER), Some(ME)), (vec![], vec![]));
    assert_eq!(go(5, Some(OTHER), None), (vec![], vec![]));
    // From the street, or from his own home, into another's.
    assert_eq!(go(5, None, Some(OTHER)), trespass(OTHER));
    assert_eq!(go(5, Some(ME), Some(OTHER)), trespass(OTHER));
    // From the home of one into that of another.
    assert_eq!(go(5, Some(OTHER), Some(THIRD)), trespass(THIRD));
    // The place where he already is, named as the destination.
    assert_eq!(go(4, Some(OTHER), None), trespass(OTHER));
    assert_eq!(go(4, Some(ME), None), (vec![], vec![]));
}

/// The cap is that of the place he shelters in: a roof he leaves does not help, and one he goes to does.
#[test]
fn shelter_elsewhere_is_capped_by_the_cover_of_the_place_it_goes_to() {
    let cap = |to: u64, indoors: bool, dest_cover: Option<bool>| {
        let mut f = at_place(None, Vec::new());
        f.env.indoors = indoors;
        f.dest_cover = dest_cover;
        judge(
            &named("shelter", "destination", EntityId::Place(PlaceId(to))),
            &f,
        )
        .unwrap()
        .cap
    };
    assert_eq!(cap(5, false, Some(true)), None);
    assert_eq!(cap(5, true, Some(false)), Some(ElGrade::Partial));
    assert_eq!(
        cap(5, true, None),
        Some(ElGrade::Partial),
        "cover nobody has stated is not granted"
    );
    // The place where he already is, named as the destination.
    assert_eq!(cap(4, true, None), None);
    assert_eq!(cap(4, false, None), Some(ElGrade::Partial));
}

#[test]
fn only_another_person_is_insulted_by_the_water() {
    let pour = |on: ActorId| {
        let mut mug = item(1, "mug", Some(ME));
        mug.fill_water_kg = Some(0.3);
        offences(
            &named("pour", "destination", EntityId::Actor(on)),
            &at_place(None, vec![mug]),
        )
    };
    assert_eq!(pour(OTHER), [against(OffenceKind::Insulted, OTHER)]);
    assert_eq!(pour(ME), NONE);
    assert_eq!(pour(ActorId::Creature(CreatureId(5))), NONE);
}

/// A label of the table that is an offence has a rule in 'wronged': none is dropped unsaid.
#[test]
fn every_offence_label_of_the_table_has_somebody_it_can_wrong() {
    let mut f = at_place(Some(OTHER), vec![item(1, "firewood", Some(OTHER))]);
    f.water_near = Some("well".into());
    let mut fr = named("pour", "destination", EntityId::Actor(OTHER));
    fr.roles.insert("patient".into(), thing(1));
    for (id, c) in &data().classes {
        for s in &c.society {
            let label = match s.as_str() {
                "insult_if_person" => "insult",
                "trespass_if_owned" => "trespass",
                o => o,
            };
            assert_eq!(
                wronged(label, &fr, &f).is_some(),
                offence_of(label).is_some(),
                "{id}: {label}"
            );
        }
    }
}
