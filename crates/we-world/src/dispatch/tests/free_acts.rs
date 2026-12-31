//! Tests of free acts: walks and refusals, touching, eating, species grip, sleep, screen time, traces, owners and item props.

use super::*;
use crate::control::GO_ROAD_GAP;
use we_sim::oracles::RoadTime;

/// s01 3.9, s09 3.16: a free act that carried the person over open ground records what is undecided
/// of it, as the Go move does; a try that left him where he was records nothing.
#[test]
pub(super) fn a_free_act_to_another_place_records_the_undecided_mud_and_snow() {
    use we_sim::oracles::{WeatherSample, ROAD_MUD_ABOUT, ROAD_SNOW_ABOUT};
    use we_sim::sky::{MUD_GAP, SNOW_GAP};
    // (mud, snow) recorded.
    let told = |e: &Engine<we_core::record::MemStore>| {
        let gap = |code: &str, subject: &str| {
            e.st.gaps
                .seen()
                .any(|(k, about)| k.as_str() == code && about == Some(subject))
        };
        (gap(MUD_GAP, ROAD_MUD_ABOUT), gap(SNOW_GAP, ROAD_SNOW_ABOUT))
    };
    for class in ["climb", "crawl"] {
        for (air_c, precip_mm_h, want) in [
            (16.0, 3.0, (true, false)),
            (-10.0, 0.0, (false, true)),
            (16.0, 0.0, (false, false)),
        ] {
            let what = format!("{class} at {air_c} C, {precip_mm_h} mm/h");
            let (mut e, c, who, to, act) = way_out(class, 0);
            e.or.cfg.mud_rain_mm = None;
            e.or.weather = Some(Arc::new(crate::genesis::ConstWeather(WeatherSample {
                air_c,
                rh: 0.6,
                wind_m_s: 2.0,
                cloud: 0.4,
                precip_mm_h,
                snow_mm_h: 0.0,
                fog: false,
            })));
            let me = ActorId::Person(who);
            let here = e.st.whereabouts.bound_for(me);
            assert_eq!(told(&e), (false, false), "{what}: the set-up");
            // A sleeper has the legs for the way, but his attempt is refused.
            let body = e.st.people.get_mut(who).unwrap().body.as_mut().unwrap();
            let awake = body.needs.sleep.clone();
            body.needs.sleep = awake.apply_sleep(body.now_min(), 60.0, None);
            assert!(
                matches!(e.go_road(who, to, e.st.now), RoadTime::Minutes(_)),
                "{what}"
            );
            let r = e.act_through(c, who, &act);
            assert_eq!(
                (r.done, r.refusal),
                (false, Some(RefuseReason::BodyDown)),
                "{what}"
            );
            assert_eq!(e.st.whereabouts.bound_for(me), here, "{what}");
            assert_eq!(told(&e), (false, false), "{what}: nobody went");
            e.st.people
                .get_mut(who)
                .unwrap()
                .body
                .as_mut()
                .unwrap()
                .needs
                .sleep = awake;
            // The roll of an attempt may fail; the dice of each one differ.
            let mut tries = 0;
            loop {
                e.act_through(c, who, &act);
                if e.st.whereabouts.bound_for(me) == Some(to) {
                    break;
                }
                assert_eq!(told(&e), (false, false), "{what}: a failed try");
                tries += 1;
                assert!(tries < 20, "{what}: log {:?}", e.st.acts.log.last());
            }
            assert_eq!(told(&e), want, "{what}");
        }
    }
}

/// P3: a walk leads to the place it names, also in the role `place` or `patient`; it is never done
/// while he stands where he was. One that names nothing is refused.
#[test]
pub(super) fn a_walk_goes_to_the_place_it_names_in_any_role() {
    use we_contracts::scales::Role;
    for (class, role) in [
        ("motion.walk", Role::Destination),
        ("motion.walk", Role::Place),
        ("motion.walk", Role::Patient),
        ("motion.travel", Role::Place),
        ("move_self", Role::Place),
    ] {
        let what = format!("{class} {role:?}");
        let (mut e, c, who, to, act) = way_out(class, 0);
        let me = ActorId::Person(who);
        let here = e.st.whereabouts.bound_for(me);
        let act = frame(class, &[(role, act.roles[&Role::Destination])]);
        let mut tries = 0;
        loop {
            let r = e.act_through(c, who, &act);
            if e.st.whereabouts.bound_for(me) == Some(to) {
                assert!(r.done, "{what}: {r:?}");
                break;
            }
            assert_eq!(e.st.whereabouts.bound_for(me), here, "{what}");
            assert!(!r.done, "{what}: done, but he did not move: {r:?}");
            tries += 1;
            assert!(tries < 20, "{what}: log {:?}", e.st.acts.log.last());
        }
    }
    for class in ["motion.walk", "motion.travel", "motion.run"] {
        let (mut e, c, who, _, _) = way_out(class, 0);
        let want = refused(class, Some(RefuseReason::ThingNone));
        assert_eq!(e.act_through(c, who, &frame(class, &[])), want);
        // The place he sets out from is no place to go to.
        let here = e.st.whereabouts.bound_for(ActorId::Person(who)).unwrap();
        let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Place(here));
        let from = EntityRef::Place(we_contracts::control::Handle(h));
        assert_eq!(
            e.act_through(c, who, &frame(class, &[(Role::Source, from)])),
            want
        );
        for role in [Role::Destination, Role::Place] {
            let unknown = EntityRef::Place(we_contracts::control::Handle(9999));
            let r = e.act_through(c, who, &frame(class, &[(role, unknown)]));
            assert_eq!(
                (r.done, r.refusal),
                (false, Some(RefuseReason::ThingNotSeen)),
                "{class} {role:?}"
            );
        }
    }
}

/// P13: a living person can be touched, embraced and examined; a dead one is not alive for the judge.
#[test]
pub(super) fn a_living_person_can_be_touched_and_a_dead_one_is_not_alive() {
    use we_contracts::control::Handle;
    use we_contracts::scales::Role;
    let (mut e, c, who, _, _, _) = bread_and_knife(74);
    empty_hands(&mut e, who);
    let other = e.st.people.keys().find(|p| *p != who).unwrap();
    let here = e.st.whereabouts.bound_for(ActorId::Person(who)).unwrap();
    assert!(crate::engine::put(&mut e.st, ActorId::Person(other), here));
    let h = e
        .sessions
        .get_mut(&c)
        .unwrap()
        .handle(HKey::Actor(ActorId::Person(other)));
    let touch = |class: &str| frame(class, &[(Role::Patient, EntityRef::Stranger(Handle(h)))]);
    let to = |class: &str| frame(class, &[(Role::Recipient, EntityRef::Stranger(Handle(h)))]);
    let mut acts = ["body_contact", "body_care.touch_other", "body_care.embrace"]
        .map(touch)
        .to_vec();
    for class in [
        "talk_society.hug",
        "talk_society.kiss",
        "talk_society.comfort",
    ] {
        acts.extend([touch(class), to(class)]);
    }
    for act in &acts {
        let class = act.class.as_str();
        let r = e.act_through(c, who, act);
        // He may be let come near and still be sent away: that is the other's answer, not a dead thing.
        if class.starts_with("talk_society.") && r.refusal == Some(RefuseReason::OtherRefused) {
            continue;
        }
        assert_eq!(r.refusal, None, "{class}: {r:?}");
        assert_ne!(r.feel, Feel::Refused, "{class}: {r:?}");
    }
    // What an examination finds out nobody keeps, so nobody begins one (`row_store`).
    let r = e.act_through(c, who, &touch("body_care.examine"));
    assert_eq!(r.refusal, Some(RefuseReason::NoOutcome), "{r:?}");
    e.st.people.get_mut(other).unwrap().core.alive = false;
    let r = e.act_through(c, who, &touch("body_contact"));
    assert_eq!(r.refusal, Some(RefuseReason::ThingUnfit), "{r:?}");
}

/// A free act refused because of the way there: nothing done, the minute of the attempt.
pub(super) fn refused(class: &str, refusal: Option<RefuseReason>) -> FreeRun {
    FreeRun {
        done: false,
        going: false,
        minutes: 1,
        seconds: 0.0,
        verb: class.to_string(),
        feel: Feel::Refused,
        refusal,
        degree: None,
        by_leave: false,
    }
}

/// DECISIONS.md 54: he is told that it is his body, as by the Go move.
#[test]
pub(super) fn who_cannot_walk_gets_nowhere_by_a_free_act() {
    for class in ["climb", "crawl"] {
        let (mut e, c, who, to, act) = way_out(class, 5);
        let me = ActorId::Person(who);
        let here = e.st.whereabouts.bound_for(me).unwrap();
        assert_eq!(
            e.go_road(who, to, e.st.now),
            RoadTime::CannotWalk,
            "the set-up"
        );
        for _ in 0..10 {
            let want = refused(class, Some(RefuseReason::BodyPosture));
            assert_eq!(e.act_through(c, who, &act), want);
            assert_eq!(e.st.whereabouts.bound_for(me), Some(here), "{class}");
        }
    }
}

/// Without a known road the act is refused and the gap told, as for the Go move; his body is sound.
#[test]
pub(super) fn a_free_act_on_a_road_nobody_knows_is_refused_and_told() {
    let (mut e, c, who, _, act) = way_out("climb", 0);
    e.or.roads = None;
    let me = ActorId::Person(who);
    let here = e.st.whereabouts.bound_for(me).unwrap();
    assert_eq!(
        e.act_through(c, who, &act),
        refused("climb", Some(RefuseReason::PlaceNoRoad))
    );
    assert_eq!(e.st.whereabouts.bound_for(me), Some(here));
    assert!(
        e.st.gaps.seen().any(|(k, _)| k.as_str() == GO_ROAD_GAP),
        "{:?}",
        e.st.gaps
    );
}

#[test]
pub(super) fn a_carried_thing_keeps_its_owner_and_eating_it_is_theft() {
    // s11 3.5: grasping or eating a thing owned by another (not mine) is Stole with that owner
    // as the victim; carrying it does not make it the carrier's.
    use we_contracts::items::ItemAt;
    use we_contracts::scales::{ItemKind, PersonSlot, Role};
    let (mut e, _c, who, mine_bread, _, _) = bread_and_knife(73);
    let me = ActorId::Person(who);
    let other =
        e.st.people
            .keys()
            .find(|p| *p != who)
            .map(ActorId::Person)
            .unwrap();
    let bag = ItemAt::Person {
        slot: PersonSlot::Bag,
        holder: me,
    };
    let theirs = put(
        &mut e,
        ItemKind::Food,
        "bread",
        0.5,
        bag.clone(),
        Some(other),
    );
    let found = put(&mut e, ItemKind::Food, "bread", 0.5, bag, None);
    let cat = FamilyRegistry::standard().unwrap().catalog().unwrap();
    let facts = e.act_facts(who, &cat);
    let f = &facts.entities[&TargetRef::Item(theirs)];
    assert_eq!((f.owner, f.mine), (Some(other), false));
    let f = &facts.entities[&TargetRef::Item(found)];
    assert_eq!((f.owner, f.mine), (None, false));
    let f = &facts.entities[&TargetRef::Item(mine_bread)];
    assert_eq!((f.owner, f.mine), (Some(me), true));
    let eat = |item| ActFrame {
        cls: ClassId::new("food.eat").unwrap(),
        lemma: None,
        roles: [(Role::Patient, RoleFill::Entity(TargetRef::Item(item)))]
            .into_iter()
            .collect(),
        unbound: Vec::new(),
        source: we_contracts::scales::FrameSource::Free,
    };
    let quals = |item| {
        let plan = we_acts::decompose(&cat, &eat(item)).unwrap();
        we_acts::quals(&cat, &plan, &facts)
    };
    let stole = quals(theirs);
    assert!(
        stole
            .iter()
            .any(|o| o.kind == we_contracts::effect::OffenceKind::Stole && o.victim == other),
        "eating another's bread: {stole:?}"
    );
    assert_eq!(quals(mine_bread), Vec::new());
    assert_eq!(quals(found), Vec::new());
}

#[test]
pub(super) fn a_person_holding_bread_and_a_knife_cuts_the_bread_and_eats_it() {
    use we_contracts::scales::Role;
    let (mut e, c, who, _, bread, knife) = bread_and_knife(70);
    let cut = frame(
        "cut",
        &[(Role::Patient, bread.clone()), (Role::Instrument, knife)],
    );
    let r = e.act_through(c, who, &cut);
    assert_eq!((r.verb.as_str(), r.refusal), ("cut", None));
    assert!(r.done, "cut bread with knife: gaps {:?}", e.st.gaps);
    let eat = frame("food.eat", &[(Role::Patient, bread)]);
    let r = e.act_through(c, who, &eat);
    assert!(r.done, "eat the bread: gaps {:?}", e.st.gaps);
}

/// The manipulator grade of a person's own species decides what its hands can do (s11 3.4):
/// cutting is fine work, refused below `FINE_GRIP`; a body that cannot grip has no hands and
/// still eats with its mouth. With the human card for everybody all of them cut the bread.
#[test]
pub(super) fn the_grip_of_the_species_gates_the_acts_of_its_people() {
    use we_contracts::keys::SpeciesId;
    use we_contracts::scales::{RefuseReason, Role};
    // A planet whose biosphere has three native species, by grip: fine work, grip only, none.
    let model = native_model(&[(77, FINE_GRIP), (78, 0.4), (79, 0.12)]);
    // A person of the species with bread and a knife in the hands, in the world of that planet.
    let world = |id| {
        let mut w = bread_and_knife(70);
        w.0.or.model = Some(Arc::clone(&model));
        w.0.st.people.get_mut(w.2).unwrap().core.species = Some(SpeciesId(id));
        w
    };
    let refused = |e: &Engine<we_core::record::MemStore>| {
        e.st.acts
            .log
            .last()
            .unwrap()
            .refusal
            .as_ref()
            .map(|r| r.reason)
    };
    let cat = FamilyRegistry::standard().unwrap().catalog().unwrap();
    for (id, grip, hands, fine) in [
        (77, FINE_GRIP, 2, true),
        (78, 0.4, 2, false),
        (79, 0.12, 0, false),
    ] {
        let (mut e, c, who, _, bread, knife) = world(id);
        let facts = e.act_facts(who, &cat);
        let s = &facts.species;
        assert_eq!(
            (s.grip, s.hands, s.fine),
            (grip, hands, fine),
            "species {id}"
        );
        assert_eq!(
            facts.body.free_hands, 0,
            "both hands are full, or there are none"
        );
        e.act_through(
            c,
            who,
            &frame("cut", &[(Role::Patient, bread), (Role::Instrument, knife)]),
        );
        let want = (!fine).then_some(RefuseReason::SpeciesCannot);
        assert_eq!(refused(&e), want, "species {id} cuts: gaps {:?}", e.st.gaps);
        if hands == 0 {
            e.act_through(c, who, &frame("food.eat", &[(Role::Patient, bread)]));
            assert_eq!(refused(&e), None, "species {id} eats: gaps {:?}", e.st.gaps);
        }
        // With nothing held the free hands are the hands of the species, not the human two.
        let (mut e, _, who, _, _, _) = world(id);
        empty_hands(&mut e, who);
        assert_eq!(
            e.act_facts(who, &cat).body.free_hands,
            hands,
            "species {id}, empty hands"
        );
    }
    let gaps = |e: &Engine<we_core::record::MemStore>| {
        e.st.gaps
            .seen()
            .filter(|(c, _)| c.as_str() == "world.dispatch.species")
            .count()
    };
    // The template human needs no row in the biosphere; another missing species is a gap.
    for (id, n) in [(HUMAN_ID.0, 0), (99, 1)] {
        let (mut e, _, who, _, _, _) = world(id);
        assert_eq!(e.act_facts(who, &cat).species, we_acts::human_caps());
        assert_eq!(gaps(&e), n, "species {id}");
    }
    // A bare world has no biosphere to read.
    let (mut e, _, who, _, _, _) = world(78);
    e.or.model = None;
    assert_eq!(e.act_facts(who, &cat).species, we_acts::human_caps());
    assert_eq!(gaps(&e), 0);
}

/// w1 3.10: a free act of the daily mode keeps him on screen until it ends, as every verb does.
#[test]
pub(super) fn a_free_act_keeps_him_on_screen_until_it_ends() {
    use we_contracts::scales::Role;
    use we_core::time::Span;
    let (mut e, c, who, _, bread, knife) = bread_and_knife(70);
    let now = e.st.now;
    let cut = frame("cut", &[(Role::Patient, bread), (Role::Instrument, knife)]);
    let r = e.act_through(c, who, &cut);
    assert!(r.done, "cut bread with knife: gaps {:?}", e.st.gaps);
    let seconds = e.st.acts.log.last().expect("the act is logged").seconds;
    assert!(seconds > 0.0);
    let spent = Span::from_seconds_f64(seconds).unwrap();
    assert_eq!(
        e.st.people.get(who).unwrap().ext.onscreen,
        Some(now.saturating_add(spent))
    );
}

/// Who went to bed at ten in the evening acts at six in the morning. The daily step at midnight
/// left his body inside the sleep, and nothing steps it again before the next midnight: judged
/// by that body, every free act of the day was refused as one of a sleeper (BodyDown).
#[test]
pub(super) fn a_free_act_after_a_night_of_sleep_is_not_refused_as_asleep() {
    use we_contracts::actions::ActionRequest;
    use we_contracts::keys::VerbKey;
    use we_core::time::Span;
    let (mut e, c, who, _, _, _) = bread_and_knife(78);
    let clock = e.st.clock_of(who);
    // He idles until two hours before his local midnight and goes to bed as the menu row does.
    let t = clock.local(e.st.now);
    let idle =
        (i64::from(t.day_minutes) - 120 - i64::from(t.minute)).rem_euclid(i64::from(t.day_minutes));
    e.wait(c, Span::minutes(idle.max(1))).unwrap();
    assert_eq!(
        e.run_until_decision(Span::std_days(2)).unwrap().waiting,
        vec![c]
    );
    let bed = e.st.now;
    let sleep = ActionRequest::new(ActorId::Person(who), VerbKey::new("sleep").unwrap());
    let mut exec = we_sim::ports::LocalExecutor;
    let (out, _) = we_sim::action::run(&mut e.st, &e.or, &mut exec, &sleep, Some(bed));
    assert!(out.done, "{:?}", out.verdict);
    e.busy(who, i64::from(out.cost.minutes));
    assert_eq!(
        e.run_until_decision(Span::std_days(1)).unwrap().waiting,
        vec![c]
    );
    let now = e.st.now;
    assert_eq!(
        now,
        bed.saturating_add(Span::minutes(i64::from(out.cost.minutes)))
    );
    assert!(
        clock.local(now).day > clock.local(bed).day,
        "the night crossed midnight"
    );

    e.act_through(c, who, &frame("play_art_faith.relax_muse", &[]));
    let row = e.st.acts.log.last().expect("the act is logged");
    assert_eq!(row.class.as_str(), "play_art_faith.relax_muse");
    assert!(row.refusal.is_none(), "{row:?}");
    let p = e.st.people.get(who).unwrap();
    assert_eq!(p.cursor, now, "the body lived up to the act");
    assert!(!p.body.as_ref().unwrap().asleep());
}

/// The acts store lays the traces of an act itself (s11 3.11): the contract of the same act
/// must not lay them again. The other effects of the contract are still applied.
#[test]
pub(super) fn a_free_act_leaves_each_trace_once() {
    use we_contracts::effect::TraceKind;
    use we_contracts::scales::Role;
    let (mut e, c, who, item, bread, knife) = bread_and_knife(70);
    let me = ActorId::Person(who);
    let place = e.st.whereabouts.bound_for(me).unwrap();
    let now = e.st.now;
    let key = we_contracts::keys::TraceKey::from(TraceKind::Shavings);
    let laid = |e: &Engine<we_core::record::MemStore>| -> Vec<we_acts::TraceRec> {
        e.st.acts
            .traces_at(place, now, None)
            .into_iter()
            .map(|(t, _)| t)
            .filter(|t| t.key == key)
            .collect()
    };
    assert!(laid(&e).is_empty(), "no shavings before the act");
    let cut = frame("cut", &[(Role::Patient, bread), (Role::Instrument, knife)]);
    assert!(
        e.act_through(c, who, &cut).done,
        "cut: gaps {:?}",
        e.st.gaps
    );
    let got = laid(&e);
    assert_eq!(got.len(), 1, "one cut leaves its shavings once: {got:?}");
    assert_eq!(
        (got[0].kind, got[0].by, got[0].at),
        (TraceKind::Shavings, me, now)
    );
    assert_eq!(
        e.st.entity_states
            .get(&TargetRef::Item(item))
            .map(|k| k.as_str()),
        Some("cut"),
        "the rest of the contract is applied"
    );
}

/// REQ-ACTS-2 in the running world: the open state an act leaves is stored and read back by
/// the next act, and a thing handed over belongs to its new owner.
#[test]
pub(super) fn an_act_leaves_its_open_state_and_the_new_owner() {
    use we_contracts::scales::Role;
    let (mut e, c, who, item, bread, knife) = bread_and_knife(70);
    let id = TargetRef::Item(item);
    let cut = frame("cut", &[(Role::Patient, bread), (Role::Instrument, knife)]);
    assert!(
        e.act_through(c, who, &cut).done,
        "cut: gaps {:?}",
        e.st.gaps
    );
    assert_eq!(
        e.st.entity_states.get(&id).map(|k| k.as_str()),
        Some("cut"),
        "gaps {:?}",
        e.st.gaps
    );
    let cat = FamilyRegistry::standard().unwrap().catalog().unwrap();
    let seen = e.act_facts(who, &cat).entities[&id].state.clone();
    assert_eq!(seen.as_ref().map(|k| k.as_str()), Some("cut"));
    // The record's own state, when newer, replaces it.
    let now = e.st.now;
    let wet = we_contracts::effect::Effect::ItemState {
        item,
        from: None,
        to: we_contracts::scales::ItemState::Wet,
    };
    e.apply_act_contract(&[wet], now, "t.contract");
    let seen = e.act_facts(who, &cat).entities[&id].state.clone();
    assert_eq!(seen.as_ref().map(|k| k.as_str()), Some("wet"));
    let other = e.st.people.keys().find(|p| *p != who).unwrap();
    let h = e
        .sessions
        .get_mut(&c)
        .unwrap()
        .handle(HKey::Actor(ActorId::Person(other)));
    let give = frame(
        "transfer_possession",
        &[
            (Role::Patient, bread),
            (
                Role::Recipient,
                EntityRef::Stranger(we_contracts::control::Handle(h)),
            ),
        ],
    );
    assert_eq!(
        e.st.items.get(item).and_then(|i| i.owner),
        Some(ActorId::Person(who))
    );
    assert!(
        e.act_through(c, who, &give).done,
        "give: gaps {:?}",
        e.st.gaps
    );
    assert_eq!(
        e.st.items.get(item).and_then(|i| i.owner),
        Some(ActorId::Person(other))
    );
}

/// A new item of `spec` at `at`, owned by `owner`.
pub(super) fn put(
    e: &mut Engine<we_core::record::MemStore>,
    kind: we_contracts::scales::ItemKind,
    spec: &str,
    mass_kg: f64,
    at: we_contracts::items::ItemAt,
    owner: Option<ActorId>,
) -> we_core::id::ItemId {
    let id = e.st.items.create(
        &mut e.st.ids,
        kind,
        we_contracts::keys::SpecKey::new(spec).unwrap(),
        mass_kg,
        we_contracts::scales::ItemSize::Small,
        at,
        owner,
    );
    crate::dispatch::tests::with_matter(e, id);
    id
}

#[test]
pub(super) fn a_thing_named_by_a_role_off_the_body_has_the_props_of_its_item() {
    // Bread on the ground where the person stands (not carried, so not in act_facts): the
    // role path must give it the catalogue props, or "cut" refuses it as unfit.
    use we_contracts::items::ItemAt;
    use we_contracts::scales::{ItemKind, PlaceSlot, Role};
    let (mut e, c, who, _, _, knife) = bread_and_knife(71);
    let me = ActorId::Person(who);
    let here = e.st.whereabouts.bound_for(me).unwrap();
    let floor = ItemAt::Place {
        slot: PlaceSlot::Place,
        holder: here,
        pos: None,
    };
    let loaf = put(&mut e, ItemKind::Food, "bread", 0.8, floor, None);
    let h = e.sessions.get_mut(&c).unwrap().handle(HKey::Item(loaf));
    let cut = frame(
        "cut",
        &[
            (
                Role::Patient,
                EntityRef::Thing(we_contracts::control::Handle(h)),
            ),
            (Role::Instrument, knife),
        ],
    );
    let r = e.act_through(c, who, &cut);
    assert!(r.done, "cut the bread on the ground: gaps {:?}", e.st.gaps);
    // The next act on the loaf, and the re-check of a long act that names it, find it cut.
    let id = TargetRef::Item(loaf);
    assert_eq!(e.st.entity_states.get(&id).map(|k| k.as_str()), Some("cut"));
    let acts = Arc::clone(&e.acts);
    let roles = [(Role::Patient, RoleFill::Entity(id.clone()))]
        .into_iter()
        .collect();
    let facts = e.process_facts(&acts.catalog, me, &roles, None).unwrap();
    assert_eq!(
        facts.entities[&id].state.as_ref().map(|k| k.as_str()),
        Some("cut")
    );
    let cool = frame(
        "cool",
        &[(
            Role::Patient,
            EntityRef::Thing(we_contracts::control::Handle(h)),
        )],
    );
    assert!(
        e.act_through(c, who, &cool).done,
        "cool: gaps {:?}",
        e.st.gaps
    );
    assert_eq!(last_from(&e, &id).as_deref(), Some("cut"));
}

/// The state the last logged act found on an entity it changed.
pub(super) fn last_from(e: &Engine<we_core::record::MemStore>, id: &TargetRef) -> Option<String> {
    e.st.acts
        .log
        .last()
        .unwrap()
        .effects
        .iter()
        .find_map(|x| match x {
            we_acts::ActEffect::StateChange { entity, from, .. } if entity == id => {
                Some(from.clone())
            }
            _ => None,
        })
        .expect("the act changed the entity")
        .map(|k| k.as_str().to_string())
}
