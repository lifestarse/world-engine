//! Tests of trades acts, of steps that engines leave unrun, of elements acts and their world facts, and of food and craft at a place fire.

use super::*;

/// A trades act that promises what nobody carries out is refused before it takes any time, and a shift is the work of the
/// world, wherever it is asked for.
#[test]
pub(super) fn a_promise_nobody_keeps_is_refused_and_a_shift_is_work() {
    let mut e = bare(85, 3);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let r = e.act_through(c, who, &frame("tr.shave_client"));
    assert!(!r.done && r.seconds == 0.0, "{r:?}");
    assert_eq!(
        r.refusal,
        Some(we_contracts::scales::RefuseReason::NoOutcome)
    );
    let r = e.act_through(c, who, &frame("tr.shift"));
    assert_ne!(
        r.refusal,
        Some(we_contracts::scales::RefuseReason::NoOutcome)
    );
    assert!(gaps(&e, "world.acts.residue")
        .iter()
        .all(|g| !g.contains("delegate")));
}

/// A row no store of the world keeps is a gap that names it. (An engine error is `world.acts.unresolved`.)
#[test]
pub(super) fn a_row_without_a_store_is_named_in_the_gap() {
    use we_acts_material::common::MatEffect;
    let mut e = bare(84, 3);
    let who = ActorId::Person(e.info().head.unwrap());
    let rows = [("set", "clean", "+1")]
        .into_iter()
        .map(|(what, key, delta)| residue::Row {
            owner: we_acts_material::Owner::Body,
            seq: 1,
            class: we_contracts::keys::ClassId::new("tr.shave_client").unwrap(),
            actor: who,
            held: false,
            effect: MatEffect::Symbolic {
                who: None,
                role: "actor".into(),
                what: what.into(),
                key: key.into(),
                delta: delta.into(),
            },
        })
        .collect();
    e.apply_residue(rows, e.st.now);
    let seen = gaps(&e, "world.acts.residue");
    let want = "body:symbolic:set:clean";
    assert!(seen.iter().any(|g| g == want), "{want}: {seen:?}");
}

/// A trades act is staged with the world's body flags and the people at the place, and its
/// time is the trades engine's own price.
#[test]
pub(super) fn trades_act_runs_the_trades_engine() {
    let mut e = bare(81, 3);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let acts = std::sync::Arc::clone(&e.acts);
    let cls = acts
        .catalog
        .classes()
        .find(|k| k.family.as_str() == "trades")
        .expect("a trades class")
        .id
        .clone();
    // Trades class ids are the "tr."-prefixed keys of the trades table ("tr.mine_ore"), so class_key
    // returns them unchanged.
    let key = super::super::typed::class_key(&cls, "trades").to_string();
    let typed = {
        let facts = e.act_facts(who, &acts.catalog);
        let af = ActFrame {
            cls: cls.clone(),
            lemma: None,
            roles: Default::default(),
            unbound: Vec::new(),
            source: we_contracts::scales::FrameSource::Free,
        };
        e.trades_typed(who, &key, &af, &facts, None, None).unwrap()
    };
    let we_acts_material::Typed::Trades { facts: x, .. } = &typed else {
        panic!("{typed:?}")
    };
    assert_eq!(x.flags.get("awake"), Some(&true));
    assert!(x.people.is_some(), "the people at the place are known");
    let r = e.act_through(
        c,
        who,
        &Frame {
            class: cls.clone(),
            roles: Default::default(),
            amount: None,
            topic: None,
            due_days: None,
        },
    );
    assert!(
        gaps(&e, "world.acts.typed").is_empty(),
        "{r:?} {:?}",
        e.st.gaps
    );
    if let Ok(v) = we_acts_material::judge_typed(&typed, None) {
        if let (Some(s), Some(row)) = (v.seconds, e.st.acts.log.last()) {
            if row.ok && row.process.is_none() {
                assert!((row.seconds - s).abs() < 1e-6, "log {row:?} typed {s}");
            }
        }
    }
}

/// A person with nothing on him, at the place of his site under `key` ("street", "field") or, for
/// "home", at his home.
pub(in super::super) fn with_nothing_at(
    seed: u64,
    key: &str,
) -> (Engine<MemStore>, ControllerId, PersonId, PlaceId) {
    let mut e = bare(seed, 3);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let me = ActorId::Person(who);
    let carried: Vec<ItemId> = e.st.items.on(me).iter().map(|it| it.id).collect();
    for id in carried {
        e.st.remove_item(id).unwrap();
    }
    let g = &e.graphs[&e.st.people.get(who).unwrap().core.site];
    let at = if key == "home" {
        g.home_of[&who]
    } else {
        g.keys[key]
    };
    assert!(crate::engine::put(&mut e.st, me, at));
    (e, c, who, at)
}

/// The typed facts the world gives an elements act with these roles.
pub(in super::super) fn elements_facts(
    e: &mut Engine<MemStore>,
    who: PersonId,
    class: &str,
    roles: &[(we_contracts::scales::Role, TargetRef)],
) -> Result<
    (
        we_acts_material::elements::ElFrame,
        we_acts_material::elements::ElFacts,
    ),
    String,
> {
    let acts = Arc::clone(&e.acts);
    let facts = e.act_facts(who, &acts.catalog);
    let af = ActFrame {
        cls: ClassId::new(class).unwrap(),
        lemma: None,
        roles: roles
            .iter()
            .map(|(r, id)| (*r, RoleFill::Entity(id.clone())))
            .collect(),
        unbound: Vec::new(),
        source: we_contracts::scales::FrameSource::Free,
    };
    match e.elements_typed(who, class, &af, &facts, None, None)? {
        we_acts_material::Typed::Elements { frame, facts } => Ok((frame, facts)),
        other => panic!("{other:?}"),
    }
}

/// Why the elements engine refuses the act on the facts of the world; None = it allows it.
pub(in super::super) fn elements_refusal(
    e: &mut Engine<MemStore>,
    who: PersonId,
    class: &str,
) -> Option<String> {
    let (frame, facts) = elements_facts(e, who, class, &[])
        .unwrap_or_else(|why| panic!("{class} not staged: {why}"));
    we_acts_material::elements::judge(&frame, &facts)
        .err()
        .map(|r| r.code)
}

/// A fire of 5 kg of dry wood that an act of `who` left at `place`.
pub(in super::super) fn put_fire(
    e: &mut Engine<MemStore>,
    who: PersonId,
    place: PlaceId,
    lit: bool,
) {
    use we_sim::fires::{stacked, stick_m, Fire};
    let wood = we_contracts::lump::Lump::of_spec("firewood", 5.0, Some(288.15), e.st.now);
    let mut wood = wood.unwrap();
    let (stick, inner_k) = (stick_m("firewood", &wood), wood.shape.inner_k);
    stacked(&mut wood, stick, inner_k);
    let what = we_contracts::keys::SpecKey::new("firewood").ok();
    let mut fire = Fire::of(wood, what, ActorId::Person(who));
    fire.kindle(if lit { 1.0 } else { 0.5 });
    // What it gives once it burns well.
    fire.watts = if lit { 20_000.0 } else { 0.0 };
    e.st.fires.insert(place, fire);
}

/// REQ-ACTS-MAT-ELEM: kindling with firewood and a flint in the hands runs on the facts of the world and
/// leaves a burning fire at the place.
#[test]
pub(super) fn kindling_with_firewood_and_flint_lights_a_fire() {
    let (mut e, c, who, street) = with_nothing_at(91, "street");
    let me = ActorId::Person(who);
    let mut tries = 0;
    let wood = loop {
        empty_hands(&mut e, who);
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
        let r = e.act_through(c, who, &frame("el.kindle"));
        for code in ["world.acts.typed", "world.acts.stage", "world.acts.port"] {
            assert!(gaps(&e, code).is_empty(), "{r:?} {:?}", e.st.gaps);
        }
        let log = e.st.acts.log.last().unwrap();
        assert!(log.refusal.is_none(), "{log:?}");
        if e.st.fires.get(&street).is_some_and(|f| f.lit()) {
            assert!(r.done, "{r:?}");
            break wood;
        }
        // The roll may fail, and a fumble burns the hand; each attempt has new wood and new dice.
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
            "no fire was lit: log {:?} gaps {:?}",
            e.st.acts.log.last(),
            e.st.gaps
        );
    };
    let fire = &e.st.fires[&street];
    assert!(fire.burning() && fire.by == me, "{fire:?}");
    assert!(e.st.items.get(wood).is_none(), "the wood is on the fire");
}

/// Without a flame, a flint or dry branches at the place there is nothing to light a fire with: the act is
/// staged, since the world knows all of that, and refused.
#[test]
pub(super) fn kindling_without_a_flame_source_is_refused() {
    let (mut e, c, who, _) = with_nothing_at(92, "street");
    let wood = give(
        &mut e,
        who,
        ItemKind::Misc,
        "firewood",
        2.0,
        PersonSlot::Hand,
    );
    assert_eq!(
        elements_refusal(&mut e, who, "el.kindle").as_deref(),
        Some("no_flame")
    );
    let r = e.act_through(c, who, &frame("el.kindle"));
    assert!(!r.done, "{r:?}");
    let log = e.st.acts.log.last().unwrap();
    assert!(!log.ok && log.refusal.is_some(), "{log:?}");
    assert!(gaps(&e, "world.acts.typed").is_empty(), "{:?}", e.st.gaps);
    assert!(e.st.fires.is_empty());
    assert_eq!(e.st.items.get(wood).map(|it| it.mass_kg), Some(2.0));

    // At home a scene may derive a hearth to take the flame from: there nobody knows.
    let (mut e, _, who, _) = with_nothing_at(92, "home");
    give(
        &mut e,
        who,
        ItemKind::Misc,
        "firewood",
        2.0,
        PersonSlot::Hand,
    );
    let why = elements_facts(&mut e, who, "el.kindle", &[]).unwrap_err();
    assert!(why.contains(super::super::typed::NO_HEARTH), "{why}");
}

/// Ice, standing water, mud and lying snow are not in the world: an act that hangs on one is
/// not staged, and the gap names the class and the fact. An act that is refused whatever they are is staged.
#[test]
pub(super) fn an_elements_act_names_the_fact_the_world_lacks() {
    let (mut e, c, who, field) = with_nothing_at(93, "field");
    give(&mut e, who, ItemKind::Tool, "pick", 2.0, PersonSlot::Hand);
    for (class, lacks) in [
        ("el.break_ice", "ice and its thickness"),
        ("el.drain", "standing water"),
        ("el.wallow", "mud and snow"),
        ("el.shelter", "cover"),
    ] {
        let why = elements_facts(&mut e, who, class, &[]).unwrap_err();
        assert!(
            why.starts_with(&format!("elements.{}: ", &class[3..])) && why.contains(lacks),
            "{why}"
        );
    }
    e.act_through(c, who, &frame("el.drain"));
    assert_eq!(
        gaps(&e, "world.acts.typed"),
        ["elements.drain: standing water is not modelled"]
    );
    // The frost in the ground follows from the weather, so digging has its facts.
    for class in ["el.dig_ditch", "el.dig_pit"] {
        elements_facts(&mut e, who, class, &[]).unwrap();
    }

    // Snow to melt is unknown only when there is a fire and a pot to melt it in.
    assert_eq!(
        elements_refusal(&mut e, who, "el.melt_snow").as_deref(),
        Some("no_fireproof")
    );
    give(
        &mut e,
        who,
        ItemKind::Container,
        "pot",
        1.0,
        PersonSlot::Hand,
    );
    put_fire(&mut e, who, field, true);
    let why = elements_facts(&mut e, who, "el.melt_snow", &[]).unwrap_err();
    assert!(why.contains("lying snow"), "{why}");

    // A paved street is not dug, frozen or not.
    let (mut e, _, who, _) = with_nothing_at(93, "street");
    assert_eq!(
        elements_refusal(&mut e, who, "el.dig_ditch").as_deref(),
        Some("not_diggable")
    );
    e.or.weather = None;
    let why = elements_facts(&mut e, who, "el.dig_ditch", &[]).unwrap_err();
    assert!(why.contains("weather"), "{why}");
}

/// Snow that falls now lies on the ground, and rain falls on the open ground and not under a roof.
#[test]
pub(super) fn the_weather_reaches_the_elements_facts_out_of_doors_only() {
    for (air_c, snow_mm_h, surface, footing) in
        [(-5.0, 2.0, "snow", "poor"), (8.0, 0.0, "mud", "poor")]
    {
        for (key, indoors) in [("field", false), ("home", true)] {
            let (mut e, _, who, _) = with_nothing_at(94, key);
            let mut w = EngineConfig::bare().bare_weather.unwrap();
            (w.air_c, w.precip_mm_h, w.snow_mm_h, w.wind_m_s) = (air_c, 2.0, snow_mm_h, 7.0);
            e.or.weather = Some(Arc::new(crate::genesis::ConstWeather(w)));
            // The rain of three hours is more than the owner's threshold (s01 3.9).
            e.or.cfg.mud_rain_mm = Some(5.0);
            let (_, f) = elements_facts(&mut e, who, "el.flee_fire", &[]).unwrap();
            let got = (
                f.env.surface.as_deref(),
                f.env.footing.as_deref(),
                f.env.rain_mm,
                f.env.snow_mm,
                f.env.wind_ms,
            );
            let want = if indoors {
                (Some("dry"), Some("good"), 0.0, 0.0, 0.0)
            } else {
                (
                    Some(surface),
                    Some(footing),
                    2.0 - snow_mm_h,
                    snow_mm_h,
                    7.0,
                )
            };
            assert_eq!(got, want, "{key} at {air_c} C");
            assert_eq!(
                f.materials.contains(surface),
                !indoors,
                "{key} at {air_c} C: {:?}",
                f.materials
            );
        }
    }
}

/// The fire an act lit is the fire of its place: feeding it binds it, and the wood goes on it. Indoors the
/// act is not staged without one; outdoors it is refused, for no scene derives a hearth there.
#[test]
pub(super) fn a_place_fire_is_seen_by_feed() {
    let (mut e, c, who, home) = with_nothing_at(95, "home");
    let wood = give(
        &mut e,
        who,
        ItemKind::Misc,
        "firewood",
        1.0,
        PersonSlot::Hand,
    );
    let why = elements_facts(&mut e, who, "el.feed", &[]).unwrap_err();
    assert_eq!(
        why,
        format!("elements.feed: {}", super::super::typed::NO_HEARTH)
    );
    // Embers can be fanned, but there is no flame to lay wood on.
    put_fire(&mut e, who, home, false);
    assert_eq!(elements_refusal(&mut e, who, "el.fan"), None);
    assert!(elements_facts(&mut e, who, "el.feed", &[]).is_err());

    put_fire(&mut e, who, home, true);
    let (named, facts) = elements_facts(&mut e, who, "el.feed", &[]).unwrap();
    let bound = we_acts_material::elements::bind(&named, &facts);
    assert_eq!(
        bound.roles.get("destination"),
        Some(&TargetRef::Place(home))
    );
    assert_eq!(bound.roles.get("material"), Some(&TargetRef::Item(wood)));
    let r = e.act_through(c, who, &frame("el.feed"));
    assert!(
        r.done,
        "{r:?} log {:?} gaps {:?}",
        e.st.acts.log.last(),
        e.st.gaps
    );
    assert!(gaps(&e, "world.acts.typed").is_empty(), "{:?}", e.st.gaps);
    let kg = e.st.fires[&home].fuel.kg();
    assert!(
        (kg - 6.0).abs() < 1e-9,
        "{kg} kg on the fire, gaps {:?}",
        e.st.gaps
    );
    assert!(e.st.items.get(wood).is_none());

    let (mut e, _, who, street) = with_nothing_at(95, "street");
    give(
        &mut e,
        who,
        ItemKind::Misc,
        "firewood",
        1.0,
        PersonSlot::Hand,
    );
    assert_eq!(
        elements_refusal(&mut e, who, "el.feed").as_deref(),
        Some("no_fire_lit")
    );
    // The fire of another place is not the one here.
    let site = e.st.people.get(who).unwrap().core.site;
    let other = e.graphs[&site].home_of[&who];
    assert_ne!(other, street);
    let there = [(
        we_contracts::scales::Role::Destination,
        TargetRef::Place(other),
    )];
    let why = elements_facts(&mut e, who, "el.feed", &there).unwrap_err();
    assert!(
        why.contains("destination is not where the actor is"),
        "{why}"
    );
}

/// The fire of the place cooks: a food act that needs heat is staged at it and done, where it was left to
/// the generic path without one. Craft work has its heat too.
#[test]
pub(super) fn a_place_fire_gives_heat_to_food_and_craft_acts() {
    use we_acts_material::craft::CraftPlace;
    use we_acts_material::Typed;
    use we_contracts::scales::Role;
    let (mut e, c, who, home) = with_nothing_at(96, "home");
    let me = ActorId::Person(who);
    let meat = give(&mut e, who, ItemKind::Food, "meat", 0.5, PersonSlot::Hand);
    let acts = Arc::clone(&e.acts);
    let af = |class: &str| ActFrame {
        cls: ClassId::new(class).unwrap(),
        lemma: None,
        roles: BTreeMap::from([(Role::Patient, RoleFill::Entity(TargetRef::Item(meat)))]),
        unbound: Vec::new(),
        source: we_contracts::scales::FrameSource::Free,
    };
    let craft_heat = |e: &mut Engine<MemStore>| {
        let facts = e.act_facts(who, &acts.catalog);
        match e
            .craft_typed(who, "cut", &af("craft.cut"), &facts, None)
            .unwrap()
        {
            Typed::Craft { facts, .. } => facts.place.heat_c,
            other => panic!("{other:?}"),
        }
    };
    let facts = e.act_facts(who, &acts.catalog);
    let why = e
        .food_typed(who, "roast", &af("food.roast"), &facts, None, None)
        .unwrap_err();
    assert_eq!(
        why,
        format!("food.roast: {}", super::super::typed::NO_HEARTH)
    );
    assert_eq!(craft_heat(&mut e), None);

    put_fire(&mut e, who, home, true);
    match e
        .food_typed(who, "roast", &af("food.roast"), &facts, None, None)
        .unwrap()
    {
        Typed::Food { facts, .. } => assert!(
            facts
                .heat_modes()
                .contains(&("roast".to_string(), "campfire".to_string())),
            "{:?}",
            facts.place.heat
        ),
        other => panic!("{other:?}"),
    }
    assert_eq!(craft_heat(&mut e), CraftPlace::heat_of("campfire"));

    // The heating step has a roll; the dice of each attempt differ.
    let thaw = frame_on(&mut e, c, "food.thaw", &[(Role::Patient, meat)]);
    let mut tries = 0;
    while !e.act_through(c, who, &thaw).done {
        tries += 1;
        assert!(
            tries < 40,
            "nothing thawed: log {:?} gaps {:?}",
            e.st.acts.log.last(),
            e.st.gaps
        );
        e.st.items.get_mut(meat).unwrap().at = ItemAt::Person {
            slot: PersonSlot::Hand,
            holder: me,
        };
        e.st.people
            .get_mut(who)
            .unwrap()
            .body
            .as_mut()
            .unwrap()
            .wounds
            .clear();
    }
    assert!(gaps(&e, "world.acts.typed").is_empty(), "{:?}", e.st.gaps);

    // Out of doors no scene derives a hearth: the act is staged and has no heat.
    let (mut e, _, who, _) = with_nothing_at(96, "street");
    let facts = e.act_facts(who, &acts.catalog);
    match e
        .food_typed(who, "roast", &af("food.roast"), &facts, None, None)
        .unwrap()
    {
        Typed::Food { facts, .. } => assert!(facts.place.heat.is_empty()),
        other => panic!("{other:?}"),
    }
}

/// The vessels of the elements facts come from the item records and the water store; a broken pot is no
/// vessel, and broken firewood still burns. Wet wood is wet fuel.
#[test]
pub(super) fn the_elements_facts_have_the_things_as_they_are() {
    let (mut e, _, who, _) = with_nothing_at(97, "street");
    let pot = give(
        &mut e,
        who,
        ItemKind::Container,
        "pot",
        1.0,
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
    give(
        &mut e,
        who,
        ItemKind::Tool,
        "flint_steel",
        0.1,
        PersonSlot::Hand,
    );
    crate::dispatch::elements::set_water(
        &mut e,
        pot,
        crate::dispatch::elements::HeldWater {
            kg: 1.2,
            temp_c: 15.0,
            boiled: false,
        },
    );
    let (_, f) = elements_facts(&mut e, who, "el.carry_water", &[]).unwrap();
    let held = f
        .held
        .iter()
        .find(|i| i.id == TargetRef::Item(pot))
        .unwrap();
    assert!(held.has("fireproof") && held.in_hand, "{held:?}");
    assert_eq!(
        (held.cap_kg, held.fill_water_kg),
        (we_space::items::capacity_l("pot"), Some(1.2))
    );
    assert!(f.load_ok && !f.hands_bound);
    assert_eq!(elements_refusal(&mut e, who, "el.carry_water"), None);

    for id in [pot, wood] {
        e.st.items.get_mut(id).unwrap().state = ItemState::Broken;
    }
    let (_, f) = elements_facts(&mut e, who, "el.kindle", &[]).unwrap();
    let held = f
        .held
        .iter()
        .find(|i| i.id == TargetRef::Item(pot))
        .unwrap();
    assert!(!held.has("container") && !held.has("fireproof"), "{held:?}");
    assert_eq!((held.cap_kg, held.fill_water_kg), (None, None));
    assert!(
        f.near
            .iter()
            .any(|i| i.id == TargetRef::Item(wood) && i.has("fuel")),
        "{:?}",
        f.near
    );
    assert!(!f.fuel_wet);
    assert_eq!(
        elements_refusal(&mut e, who, "el.carry_water").as_deref(),
        Some("no_water_in_hand")
    );

    // More water than its fibres hold: green wood.
    let it = e.st.items.get_mut(wood).unwrap();
    let mut green = it.lump.clone().unwrap();
    let water = we_contracts::lump::Grain::from_kg(0.5 * green.dry_kg()).unwrap();
    green.stuff.insert("water".into(), water);
    it.set_lump(green);
    assert!(
        elements_facts(&mut e, who, "el.kindle", &[])
            .unwrap()
            .1
            .fuel_wet
    );
}
