//! Tests of free acts outside scenes: felt degree, facts of body, hands and held things, snowfall and the way.

use super::*;
use we_cosmos::life::species::HUMAN_ID;
use we_sim::oracles::RoadTime;

/// Four native peoples by their body plan: what they signal with, what they sense, and what their bodies
/// can do.
pub(crate) fn people_of(id: u64, plan: &str) -> SpeciesProfile {
    use we_contracts::keys::SpeciesId;
    use we_contracts::scales::Sense::{Hearing, Light, Sight, Smell, Vibration};
    use we_contracts::scales::Signal;
    let h = SpeciesProfile {
        species_id: SpeciesId(id),
        is_human: false,
        ..we_cosmos::life::species::human_profile()
    };
    let (signals, senses): (Vec<Signal>, Vec<_>) = match plan {
        "flyer" => (
            vec![Signal::Whistle, Signal::Gesture],
            vec![(Sight, 16.0), (Hearing, 9.0)],
        ),
        "many_legged" => (
            vec![Signal::Scent, Signal::VibrationSignal],
            vec![(Sight, 6.0), (Smell, 8.0), (Vibration, 8.0)],
        ),
        "burrower" => (
            vec![Signal::VibrationSignal, Signal::Scent, Signal::Whistle],
            vec![(Hearing, 7.0), (Smell, 9.0), (Vibration, 10.0)],
        ),
        "plantlike" => (
            vec![Signal::Scent, Signal::VibrationSignal],
            vec![(Light, 10.0), (Smell, 6.0), (Vibration, 5.0)],
        ),
        _ => panic!("{plan}"),
    };
    let base = SpeciesProfile {
        communication: signals[0].class(),
        signals,
        senses: senses.into_iter().collect(),
        ..h
    };
    match plan {
        "flyer" => SpeciesProfile {
            manipulator: 0.4,
            fire: false,
            pace: 2.5,
            ..base
        },
        "plantlike" => SpeciesProfile {
            manipulator: 0.3,
            fire: false,
            pace: 0.015,
            run: false,
            swim: false,
            dig: false,
            ..base
        },
        "burrower" => SpeciesProfile {
            manipulator: 0.55,
            pace: 0.5,
            ..base
        },
        _ => base,
    }
}

/// The genesis planet of seed 1 with a biosphere of native species: (species id, manipulator
/// grade).
pub(crate) fn native_model(natives: &[(u64, f64)]) -> Arc<we_cosmos::PlanetModel> {
    use we_contracts::keys::SpeciesId;
    let species = natives.iter().map(|(id, manipulator)| SpeciesProfile {
        species_id: SpeciesId(*id),
        is_human: false,
        manipulator: *manipulator,
        ..we_cosmos::life::species::human_profile()
    });
    native_planet(species.collect())
}

/// The genesis planet of seed 1 with these native species, in equal shares.
pub(crate) fn native_planet(species: Vec<SpeciesProfile>) -> Arc<we_cosmos::PlanetModel> {
    use we_contracts::genesis::GenesisSpec;
    use we_contracts::world::{Biosphere, CosmicYear};
    use we_cosmos::{CosmosConfig, PlanetCosmosService};
    let cosmos = PlanetCosmosService::new(CosmosConfig {
        subdiv: 2,
        ..CosmosConfig::default()
    })
    .unwrap();
    let planet = cosmos
        .try_genesis_world(we_core::id::WorldSeed(1), &GenesisSpec::default())
        .unwrap();
    let mut model = we_cosmos::assemble(&cosmos, &planet).unwrap();
    let shares = vec![1.0 / species.len() as f64; species.len()];
    model.biosphere = Some(Biosphere {
        planet: model.refs.clone(),
        epoch: 0,
        year: CosmicYear(0.0),
        species,
        shares,
        genesis: true,
    });
    Arc::new(model)
}

/// Gives a thing that a test laid down the matter it has when it is born in the world (`we_sim::effects`): its make-up row, if
/// its spec has one.
pub(crate) fn with_matter(e: &mut Engine<we_core::record::MemStore>, id: we_core::id::ItemId) {
    let at = e.st.now;
    let it = e.st.items.get_mut(id).unwrap();
    let born = we_contracts::lump::Lump::of_spec(it.spec.as_str(), it.mass_kg, None, at);
    if let Some(lump) = born {
        it.set_lump(lump);
    }
}

/// Describes the shipped laws of matter, the files `we new` tells a world.
pub(crate) fn tell_laws(e: &mut Engine<we_core::record::MemStore>) {
    let files = [
        (
            "library.json",
            include_str!("../../../../laws/library.json"),
        ),
        ("book.json", include_str!("../../../../laws/book.json")),
        ("matter.json", include_str!("../../../../laws/matter.json")),
    ]
    .map(|(name, text)| crate::LawFile {
        name: name.into(),
        text: text.into(),
    });
    e.describe_matter(&files).unwrap();
}

/// So many kg of germs in a thing that has matter, in the place of as much water: it lay for long.
pub(crate) fn grow_germs(
    e: &mut Engine<we_core::record::MemStore>,
    id: we_core::id::ItemId,
    kg: f64,
) {
    use we_contracts::lump::Grain;
    let it = e.st.items.get_mut(id).unwrap();
    let mut lump = it.lump.clone().unwrap();
    let more = Grain::from_kg(kg).unwrap();
    let water = lump.stuff["water"];
    lump.stuff.insert("water".into(), water - more);
    let germs = lump.stuff.get("germs").copied().unwrap_or_default();
    lump.stuff.insert("germs".into(), germs + more);
    it.set_lump(lump);
}

/// A world with one person holding bread and a knife in the hands (s11 3.8: the things have
/// the facts of their item records), the controller attached and the handles of both things.
fn bread_and_knife(
    seed: u64,
) -> (
    Engine<we_core::record::MemStore>,
    ControllerId,
    PersonId,
    we_core::id::ItemId,
    EntityRef,
    EntityRef,
) {
    use we_contracts::items::ItemAt;
    use we_contracts::keys::SpecKey;
    use we_contracts::scales::{ItemKind, ItemSize, PersonSlot};
    let mut s: we_contracts::genesis::GenesisSpec = serde_json::from_str("{}").unwrap();
    s.persons = 2;
    let mut e = Engine::genesis(
        we_core::id::WorldSeed(seed),
        &s,
        crate::config::EngineConfig::bare(),
        we_core::record::MemStore::new(),
    )
    .unwrap();
    tell_laws(&mut e);
    let who = e.info().head.unwrap();
    let me = ActorId::Person(who);
    // Free hands: whatever genesis put in them goes to the bag.
    empty_hands(&mut e, who);
    let hand = ItemAt::Person {
        slot: PersonSlot::Hand,
        holder: me,
    };
    let bread = e.st.items.create(
        &mut e.st.ids,
        ItemKind::Food,
        SpecKey::new("bread").unwrap(),
        0.5,
        ItemSize::Small,
        hand.clone(),
        Some(me),
    );
    with_matter(&mut e, bread);
    let knife = e.st.items.create(
        &mut e.st.ids,
        ItemKind::Weapon,
        SpecKey::new("knife").unwrap(),
        0.3,
        ItemSize::Small,
        hand,
        Some(me),
    );
    let c = e
        .attach(who, crate::control::ControlMode::External)
        .unwrap();
    let obs = e.observe(c).unwrap();
    let h = |id| {
        let s = e.sessions.get(&c).unwrap();
        obs.me
            .held
            .iter()
            .find(|v| s.resolve(v.thing.0) == Some(HKey::Item(id)))
            .map(|v| EntityRef::Thing(v.thing))
            .unwrap()
    };
    let (b, k) = (h(bread), h(knife));
    (e, c, who, bread, b, k)
}

fn frame(class: &str, roles: &[(we_contracts::scales::Role, EntityRef)]) -> Frame {
    Frame {
        class: ClassId::new(class).unwrap(),
        roles: roles.iter().cloned().collect(),
        amount: None,
        topic: None,
        due_days: None,
    }
}

/// A world as in `bread_and_knife` in which the person has hardly an eye for things, so that many of
/// his looks at the bread fail, and the frame of such a look: it takes nothing and changes nothing.
fn poor_eye(
    seed: u64,
) -> (
    Engine<we_core::record::MemStore>,
    ControllerId,
    PersonId,
    Frame,
) {
    let (mut e, c, who, _, bread, _) = bread_and_knife(seed);
    let now = e.st.now.minute().0;
    let mind = &mut e.st.people.get_mut(who).unwrap().mind;
    mind.set_level(we_core::scale::SkillId::ATTENTION, 5, now);
    (
        e,
        c,
        who,
        frame("look", &[(we_contracts::scales::Role::Patient, bread)]),
    )
}

/// s11 3.9: a free act is felt by the degree of its roll. One that was tried and failed is not a
/// refused one, and a slow success is told from a full one.
#[test]
fn a_free_act_is_felt_by_its_degree() {
    let (mut e, c, who, look) = poor_eye(72);
    let mut seen = BTreeSet::new();
    for _ in 0..200 {
        let r = e.act_through(c, who, &look);
        assert_eq!(r.refusal, None, "gaps {:?}", e.st.gaps);
        let degree =
            e.st.acts
                .log
                .last()
                .unwrap()
                .degree
                .expect("a look is rolled")
                .value();
        let felt = match degree {
            2 | 3 => r.feel == Feel::Done,
            1 => r.feel == Feel::DoneSlow,
            -1 => r.feel == Feel::Partial,
            _ => matches!(r.feel, Feel::Partial | Feel::Spoiled),
        };
        assert!(
            felt && r.done == (degree >= 1) && !r.going,
            "degree {degree}: {r:?}"
        );
        seen.insert(degree);
    }
    assert!(seen.contains(&1) && seen.contains(&-1), "{seen:?}");
}

/// The view of the controller says the same: his failed look is a try that came to little, with no
/// reason of a refusal.
#[test]
fn the_view_tells_a_failed_free_act_from_a_refused_one() {
    use we_contracts::control::{Choice, Intent};
    let (mut e, c, _, look) = poor_eye(72);
    for _ in 0..40 {
        e.run_until_decision(Span::minutes(5)).unwrap();
        e.submit(
            c,
            Intent {
                choice: Choice::Free(look.clone()),
                ..Intent::wait()
            },
        )
        .unwrap();
        let row = e.st.acts.log.last().expect("the look is in the log");
        let degree = row.degree.expect("a look is rolled").value();
        let view = e.sessions[&c].inbox.results.last().expect("a view");
        assert_eq!((view.verb.as_str(), view.refusal), ("look", None));
        if degree >= 1 {
            assert!(
                matches!(view.feel, Feel::Done | Feel::DoneSlow),
                "{degree}: {view:?}"
            );
            continue;
        }
        assert!(
            matches!(view.feel, Feel::Partial | Feel::Spoiled),
            "{degree}: {view:?}"
        );
        return;
    }
    panic!("no look failed: {:?}", e.st.acts.log);
}

#[test]
fn held_things_have_the_props_mass_and_kind_of_their_items() {
    let (mut e, _c, who, bread, _, _) = bread_and_knife(70);
    let cat = FamilyRegistry::standard().unwrap().catalog().unwrap();
    let facts = e.act_facts(who, &cat);
    let f = &facts.entities[&TargetRef::Item(bread)];
    let props: Vec<&str> = f.props.iter().map(|p| p.as_str()).collect();
    for p in ["grabbable", "edible", "cuttable", "cookable"] {
        assert!(props.contains(&p), "bread props {props:?}");
    }
    assert_eq!(f.words, vec!["bread".to_string()]);
    assert_eq!(f.mass_kg, Some(0.5));
    assert!(f.held && f.mine);
    assert_eq!(f.item_kind, Some(we_contracts::scales::ItemKind::Food));
}

#[test]
fn the_body_fills_the_grasp_slots_manual_factor_and_walking_speed() {
    // requests/we-acts.md 1: the facts fields come from the world, not from the defaults.
    use we_contracts::validate::Record;
    let (mut e, _c, who, bread, _, _) = bread_and_knife(70);
    let cat = FamilyRegistry::standard().unwrap().catalog().unwrap();
    let facts = e.act_facts(who, &cat);
    assert!(facts.check().is_ok(), "{:?}", facts.check());
    let held: Vec<TargetRef> =
        e.st.items
            .on(ActorId::Person(who))
            .iter()
            .filter(|it| it.at.in_hand_of(ActorId::Person(who)))
            .map(|it| TargetRef::Item(it.id))
            .collect();
    assert_eq!(held.len(), 2);
    assert!(held.contains(&TargetRef::Item(bread)));
    let (first, second) = (
        held.iter().min().unwrap().clone(),
        held.iter().max().unwrap().clone(),
    );
    assert_eq!(
        facts.body.slots,
        Some(vec![
            GraspSlot::new(SlotKind::RightHand, SlotUse::Holds(first.clone())),
            GraspSlot::new(SlotKind::LeftHand, SlotUse::Holds(second)),
            GraspSlot::new(SlotKind::Mouth, SlotUse::Free),
        ])
    );
    assert_eq!(facts.body.free_hands, 0);
    // A held thing a step acts on frees its own hand; the other stays full.
    assert_eq!(facts.hands_for(&[&first]), 1);
    // The body's own walking speed (a healthy adult walks at about 1.2-1.6 m/s) and its
    // manual factor (the fine capacity of a calm body: about the reference).
    let v = facts.body.speed_m_s.expect("a body has a walking speed");
    assert!((0.8..2.0).contains(&v), "walk {v} m/s");
    let b = e.st.people.get(who).and_then(|p| p.body.as_ref()).unwrap();
    let p = &e.or.body;
    let ctx = e.st.step_ctx(who, e.st.now);
    assert_eq!(
        facts.body.manual,
        1.0 / b.caps(&ctx, p).fine.max(p.cfg.manual_floor)
    );
    assert!(
        facts.body.manual.is_finite() && facts.body.manual >= 1.0,
        "manual {}",
        facts.body.manual
    );
}

#[test]
fn numb_hands_and_alcohol_slow_manual_work() {
    // s06 3.23: manual time is base / (fine capacity with the hand factor); numb hands keep a
    // tenth of their function (s06 hand_function), 2 g/L of alcohol 0.7 of the fine motor.
    let (mut e, _c, who, _, _, _) = bread_and_knife(70);
    let mut manual = |hand_exposure: f64, bac_g_l: f64| {
        let b = e.st.people.get_mut(who).unwrap().body.as_mut().unwrap();
        b.thermal.shiver = 0.0;
        b.thermal.hand_exposure = hand_exposure;
        b.intox.bac_g_l = bac_g_l;
        hands_of(&mut e, who).0.body.manual
    };
    let calm = manual(0.0, 0.0);
    let numb = manual(1.0, 0.0);
    let drunk = manual(0.0, 2.0);
    assert!(numb >= 5.0 * calm, "numb {numb}, calm {calm}");
    assert!(drunk > 1.3 * calm, "drunk {drunk}, calm {calm}");
}

/// Puts everything in the hands of a person into the bag.
fn empty_hands(e: &mut Engine<we_core::record::MemStore>, who: PersonId) {
    use we_contracts::items::ItemAt;
    let me = ActorId::Person(who);
    let held: Vec<_> =
        e.st.items
            .on(me)
            .iter()
            .filter(|it| it.at.in_hand_of(me))
            .map(|it| it.id)
            .collect();
    for id in held {
        e.st.items.get_mut(id).unwrap().at = ItemAt::Person {
            slot: we_contracts::scales::PersonSlot::Bag,
            holder: me,
        };
    }
}

/// The facts of a person, checked against the contract, and the use of the right and left hand.
fn hands_of(
    e: &mut Engine<we_core::record::MemStore>,
    who: PersonId,
) -> (we_acts::Facts, SlotUse, SlotUse) {
    use we_contracts::validate::Record;
    let cat = FamilyRegistry::standard().unwrap().catalog().unwrap();
    let facts = e.act_facts(who, &cat);
    assert!(facts.check().is_ok(), "{:?}", facts.check());
    let slots = facts.body.slots.clone().unwrap();
    let hand = |k: SlotKind| slots.iter().find(|s| s.kind == k).unwrap().state.clone();
    let (right, left) = (hand(SlotKind::RightHand), hand(SlotKind::LeftHand));
    (facts, right, left)
}

#[test]
fn a_two_handed_thing_fills_both_hands() {
    // s09 3.18: the hands in use are the sum of the grips.
    use we_contracts::items::ItemAt;
    use we_contracts::scales::{ItemKind, PersonSlot};
    let (mut e, _c, who, _, _, _) = bread_and_knife(70);
    empty_hands(&mut e, who);
    let me = ActorId::Person(who);
    let (free, right, left) = hands_of(&mut e, who);
    assert_eq!(
        (free.body.free_hands, right, left),
        (2, SlotUse::Free, SlotUse::Free)
    );

    let hand = ItemAt::Person {
        slot: PersonSlot::Hand,
        holder: me,
    };
    let plank = put(&mut e, ItemKind::Float, "plank", 6.0, hand, Some(me));
    e.st.items.get_mut(plank).unwrap().grips = 2;
    let that = TargetRef::Item(plank);
    let (facts, right, left) = hands_of(&mut e, who);
    assert_eq!(
        (right, left),
        (SlotUse::Holds(that.clone()), SlotUse::Holds(that.clone()))
    );
    assert_eq!(facts.body.free_hands, 0);
    assert_eq!(facts.hands_for(&[]), 0);
    assert_eq!(facts.hands_for(&[&that]), 2);

    // A thing of no grips still takes the hand it is in; the other stays free.
    e.st.items.get_mut(plank).unwrap().grips = 0;
    let (facts, right, left) = hands_of(&mut e, who);
    assert_eq!((right, left), (SlotUse::Holds(that), SlotUse::Free));
    assert_eq!(facts.body.free_hands, 1);
}

#[test]
fn a_hand_whose_arm_does_not_work_is_lost() {
    use we_body::types::Wound;
    use we_core::id::WoundId;
    use we_core::scale::BodyPart;
    for (tourniquet_s, limb_told) in [(Some(60.0), 0), (None, 2)] {
        let (mut e, _c, who, bread, _, _) = bread_and_knife(70);
        empty_hands(&mut e, who);
        let now = e.st.now;
        let mut w = Wound::new(
            WoundId(1),
            BodyPart::LeftArm,
            we_contracts::scales::WoundKind::Cut,
            3,
            0.0,
            now,
        );
        let hurt = |e: &mut Engine<we_core::record::MemStore>, w: &Wound| {
            e.st.people
                .get_mut(who)
                .unwrap()
                .body
                .as_mut()
                .unwrap()
                .wounds = vec![w.clone()];
        };
        // The wound alone leaves the hand its use.
        hurt(&mut e, &w);
        let (facts, right, left) = hands_of(&mut e, who);
        assert_eq!(
            (facts.body.free_hands, right, left),
            (2, SlotUse::Free, SlotUse::Free)
        );

        w.tourniquet_s = tourniquet_s;
        w.limb_told = limb_told;
        hurt(&mut e, &w);
        let (facts, right, left) = hands_of(&mut e, who);
        assert_eq!(
            (facts.body.free_hands, right, left),
            (1, SlotUse::Free, SlotUse::Lost)
        );
        assert_eq!(facts.hands_for(&[]), 1);

        // With the right arm hurt instead, what is held is in the left hand; a two-handed
        // thing gets no hand the body does not have.
        w.part = BodyPart::RightArm;
        hurt(&mut e, &w);
        let me = ActorId::Person(who);
        let it = e.st.items.get_mut(bread).unwrap();
        it.at = we_contracts::items::ItemAt::Person {
            slot: we_contracts::scales::PersonSlot::Hand,
            holder: me,
        };
        it.grips = 2;
        let that = TargetRef::Item(bread);
        let (facts, right, left) = hands_of(&mut e, who);
        assert_eq!(
            (facts.body.free_hands, right, left),
            (0, SlotUse::Lost, SlotUse::Holds(that.clone()))
        );
        assert_eq!(facts.hands_for(&[&that]), 1);
    }
}

#[test]
fn water_soaked_into_worn_things_slows_the_walk() {
    use we_contracts::items::ItemAt;
    use we_contracts::scales::{ItemKind, ItemState, PersonSlot};
    let (mut e, _c, who, _, _, _) = bread_and_knife(70);
    let me = ActorId::Person(who);
    let worn = ItemAt::Person {
        slot: PersonSlot::Worn,
        holder: me,
    };
    let cloak = put(&mut e, ItemKind::Clothing, "cloak", 1.5, worn, Some(me));
    let dry = hands_of(&mut e, who).0.body.speed_m_s.unwrap();
    let it = e.st.items.get_mut(cloak).unwrap();
    it.state = ItemState::Wet;
    it.soak = Some(5.0);
    let wet = hands_of(&mut e, who).0.body.speed_m_s.unwrap();
    assert!(wet < dry, "wet {wet} m/s, dry {dry} m/s");
}

/// A person whose stored data make no sheet acts without skills, and that is reported, once.
#[test]
fn a_free_act_without_a_sheet_is_a_gap() {
    let (mut e, c, who, _, bread, knife) = bread_and_knife(70);
    // Hours at a trade that nobody knows of.
    let now = e.st.now.minute().0;
    let nobody_knows = we_core::scale::SkillId(u16::MAX);
    let mind = &mut e.st.people.get_mut(who).unwrap().mind;
    mind.set_level(nobody_knows, 50, now);
    let gaps = |e: &Engine<we_core::record::MemStore>| {
        e.st.gaps
            .seen()
            .filter(|(code, _)| code.as_str() == "sim.action.sheet")
            .count()
    };
    assert_eq!(gaps(&e), 0);
    use we_contracts::scales::Role;
    let cut = frame("cut", &[(Role::Patient, bread), (Role::Instrument, knife)]);
    e.act_through(c, who, &cut);
    assert_eq!(gaps(&e), 1);
}

#[test]
fn snowfall_is_no_rain_for_an_act_and_washes_no_footprint_away() {
    use we_acts::trace::{life_of, TraceEnv};
    use we_contracts::effect::TraceKind;
    // Whether an act in the open (or at home) has rain when 2 mm/h fall at this air temperature,
    // and the life of a footprint it leaves.
    let act = |air_c: f64, snow_mm_h: f64, open: bool| {
        let mut e = crate::scene::fixture::bare(74, 2, |c| {
            let w = c.bare_weather.as_mut().unwrap();
            (w.air_c, w.precip_mm_h, w.snow_mm_h) = (air_c, 2.0, snow_mm_h);
        });
        let who = e.info().head.unwrap();
        let site = e.st.people.get(who).unwrap().core.site;
        let g = e.graphs.get(&site).unwrap();
        let place = if open { g.street } else { g.home_of[&who] };
        assert!(crate::engine::put(&mut e.st, ActorId::Person(who), place));
        let acts = Arc::clone(&e.acts);
        let at = e.act_facts(who, &acts.catalog).place;
        assert_eq!((at.id, at.indoors), (Some(place), !open));
        let env = TraceEnv {
            indoors: at.indoors,
            rain: at.rain,
            wind: at.wind,
        };
        (at.rain, life_of(TraceKind::Footprint, env))
    };
    let dry = life_of(TraceKind::Footprint, TraceEnv::default());
    let (rain, washed) = act(10.0, 0.0, true);
    assert!(rain && washed < dry, "{washed:?}");
    assert_eq!(
        act(-10.0, 0.0, true),
        (false, dry),
        "a sample without a split"
    );
    assert_eq!(
        act(-10.0, 2.0, true),
        (false, dry),
        "a sample with its own split"
    );
    // The planet's split is a logistic of the wet bulb: some rain is left in every snowfall.
    let planet = 2.0 * (1.0 - 1e-10);
    assert!(planet < 2.0);
    assert_eq!(
        act(-10.0, planet, true),
        (false, dry),
        "a snowfall of the planet's weather"
    );
    // Sleet: its rain part washes.
    assert_eq!(act(1.0, 1.0, true), (true, washed));
    // No rain falls under a roof.
    assert!(!act(10.0, 0.0, false).0);
}

/// A head of a household at home, whose ways out are 600 m long, with the frame of `class` to the
/// first of them; a leg wound of `severity` (0 = none).
fn way_out(
    class: &str,
    severity: u8,
) -> (
    Engine<we_core::record::MemStore>,
    ControllerId,
    PersonId,
    PlaceId,
    Frame,
) {
    use we_contracts::scales::Role;
    let mut e = crate::scene::fixture::bare(43, 4, |_| {});
    let who = e.info().head.unwrap();
    // First: it rebuilds the place graphs and the roads.
    let c = e
        .attach(who, crate::control::ControlMode::External)
        .unwrap();
    for g in e.graphs.values_mut() {
        for l in &mut g.graph.links {
            l.length_m = Some(600.0);
        }
    }
    let graphs = e
        .graphs
        .iter()
        .map(|(k, g)| (*k, g.graph.clone()))
        .collect();
    e.or.roads = Some(Arc::new(we_sim::oracles::GraphRoads {
        graphs,
        opts: Default::default(),
    }));
    let now = e.st.now;
    let p = e.st.people.get_mut(who).unwrap();
    let site = p.core.site;
    if severity > 0 {
        p.body
            .as_mut()
            .unwrap()
            .wounds
            .push(we_body::types::Wound::new(
                we_core::id::WoundId(1),
                we_core::scale::BodyPart::LeftLeg,
                we_contracts::scales::WoundKind::Cut,
                severity,
                0.0,
                now,
            ));
    }
    let here = e.st.whereabouts.bound_for(ActorId::Person(who)).unwrap();
    let to = e.graphs[&site].neighbours(here)[0].0;
    let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Place(to));
    let to_exit = EntityRef::Place(we_contracts::control::Handle(h));
    (e, c, who, to, frame(class, &[(Role::Destination, to_exit)]))
}

/// requests:REQ-BODY-2: a free act to another place is no short cut past the road: it takes the
/// minutes of the Go move, and a failed one leaves the person where he was.
#[test]
fn a_free_act_to_another_place_takes_the_minutes_of_the_way() {
    for class in ["climb", "crawl"] {
        let (mut e, c, who, to, act) = way_out(class, 0);
        let me = ActorId::Person(who);
        let here = e.st.whereabouts.bound_for(me).unwrap();
        let now = e.st.now;
        // The roll of an attempt may fail; the dice of each one differ.
        let mut tries = 0;
        let (way, minutes) = loop {
            let RoadTime::Minutes(road) = e.go_road(who, to, now) else {
                panic!("{class}: he can walk a known road");
            };
            let way = (road.ceil() as i64).max(1);
            let minutes = e.act_through(c, who, &act).minutes;
            if e.st.whereabouts.bound_for(me) == Some(to) {
                break (way, minutes);
            }
            assert_eq!(e.st.whereabouts.bound_for(me), Some(here));
            assert!(minutes < way, "{class}: a failed act does not take the way");
            tries += 1;
            assert!(tries < 20, "{class}: log {:?}", e.st.acts.log.last());
        };
        assert!(way > 1, "{class}: 600 m take {way} min");
        assert_eq!(minutes, way, "{class}");
        let until = e.st.people.get(who).unwrap().ext.onscreen;
        assert_eq!(
            until,
            Some(now.saturating_add(Span::minutes(way))),
            "{class}"
        );
    }
}

mod free_acts;

/// The country round the site of a person, where nothing but wheat grows.
pub(crate) fn wheat_country(e: &mut Engine<we_core::record::MemStore>, who: PersonId) {
    let site = e.st.people.get(who).unwrap().core.site;
    let card = we_contracts::plants::given()["wheat"];
    let stand = we_contracts::plants::PlantStand {
        g_m2: 500.0,
        guests: 0.0,
        card,
    };
    e.st.sites.get_mut(site).unwrap().wild = Some(we_sim::wild::WildSite {
        eco: None,
        biome: None,
        country: we_body::animals::Country::on_earth(10.0),
        fauna: BTreeMap::new(),
        flora: [("wheat".to_string(), stand)].into_iter().collect(),
        land_km2: 0.0,
        now: BTreeMap::new(),
        picked: 0.0,
        harvests: we_acts_material::land::data::harvests_of(1),
        lived: None,
        sick: BTreeMap::new(),
        herd_sick: BTreeMap::new(),
    });
}

use free_acts::*;

mod thing_state_and_reach;
use thing_state_and_reach::*;

mod family_state;
use family_state::*;

mod class_routing;
