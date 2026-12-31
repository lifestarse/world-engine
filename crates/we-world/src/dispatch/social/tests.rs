//! Tests of how social acts are staged with partners and audience, and how their moods, facts, flags and traces are applied.

use super::*;
use crate::config::EngineConfig;
use crate::control::ControlMode;
use std::sync::Arc;
use we_acts_social::common::Outcome;
use we_acts_social::common::{TieAxis, Trace};
use we_acts_social::paf::PReason;
use we_contracts::control::Frame;
use we_contracts::genesis::GenesisSpec;
use we_contracts::scales::FrameSource;
use we_contracts::world::SpeciesProfile;
use we_core::id::WorldSeed;
use we_core::record::MemStore;
use we_core::scale::Degree;
use we_mind::mind::mood::{appraise, Emotion, MemoryEvent, StressAnchor};

fn bare(seed: u64) -> Engine<MemStore> {
    let mut spec: GenesisSpec = serde_json::from_str("{}").unwrap();
    spec.persons = 3;
    let mut e = Engine::genesis(
        WorldSeed(seed),
        &spec,
        EngineConfig::bare(),
        MemStore::new(),
    )
    .unwrap();
    crate::dispatch::tests::tell_laws(&mut e);
    e
}

fn cls(s: &str) -> ClassId {
    ClassId::new(s).unwrap()
}

fn ent(p: PersonId) -> Ent {
    Ent::Actor(ActorId::Person(p))
}

fn mood(who: PersonId, axis: MoodAxis, delta: i32) -> SocEffect {
    SocEffect::Mood {
        who: ent(who),
        axis,
        delta,
    }
}

fn two(e: &Engine<MemStore>) -> (PersonId, PersonId) {
    let v: Vec<PersonId> = e.st.people.keys().take(2).collect();
    (v[0], v[1])
}

/// The memories of a person of one kind.
fn memories(e: &Engine<MemStore>, who: PersonId, kind: &str) -> Vec<MemoryEvent> {
    e.st.people
        .get(who)
        .unwrap()
        .mind
        .events
        .iter()
        .filter(|m| m.kind.as_str() == kind)
        .cloned()
        .collect()
}

fn gaps(e: &Engine<MemStore>) -> Vec<String> {
    e.st.gaps
        .seen()
        .filter(|(c, _)| c.as_str() == "world.acts.social")
        .map(|(_, s)| s.unwrap_or("").to_string())
        .collect()
}

fn frame_of(class: &ClassId, roles: &[(Role, PersonId)]) -> ActFrame {
    ActFrame {
        cls: class.clone(),
        lemma: None,
        roles: roles
            .iter()
            .map(|(r, p)| (*r, RoleFill::Entity(ent(*p))))
            .collect(),
        unbound: Vec::new(),
        source: we_contracts::scales::FrameSource::Free,
    }
}

/// The outcome of an act as `settle_social` hands it on.
fn held(
    family: &str,
    cls: &ClassId,
    actor: PersonId,
    target: Option<PersonId>,
    outcome: Outcome,
) -> HeldSocial {
    HeldSocial {
        family: family.into(),
        cls: cls.clone(),
        actor: ActorId::Person(actor),
        target,
        outcome,
        ask: None,
        due_min: None,
    }
}

/// s07 3.3: one memory per person and act, kind = the act, who = the other party, weight
/// from the summed deltas of all axes (1 + 120 / 40).
#[test]
fn the_moods_of_one_act_are_one_memory() {
    let mut e = bare(90);
    let (a, b) = two(&e);
    let c = cls("talk_society.insult");
    let o = Outcome {
        effects: vec![
            mood(a, MoodAxis::Pleasure, -60),
            mood(b, MoodAxis::Arousal, 40),
            SocEffect::Tie {
                who: ent(b),
                toward: ActorId::Person(a),
                axis: TieAxis::Grudge,
                delta: 2,
            },
            mood(a, MoodAxis::Stress, 60),
        ],
        ..Outcome::default()
    };
    let now = e.st.now;
    e.settle_outcome(&held(TALK, &c, a, Some(b), o), now);
    let got = |who: PersonId| {
        memories(&e, who, c.as_str())
            .into_iter()
            .map(|m| (m.who, m.weight))
            .collect::<Vec<_>>()
    };
    assert_eq!(got(a), [(Some(b), 4)], "gaps {:?}", e.st.gaps);
    assert_eq!(got(b), [(Some(a), 2)], "gaps {:?}", e.st.gaps);
    assert!(memories(&e, a, "effect").is_empty());
    assert!(
        e.st.ties
            .get(b, a)
            .is_some_and(|t| t.sparse.values().any(|(v, _)| *v > 0)),
        "no grudge"
    );
    assert!(gaps(&e).is_empty(), "{:?}", e.st.gaps);
}

/// The rows are lowered by the family's own lowering, with its limits; a tie to oneself is a gap.
#[test]
fn rows_are_lowered_by_the_family() {
    let p = PersonId(1);
    let row = mood(p, MoodAxis::Pleasure, 5000);
    assert_eq!(lower_soc(&row), lower_one(&row));
    assert_eq!(
        lower_soc(&row),
        Some(vec![Effect::Mood {
            who: p,
            axis: MoodAxis::Pleasure,
            delta: 1000
        }])
    );
    let tie = SocEffect::Tie {
        who: ent(p),
        toward: ActorId::Person(p),
        axis: TieAxis::Trust,
        delta: 1,
    };
    assert_eq!(lower_soc(&tie), None);
    let item = we_core::id::ItemId(7);
    let given_up = SocEffect::Owner {
        item: Ent::Item(item),
        to: None,
    };
    assert_eq!(
        lower_soc(&given_up),
        Some(vec![Effect::ItemOwner { item, to: None }])
    );
}

/// What a social act makes of a food is the matter of that food, to the grain, as on the paths of the other acts.
#[test]
fn food_used_up_by_a_social_act_goes_over_into_what_it_makes() {
    use we_contracts::effect::ThingSpec;
    use we_contracts::items::ItemAt;
    use we_contracts::keys::SpecKey;
    use we_contracts::scales::{ItemKind, ItemSize, ItemState, PersonSlot};
    let mut e = bare(103);
    let (a, _) = two(&e);
    let by = ActorId::Person(a);
    let hand = ItemAt::Person {
        slot: PersonSlot::Hand,
        holder: by,
    };
    let bread = e.st.items.create(
        &mut e.st.ids,
        ItemKind::Food,
        SpecKey::new("bread").unwrap(),
        0.5,
        ItemSize::Small,
        hand,
        Some(by),
    );
    crate::dispatch::tests::with_matter(&mut e, bread);
    let was = e.st.items.get(bread).unwrap().lump.clone().unwrap();
    let spec = ThingSpec {
        spec: SpecKey::new("mixture").unwrap(),
        kind: ItemKind::Food,
        mass_kg: 0.5,
        from: vec![bread],
        state: ItemState::Whole,
    };
    let (at, now) = (e.st.whereabouts.bound_for(by).unwrap(), e.st.now);
    e.apply_soc_effects(
        &cls("play_art_faith.offering"),
        &[Effect::ItemMade { spec, by, at }],
        None,
        now,
    );
    assert!(e.st.items.get(bread).is_none(), "used up: {:?}", e.st.gaps);
    let made = e.st.items.iter().find(|it| it.spec.as_str() == "mixture");
    let made = made.unwrap().lump.as_ref().unwrap();
    assert_eq!(made.stuff, was.stuff);
}

/// Hiding is a flag of the item record, set and cleared, and no open state of the thing; how well
/// it is hidden has no field there.
#[test]
fn a_hidden_thing_is_hidden_on_its_record() {
    use we_acts_social::common::{vals, Val, Vals};
    let mut e = bare(99);
    let (a, _) = two(&e);
    let me = ActorId::Person(a);
    let hand = we_contracts::items::ItemAt::Person {
        slot: we_contracts::scales::PersonSlot::Hand,
        holder: me,
    };
    let ring = we_contracts::keys::SpecKey::new("ring").unwrap();
    let item = e.st.items.create(
        &mut e.st.ids,
        we_contracts::scales::ItemKind::Misc,
        ring,
        0.01,
        we_contracts::scales::ItemSize::Tiny,
        hand,
        Some(me),
    );
    let c = cls("things_exchange.hide");
    let row = |on: bool, vals: Vals| SocEffect::State {
        who: Ent::Item(item),
        key: "hidden".into(),
        on,
        vals,
    };
    let now = e.st.now;
    for on in [true, false] {
        e.apply_soc(&c, &[row(on, Vals::new())], None, now);
        assert_eq!(
            e.st.items.get(item).map(|it| it.hidden),
            Some(on),
            "gaps {:?}",
            e.st.gaps
        );
    }
    assert!(gaps(&e).is_empty(), "{:?}", e.st.gaps);
    assert_eq!(e.st.entity_states.get(&Ent::Item(item)), None);
    e.apply_soc(
        &c,
        &[row(true, vals(vec![("quality", Val::Int(2))]))],
        None,
        now,
    );
    assert_eq!(gaps(&e), ["things_exchange.hide:state"]);
}

/// A fact with fields is stored with them, a heard one with who told it.
#[test]
fn facts_of_a_social_act_reach_the_knowledge_store() {
    use we_acts_social::common::{vals, Val, Vals};
    use we_contracts::keys::FactId;
    use we_contracts::scales::MemorySource;
    use we_perception::knowledge::Provenance;
    let mut e = bare(100);
    let (a, b) = two(&e);
    let (me, teller) = (ActorId::Person(a), ActorId::Person(b));
    let said = format!("said.{teller}.oath");
    let now = e.st.now;
    let known = |key: &str, vals: Vals| SocEffect::Known {
        who: me,
        key: key.into(),
        vals,
    };
    e.apply_soc(
        &cls("talk_society.swear"),
        &[
            known(&said, Vals::new()),
            known("mark:t2", vals(vec![("kind", Val::Text("notch".into()))])),
        ],
        None,
        now,
    );
    assert!(
        !e.st
            .gaps
            .seen()
            .any(|(c, _)| c.as_str().starts_with("world.acts.social")
                || c.as_str() == "sim.effects.learn"),
        "{:?}",
        e.st.gaps
    );
    let belief = |key: &str| {
        e.st.knowledge
            .belief(me, &FactId::new(key).unwrap(), now)
            .expect("learned")
    };
    let heard = belief(&said);
    assert_eq!(heard.source, MemorySource::Heard);
    assert!(
        matches!(&heard.record.from, Provenance::One(t) if t.actor == Some(teller)),
        "{:?}",
        heard.record.from
    );
    let fields =
        we_perception::knowledge::Value::from_json(&serde_json::json!({ "kind": "notch" }))
            .unwrap();
    assert_eq!(belief("mark:t2").value, fields);
}

/// Several flags of one actor hold at once, and no store keeps them: each is a gap, and none ends
/// up as his one open state.
#[test]
fn flags_of_an_actor_are_gaps() {
    let mut e = bare(101);
    let (a, _) = two(&e);
    let flag = |key: &str| SocEffect::State {
        who: ent(a),
        key: key.into(),
        on: true,
        vals: Default::default(),
    };
    let now = e.st.now;
    let c = cls("motion.ford");
    let rows = [flag("in_water"), flag("swept")];
    assert!(rows
        .iter()
        .all(|r| !in_pipeline(r) && lower_soc(r).is_none()));
    e.apply_soc(&c, &rows, None, now);
    assert!(
        gaps(&e).iter().all(|g| g == "motion.ford:state") && !gaps(&e).is_empty(),
        "{:?}",
        e.st.gaps
    );
    assert_eq!(e.st.entity_states.get(&ent(a)), None);
}

/// spec-mind-perc:F1 in a real run: an act whose table says it relieves stress does so, and
/// its mood rows (stress and arousal) are one memory of the act.
#[test]
fn a_play_art_faith_act_relieves_stress() {
    let mut e = bare(91);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let now = e.st.now.minute().0;
    e.st.people.get_mut(who).unwrap().mind.stress = StressAnchor { m: now, v: 200 };
    let k = "play_art_faith.relax_muse";
    let r = e.act_through(
        c,
        who,
        &Frame {
            class: cls(k),
            roles: Default::default(),
            amount: None,
            topic: None,
            due_days: None,
        },
    );
    assert!(r.done, "{r:?} gaps {:?}", e.st.gaps);
    assert_eq!(
        e.st.people.get(who).unwrap().mind.stress.v,
        200 - STEP_STRESS as i16,
        "gaps {:?}",
        e.st.gaps
    );
    assert_eq!(memories(&e, who, k).len(), 1);
    assert!(gaps(&e).is_empty(), "{:?}", e.st.gaps);
}

/// What is asked of the stage for an act that names no amount, outside a scene.
fn ask(person: PersonId, terms: &ActTerms) -> StageAsk<'_> {
    StageAsk {
        person,
        family: None,
        amount: None,
        step_s: None,
        terms,
        stage: true,
        around: None,
    }
}

/// A world billions of years old counts more milliseconds than an i64 holds; its acts of play, art and
/// faith are staged all the same.
#[test]
fn an_old_world_stages_its_play_art_and_faith() {
    let mut e = bare(91);
    let (who, _) = two(&e);
    let acts = Arc::clone(&e.acts);
    let facts = e.act_facts(who, &acts.catalog);
    e.st.now = Instant::at_minute(7_250_000_000_000_000);
    for class in ["pray", "sing", "relax_muse"] {
        let staged = e.social_typed(
            PAF,
            class,
            &ask(who, &ActTerms::default()),
            &frame_of(&cls(&format!("{PAF}.{class}")), &[]),
            &facts,
        );
        assert!(
            matches!(staged, Ok(SocStaged::Paf { .. })),
            "{class}: {:?}",
            staged.err()
        );
    }
}

/// The steps are the weakest appraisals of s07 3.3, and every mood row of the family table has
/// one, except the omen of a divination, which is no mood axis.
#[test]
fn symbolic_mood_steps_follow_the_appraisal_table() {
    let e = bare(92);
    let joy = appraise(Emotion::Joy, 1, &e.or.mind.mood).unwrap();
    let distress = appraise(Emotion::Distress, 1, &e.or.mind.mood).unwrap();
    assert_eq!(
        (i32::from(joy.dp), i32::from(joy.da)),
        (STEP_PLEASURE, STEP_AROUSAL)
    );
    assert_eq!(
        (i32::from(distress.dp), i32::from(distress.stress)),
        (-STEP_PLEASURE, STEP_STRESS)
    );
    for (key, delta, want) in [
        ("p", "improve", (MoodAxis::Pleasure, 20)),
        ("p", "improve_much", (MoodAxis::Pleasure, 40)),
        ("p", "worsen", (MoodAxis::Pleasure, -20)),
        ("a", "up", (MoodAxis::Arousal, 10)),
        ("a", "down", (MoodAxis::Arousal, -10)),
        ("stress", "raise", (MoodAxis::Stress, 10)),
        ("stress", "relieve", (MoodAxis::Stress, -10)),
        ("stress", "relieve_much", (MoodAxis::Stress, -20)),
    ] {
        assert_eq!(fx_mood(key, delta), Some(want), "{key} {delta}");
    }
    for (key, delta) in [
        ("p", "improve_if_welcome"),
        ("stress", "calm"),
        ("stress", "calm_if_welcome"),
        ("a", "worsen"),
    ] {
        assert_eq!(fx_mood(key, delta), None, "{key} {delta}: no decided size");
    }
    let rows: Vec<_> = paf::catalogue()
        .iter()
        .flat_map(|c| c.fx.values().flatten())
        .filter(|r| r.what == FxWhat::Mood)
        .collect();
    assert!(!rows.is_empty());
    for r in rows {
        assert_eq!(
            fx_mood(&r.key, &r.delta).is_none(),
            r.key == "omen",
            "{r:?}"
        );
    }
}

/// The actor of a staged act has the open state acts left on him, as anybody a role names has.
#[test]
fn a_staged_actor_carries_his_open_state() {
    let mut e = bare(96);
    let (who, _) = two(&e);
    let me = ent(who);
    let wet = we_contracts::keys::StateKey::new("wet").unwrap();
    e.st.entity_states.insert(me.clone(), wet.clone());
    let acts = std::sync::Arc::clone(&e.acts);
    let idx = acts
        .registry
        .social
        .iter()
        .position(|f| f.id().as_str() == PAF)
        .unwrap();
    let c = cls("play_art_faith.relax_muse");
    let mut facts = e.act_facts(who, &acts.catalog);
    let mut gaps = Gaps::new();
    let staged = e.stage_social(
        &acts.registry,
        idx,
        &ask(who, &ActTerms::default()),
        &frame_of(&c, &[]),
        &mut facts,
        &mut gaps,
    );
    assert!(matches!(staged, Staged::Social { .. }), "{:?}", e.st.gaps);
    let myself = &facts.entities[&me];
    assert_eq!(
        (myself.kind, myself.state.as_ref()),
        (EntityKind::Myself, Some(&wet))
    );
    assert!(
        myself.props.iter().any(|p| p.as_str() == "wet"),
        "{:?}",
        myself.props
    );
    assert!(acts.registry.social[idx]
        .unstage(ActorId::Person(who), &c)
        .is_some());
}

/// A trace the outcome hook could not lay is reported, a valid one is not.
#[test]
fn a_trace_without_a_valid_key_is_a_gap() {
    let mut e = bare(93);
    let (a, _) = two(&e);
    let trace = |kind: &str| Trace {
        place: None,
        kind: kind.into(),
        on: None,
        by: ActorId::Person(a),
        fade_min: 10.0,
        strength: 1.0,
        meaning: None,
    };
    let o = Outcome {
        traces: vec![trace("trampled"), trace("Bad Key")],
        ..Outcome::default()
    };
    let now = e.st.now;
    e.settle_outcome(&held(PAF, &cls("play_art_faith.dance"), a, None, o), now);
    assert_eq!(gaps(&e), ["play_art_faith.dance:trace:Bad Key"]);
}

/// The outcome of a long act is held until its end: broken off it moves nobody, done it is one memory.
#[test]
fn a_going_act_moves_no_mood_yet() {
    let mut e = bare(94);
    let (a, _) = two(&e);
    let c = cls("play_art_faith.dance");
    let o = Outcome {
        effects: vec![mood(a, MoodAxis::Pleasure, 100)],
        ..Outcome::default()
    };
    let mind0 = e.st.people.get(a).unwrap().mind.clone();
    let (id, now) = (we_core::id::ProcessId(1), e.st.now);
    let ended = |state: we_acts::ProcState| we_acts::system::ProcessReport {
        id,
        actor: ActorId::Person(a),
        state,
        refused: None,
        feel: we_contracts::scales::Feel::Done,
        effects: vec![],
        contract: vec![],
        events: vec![],
        noticed: vec![],
    };
    for (state, times) in [
        (we_acts::ProcState::Stopped, 0),
        (we_acts::ProcState::Done, 1),
    ] {
        e.acts_ext
            .held_social
            .insert(id, held(PAF, &c, a, None, o.clone()));
        e.settle_long_act(
            &ended(we_acts::ProcState::Going),
            None,
            now,
            now,
            "t.contract",
        );
        assert_eq!(e.st.people.get(a).unwrap().mind, mind0, "still at it");
        e.settle_long_act(&ended(state), None, now, now, "t.contract");
        assert!(e.acts_ext.held_social.is_empty(), "{state:?}");
        assert_eq!(
            memories(&e, a, c.as_str()).len(),
            times,
            "{state:?}: {:?}",
            e.st.gaps
        );
        assert_eq!(
            e.st.people.get(a).unwrap().mind == mind0,
            times == 0,
            "{state:?}"
        );
    }
    assert!(gaps(&e).is_empty(), "{:?}", e.st.gaps);
}

/// Three people of the world at one place, in id order.
fn three_together(e: &mut Engine<MemStore>) -> [PersonId; 3] {
    let v: Vec<PersonId> = e.st.people.keys().take(3).collect();
    let here = e.st.whereabouts.bound_for(ActorId::Person(v[0])).unwrap();
    for p in [v[1], v[2]] {
        assert!(crate::engine::put(&mut e.st, ActorId::Person(p), here));
    }
    [v[0], v[1], v[2]]
}

fn put_to_sleep(e: &mut Engine<MemStore>, p: PersonId) {
    let ctx = e.st.step_ctx(p, e.st.now);
    e.st.people
        .get_mut(p)
        .unwrap()
        .body
        .as_mut()
        .unwrap()
        .fall_asleep(Some(60.0), None, &ctx, &mut Vec::new());
}

fn set_stress(e: &mut Engine<MemStore>, p: PersonId, v: i16) {
    let m = e.st.now.minute().0;
    e.st.people.get_mut(p).unwrap().mind.stress = StressAnchor { m, v };
}

fn stress(e: &Engine<MemStore>, p: PersonId) -> i16 {
    e.st.people.get(p).unwrap().mind.stress.v
}

/// The staging of a play/art/faith act of `who`, who sees everybody its frame names.
fn paf_staged(
    e: &mut Engine<MemStore>,
    who: PersonId,
    class: &str,
    roles: &[(Role, PersonId)],
) -> (SocStaged, ActFrame) {
    let acts = std::sync::Arc::clone(&e.acts);
    let af = frame_of(&cls(&format!("{PAF}.{class}")), roles);
    let mut facts = e.act_facts(who, &acts.catalog);
    for (_, p) in roles {
        let seen = crate::dispatch::role_entity(
            &acts.catalog,
            ActorId::Person(who),
            EntityKind::Person,
            &ent(*p),
            None,
            None,
        );
        facts.entities.insert(ent(*p), seen);
    }
    (
        e.social_typed(PAF, class, &ask(who, &ActTerms::default()), &af, &facts)
            .unwrap(),
        af,
    )
}

fn partners_and_audience(s: &SocStaged) -> (Option<Vec<ActorId>>, Option<Vec<ActorId>>) {
    let SocStaged::Paf { x, .. } = s else {
        panic!("{s:?}")
    };
    (x.partners.clone(), x.audience.clone())
}

/// Who is around only watches an act that names nobody; an act that needs a partner is done
/// with him. The dead and the sleepers do neither.
#[test]
fn partners_audience_and_the_other_party() {
    let mut e = bare(95);
    let [who, b, dead] = three_together(&mut e);
    e.st.people.get_mut(dead).unwrap().core.alive = false;
    let only_b = Some(vec![ActorId::Person(b)]);

    let (s, af) = paf_staged(&mut e, who, "lead_rite", &[]);
    assert_eq!(partners_and_audience(&s), (None, only_b.clone()));
    assert_eq!(other_party(&s, &af), None);
    let (s, af) = paf_staged(&mut e, who, "contest", &[]);
    assert_eq!(partners_and_audience(&s), (only_b.clone(), only_b.clone()));
    assert_eq!(other_party(&s, &af), Some(b));

    // A dead man who is named is no opponent, and nobody around takes his place.
    for class in ["contest", "dice", "archery_contest"] {
        let (s, af) = paf_staged(&mut e, who, class, &[(Role::Recipient, dead)]);
        assert_eq!(
            partners_and_audience(&s),
            (Some(vec![]), only_b.clone()),
            "{class}"
        );
        assert_eq!(other_party(&s, &af), None, "{class}");
        if class != "archery_contest" {
            // Shooting at a mark can be done alone; these two cannot.
            assert!(
                s.refusal()
                    .is_some_and(|r| r.key == paf::PReason::Partner.key()),
                "{class}: {:?}",
                s.refusal()
            );
        }
    }

    put_to_sleep(&mut e, b);
    let (s, af) = paf_staged(&mut e, who, "contest", &[]);
    assert_eq!(partners_and_audience(&s), (Some(vec![]), Some(vec![])));
    assert_eq!(other_party(&s, &af), None);
    assert!(
        s.refusal()
            .is_some_and(|r| r.key == paf::PReason::Partner.key()),
        "nobody to compete with"
    );

    // An act with no contest: the person it is done to, never the actor.
    let (muse, _) = paf_staged(&mut e, who, "relax_muse", &[]);
    let c = cls("play_art_faith.relax_muse");
    assert_eq!(
        other_party(
            &muse,
            &frame_of(&c, &[(Role::Patient, who), (Role::Recipient, b)])
        ),
        Some(b)
    );
    assert_eq!(other_party(&muse, &frame_of(&c, &[])), None);
}

/// What an exchange found around somebody serves for all acts of one look: his own body and eyes are read anew for each, and
/// another place is looked at anew.
#[test]
fn the_facts_of_an_exchange_are_the_same_when_what_is_around_is_known() {
    let mut e = bare(96);
    let [who, _, _] = three_together(&mut e);
    let acts = Arc::clone(&e.acts);
    let facts = e.act_facts(who, &acts.catalog);
    let around = Around::new();
    let mut asleep = facts.clone();
    (asleep.body.asleep, asleep.place.lux) = (true, Some(0.5));
    let mut away = facts.clone();
    away.place.id = None;
    let found = [&facts, &asleep, &away, &facts].map(|f| {
        let known = e.things_facts(who, f, Some(&around)).unwrap();
        assert_eq!(known, e.things_facts(who, f, None).unwrap());
        known
    });
    assert_eq!(found[0].present.len(), 2);
    assert!(!found[1].awake && found[0] != found[1] && found[0] != found[2]);
}

/// s11 3.3: who names an opponent who is not there does not compete with somebody else, nor alone.
/// The act is not staged, the reason is reported, and the act is refused because the opponent is not
/// seen, whether anybody else attends or not.
#[test]
fn a_vanished_opponent_is_not_replaced_by_who_is_around() {
    let mut e = bare(95);
    let [who, b, third] = three_together(&mut e);
    let acts = std::sync::Arc::clone(&e.acts);
    let mut af = frame_of(&cls("play_art_faith.contest"), &[]);
    let mut facts = e.act_facts(who, &acts.catalog);
    let s = e
        .social_typed(PAF, "contest", &ask(who, &ActTerms::default()), &af, &facts)
        .unwrap();
    assert!(
        partners_and_audience(&s)
            .0
            .is_some_and(|v| v.contains(&ActorId::Person(b))),
        "{s:?}"
    );

    af.unbound = vec![we_contracts::acts::Unbound::role(Role::Recipient, "ghost")];
    let idx = acts
        .registry
        .social
        .iter()
        .position(|f| f.id().as_str() == PAF)
        .unwrap();
    let mut gaps = Gaps::new();
    let staged = e.stage_social(
        &acts.registry,
        idx,
        &ask(who, &ActTerms::default()),
        &af,
        &mut facts,
        &mut gaps,
    );
    assert!(matches!(staged, Staged::No));
    let why: Vec<&str> = gaps
        .iter()
        .filter(|g| g.code.as_str() == "world.acts.typed")
        .filter_map(|g| g.subject.as_deref())
        .collect();
    assert!(why.len() == 1 && why[0].contains("recipient"), "{why:?}");
    // The class-table path still knows who acts.
    assert_eq!(facts.myself(), Some(ActorId::Person(who)));

    // No step of a contest reads the recipient: the refusal is the family's.
    let c = e.attach(who, ControlMode::External).unwrap();
    let gone = we_contracts::control::Handle(u32::MAX);
    assert_eq!(e.sessions.get(&c).unwrap().resolve(gone.0), None);
    let roles = [(
        Role::Recipient,
        we_contracts::control::EntityRef::Stranger(gone),
    )]
    .into_iter()
    .collect();
    let frame = Frame {
        class: af.cls.clone(),
        roles,
        amount: None,
        topic: None,
        due_days: None,
    };
    for alone in [false, true] {
        if alone {
            for p in [b, third] {
                put_to_sleep(&mut e, p);
            }
        }
        let r = e.act_through(c, who, &frame);
        let last = e.st.acts.log.last().unwrap();
        let refused = last.refusal.as_ref().map(|r| (r.reason, r.role));
        let want = Some((
            we_contracts::scales::RefuseReason::ThingNotSeen,
            Some(Role::Recipient),
        ));
        assert_eq!(refused, want, "alone {alone}: {last:?}");
        assert!(!r.done && !r.going, "alone {alone}: {r:?}");
    }
}

/// s11 8.4: the hands that hold the thing of the act are usable for it. A drum that fills both hands
/// is played by the one who holds it; for another act his hands are full.
#[test]
fn an_instrument_held_in_both_hands_is_played() {
    use we_contracts::items::ItemAt;
    use we_contracts::keys::SpecKey;
    use we_contracts::scales::{ItemKind, ItemSize, PersonSlot};
    let mut e = bare(104);
    let (who, _) = two(&e);
    let me = ActorId::Person(who);
    let carried: Vec<_> = e.st.items.on(me).iter().map(|it| it.id).collect();
    for id in carried {
        e.st.items.get_mut(id).unwrap().at = ItemAt::Person {
            slot: PersonSlot::Bag,
            holder: me,
        };
    }
    let hand = ItemAt::Person {
        slot: PersonSlot::Hand,
        holder: me,
    };
    let drum = e.st.items.create(
        &mut e.st.ids,
        ItemKind::Misc,
        SpecKey::new("drum").unwrap(),
        2.0,
        ItemSize::Small,
        hand,
        Some(me),
    );
    e.st.items.get_mut(drum).unwrap().grips = 2;
    let acts = std::sync::Arc::clone(&e.acts);
    let facts = e.act_facts(who, &acts.catalog);
    let mut af = frame_of(&cls("play_art_faith.play_instrument"), &[]);
    let refusal = |af: &ActFrame| {
        e.social_typed(
            PAF,
            "play_instrument",
            &ask(who, &ActTerms::default()),
            af,
            &facts,
        )
        .unwrap()
        .refusal()
        .map(|r| r.key)
    };
    assert_eq!(refusal(&af).as_deref(), Some(paf::PReason::Hands1.key()));
    af.roles
        .insert(Role::Instrument, RoleFill::Entity(Ent::Item(drum)));
    assert_eq!(refusal(&af), None);
}

/// The challenged person is the opponent, not the first one at the place, awake or asleep;
/// the partner rows of the act are his alone.
#[test]
fn the_named_person_is_the_opponent() {
    let mut e = bare(97);
    let [first, named, who] = three_together(&mut e);
    for asleep in [false, true] {
        if asleep {
            put_to_sleep(&mut e, first);
        }
        for role in [Role::Recipient, Role::Patient] {
            let (s, af) = paf_staged(&mut e, who, "contest", &[(role, named)]);
            assert_eq!(
                partners_and_audience(&s).0,
                Some(vec![ActorId::Person(named)]),
                "{role:?}"
            );
            assert_eq!(other_party(&s, &af), Some(named), "{role:?}");
            let run = s.run_at(Degree::Great);
            let o = run.outcome.unwrap();
            let tied: Vec<&Ent> = o
                .effects
                .iter()
                .filter_map(|x| match x {
                    SocEffect::Fx { who, what, .. } if what == FxWhat::Tie.key() => Some(who),
                    _ => None,
                })
                .collect();
            assert_eq!(tied, [&ent(named)], "{role:?} refusal {:?}", run.refusal);
        }
    }
    // Nobody named: somebody who is awake, though the sleeper comes first.
    let (s, af) = paf_staged(&mut e, who, "contest", &[]);
    assert_eq!(other_party(&s, &af), Some(named));
}

/// The dead are no partners (DECISIONS.md 27): an act that needs one is refused when the frame
/// names a dead person, as recipient or as patient, though somebody awake is around. Nobody is
/// its opponent, no stake changes hands and no tie moves.
#[test]
fn a_dead_person_is_no_partner() {
    let mut e = bare(95);
    let [who, dead, _awake] = three_together(&mut e);
    e.st.people.get_mut(dead).unwrap().core.alive = false;
    for class in ["contest", "dice", "race", "board"] {
        for role in [Role::Recipient, Role::Patient] {
            let (s, af) = paf_staged(&mut e, who, class, &[(role, dead)]);
            assert_eq!(
                partners_and_audience(&s).0,
                Some(vec![]),
                "{class} {role:?}"
            );
            assert_eq!(
                s.refusal().map(|r| r.key).as_deref(),
                Some(paf::PReason::Partner.key()),
                "{class} {role:?}"
            );
            assert_eq!(other_party(&s, &af), None, "{class} {role:?}");
            let run = s.run_at(Degree::Great);
            let rows = run.outcome.map(|o| o.effects).unwrap_or_default();
            assert!(
                rows.iter().all(|r| matches!(r, SocEffect::Time { .. })),
                "{class} {role:?}: {rows:?}"
            );
        }
    }
    // A living person named beside the dead one is the partner, whichever role he has.
    let mut e = bare(95);
    let [who, dead, living] = three_together(&mut e);
    e.st.people.get_mut(dead).unwrap().core.alive = false;
    for roles in [
        [(Role::Recipient, dead), (Role::Patient, living)],
        [(Role::Recipient, living), (Role::Patient, dead)],
    ] {
        let (s, af) = paf_staged(&mut e, who, "contest", &roles);
        assert_eq!(s.refusal(), None, "{roles:?}");
        assert_eq!(other_party(&s, &af), Some(living), "{roles:?}");
        let o = s.run_at(Degree::Great).outcome.unwrap();
        assert!(
            !o.effects
                .iter()
                .any(|x| matches!(x, SocEffect::Fx { who, .. } if *who == ent(dead))),
            "{roles:?}: {:?}",
            o.effects
        );
    }
}

/// The audience rows of a full rite reach who watches it, one memory each, and no sleeper.
#[test]
fn a_full_rite_relieves_its_audience() {
    let mut e = bare(98);
    let [who, watcher, sleeper] = three_together(&mut e);
    put_to_sleep(&mut e, sleeper);
    for p in [who, watcher, sleeper] {
        set_stress(&mut e, p, 200);
    }
    let (s, af) = paf_staged(&mut e, who, "lead_rite", &[]);
    let run = s.run_at(Degree::Great);
    let o = run.outcome.unwrap();
    let now = e.st.now;
    e.settle_outcome(&held(PAF, &af.cls, who, None, o), now);
    assert_eq!(
        stress(&e, watcher),
        200 - STEP_STRESS as i16,
        "refusal {:?} gaps {:?}",
        run.refusal,
        e.st.gaps
    );
    let seen: Vec<_> = memories(&e, watcher, af.cls.as_str())
        .into_iter()
        .map(|m| m.who)
        .collect();
    assert_eq!(seen, [Some(who)]);
    for p in [who, sleeper] {
        assert_eq!(stress(&e, p), 200);
        assert!(memories(&e, p, af.cls.as_str()).is_empty());
    }
}

/// A dispatched act done to or for somebody is remembered with him.
#[test]
fn a_dispatched_act_is_remembered_with_the_other_party() {
    use we_contracts::control::{EntityRef, Handle};
    let k = "play_art_faith.relax_muse";
    for role in [Role::Recipient, Role::Patient] {
        let mut e = bare(91);
        let who = e.info().head.unwrap();
        let other = e.st.people.keys().find(|p| *p != who).unwrap();
        let here = e.st.whereabouts.bound_for(ActorId::Person(who)).unwrap();
        assert!(crate::engine::put(&mut e.st, ActorId::Person(other), here));
        let c = e.attach(who, ControlMode::External).unwrap();
        set_stress(&mut e, who, 200);
        let h = e
            .sessions
            .get_mut(&c)
            .unwrap()
            .handle(crate::control::HKey::Actor(ActorId::Person(other)));
        let frame = Frame {
            class: cls(k),
            roles: [(role, EntityRef::Stranger(Handle(h)))]
                .into_iter()
                .collect(),
            amount: None,
            topic: None,
            due_days: None,
        };
        let r = e.act_through(c, who, &frame);
        let with: Vec<_> = memories(&e, who, k).into_iter().map(|m| m.who).collect();
        assert_eq!(with, [Some(other)], "{role:?} {r:?} gaps {:?}", e.st.gaps);
    }
}

/// The same act dispatched in a scene with a step shorter than its work is going: it has
/// relieved nothing yet, and what it will do is held.
#[test]
fn a_dispatched_long_act_moves_no_mood_at_its_start() {
    use we_contracts::scales::{CastTier, SceneKind};
    use we_contracts::scene::{CastRole, SceneSpec};
    let mut e = bare(91);
    let who = e.info().head.unwrap();
    let other = e.st.people.keys().find(|p| *p != who).unwrap();
    let place = e.st.whereabouts.bound_for(ActorId::Person(who)).unwrap();
    assert!(crate::engine::put(&mut e.st, ActorId::Person(other), place));
    let c = e.attach(who, ControlMode::External).unwrap();
    let role = |p: PersonId| CastRole {
        actor: ActorId::Person(p),
        tier: CastTier::Lead,
        side: None,
        group: None,
        at_m: None,
        face_deg: None,
    };
    let spec = SceneSpec {
        key: we_contracts::keys::SceneKey::new("t.long_muse").unwrap(),
        kind: SceneKind::Daily,
        place,
        start: e.st.now,
        step: we_core::time::Span::seconds(20),
        cast: vec![role(who), role(other)],
        ends: vec![],
        max_moments: 20,
        beats: vec![],
    };
    let id = e.open_scene(spec).unwrap();
    let run = e.scenes.remove(&id).unwrap();
    set_stress(&mut e, who, 200);
    let k = "play_art_faith.relax_muse";
    let r = e.dispatch_free_in(
        c,
        who,
        &Frame {
            class: cls(k),
            roles: Default::default(),
            amount: None,
            topic: None,
            due_days: None,
        },
        Some(&run),
        None,
    );
    assert!(r.going, "{r:?} gaps {:?}", e.st.gaps);
    assert_eq!(stress(&e, who), 200);
    assert!(memories(&e, who, k).is_empty());
    assert!(gaps(&e).is_empty(), "{:?}", e.st.gaps);
    assert_eq!(e.acts_ext.held_social.len(), 1);
}

/// Playing with a beast and a burial are for a species with hands (s13 8.1) and name no free
/// hand in their needs, so only the species card can refuse them to a body that cannot grip.
#[test]
fn play_and_rites_judge_a_native_by_its_own_hands() {
    let mut spec: GenesisSpec = serde_json::from_str("{}").unwrap();
    spec.persons = 3;
    let mut e =
        Engine::genesis(WorldSeed(82), &spec, EngineConfig::bare(), MemStore::new()).unwrap();
    let who = e.info().head.unwrap();
    let acts = Arc::clone(&e.acts);
    let mut facts = e.act_facts(who, &acts.catalog);
    let no_grip = SpeciesProfile {
        manipulator: 0.12,
        ..we_cosmos::life::species::human_profile()
    };
    for (card, can) in [
        (we_acts::human_caps(), true),
        (super::super::species_caps(&no_grip), false),
    ] {
        facts.species = card;
        for cls in ["play_beast", "bury"] {
            let af = ActFrame {
                cls: ClassId::new(cls).unwrap(),
                lemma: None,
                roles: Default::default(),
                unbound: Vec::new(),
                source: FrameSource::Free,
            };
            let (f, x) = e.paf_typed(who, cls, &af, &facts, None).unwrap();
            assert_eq!(paf::judge(&f, &x) == Some(PReason::Species), !can, "{cls}");
        }
    }
}
