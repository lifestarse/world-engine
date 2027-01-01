//! Every class of act there is, on every sort of thing that lies about in a home, on another person and on nothing: more than ten
//! thousand cases, made out of the catalogue and the world and not written down one by one. A new class and a new thing are
//! in here by themselves.
use super::tests::{tell_laws, with_matter};
use super::*;
use crate::control::ControlMode;
use std::collections::BTreeMap;
use we_contracts::acts::ActFrame;
use we_contracts::control::Handle;
use we_contracts::items::ItemAt;
use we_contracts::scales::{FrameSource, PersonSlot, Role};
use we_core::record::MemStore;

/// Fewer cases than this would mean that the catalogue or the home came out nearly empty.
const CASES: usize = 10_000;
/// Things are taken out of so many homes.
const SEEDS: [u64; 3] = [70, 71, 72];

/// A person who stands at home with free hands, and what an act may be about there.
struct Home {
    e: Engine<MemStore>,
    c: ControllerId,
    who: PersonId,
    other: PersonId,
    /// One thing of each spec.
    things: BTreeMap<String, ItemId>,
}

/// What an act is done to.
#[derive(Clone, Copy, Debug)]
enum About {
    Nothing,
    Other,
    InHand(ItemId),
}

fn home(seed: u64) -> Home {
    let mut spec: we_contracts::genesis::GenesisSpec = serde_json::from_str("{}").unwrap();
    spec.persons = 2;
    let mut e = Engine::genesis(
        we_core::id::WorldSeed(seed),
        &spec,
        crate::config::EngineConfig::bare(),
        MemStore::new(),
    )
    .unwrap();
    tell_laws(&mut e);
    let who = e.info().head.unwrap();
    let other = e.st.people.iter().map(|(id, _)| id).find(|id| *id != who);
    let all: Vec<(String, ItemId)> = {
        let items = e.st.items.iter();
        items
            .map(|it| (it.spec.as_str().to_string(), it.id))
            .collect()
    };
    let things: BTreeMap<String, ItemId> = all.into_iter().collect();
    for id in things.values() {
        if e.st.items.get(*id).is_some_and(|it| it.lump.is_none()) {
            with_matter(&mut e, *id);
        }
    }
    let me = ActorId::Person(who);
    let held: Vec<ItemId> = {
        let on = e.st.items.on(me);
        on.iter()
            .filter(|i| i.at.in_hand_of(me))
            .map(|i| i.id)
            .collect()
    };
    for id in held {
        put(&mut e, id, who, PersonSlot::Bag);
    }
    let c = e.attach(who, ControlMode::External).unwrap();
    Home {
        e,
        c,
        who,
        other: other.unwrap(),
        things,
    }
}

fn put(e: &mut Engine<MemStore>, id: ItemId, who: PersonId, slot: PersonSlot) {
    e.st.items.get_mut(id).unwrap().at = ItemAt::Person {
        slot,
        holder: ActorId::Person(who),
    };
}

/// The answers of the judge of a menu to every class about one thing.
fn judged(h: &Home, about: About) -> Vec<(ClassId, Result<f64, RefuseReason>)> {
    let (people, things) = match about {
        About::Nothing => (vec![], vec![]),
        About::Other => (vec![h.other], vec![]),
        About::InHand(i) => (vec![], vec![i]),
    };
    let look = h.e.look_about(h.who, &people, &things, None).unwrap();
    let target = match about {
        About::Nothing => None,
        About::Other => Some(TargetRef::Actor(ActorId::Person(h.other))),
        About::InHand(i) => Some(TargetRef::Item(i)),
    };
    let patient = target.map(|t| (Role::Patient, RoleFill::Entity(t)));
    let classes = h.e.acts.catalog.class_ids().iter();
    classes
        .map(|cls| {
            let af = ActFrame {
                cls: cls.clone(),
                lemma: None,
                roles: patient.clone().into_iter().collect(),
                unbound: Vec::new(),
                source: FrameSource::Menu,
            };
            (cls.clone(), h.e.judge_free(h.who, &look, &af))
        })
        .collect()
}

/// Goes through every act about everything there is, each from the same state of the home.
fn through_all(mut f: impl FnMut(&mut Home, About, &str)) {
    for seed in SEEDS {
        let mut h = home(seed);
        let start = h.e.st.clone();
        f(&mut h, About::Nothing, "nothing");
        f(&mut h, About::Other, "somebody");
        for (spec, id) in h.things.clone() {
            h.e.st = start.clone();
            put(&mut h.e, id, h.who, PersonSlot::Hand);
            f(&mut h, About::InHand(id), &spec);
        }
    }
}

/// The judge of the menu only looks: asked twice it says the same, a time that is a time, and the world is as it was.
#[test]
fn the_judge_of_every_act_says_the_same_twice_and_changes_nothing() {
    let (mut cases, mut wrong) = (0, Vec::new());
    through_all(|h, about, what| {
        let before = h.e.fingerprint().unwrap();
        let (one, two) = (judged(h, about), judged(h, about));
        cases += one.len();
        for ((cls, a), (_, b)) in one.iter().zip(&two) {
            let sane = a.as_ref().map_or(true, |s| s.is_finite() && *s >= 0.0);
            if a != b || !sane {
                wrong.push(format!("{} on {what}: {a:?}, then {b:?}", cls.as_str()));
            }
        }
        if h.e.fingerprint().unwrap() != before {
            wrong.push(format!("the world changed by looking at {what}"));
        }
    });
    assert!(cases >= CASES, "{cases} cases");
    assert!(
        wrong.is_empty(),
        "{} of {cases}:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// What the judge of the menu lets him do is not refused when he does it in the same instant. It may fail by a roll: that is no
/// refusal.
#[test]
fn what_the_judge_allows_is_not_refused_when_it_is_done() {
    let (mut cases, mut allowed) = (0, 0);
    let mut refused: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    through_all(|h, about, what| {
        let answers = judged(h, about);
        cases += answers.len();
        let stood = h.e.st.clone();
        for (cls, answer) in answers {
            if answer.is_err() {
                continue;
            }
            allowed += 1;
            let key = match about {
                About::Nothing => None,
                About::Other => Some(HKey::Actor(ActorId::Person(h.other))),
                About::InHand(i) => Some(HKey::Item(i)),
            };
            let target = key.map(|k| {
                let handle = Handle(h.e.sessions.get_mut(&h.c).unwrap().handle(k));
                match about {
                    About::Other => EntityRef::Stranger(handle),
                    _ => EntityRef::Thing(handle),
                }
            });
            let frame = Frame {
                class: cls.clone(),
                roles: target.map(|t| (Role::Patient, t)).into_iter().collect(),
                amount: None,
                topic: None,
                due_days: None,
            };
            let run = h.e.act_through(h.c, h.who, &frame);
            // Somebody else had a say in it, and he lost: nobody could foresee that.
            let lost = Some(RefuseReason::ContestLost);
            if let Some(why) = run.refusal.filter(|_| run.refusal != lost) {
                let key = (cls.as_str().to_string(), format!("{why:?}"));
                refused.entry(key).or_default().push(what.to_string());
            }
            h.e.st = stood.clone();
        }
    });
    assert!(cases >= CASES, "{cases} cases");
    let rows = refused.iter().map(|((cls, why), on)| {
        let first: Vec<&str> = on.iter().take(4).map(String::as_str).collect();
        format!("{cls}: {why}, {} times: {}", on.len(), first.join(", "))
    });
    let rows: Vec<String> = rows.collect();
    assert!(
        rows.is_empty(),
        "{} of {allowed} allowed acts ({cases} cases) were refused, {} sorts:\n{}",
        refused.values().map(Vec::len).sum::<usize>(),
        rows.len(),
        rows.join("\n")
    );
}
