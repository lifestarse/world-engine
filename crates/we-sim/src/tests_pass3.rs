//! Pass-3 tests: cataclysm consequences, engagement through we-society, the event-log envelope,
//! store effects applied by the router, gear items, contests and the planet patch ground.
use crate::action::NoExecutor;
use crate::daily::advance_minutes;
use crate::events::{to_event, SimEvent};
use crate::oracles::WorldOracles;
use crate::state::{PersonInit, Relation, SiteState, WorldState};
use std::collections::BTreeMap;
use std::sync::Arc;
use we_contracts::effect::{Effect, FactRef, KnowSource, ThingSpec};
use we_contracts::keys::{FactId, PolityId, SpecKey, StateKey};
use we_contracts::scales::{Channel, ItemKind, ItemState, MemorySource, Posture};
use we_core::event::Scope;
use we_core::id::{ActorId, CellId, PersonId, PlaceId, SiteId, WorldSeed};
use we_core::sched::Lod;
use we_core::time::Instant;

fn site() -> SiteId {
    SiteId {
        cell: CellId(7),
        nth: 0,
    }
}

fn small_world(seed: u64, or: &WorldOracles, n: usize) -> (WorldState, Vec<PersonId>) {
    let now = Instant::at_minute(10_000);
    let mut st = WorldState::new(WorldSeed(seed), now);
    let mut a = SiteState::new(site(), 45.0, 10.0, now, 1440);
    a.lod = Lod::Active;
    a.population = 800;
    a.hazard_site = Some(we_hazards::local::Site::flat(we_planet::Biome::Grassland));
    st.add_site(a);
    let mut ids = Vec::new();
    for i in 0..n {
        let mut init = PersonInit::new(format!("p{i}"), site());
        init.relation = Some(Relation::Neighbor);
        init.age = Some(20.0 + i as f64);
        ids.push(st.add_person(or, init).expect("person").0);
    }
    crate::homes::assign(&mut st);
    (st, ids)
}

fn quake_world() -> Arc<we_hazards::cataclysm::CataclysmWorld> {
    use we_hazards::cataclysm::{example_planet, CataclysmWorld, ForcedEventSpec, Kind};
    // The schedule is in cataclysm years since the world epoch (small_world starts at minute 10 000).
    let t = we_hazards::cataclysm::years_of(
        &we_core::time::Epoch::new(Instant::at_minute(10_000)),
        Instant::at_minute(10_000 + 600),
    );
    let spec = ForcedEventSpec::new(Kind::Earthquake, t)
        .at(45.0, 10.0)
        .with_scale(5)
        .num("mw", 9.0)
        .flag("offshore", false);
    Arc::new(
        CataclysmWorld::new(3, example_planet(3, 8e9, 48), vec![], vec![spec])
            .expect("cataclysm world"),
    )
}

/// A hundred supernovae a fifth of a parsec away, seen 600 minutes after the start: their ultraviolet light is no strike.
/// It lasts for years, reaches everybody in the open and only a part of it who is under a roof.
fn starlight_world() -> Arc<we_hazards::cataclysm::CataclysmWorld> {
    use we_hazards::cataclysm::{example_planet, CataclysmWorld, ForcedEventSpec, Kind};
    let t = we_hazards::cataclysm::years_of(
        &we_core::time::Epoch::new(Instant::at_minute(10_000)),
        Instant::at_minute(10_000 + 600),
    );
    let spec = ForcedEventSpec::new(Kind::Supernova, t).num("distance_pc", 0.2);
    Arc::new(
        CataclysmWorld::new(3, example_planet(3, 8e9, 48), vec![], vec![spec; 100])
            .expect("cataclysm world"),
    )
}

/// What is said about the well.
fn well(water: bool) -> FactRef {
    FactRef {
        fact: FactId::new("well.water").expect("a fact"),
        value: we_contracts::simple::SimpleValue::of(&serde_json::json!(water)).expect("simple"),
        topic: None,
    }
}

/// The great quake of the schedule is a strike of the site's own ledger: each of its shocks with a row has one.
#[test]
fn cataclysm_onset_is_reported_once_and_is_deterministic() {
    let mut or = WorldOracles::bare();
    or.weather = Some(Arc::new(crate::tests::Stormy));
    or.cataclysm = Some(quake_world());
    let run = |or: &WorldOracles, split: bool| {
        let (mut st, _) = small_world(4, or, 6);
        let mut ev = Vec::new();
        if split {
            ev.extend(advance_minutes(&mut st, or, &mut NoExecutor, 1440 + 333).expect("advance"));
            ev.extend(
                advance_minutes(&mut st, or, &mut NoExecutor, 1440 * 3 - 333).expect("advance"),
            );
        } else {
            ev.extend(advance_minutes(&mut st, or, &mut NoExecutor, 1440 * 4).expect("advance"));
        }
        (st, ev)
    };
    let (a, ev) = run(&or, false);
    let onsets: Vec<&String> = ev
        .iter()
        .filter_map(|e| match e {
            SimEvent::Hazard { kind, detail, .. }
                if kind == "event" && detail.starts_with("quake.") =>
            {
                Some(detail)
            }
            _ => None,
        })
        .collect();
    assert!(!onsets.is_empty(), "a Mw 9 quake under the site reaches it");
    let uniq: std::collections::BTreeSet<&String> = onsets.iter().copied().collect();
    assert_eq!(uniq.len(), onsets.len(), "each quake once");
    let (b, _) = run(&or, false);
    assert_eq!(a.fingerprint().expect("fp"), b.fingerprint().expect("fp"));
    let (c, _) = run(&or, true);
    assert_eq!(a.fingerprint().expect("fp"), c.fingerprint().expect("fp"));
    // Without a schedule nothing happens and no gap is recorded.
    let mut bare = WorldOracles::bare();
    bare.weather = Some(Arc::new(crate::tests::Stormy));
    let (mut d, _) = small_world(4, &bare, 6);
    let ev = advance_minutes(&mut d, &bare, &mut NoExecutor, 1440 * 4).expect("advance");
    assert!(!ev.iter().any(|e| matches!(e, SimEvent::Hazard { kind, detail, .. } if kind == "cataclysm" || detail.starts_with("quake."))), "{ev:?}");
}

/// spec-mind-perc:F4: who survives a day of deadly cataclysm is frightened by the chance of death
/// it was, 100 x (1 - exp(-H)) with H the day's integrated hazard (times `HOME_SHELTER` for a person
/// at home, the others have no known place), or by the panic floor (90) when the fear save fails; without a schedule nobody is.
#[test]
fn cataclysm_survivors_are_frightened() {
    // The integrated hazard of the day in the open and at home, and the (has a home, fear) of every survivor.
    let run =
        |cw: Option<Arc<we_hazards::cataclysm::CataclysmWorld>>| -> ([f64; 2], Vec<(bool, f64)>) {
            use we_hazards::cataclysm::{years_of, Detail, HazardChannel, Shelter};
            let mut or = WorldOracles::bare();
            or.cataclysm = cw;
            let (mut st, ids) = small_world(4, &or, 40);
            for (i, pid) in ids.iter().enumerate() {
                let home = (i % 2 == 0).then_some(PlaceId(900 + i as u64));
                st.people.get_mut(*pid).expect("p").ext.home = home;
                if let Some(home) = home {
                    st.whereabouts
                        .place(ActorId::Person(*pid), home, None, None)
                        .expect("placed");
                }
            }
            let s = st.sites.get(site()).expect("site");
            let (clock, lat, lon) = (s.clock(st.epoch), s.lat, s.lon);
            let point = s.hazard_site.as_ref().expect("the ground").query_site();
            let day = clock.local(st.now).day;
            let (from, at) = (
                clock.day_start(day),
                clock.day_start(we_core::time::LocalDay(day.0 + 1)),
            );
            // The world has no time before its epoch: the first day starts there.
            let (t0, t1) = (years_of(&st.epoch, from).max(0.0), years_of(&st.epoch, at));
            let hazard = or.cataclysm.as_ref().map_or([0.0; 2], |cw| {
                let day = cw
                    .day_at(lat, lon, t0, t1, Detail::Near, &Shelter::default(), point)
                    .expect("day");
                // A roof keeps out a part of the light, and nothing of the rest.
                let at_home = |c: HazardChannel| {
                    if c == HazardChannel::Uv {
                        crate::hazards::HOME_SHELTER
                    } else {
                        1.0
                    }
                };
                [
                    day.exposure.iter().map(|x| x.integrated_hazard).sum(),
                    day.exposure
                        .iter()
                        .map(|x| x.integrated_hazard * at_home(x.channel))
                        .sum(),
                ]
            });
            crate::hazards::cataclysm_day(&mut st, &or, site(), day, at);
            let alive = ids
                .iter()
                .filter_map(|p| st.people.get(*p))
                .filter(|p| p.core.alive)
                .map(|p| {
                    (
                        p.ext.home.is_some(),
                        p.mind.fear.at(at.minute().0, &or.mind.morale),
                    )
                })
                .collect();
            (hazard, alive)
        };
    const PANIC: f64 = 90.0;
    let (hazard, hit) = run(Some(starlight_world()));
    let fear_of = |h: f64| we_mind::mind::morale::round3(100.0 * (1.0 - we_core::math::exp(-h)));
    let (open, sheltered) = (fear_of(hazard[0]), fear_of(hazard[1]));
    assert!(
        0.0 < sheltered && sheltered < open && open < PANIC,
        "the shelter shows in the fear: {sheltered} {open}"
    );
    for (home, want) in [(false, open), (true, sheltered)] {
        let fear: Vec<f64> = hit
            .iter()
            .filter(|(h, _)| *h == home)
            .map(|(_, f)| *f)
            .collect();
        assert!(
            fear.iter().all(|f| *f == want || *f == PANIC),
            "home {home}: want {want} or {PANIC}, got {fear:?}"
        );
        assert!(
            fear.contains(&want),
            "home {home}: somebody keeps their head, want {want}, got {fear:?}"
        );
    }
    let (_, calm) = run(None);
    assert_eq!(calm.len(), 40);
    assert!(calm.iter().all(|(_, f)| *f == 0.0), "{calm:?}");
}

#[test]
fn engagement_tally_moves_the_war_score() {
    let or = WorldOracles::bare();
    let (mut st, ids) = small_world(5, &or, 6);
    let mut sides = BTreeMap::new();
    for (i, p) in ids.iter().enumerate() {
        sides.insert(
            *p,
            if i < 3 {
                "a".to_string()
            } else {
                "b".to_string()
            },
        );
    }
    let outcome = we_society::engagement::EngagementOutcome {
        dead: vec![ActorId::Person(ids[3]), ActorId::Person(ids[4])],
        ..Default::default()
    };
    let at = st.now;
    // No polity on the site: sides have no country, the delta is zero but the tally is made.
    let r =
        crate::polity::settle_engagement(&mut st, &sides, &outcome, (PolityId(1), PolityId(2)), at)
            .expect("two sides");
    assert_eq!(r.tally.winner, r.side_ids.get("a").copied());
    assert_eq!(r.delta.score, 0.0);
    // A single side is no engagement.
    let one: BTreeMap<PersonId, String> = ids.iter().map(|p| (*p, "a".to_string())).collect();
    assert!(crate::polity::settle_engagement(
        &mut st,
        &one,
        &outcome,
        (PolityId(1), PolityId(2)),
        at
    )
    .is_none());
}

#[test]
fn sim_events_get_an_envelope_and_gaps_are_diagnostic() {
    let at = Instant::at_minute(5);
    let ev = SimEvent::Drafted {
        who: PersonId(9),
        enemy: PolityId(2),
    };
    let e = to_event(&ev, at, None, Scope::World).expect("event");
    assert_eq!(e.kind, "sim.event");
    assert_eq!(e.actor, Some(ActorId::Person(PersonId(9))));
    assert_eq!(e.decode::<SimEvent>().expect("decode"), Some(ev));
    let g = to_event(
        &SimEvent::Gap {
            code: "sim.x:about".to_string(),
        },
        at,
        None,
        Scope::World,
    )
    .expect("gap");
    assert!(g.is_diagnostic());
    assert_eq!(g.kind, "core.gap");
    let h = to_event(
        &SimEvent::Hazard {
            site: site(),
            kind: "event".into(),
            detail: "d".into(),
        },
        at,
        Some(we_core::id::PlanetId(1)),
        Scope::World,
    )
    .expect("hazard");
    assert_eq!(h.scope, Scope::Site(we_core::id::PlanetId(1), site()));
}

#[test]
fn store_effects_are_applied_and_checked_before_writing() {
    let or = WorldOracles::bare();
    let (mut st, ids) = small_world(6, &or, 2);
    let at = st.now;
    let me = ActorId::Person(ids[0]);
    let place = PlaceId(77);
    let spec = ThingSpec {
        spec: SpecKey::new("knife").expect("key"),
        kind: ItemKind::Weapon,
        mass_kg: 0.3,
        from: vec![],
        state: ItemState::Whole,
    };
    let ev = crate::effects::apply_effects(
        &mut st,
        &or,
        &[
            Effect::ItemMade {
                spec,
                by: me,
                at: place,
            },
            Effect::Posture {
                who: me,
                to: Posture::Sit,
            },
        ],
        None,
        at,
    )
    .expect("apply");
    assert_eq!(
        ev.iter()
            .filter(|e| matches!(e, SimEvent::Applied { .. }))
            .count(),
        2
    );
    let item = st
        .items
        .at_place(place)
        .first()
        .map(|i| i.id)
        .expect("made");
    assert_eq!(
        st.people
            .get(ids[0])
            .and_then(|p| p.body.as_ref())
            .map(|b| b.posture),
        Some(Posture::Sit)
    );
    // A wrong expected state refuses the whole batch: the posture is not changed either.
    let bad = [
        Effect::Posture {
            who: me,
            to: Posture::Stand,
        },
        Effect::ItemState {
            item,
            from: Some(ItemState::Broken),
            to: ItemState::Wet,
        },
    ];
    assert!(crate::effects::apply_effects(&mut st, &or, &bad, None, at).is_err());
    assert_eq!(
        st.people
            .get(ids[0])
            .and_then(|p| p.body.as_ref())
            .map(|b| b.posture),
        Some(Posture::Sit)
    );
    crate::effects::apply_effects(
        &mut st,
        &or,
        &[Effect::ItemState {
            item,
            from: Some(ItemState::Whole),
            to: ItemState::Broken,
        }],
        None,
        at,
    )
    .expect("state");
    assert_eq!(st.items.get(item).map(|i| i.state), Some(ItemState::Broken));
    // Item.hidden has its own effect (requests/we-sim.md 24); an unknown item refuses the batch.
    crate::effects::apply_effects(
        &mut st,
        &or,
        &[Effect::ItemHidden { item, hidden: true }],
        None,
        at,
    )
    .expect("hide");
    assert_eq!(st.items.get(item).map(|i| i.hidden), Some(true));
    assert!(crate::effects::apply_effects(
        &mut st,
        &or,
        &[Effect::ItemHidden {
            item: we_core::id::ItemId(987_654),
            hidden: true
        }],
        None,
        at
    )
    .is_err());
    crate::effects::apply_effects(
        &mut st,
        &or,
        &[Effect::ItemHidden {
            item,
            hidden: false,
        }],
        None,
        at,
    )
    .expect("show");
    assert_eq!(st.items.get(item).map(|i| i.hidden), Some(false));
    let lit = StateKey::new("fire.lit").expect("key");
    crate::effects::apply_effects(
        &mut st,
        &or,
        &[Effect::PlaceState {
            place,
            from: None,
            to: lit.clone(),
        }],
        None,
        at,
    )
    .expect("place");
    assert_eq!(st.place_states.get(&place), Some(&lit));
}

#[test]
fn entity_state_owner_and_trace_key_are_applied() {
    // REQ-ACTS-2: EntityState and ItemOwner reach their stores (they used to be only Routed);
    // REQ-TRACEKEY: a trace keeps its exact key in the acts store.
    use we_contracts::actions::EntityId;
    use we_contracts::effect::TraceKind;
    use we_contracts::keys::TraceKey;
    let or = WorldOracles::bare();
    let (mut st, ids) = small_world(6, &or, 2);
    let at = st.now;
    let (me, you) = (ActorId::Person(ids[0]), ActorId::Person(ids[1]));
    let place = PlaceId(77);
    let spec = ThingSpec {
        spec: SpecKey::new("rope").expect("key"),
        kind: ItemKind::Misc,
        mass_kg: 1.0,
        from: vec![],
        state: ItemState::Whole,
    };
    crate::effects::apply_effects(
        &mut st,
        &or,
        &[Effect::ItemMade {
            spec,
            by: me,
            at: place,
        }],
        None,
        at,
    )
    .expect("made");
    let item = st
        .items
        .at_place(place)
        .first()
        .map(|i| i.id)
        .expect("made");
    let tied = StateKey::new("tied").expect("key");
    let ev = crate::effects::apply_effects(
        &mut st,
        &or,
        &[
            Effect::EntityState {
                entity: EntityId::Item(item),
                from: None,
                to: tied.clone(),
            },
            Effect::ItemOwner {
                item,
                to: Some(you),
            },
        ],
        None,
        at,
    )
    .expect("apply");
    assert_eq!(
        ev.iter()
            .filter(|e| matches!(e, SimEvent::Applied { .. }))
            .count(),
        2,
        "{ev:?}"
    );
    assert!(
        !ev.iter().any(|e| matches!(e, SimEvent::Routed { .. })),
        "{ev:?}"
    );
    assert_eq!(st.entity_states.get(&EntityId::Item(item)), Some(&tied));
    assert_eq!(st.items.get(item).and_then(|i| i.owner), Some(you));
    // The expected state is checked before anything is written; an unknown item refuses the batch.
    let loose = StateKey::new("loose").expect("key");
    let bad = [
        Effect::ItemOwner { item, to: None },
        Effect::EntityState {
            entity: EntityId::Item(item),
            from: Some(loose.clone()),
            to: tied.clone(),
        },
    ];
    assert!(crate::effects::apply_effects(&mut st, &or, &bad, None, at).is_err());
    assert_eq!(st.items.get(item).and_then(|i| i.owner), Some(you));
    assert!(crate::effects::apply_effects(
        &mut st,
        &or,
        &[Effect::ItemOwner {
            item: we_core::id::ItemId(987_654),
            to: None
        }],
        None,
        at
    )
    .is_err());
    crate::effects::apply_effects(
        &mut st,
        &or,
        &[Effect::EntityState {
            entity: EntityId::Item(item),
            from: Some(tied),
            to: loose.clone(),
        }],
        None,
        at,
    )
    .expect("untie");
    assert_eq!(st.entity_states.get(&EntityId::Item(item)), Some(&loose));
    // One state per thing: a newer closed state replaces the open key, and the precheck knows it.
    let wet = Effect::ItemState {
        item,
        from: None,
        to: ItemState::Wet,
    };
    let stale = Effect::EntityState {
        entity: EntityId::Item(item),
        from: Some(loose.clone()),
        to: loose.clone(),
    };
    assert!(crate::effects::apply_effects(&mut st, &or, &[wet.clone(), stale], None, at).is_err());
    assert_eq!(st.entity_states.get(&EntityId::Item(item)), Some(&loose));
    crate::effects::apply_effects(&mut st, &or, &[wet], None, at).expect("wet");
    assert_eq!(st.entity_states.get(&EntityId::Item(item)), None);
    // An unknown person has no state.
    let nobody = EntityId::Actor(ActorId::Person(we_core::id::PersonId(987_654)));
    assert!(crate::effects::apply_effects(
        &mut st,
        &or,
        &[Effect::EntityState {
            entity: nobody,
            from: None,
            to: loose.clone()
        }],
        None,
        at
    )
    .is_err());
    // A used-up thing leaves no state behind.
    let rag = ThingSpec {
        spec: SpecKey::new("rag").expect("key"),
        kind: ItemKind::Misc,
        mass_kg: 1.0,
        from: vec![],
        state: ItemState::Whole,
    };
    crate::effects::apply_effects(
        &mut st,
        &or,
        &[Effect::ItemMade {
            spec: rag.clone(),
            by: me,
            at: place,
        }],
        None,
        at,
    )
    .expect("rag");
    let old = st
        .items
        .at_place(place)
        .iter()
        .map(|i| i.id)
        .find(|i| *i != item)
        .expect("rag");
    crate::effects::apply_effects(
        &mut st,
        &or,
        &[
            Effect::EntityState {
                entity: EntityId::Item(old),
                from: None,
                to: loose.clone(),
            },
            Effect::ItemMade {
                spec: ThingSpec {
                    from: vec![old],
                    ..rag
                },
                by: me,
                at: place,
            },
        ],
        None,
        at,
    )
    .expect("used");
    assert!(st.items.get(old).is_none());
    assert_eq!(st.entity_states.get(&EntityId::Item(old)), None);
    crate::effects::apply_effects(
        &mut st,
        &or,
        &[Effect::EntityState {
            entity: EntityId::Item(item),
            from: None,
            to: loose.clone(),
        }],
        None,
        at,
    )
    .expect("loose again");
    let attached = StateKey::new("attached").expect("key");
    crate::effects::apply_effects(
        &mut st,
        &or,
        &[Effect::EntityState {
            entity: EntityId::Item(item),
            from: None,
            to: attached,
        }],
        None,
        at,
    )
    .expect("attached");
    // Both stores survive a snapshot round trip.
    let back: WorldState =
        serde_json::from_slice(&st.snapshot().expect("snapshot")).expect("restore");
    assert_eq!(back.entity_states, st.entity_states);
    assert_eq!(
        back.entity_states.get(&EntityId::Item(item)),
        Some(&loose),
        "attached holds next to the open state"
    );
    assert!(back.attached.contains(&item) && back.attached == st.attached);
    let key = TraceKey::new("rope_bits").expect("key");
    crate::effects::apply_effects(
        &mut st,
        &or,
        &[Effect::Trace {
            place,
            kind: TraceKind::Debris,
            key: key.clone(),
            channel: Channel::Smell,
            by: me,
            life: we_core::time::Span::hours(1),
        }],
        None,
        at,
    )
    .expect("trace");
    let alive = st.acts.traces_at(place, at, None);
    assert_eq!(alive.len(), 1);
    assert_eq!(
        (alive[0].0.kind, &alive[0].0.key, alive[0].0.channel),
        (TraceKind::Debris, &key, Channel::Smell)
    );
}

#[test]
fn an_interrupt_from_outside_leaves_each_trace_once() {
    // The acts store lays the traces of a process it stops (s11 3.10); the report of that stop must not
    // lay them a second time.
    use we_contracts::effect::{ProcessOp, TraceKind};
    use we_contracts::keys::{ClassId, TraceKey};
    let or = WorldOracles::bare();
    let (mut st, ids) = small_world(6, &or, 1);
    let at = st.now;
    let me = ActorId::Person(ids[0]);
    let place = PlaceId(77);
    let key = TraceKey::new("sweepings").expect("key");
    let frame = we_contracts::acts::ActFrame {
        cls: ClassId::new("sweep").expect("key"),
        lemma: None,
        roles: BTreeMap::new(),
        unbound: vec![],
        source: we_contracts::scales::FrameSource::Free,
    };
    let plan = we_acts::Plan {
        frame,
        steps: vec![],
    };
    let trace = we_acts::ActEffect::Trace {
        place: Some(place),
        kind: TraceKind::Debris,
        key: key.clone(),
        channel: Channel::Sight,
        by: me,
        life: Some(we_core::time::Span::hours(1)),
    };
    let id = st.acts.start_process(
        &mut st.ids,
        me,
        plan,
        90.0,
        Some(place),
        vec![trace],
        we_acts::FamilyId::core(),
        we_contracts::simple::SimpleValue::NULL,
        at,
    );
    // Some work done on a failed roll: the trace of the mishap stands when it is stopped.
    let run = st.acts.processes.get_mut(&id).expect("going");
    run.done_s = 1.0;
    run.degree = Some(we_core::scale::Degree::Fumble);
    let why = we_contracts::actions::CodeKey::new("t.stop").expect("key");
    let op = Effect::Process {
        op: ProcessOp::Interrupt { id, why },
    };
    let keys = |st: &WorldState| -> Vec<TraceKey> {
        st.acts
            .traces
            .by_place
            .values()
            .flatten()
            .map(|t| t.key.clone())
            .collect()
    };
    // An effect does not stop a going act: the batch is refused and nothing is laid.
    assert!(
        crate::effects::apply_effects(&mut st, &or, std::slice::from_ref(&op), None, at).is_err()
    );
    assert_eq!(
        st.acts.processes.get(&id).map(|p| p.state),
        Some(we_acts::ProcState::Going)
    );
    assert_eq!(keys(&st), vec![]);
    // The acts store stops it and lays the trace; the op is then only its report.
    st.acts.interrupt(id, at, None).expect("going");
    crate::effects::apply_effects(&mut st, &or, &[op], None, at).expect("report");
    assert_eq!(
        st.acts.processes.get(&id).map(|p| p.state),
        Some(we_acts::ProcState::Stopped)
    );
    assert_eq!(keys(&st), vec![key]);
}

#[test]
fn carried_gear_becomes_items_idempotently() {
    let or = WorldOracles::bare();
    let (mut st, ids) = small_world(7, &or, 1);
    let pid = ids[0];
    if let Some(p) = st.people.get_mut(pid) {
        *p.econ
            .stock
            .0
            .entry(we_contracts::keys::GoodId::new("sword").expect("good"))
            .or_insert(0) += 2;
    }
    crate::gear::sync(&mut st);
    let swords = |st: &WorldState| {
        st.items
            .on(ActorId::Person(pid))
            .iter()
            .filter(|i| i.spec.as_str() == "sword")
            .count()
    };
    assert_eq!(swords(&st), 2);
    crate::gear::sync(&mut st);
    assert_eq!(swords(&st), 2, "a second sync makes nothing new");
    if let Some(p) = st.people.get_mut(pid) {
        p.econ
            .stock
            .0
            .insert(we_contracts::keys::GoodId::new("sword").expect("good"), 1);
    }
    crate::gear::sync(&mut st);
    assert_eq!(swords(&st), 1);
}

/// A contest verb is won by the p6 3.12 opposed rule over the two checks of its contest: the active
/// side must succeed and beat the passive side (the rule itself is tested in we-checks).
#[test]
fn contests_use_opposed_rolls() {
    use we_checks::resolve::{act_key, opposed, Role};
    use we_checks::{DiceScope, DiceSource};
    use we_core::scale::SkillId;
    let or = WorldOracles::bare();
    let (mut st, ids) = small_world(8, &or, 2);
    let (me, other) = (ids[0], ids[1]);
    st.people
        .get_mut(me)
        .expect("me")
        .mind
        .learned
        .extend([(SkillId::DECEPTION, 60), (SkillId::WRESTLING, 50)]);
    st.people
        .get_mut(other)
        .expect("other")
        .mind
        .learned
        .extend([(SkillId::INSIGHT, 50), (SkillId::WRESTLING, 50)]);
    // Who lies says something else than he knows.
    let now = st.now;
    crate::effects::apply_effects(
        &mut st,
        &or,
        &[Effect::Learn {
            who: me,
            fact: well(true),
            source: KnowSource {
                kind: MemorySource::Seen,
                from: None,
            },
        }],
        None,
        now,
    )
    .expect("he has seen the well");
    for verb in ["lie", "wrestle"] {
        let (mut wins, mut beaten, mut better_failure) = (0, 0, 0);
        for _ in 0..100 {
            let args = if verb == "lie" {
                serde_json::json!({"claim": well(false)})
            } else {
                serde_json::json!({})
            };
            let mut r = crate::tests::with_args(crate::tests::req(me, verb), args);
            r.versus = Some(ActorId::Person(other));
            // Each try is the first lie this listener hears.
            st.marks.lies.clear();
            let start = st.now.max(Instant::at_minute(
                st.people.get(me).expect("me").plan.busy_until,
            ));
            // The sheets are those of bodies that have lived up to the act, as the act reads them.
            crate::daily::ready_to_act(&mut st, &or, me, start);
            crate::daily::catch_up_person(&mut st, &or, other, start);
            let mine = crate::action::sheet_of(&st, &or, me, start)
                .expect("my sheet")
                .expect("a body");
            let theirs = crate::action::sheet_of(&st, &or, other, start)
                .expect("their sheet")
                .expect("a body");
            let (out, _) = crate::action::run(&mut st, &or, &mut NoExecutor, &r, None);
            assert!(out.n > 0, "{verb}: {:?}", out.verdict);
            let dice = DiceSource::new(st.seed, DiceScope::Act);
            let key = act_key(out.n, Role::Actor).expect("a numbered action");
            let (a, b) = if verb == "lie" {
                let c = or
                    .judge
                    .lie_vs_insight(&mine, &theirs, &dice, &key, 0.0, 0.0)
                    .expect("lie");
                (c.lie, c.probe)
            } else {
                let c = or
                    .judge
                    .force_vs_force(&mine, &theirs, &dice, &key)
                    .expect("wrestle");
                (c.a_check, c.b_check)
            };
            let (a, b) = (
                a.expect("the active side rolls"),
                b.expect("the passive side rolls"),
            );
            let won = opposed(&a, &b, true).active_won;
            assert_eq!(out.done, won, "{verb} {}: {:?}", out.n, out.verdict);
            let recorded = out
                .check
                .as_ref()
                .and_then(|c| c.get("won"))
                .and_then(|v| v.get().as_bool());
            assert_eq!(recorded, Some(won), "{verb} {}: recorded", out.n);
            wins += usize::from(won);
            beaten += usize::from(a.success() && !won);
            better_failure += usize::from(opposed(&a, &b, false).active_won && !won);
        }
        // The cases that tell the opposed rule from "own success" and from "higher roll wins".
        assert!(wins > 0 && beaten > 0 && better_failure > 0, "{verb}: {wins} won, {beaten} succeeded but were beaten, {better_failure} failed less badly");
    }
}

#[test]
fn planet_refine_gives_a_real_patch_ground() {
    let planet =
        we_planet::generate(1, 0, &we_planet::PlanetOverrides::earth_at(3)).expect("planet");
    let land = (0..planet.n_cells() as u32)
        .filter_map(|i| planet.cell(i).ok())
        .find(|c| c.land && !c.ice)
        .expect("a land cell");
    let r = planet
        .refine(
            land.lat,
            land.lon,
            we_planet::records::RefineLevel::Street,
            crate::patch::GRID as u32,
        )
        .expect("refine");
    let clock = crate::time::SiteDay::unit(1440, land.lon).clock(we_core::time::Epoch::default());
    let g = crate::patch::PatchGround::from_refined(&r, Some(clock)).expect("ground");
    assert!(g.real);
    assert_eq!(g.tiles.len(), crate::patch::GRID * crate::patch::GRID);
    assert!(g.t_c.is_finite());
    let (p, t) = crate::patch::planet_land_means(&planet).expect("means");
    let eco = crate::patch::PatchGround::eco_of(&r, p, t, 1.0);
    assert!(eco.rich_land.is_finite() && eco.rich_land >= 0.0);
    // Same planet, same ground.
    let again = crate::patch::PatchGround::of_planet(&planet, land.lat, land.lon, Some(clock))
        .expect("ground");
    assert_eq!(g, again);
    // A patch of the wrong size is refused.
    let small = planet
        .refine(
            land.lat,
            land.lon,
            we_planet::records::RefineLevel::Street,
            5,
        )
        .expect("refine");
    assert!(crate::patch::PatchGround::from_refined(&small, None).is_err());
}
