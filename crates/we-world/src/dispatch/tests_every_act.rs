//! Every class of act there is, on every sort of thing that lies about in a home, on another person and on nothing: more than ten
//! thousand cases, made out of the catalogue and the world and not written down one by one. A new class and a new thing are
//! in here by themselves.
mod billion;
mod millions;

use super::tests::{tell_laws, with_matter};
use super::tests_typed::put_fire;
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
    home_on(seed, crate::config::EngineConfig::bare())
}

fn home_on(seed: u64, cfg: crate::config::EngineConfig) -> Home {
    let mut spec: we_contracts::genesis::GenesisSpec = serde_json::from_str("{}").unwrap();
    spec.persons = 2;
    let store = MemStore::new();
    let mut e = Engine::genesis(we_core::id::WorldSeed(seed), &spec, cfg, store).unwrap();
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
        About::Other => (vec![ActorId::Person(h.other)], vec![]),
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
            let answer = h.e.judge_free(h.who, &look, &af);
            (cls.clone(), answer.map(|may| may.seconds()))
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

/// The acts that ask another for something, who may say no.
const ASKS_ANOTHER: [&str; 6] = [
    "talk_society.marry",
    "talk_society.challenge",
    "talk_society.reconcile",
    "talk_society.apologize",
    "talk_society.request",
    "things_exchange.borrow",
];

/// Somebody else had a say in it, and he lost or was told no: nobody could foresee that.
fn lost_to_another(cls: &ClassId, other_named: bool, why: RefuseReason) -> bool {
    let asks = other_named && ASKS_ANOTHER.contains(&cls.as_str());
    why == RefuseReason::ContestLost || why == RefuseReason::OtherRefused && asks
}

/// Does an act about things and persons, and gives why it was refused, when it was not for the will of another
/// (`lost_to_another`).
fn refusal(h: &mut Home, cls: &ClassId, about: &[(Role, HKey)]) -> Option<RefuseReason> {
    let other_named = (about.iter()).any(|(_, key)| *key == HKey::Actor(ActorId::Person(h.other)));
    let why = done(h, cls, about).refusal;
    why.filter(|why| !lost_to_another(cls, other_named, *why))
}

fn done(h: &mut Home, cls: &ClassId, about: &[(Role, HKey)]) -> FreeRun {
    let frame = frame_of(h, cls, about);
    h.e.act_through(h.c, h.who, &frame)
}

/// The act as a controller names it.
fn frame_of(h: &mut Home, cls: &ClassId, about: &[(Role, HKey)]) -> Frame {
    let session = h.e.sessions.get_mut(&h.c).unwrap();
    let named = about.iter().map(|(role, key)| {
        let handle = Handle(session.handle(key.clone()));
        let target = match key {
            HKey::Actor(_) => EntityRef::Stranger(handle),
            _ => EntityRef::Thing(handle),
        };
        (*role, target)
    });
    Frame {
        class: cls.clone(),
        roles: named.collect(),
        amount: None,
        topic: None,
        due_days: None,
    }
}

/// Who is unconscious does nothing: no act there is, about nothing, another person, a thing or food, also laid into the store of his
/// home. The judge says so, and so does the doing. A sleeper sleeps on or gets up, and nothing else; his menu has the way out of it.
#[test]
fn nobody_acts_without_his_senses() {
    use we_contracts::effect::{FoodAt, Party};
    let (mut cases, mut wrong) = (0, BTreeMap::<String, Vec<String>>::new());
    let mut wakes = std::collections::BTreeSet::new();
    for how in ["unconscious", "asleep"] {
        let mut h = home(SEEDS[0]);
        let foods = ["bread", "meat", "berries"]
            .map(|food| (food.to_string(), billion::thing(&mut h, food)));
        let things: Vec<(String, ItemId)> = (h.things.clone().into_iter().step_by(2))
            .chain(foods)
            .collect();
        let who = h.who;
        millions::condition(&mut h, who, how);
        if how == "asleep" {
            let menu = h.e.observe(h.c).unwrap().menu;
            let rows: Vec<&str> = menu.iter().map(|m| m.verb.as_str()).collect();
            assert!(rows.contains(&"stand"), "{rows:?}");
        }
        // To sleep on.
        let sleeps = |e: &Engine<MemStore>, cls: &ClassId| {
            let plan = e.acts.catalog.class(cls).map(|c| &c.plan);
            how == "asleep"
                && plan.is_some_and(|p| p.iter().all(|s| s.prim == we_acts::Prim::Sleep))
        };
        let other = HKey::Actor(ActorId::Person(h.other));
        let purse = we_sim::household::purse_head(&h.e.st, h.who).unwrap_or(h.who);
        let at = FoodAt::Of(Party::Person(purse));
        let no = we_contracts::makeup::spec_no("bread").unwrap();
        let store = (Role::Destination, HKey::Lot { at, no });
        let mut about = vec![
            ("nothing".to_string(), About::Nothing, vec![]),
            (
                "somebody".to_string(),
                About::Other,
                vec![(Role::Patient, other)],
            ),
        ];
        for (spec, id) in things {
            let it = (Role::Patient, HKey::Item(id));
            about.push((spec.clone(), About::InHand(id), vec![it.clone()]));
            if we_contracts::makeup::is_food(&spec) {
                about.push((
                    format!("{spec} into the store"),
                    About::InHand(id),
                    vec![it, store.clone()],
                ));
            }
        }
        let stood = h.e.st.clone();
        for (what, one, roles) in about {
            if let About::InHand(id) = one {
                put(&mut h.e, id, h.who, PersonSlot::Hand);
            }
            let stands = h.e.st.clone();
            for (cls, answer) in judged(&h, one) {
                cases += 1;
                let sleeps = sleeps(&h.e, &cls);
                let mut note = |whose: &str| {
                    let row = format!("{}: {whose} {how}", cls.as_str());
                    wrong.entry(row).or_default().push(what.clone());
                };
                let run = done(&mut h, &cls, &roles);
                let body = h.e.st.people.get(h.who).and_then(|p| p.body.as_ref());
                let up = body.is_some_and(|b| b.vit.conscious() && !b.asleep());
                if up && run.done && answer.is_ok() {
                    wakes.insert(cls.as_str().to_string());
                } else if !sleeps {
                    // Who may get up may still not do it about everything.
                    if answer.is_ok() && !wakes.contains(cls.as_str()) {
                        note("allowed to who is");
                    }
                    if run.refusal.is_none() {
                        note("done by who is");
                    }
                }
                h.e.st = stands.clone();
            }
            h.e.st = stood.clone();
        }
    }
    assert!(cases >= CASES, "{cases} cases");
    let rows = wrong.iter().map(|(row, on)| {
        format!(
            "{row}, {} times: {}",
            on.len(),
            on[..on.len().min(4)].join(", ")
        )
    });
    let rows: Vec<String> = rows.collect();
    assert!(
        rows.is_empty(),
        "{} sorts in {cases} cases:\n{}",
        rows.len(),
        rows.join("\n")
    );
    assert_eq!(Vec::from_iter(wakes), ["body_care.get_up"]);
}

/// The same holds for the food in the store of his home, which he has not yet in his hand: every act about every sort of
/// it, beside a cold hearth and beside a fire. Judging it leaves the world as it was. He can cook what is there: the pot
/// stands beside him.
#[test]
fn what_the_judge_allows_with_food_out_of_the_store_is_not_refused() {
    use we_contracts::effect::{FoodAt, Party};
    let (mut allowed, mut cooked, mut wrong) = (0, 0, Vec::new());
    for (seed, fire) in SEEDS.into_iter().flat_map(|s| [(s, false), (s, true)]) {
        let mut h = home(seed);
        let here = h.e.here_now(h.who).unwrap();
        if fire {
            put_fire(&mut h.e, h.who, here, true);
        }
        let purse = we_sim::household::purse_head(&h.e.st, h.who).unwrap_or(h.who);
        let at = FoodAt::Of(Party::Person(purse));
        assert_eq!(h.e.store_out_of_reach(h.who, at), None);
        let larder = &h.e.st.people.get(purse).unwrap().econ.larder;
        let foods: BTreeSet<_> = larder.0.iter().map(|lot| lot.spec.clone()).collect();
        assert!(!foods.is_empty());
        let classes = h.e.acts.catalog.class_ids().clone();
        for food in foods {
            let before = h.e.fingerprint().unwrap();
            let judged: Vec<ClassId> = (classes.iter())
                .filter(|cls| h.e.judge_stored(h.who, cls, at, &food).is_ok())
                .cloned()
                .collect();
            if h.e.fingerprint().unwrap() != before {
                wrong.push(format!("the world changed by judging {}", food.as_str()));
            }
            let no = we_contracts::makeup::spec_no(food.as_str()).unwrap();
            let stood = h.e.st.clone();
            for cls in judged {
                allowed += 1;
                cooked += usize::from(cls.as_str() == "food.cook");
                if let Some(why) = refusal(&mut h, &cls, &[(Role::Patient, HKey::Lot { at, no })]) {
                    wrong.push(format!("{} on {}: {why:?}", cls.as_str(), food.as_str()));
                }
                h.e.st = stood.clone();
            }
        }
    }
    assert!(cooked > 0, "nobody could cook");
    assert!(
        wrong.is_empty(),
        "{} of {allowed}:\n{}",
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
            let about: Vec<_> = key.map(|k| (Role::Patient, k)).into_iter().collect();
            if let Some(why) = refusal(h, &cls, &about) {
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

/// Who looks what he could cook knows it as everybody does: the laws are asked how long this very piece takes only when he
/// puts it over the fire.
#[test]
fn a_look_at_the_kitchen_does_not_ask_the_laws_about_the_very_piece() {
    let mut h = home(SEEDS[0]);
    let heard = Arc::new(crate::ahead::tests::Heard(
        h.e.or.matter.clone().unwrap(),
        Default::default(),
    ));
    h.e.or.matter = Some(heard.clone());
    let here = h.e.here_now(h.who).unwrap();
    put_fire(&mut h.e, h.who, here, true);
    let (cook, food) = ("food.cook", "groceries");
    let (cook, food) = (
        ClassId::new(cook).unwrap(),
        we_contracts::keys::SpecKey::new(food).unwrap(),
    );
    let purse = we_sim::household::purse_head(&h.e.st, h.who).unwrap_or(h.who);
    let at = we_contracts::effect::FoodAt::Of(we_contracts::effect::Party::Person(purse));
    let no = we_contracts::makeup::spec_no(food.as_str()).unwrap();
    let over_fire = || {
        let asked = heard.take();
        let hot = |q: &String| q.starts_with("hot") || q.starts_with("heat");
        asked.into_iter().filter(hot).count()
    };
    let may = h.e.judge_stored(h.who, &cook, at, &food).unwrap();
    assert!(may.seconds() > 60.0, "{may:?}");
    over_fire();
    // A little warmer it is another piece for the laws and the same food for him.
    for k in 1..4 {
        let p = h.e.st.people.get_mut(purse).unwrap();
        for lot in &mut p.econ.larder.0 {
            lot.lump.kelvin = Some(285.0 + 0.1 * f64::from(k));
        }
        assert_eq!(h.e.judge_stored(h.who, &cook, at, &food), Ok(may));
        assert_eq!(over_fire(), 0);
    }
    let why = refusal(&mut h, &cook, &[(Role::Patient, HKey::Lot { at, no })]);
    assert_eq!(why, None);
    assert!(over_fire() > 0);
}
