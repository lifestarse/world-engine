//! Tests of what a fight does to the bodies of the cast: choke deaths, bandaged wounds, attack records and their gaps.

use super::*;
use crate::config::EngineConfig;
use crate::control::Pending;
use crate::ControlMode;
use we_body::types::LocCause;
use we_contracts::fight::{Grab, SheetCondition};
use we_contracts::genesis::GenesisSpec;
use we_contracts::keys::{ConditionKey, SideId};
use we_contracts::scales::{FightStatus, GrabWhat, WoundKind};
use we_core::event::GapReported;
use we_core::geo::Xy;
use we_core::id::{WorldSeed, WoundId};
use we_core::record::MemStore;
use we_core::scale::BodyPart;
use we_links::scene::{DeathCause, SceneEvent, SceneEventKind};
use we_sim::SimEvent;

/// A world of four and the spec of a scene of its first two people, who stand side by side.
fn two(kind: SceneKind) -> (Engine<MemStore>, SceneSpec, PersonId, PersonId) {
    let mut s: GenesisSpec = serde_json::from_str("{}").unwrap();
    s.persons = 4;
    let mut e = Engine::genesis(WorldSeed(7), &s, EngineConfig::bare(), MemStore::new()).unwrap();
    let p: Vec<PersonId> =
        e.st.people
            .iter()
            .filter(|(_, x)| x.core.alive && x.body.is_some())
            .map(|(p, _)| p)
            .take(2)
            .collect();
    let place = e.st.whereabouts.bound_for(ActorId::Person(p[0])).unwrap();
    crate::engine::put(&mut e.st, ActorId::Person(p[1]), place);
    let role = |p: PersonId, side: u64| CastRole {
        actor: ActorId::Person(p),
        tier: CastTier::Lead,
        side: (kind == SceneKind::Fight).then_some(SideId(side)),
        group: None,
        at_m: None,
        face_deg: None,
    };
    let spec = SceneSpec {
        key: SceneKey::new("t.death").unwrap(),
        kind,
        place,
        start: e.st.now,
        step: Span::seconds(6),
        cast: vec![role(p[0], 1), role(p[1], 2)],
        ends: Vec::new(),
        max_moments: 20,
        beats: Vec::new(),
    };
    (e, spec, p[0], p[1])
}

/// The scene of `two`, open.
fn pair(kind: SceneKind) -> (Engine<MemStore>, SceneId, PersonId, PersonId) {
    let (mut e, spec, a, b) = two(kind);
    let id = e.open_scene(spec).unwrap();
    (e, id, a, b)
}

fn body(e: &Engine<MemStore>, p: PersonId) -> &we_body::body::Body {
    e.st.people.get(p).unwrap().body.as_ref().unwrap()
}

/// A leg wound that does not clot and bleeds `ml_min`.
fn leg_cut(ml_min: f64, now: Instant) -> we_body::types::Wound {
    let (part, kind) = (BodyPart::LeftLeg, WoundKind::Cut);
    we_body::types::Wound::new(WoundId(1), part, kind, 5, ml_min, now)
}

/// Warm water over a man's head.
fn lake() -> we_contracts::env::WaterAt {
    we_contracts::env::WaterAt {
        depth_m: 2.5,
        flow_ms: 0.0,
        flow_to: None,
        temp_c: Some(28.0),
        temp_gap: None,
        temp_hours_needed: None,
        bottom: we_contracts::keys::PropKey::new("sand").unwrap(),
        kind: we_contracts::keys::PropKey::new("lake").unwrap(),
        wade: we_contracts::scales::WadeLevel::Swim,
        lake_depth_m: None,
        temp_window_full: true,
    }
}

/// The recorded causes of a person's death.
fn causes(e: &mut Engine<MemStore>, who: PersonId) -> Vec<String> {
    e.commit(false, false).unwrap();
    e.god()
        .events_of::<SimEvent>()
        .unwrap()
        .into_iter()
        .filter_map(|ev| match ev {
            SimEvent::PersonDied { who: w, cause, .. } if w == who => Some(cause),
            _ => None,
        })
        .collect()
}

/// Whom the world's gap ledger names under a code.
fn gap_subjects(e: &Engine<MemStore>, code: &str) -> Vec<String> {
    e.st.gaps
        .seen()
        .filter(|(c, _)| c.as_str() == code)
        .map(|(_, s)| s.unwrap_or_default().to_string())
        .collect()
}

fn cause_gaps(e: &Engine<MemStore>) -> usize {
    gap_subjects(e, "world.scene.death_cause").len()
}

/// Each of them is driven by a controller who waits this moment, so nobody strikes.
/// Sets next pending decision without re-attaching a controller (safe to call every moment).
fn set_next(e: &mut Engine<MemStore>, p: PersonId, kind: MenuKind) {
    let existing = e
        .sessions
        .iter()
        .find(|(_, s)| s.person == p)
        .map(|(id, _)| *id);
    let cid = existing.unwrap_or_else(|| e.attach(p, ControlMode::External).unwrap());
    e.sessions.get_mut(&cid).unwrap().pending = Some(Pending {
        kind,
        say: None,
        to: None,
    });
}

fn set_wait_all(e: &mut Engine<MemStore>, who: &[PersonId]) {
    for &p in who {
        set_next(e, p, MenuKind::Wait);
    }
}

/// The foe goes for somebody again and again from where no blow reaches: a fight in which nobody goes for anybody is over
/// (`we_fight::outcome::at_rest`), and its scene closes.
fn threatens(e: &mut Engine<MemStore>, id: SceneId, foe: PersonId, whom: PersonId) {
    let f = e.scenes.get_mut(&id).unwrap().scene.fight.as_mut().unwrap();
    let near = f.arena.pos[&ActorId::Person(whom)].clone();
    let x = f.arena.pos.get_mut(&ActorId::Person(foe)).unwrap();
    *x = near;
    x.x += 6.0;
    set_fight(e, foe, "strike", whom);
}

fn set_fight(e: &mut Engine<MemStore>, who: PersonId, key: &str, target: PersonId) {
    set_next(
        e,
        who,
        MenuKind::Fight {
            key: key.into(),
            target: Some(ActorId::Person(target)),
        },
    );
}

fn all_wait(e: &mut Engine<MemStore>, who: &[PersonId]) {
    for p in who {
        let ctrl = e.attach(*p, ControlMode::External).unwrap();
        e.sessions.get_mut(&ctrl).unwrap().pending = Some(Pending {
            kind: MenuKind::Wait,
            say: None,
            to: None,
        });
    }
}

/// The body of the dead is matter that lies there (`we_sim::remains`), no body of a person any more.
fn is_remains(e: &Engine<MemStore>, p: PersonId) -> bool {
    let x = e.st.people.get(p).unwrap();
    x.body.is_none() && x.ext.remains.is_some()
}

fn alive(e: &Engine<MemStore>, p: PersonId) -> bool {
    e.st.people.get(p).unwrap().core.alive
}

/// The captive lies choked out in the holder's grip, four seconds short of the choke death.
fn on_the_brink(e: &mut Engine<MemStore>, id: SceneId, h: PersonId, c: PersonId) {
    let (ha, ca) = (ActorId::Person(h), ActorId::Person(c));
    let b = e.st.people.get_mut(c).unwrap().body.as_mut().unwrap();
    b.vit.loc_cause = Some(LocCause::Asphyxia);
    let sc = &mut e.scenes.get_mut(&id).unwrap().scene;
    let mid = sc.side_m / 2.0;
    sc.actors.get_mut(&ha).unwrap().pos = Some(Xy { x: mid, y: mid });
    let x = sc.actors.get_mut(&ca).unwrap();
    x.pos = Some(Xy {
        x: mid + 0.5,
        y: mid,
    });
    x.unconscious = true;
    for k in ["grabbed", "prone", crate::faint::FAINTED] {
        x.sheet.conditions.insert(
            ConditionKey::new(k).unwrap(),
            SheetCondition {
                level: 1,
                until_s: None,
            },
        );
    }
    x.sheet.body.breath_held_s = Some(we_fight::kernel::CHOKE_DEATH_S - 4.0);
    x.sheet.body.choke_out_s = Some(0.0);
    let f = sc.fight.as_mut().unwrap();
    f.status.entry(ca).or_default().insert(FightStatus::Fainted);
    f.grabbed.insert(
        ha,
        Grab {
            target: ca,
            what: GrabWhat::Body,
            item: None,
        },
    );
}

#[test]
fn a_choke_death_is_recorded_with_its_cause() {
    let (mut e, id, h, c) = pair(SceneKind::Fight);
    let ctrl = e.attach(h, ControlMode::External).unwrap();
    on_the_brink(&mut e, id, h, c);
    e.sessions.get_mut(&ctrl).unwrap().pending = Some(Pending {
        kind: MenuKind::Fight {
            key: "keep".into(),
            target: Some(ActorId::Person(c)),
        },
        say: None,
        to: None,
    });
    e.resolve_moment(id).unwrap();
    assert!(!alive(&e, c), "the held choke kills");
    assert!(is_remains(&e, c), "the world body dies with the fighter");
    assert_eq!(causes(&mut e, c), vec!["asphyxia".to_string()]);
    assert_eq!(cause_gaps(&e), 0);
}

/// Lays the person down in the open fight, out from blood loss, 30 ml short of the deadly half of
/// his blood, with a leg wound that does not clot and bleeds 60 ml in a moment of 6 s. `care`
/// tends the wound before the fight sees the body.
fn bleeding_out(
    e: &mut Engine<MemStore>,
    id: SceneId,
    c: PersonId,
    care: impl Fn(&mut we_body::body::Body),
) {
    let now = e.st.now;
    let b = e.st.people.get_mut(c).unwrap().body.as_mut().unwrap();
    b.blood.lost_l = we_body::bleeding::DEATH_SHARE * b.blood_volume_l() - 0.03;
    b.vit.loc_cause = Some(LocCause::BloodLoss);
    b.wounds.push(leg_cut(600.0, now));
    care(b);
    let mut run = e.scenes.remove(&id).unwrap();
    let x = run.scene.actors.get_mut(&ActorId::Person(c)).unwrap();
    x.unconscious = true;
    let at = run.next_time();
    e.sync_fight_sheets(&mut run, at);
    e.scenes.insert(id, run);
}

/// One moment of the fight in which nobody does anything. Returns the codes of the fight's rows
/// about `c`, from the same moment run on a copy of the scene.
fn idle_moment(e: &mut Engine<MemStore>, id: SceneId, h: PersonId, c: PersonId) -> Vec<String> {
    all_wait(e, &[h]);
    let mut copy = e.scenes[&id].scene.clone();
    assert!(copy.fight_live());
    let codes = we_links::fight::run_moment(&mut copy, &Moves::new())
        .into_iter()
        .filter(|ev| ev.actor == Some(ActorId::Person(c)))
        .filter_map(|ev| match ev.kind {
            SceneEventKind::Fight { code, .. } => Some(code),
            _ => None,
        })
        .collect();
    e.resolve_moment(id).unwrap();
    codes
}

/// The two stand half a metre apart in the middle of the arena, in the scene and in its fight.
fn side_by_side(e: &mut Engine<MemStore>, id: SceneId, a: PersonId, b: PersonId) {
    let sc = &mut e.scenes.get_mut(&id).unwrap().scene;
    let mid = sc.side_m / 2.0;
    for (p, x) in [(a, mid), (b, mid + 0.5)] {
        sc.actors.get_mut(&ActorId::Person(p)).unwrap().pos = Some(Xy { x, y: mid });
    }
    we_links::Link::before_inputs(&we_links::fight::FightLink, sc).unwrap();
}

/// `who` is driven by a controller who makes the fight move `key` at `target` this moment. Returns
/// the same move for a run on a copy of the scene.
fn fights(e: &mut Engine<MemStore>, who: PersonId, key: &str, target: PersonId) -> Moves {
    let target = ActorId::Person(target);
    let ctrl = e.attach(who, ControlMode::External).unwrap();
    e.sessions.get_mut(&ctrl).unwrap().pending = Some(Pending {
        kind: MenuKind::Fight {
            key: key.into(),
            target: Some(target),
        },
        say: None,
        to: None,
    });
    let rec = MoveRec {
        fight: Some(key.into()),
        target: Target::Actor(target),
        ..MoveRec::default()
    };
    Moves::from([(ActorId::Person(who), rec)])
}

/// A link that refuses every moment, after the fight link has resolved it.
struct RefusesResolve;

impl we_links::Link for RefusesResolve {
    fn id(&self) -> we_links::LinkId {
        we_links::LinkId::Perception
    }
    fn resolve(&self, _s: &mut Scene, _m: &Moves) -> Result<Vec<SceneEvent>, String> {
        Err("refused".into())
    }
}

/// REQ-CHECKS-4-LEDGER: the wounds of a moment that fails after its fight still reach the world at
/// the close, so the records of its blows do too.
#[test]
fn a_moment_that_fails_after_its_fight_keeps_the_records_of_its_blows() {
    let (mut e, id, a, b) = pair(SceneKind::Fight);
    let links: Vec<Box<dyn we_links::Link>> = vec![
        Box::new(we_links::fight::FightLink),
        Box::new(RefusesResolve),
    ];
    let reg = we_links::LinkRegistry::build(links).unwrap();
    e.set_links(Box::leak(Box::new(reg)));
    side_by_side(&mut e, id, a, b);
    all_wait(&mut e, &[b]);
    let moves = fights(&mut e, a, "strike", b);
    let mut copy = e.scenes[&id].scene.clone();
    let rows = we_links::fight::run_moment(&mut copy, &moves);
    assert!(!copy.attacks.is_empty(), "a blow was struck: {rows:?}");
    assert!(e.st.attacks.is_empty());
    e.resolve_moment(id).unwrap();
    assert!(e.scenes.is_empty(), "the scene failed");
    let points: Vec<we_links::Point> = e.failures.iter().map(|f| f.point).collect();
    assert_eq!(points, vec![we_links::Point::Resolve]);
    assert_eq!(e.st.attacks, copy.attacks);
    assert_eq!(
        gap_subjects(&e, "world.scene.attack_ledger"),
        Vec::<String>::new()
    );
}

/// The records of two blows, `a` at `b` and `b` at `a`, struck from `distance_m`. The dice key is
/// the same for every distance, so the ids are too, and only the content differs.
fn exchange(a: PersonId, b: PersonId, distance_m: f64) -> we_checks::combat::AttackLedger {
    use we_checks::{Actor, Body, DiceScope, DiceSource, Judge, RollKey};
    let judge = Judge::standard();
    let catalog = we_checks::combat::Catalog::standard();
    let src = DiceSource::new(WorldSeed(7), DiceScope::Fight);
    let actor = |p| Actor::new(ActorId::Person(p), Body::reference(30.0).unwrap());
    let opts = we_checks::combat::AttackOpts {
        distance_m: Some(distance_m),
        ..Default::default()
    };
    let mut out = we_checks::combat::AttackLedger::new();
    for (by, on) in [(actor(a), actor(b)), (actor(b), actor(a))] {
        let key = RollKey::new(("strike", 1u32, by.id, on.id));
        let fist = catalog.weapon("fist").unwrap();
        judge
            .attack_logged(&mut out, &by, &on, fist, &src, &key, &opts)
            .unwrap();
    }
    out
}

/// REQ-CHECKS-4-LEDGER: a record that differs from the kept one under its id is refused, and every
/// refused record leaves a gap that names its blow, also when the same ids are refused again.
#[test]
fn every_refused_attack_record_is_a_gap_that_names_its_blow() {
    const CODE: &str = "world.scene.attack_ledger";
    let (mut e, id, a, b) = pair(SceneKind::Fight);
    let mut run = e.scenes.remove(&id).unwrap();
    let kept = exchange(a, b, 0.5);
    // The second time they are the same records: no clash.
    for _ in 0..2 {
        run.scene.attacks = kept.clone();
        e.keep_attacks(&mut run.scene);
    }
    assert_eq!(e.st.attacks, kept);
    assert_eq!(gap_subjects(&e, CODE), Vec::<String>::new());
    let mut refused = 0;
    for distance_m in [0.4, 0.3] {
        let other = exchange(a, b, distance_m);
        run.scene.attacks = other.clone();
        e.keep_attacks(&mut run.scene);
        assert_eq!(e.st.attacks, kept, "the kept records stay");
        refused += other.len();
        let rows = gap_subjects(&e, CODE);
        assert_eq!(rows.len(), refused, "{rows:?}");
        for rec in other.iter() {
            assert!(kept.contains(rec.id()), "the same id");
            let blow = format!("{} {} -> {}", rec.id(), rec.attacker(), rec.defender());
            let named = |s: &&String| {
                s.starts_with(&run.scene.key)
                    && s.contains(&blow)
                    && s.contains(&rec.digest().hex())
            };
            assert_eq!(rows.iter().filter(named).count(), 1, "{blow}: {rows:?}");
        }
    }
    assert_eq!(refused, 4);
    // The log of the world has them too.
    e.scenes.insert(id, run);
    e.commit(false, false).unwrap();
    let logged = e.god().events_of::<GapReported>().unwrap();
    assert_eq!(logged.iter().filter(|g| g.code == CODE).count(), refused);
}

const BANDAGE: we_contracts::keys::ItemId = we_contracts::keys::ItemId(1_000_000);

/// A fight scene of three, another one for each `n` (another scene key gives other dice): a helper
/// with surgery 70 and a bandage beside a patient with a leg cut of severity 3 that bleeds
/// `bleed_ml_min`, both on one side, and a foe. Returns the helper, the patient and the foe.
fn bandager_patient_foe(
    n: u32,
    bleed_ml_min: f64,
) -> (Engine<MemStore>, SceneId, PersonId, PersonId, PersonId) {
    let (mut e, mut spec, ..) = two(SceneKind::Fight);
    // The helper is the one nearest to 30 years: the fright of a fight takes from what the hands can do, and those of an old
    // person fall below what the care of a wound asks.
    let mut all: Vec<(f64, PersonId)> =
        e.st.people
            .iter()
            .filter(|(_, x)| x.core.alive && x.body.is_some())
            .map(|(p, x)| ((x.core.age_years(e.st.now) - 30.0).abs(), p))
            .collect();
    all.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (h, c, foe) = (all[0].1, all[1].1, all[2].1);
    let ha = ActorId::Person(h);
    for p in [h, c, foe] {
        crate::engine::put(&mut e.st, ActorId::Person(p), spec.place);
    }
    (spec.cast[0].actor, spec.cast[1].actor) = (ha, ActorId::Person(c));
    spec.key = SceneKey::new(format!("t.aid{n}")).unwrap();
    // Helper and patient on one side; the third person makes it a fight.
    spec.cast[1].side = spec.cast[0].side;
    let mut third = spec.cast[0].clone();
    third.actor = ActorId::Person(foe);
    third.side = Some(SideId(2));
    spec.cast.push(third);
    let id = e.open_scene(spec).unwrap();
    let mut cut = leg_cut(bleed_ml_min, e.st.now);
    // Below severity 5, where the factor has a floor.
    cut.severity = 3;
    e.st.people
        .get_mut(c)
        .unwrap()
        .body
        .as_mut()
        .unwrap()
        .wounds
        .push(cut);
    let mut run = e.scenes.remove(&id).unwrap();
    let at = run.next_time();
    e.sync_fight_sheets(&mut run, at);
    let x = run.scene.actors.get_mut(&ha).unwrap();
    x.hands = vec![None, None];
    x.sheet.skills.insert(we_core::scale::SkillId::SURGERY, 70);
    let kind = we_contracts::scales::ItemKind::Misc;
    let mut it = we_links::SceneItem::new(BANDAGE, "bandage", kind, 0.1);
    it.holder = Some(ha);
    assert!(run.scene.items.insert(BANDAGE, it).is_none());
    e.scenes.insert(id, run);
    side_by_side(&mut e, id, h, c);
    (e, id, h, c, foe)
}

/// REQ-BODY-10: a bandage in the fight slows the wound of the world's body by the factor of the
/// degree the helper rolled, after a failed check too, and the fight and the body agree on it.
#[test]
fn a_fight_bandage_slows_the_same_wound_in_the_body_and_in_the_fight() {
    use we_contracts::body::Wound;
    use we_contracts::effect::Effect;
    use we_contracts::scales::AidKind;
    use we_core::scale::Degree;
    const BLEED: f64 = 60.0;
    // Whether the check succeeded, of the bandages that slowed the wound.
    let mut seen: BTreeSet<bool> = BTreeSet::new();
    for n in 0..40 {
        if seen.len() == 2 {
            break;
        }
        let (mut e, id, h, c, foe) = bandager_patient_foe(n, BLEED);
        let ca = ActorId::Person(c);
        let ha = ActorId::Person(h);
        let pos0 = e.scenes[&id]
            .scene
            .fight
            .as_ref()
            .unwrap()
            .arena
            .pos
            .clone();
        set_wait_all(&mut e, &[h, c, foe]);
        set_fight(&mut e, h, "bandage", c);
        let mut degree_opt = None;
        for _ in 0..25 {
            if !e.scenes.contains_key(&id) {
                break;
            }
            // This test checks the bandage factor on body and sheet, not morale flight: keep both beside each other.
            if let Some(f) = e.scenes.get_mut(&id).unwrap().scene.fight.as_mut() {
                f.forced.clear();
                for st in f.status.values_mut() {
                    st.remove(&we_contracts::scales::FightStatus::Panic);
                    st.remove(&we_contracts::scales::FightStatus::Fled);
                }
                for a in [ha, ca] {
                    if let Some(p) = pos0.get(&a) {
                        f.arena.pos.insert(a, p.clone());
                    }
                }
            }
            threatens(&mut e, id, foe, c);
            e.resolve_moment(id).unwrap();
            e.commit(false, false).unwrap();
            let aids: Vec<Degree> = e
                .god()
                .events_of::<SimEvent>()
                .unwrap()
                .into_iter()
                .filter_map(|ev| match ev {
                    SimEvent::Applied { effect, .. } => match *effect {
                        Effect::Aid {
                            who,
                            wound: WoundId(1),
                            kind: AidKind::Bandage,
                            degree,
                        } if who == ca => Some(degree),
                        _ => None,
                    },
                    _ => None,
                })
                .collect();
            if let [degree] = aids[..] {
                degree_opt = Some(degree);
                break;
            }
            if aids.len() > 1 {
                panic!("scene {n}: more than one bandage of the wound: {aids:?}");
            }
            set_wait_all(&mut e, &[h, c, foe]);
        }
        let Some(degree) = degree_opt else {
            panic!("scene {n}: bandage never reached the body");
        };
        let factor = we_body::bleeding::bandage_bleed_factor(3, degree);
        let bleed = |ws: &[Wound]| {
            ws.iter()
                .find(|w| w.id == WoundId(1))
                .map(|w| w.bleed_ml_min)
                .unwrap()
        };
        let own: Vec<Wound> = body(&e, c).wounds.iter().map(Wound::from).collect();
        let synced = &e.scenes[&id].scene.fight.as_ref().unwrap().bodies[&ca].wounds;
        // The body step ages the wound; it does not change this rate.
        for (whose, ws) in [("body", &own), ("synced sheet", synced)] {
            let got = bleed(ws);
            assert!(
                (got - BLEED * factor).abs() < 1e-9,
                "scene {n}, {whose}, {degree:?}: {got}"
            );
        }
        assert_eq!(synced, &own, "scene {n}");
        if factor < 1.0 {
            seen.insert(degree.is_success());
        }
    }
    assert_eq!(
        seen,
        BTreeSet::from([false, true]),
        "one failure and one success"
    );
}

/// The gap of a fear save that cannot be made.
const SAVE: &str = "fight.morale.save";

/// A link that notes a gap and then refuses the start of the scene.
struct RefusesStart;

/// A link that tells of a shock death in the fight, as the fight link does.
struct KillsByShock(ActorId);

mod wounds_and_flight;

mod deaths_and_gaps;
