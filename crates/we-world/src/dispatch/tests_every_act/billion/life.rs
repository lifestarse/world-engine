//! A life of some dozens of acts one after another, each chosen among those the judge lets him do there and then, with time between them,
//! through the door a controller has. After every act the books of the world are looked over, and now and then it is saved and opened.
use super::borders::*;
use super::*;
use we_contracts::control::Observation;
use we_invariants::below_zero;
use we_invariants::known::unknown;
use we_invariants::Ledger;

/// Classes he thinks of for one step.
const THOUGHT_OF: usize = 120;
/// The world is saved and opened after so many steps.
const SAVED_EVERY: usize = 9;
/// Who cannot decide for so long has no more steps: he lies senseless, or is at something that takes days.
const WAITS_H: i64 = 24;

/// A row of numbers that follows from the number of the life.
struct Draw(u64);

impl Draw {
    fn below(&mut self, n: usize) -> usize {
        self.0 = mixed(self.0);
        (self.0 % n as u64) as usize
    }

    fn of<'a, T>(&mut self, all: &'a [T]) -> Option<&'a T> {
        (!all.is_empty()).then(|| &all[self.below(all.len())])
    }
}

/// What he has decided to do.
struct Deed {
    cls: ClassId,
    about: Vec<(Role, EntityRef)>,
    asked: Asked,
    words: String,
}

/// The books of the world as it is. What was amiss when the life began (things laid down by the test) is no fault of his acts.
#[derive(Default)]
pub(super) struct Books {
    matter: Option<Ledger>,
    known: BTreeSet<String>,
}

impl Books {
    /// What is amiss now and was not before: the code and the words of each.
    pub(super) fn look(&mut self, e: &World) -> Vec<(&'static str, String)> {
        let st = e.god().state();
        let state = match we_core::canon::to_value(st) {
            Ok(state) => state,
            Err(why) => return vec![("a number that is none", why.to_string())],
        };
        let matter = borders::matter(&state);
        let mut rows = Vec::new();
        let mut all = |code: &'static str, found: Vec<String>| {
            rows.extend(found.into_iter().map(|f| (code, f)));
        };
        if let Some(was) = self.matter.replace(matter.clone()) {
            all("matter does not balance", was.unbalanced(&matter, 0));
        }
        all("money and goods do not balance", faults_of_books(st));
        all("things on nobody or of no mass", lost_things(st));
        all("tools that are not counted", uncounted_tools(st));
        all("an amount below zero", below_zero(&state, &AMOUNTS));
        rows.retain(|(_, f)| self.known.insert(f.clone()));
        rows
    }
}

/// What he can act on: what he sees, holds and has in store, each with its key.
fn around(b: &Bench, obs: &Observation) -> Vec<(EntityRef, HKey)> {
    let seen = obs.seen.iter().map(|s| s.who);
    let held = obs.me.held.iter().map(|h| EntityRef::Thing(h.thing));
    let stored = obs.stores.iter().map(|s| EntityRef::Thing(s.thing));
    let session = &b.h.e.sessions[&b.h.c];
    let all: BTreeSet<EntityRef> = seen.chain(held).chain(stored).collect();
    let keyed = all.into_iter().filter_map(|r| {
        let (EntityRef::Known(h) | EntityRef::Stranger(h) | EntityRef::Thing(h)) = r else {
            return None;
        };
        Some((r, session.resolve(h.0)?))
    });
    keyed
        .filter(|(_, k)| matches!(k, HKey::Actor(_) | HKey::Item(_) | HKey::Lot { .. }))
        .collect()
}

fn word(b: &Bench, key: &HKey) -> String {
    match key {
        HKey::Actor(ActorId::Person(p)) if *p == b.h.other => "the other".to_string(),
        HKey::Item(i) => {
            let it = b.h.e.st.items.get(*i);
            it.map_or("a thing that is gone".to_string(), |it| {
                it.spec.as_str().to_string()
            })
        }
        HKey::Lot { no, .. } => format!("{} in a store", makeup::spec_at(*no).unwrap()),
        other => format!("{other:?}"),
    }
}

/// An act the judge lets him do now, or None when nothing he thought of was possible.
fn choose(b: &mut Bench, obs: &Observation, r: &mut Draw) -> Option<Deed> {
    let all = around(b, obs);
    let things: Vec<&(EntityRef, HKey)> = all
        .iter()
        .filter(|(_, k)| matches!(k, HKey::Item(_)))
        .collect();
    let people: Vec<&(EntityRef, HKey)> = all
        .iter()
        .filter(|(_, k)| matches!(k, HKey::Actor(_)))
        .collect();
    for _ in 0..5 {
        let mut about: Vec<(Role, &(EntityRef, HKey))> = Vec::new();
        if r.below(6) > 0 {
            about.extend(r.of(&all).map(|x| (Role::Patient, x)));
        }
        if matches!(about.first(), Some((_, (_, HKey::Item(_))))) {
            about.extend(match r.below(6) {
                0 => r.of(&people).map(|x| (Role::Recipient, *x)),
                1 => r.of(&things).map(|x| (Role::Instrument, *x)),
                2 => r.of(&things).map(|x| (Role::Material, *x)),
                _ => None,
            });
        }
        let first = about.first().map(|(_, x)| x.1);
        if about.len() == 2 && about[0].1 == about[1].1 {
            about.pop();
        }
        let mut asked = Asked {
            people: Vec::new(),
            things: Vec::new(),
            roles: Vec::new(),
            stored: None,
        };
        for (role, (_, key)) in &about {
            match key {
                HKey::Actor(a) => {
                    asked.people.push(*a);
                    asked.roles.push((*role, TargetRef::Actor(*a)));
                }
                HKey::Item(i) => {
                    asked.things.push(*i);
                    asked.roles.push((*role, TargetRef::Item(*i)));
                }
                _ => {}
            }
        }
        if let Some(HKey::Lot { at, no }) = first {
            asked.stored = Some((at, SpecKey::new(makeup::spec_at(no).unwrap()).unwrap()));
        }
        let from = r.below(obs.classes.len());
        let step = 1 + 2 * r.below(obs.classes.len() / 2);
        let thought = (0..THOUGHT_OF).map(|k| &obs.classes[(from + k * step) % obs.classes.len()]);
        let thought: BTreeSet<&ClassId> = thought.collect();
        let mut may = Vec::new();
        b.judge_of(&asked, thought.into_iter(), |_, cls, answer| {
            if answer.is_ok() {
                may.push(cls.clone());
            }
        });
        if let Some(cls) = r.of(&may) {
            let words = about
                .iter()
                .map(|(role, (_, k))| format!("{role:?} {}", word(b, k)));
            return Some(Deed {
                cls: cls.clone(),
                words: words.collect::<Vec<_>>().join(", "),
                about: about.iter().map(|(role, (r, _))| (*role, *r)).collect(),
                asked,
            });
        }
    }
    None
}

/// Goes on until he is asked what he does, or not at all: he died, or cannot decide for a day.
fn asked_again(b: &mut Bench) -> Result<bool, String> {
    let c = b.h.c;
    for _ in 0..WAITS_H {
        if b.h.e.waiting().contains(&c) {
            return Ok(true);
        }
        if b.h.e.sessions.get(&c).is_none_or(|s| s.died) {
            return Ok(false);
        }
        let went = b.h.e.run_until_decision(Span::hours(1));
        went.map_err(|e| e.to_string())?;
    }
    Ok(false)
}

/// Saves the world and opens it: by its log since the last snapshot, or by a snapshot of now. A planet and laws that were
/// put in by the test are in no save and have to be put in again.
fn saved_and_opened(b: &mut Bench, by_log: bool) -> Result<(), String> {
    let model = b.h.e.or.model.clone();
    if !by_log || model.is_some() || no_times(b.ground) {
        b.h.e.save_point().map_err(|e| e.to_string())?;
    }
    let was = b.h.e.fingerprint().map_err(|e| e.to_string())?;
    let store = b.h.e.record.store().clone();
    let mut e = Engine::open(store, None).map_err(|e| e.to_string())?;
    e.or.model = model;
    let is = e.fingerprint().map_err(|e| e.to_string())?;
    // What was worked out of the laws so far is not worked out again.
    e.or.matter = b.h.e.or.matter.take();
    b.h.e = e;
    (is == was)
        .then_some(())
        .ok_or("another fingerprint".to_string())
}

/// The life of this number. `steps`: so many and not as many as its number says; `tell` hears what he does.
pub(super) fn live(
    b: &mut Benches,
    nth: u64,
    steps: Option<usize>,
    mut tell: Option<&mut dyn FnMut(String)>,
    out: &mut Found,
) {
    let mut s = block(nth).next().unwrap();
    if BODIES[s.body] == "unconscious" {
        s.body = 0;
    }
    let mut r = Draw(mixed(nth ^ 0x11fe));
    let steps = steps.unwrap_or(20 + r.below(31));
    if let Some(tell) = tell.as_mut() {
        tell(format!("life {nth}: {steps} steps from: {}", s.words()));
    }
    // What he was at when something broke.
    let at = RefCell::new("the beginning".to_string());
    let bench = b.of(&s);
    let run = catch_unwind(AssertUnwindSafe(|| {
        let mut fault = |cls: &str, code: String, words: String| {
            let cause = [format!("life: {cls}"), code, position(&s)];
            out.fault(cause, format!("life {nth}"), words);
        };
        let done = go_through(bench, &s, steps, &mut r, &at, &mut tell, &mut fault);
        out.steps += done;
    }));
    match run {
        Ok(()) => bench.reopened(),
        Err(_) => {
            let said = PANIC.with(|p| p.borrow().clone());
            let words = at.borrow().clone();
            let cls = words.split(' ').next().unwrap_or_default();
            let cause = [
                format!("life: {cls}"),
                format!("panic {said}"),
                position(&s),
            ];
            out.fault(cause, format!("life {nth}"), words.clone());
            b.broken(&s);
        }
    }
}

/// The things that are matter in a lump and nothing of the catalogue.
fn weighed(st: &we_sim::WorldState) -> BTreeSet<ItemId> {
    let all = st.items.iter();
    all.filter(|i| i.lump.is_some() && gear::spec(i.spec.as_str()).is_none())
        .map(|i| i.id)
        .collect()
}

fn go_through(
    b: &mut Bench,
    s: &State,
    steps: usize,
    r: &mut Draw,
    at: &RefCell<String>,
    tell: &mut Option<&mut dyn FnMut(String)>,
    fault: &mut dyn FnMut(&str, String, String),
) -> u64 {
    b.opened();
    b.set(s);
    // What he carries of the catalogue is counted among his goods, as it is with everybody.
    let keys = gear::CATALOG.iter().map(|row| row.key).collect();
    gear::recount(&mut b.h.e.st, b.h.who, &keys);
    b.h.e.save_point().unwrap();
    let mut books = Books::default();
    books.look(&b.h.e);
    let st = b.h.e.god().state();
    let (first, had, was_weighed) = (living(st), things(st), weighed(st));
    let (owned, begun) = (money_and_goods(st), sim_rows(&b.h.e).len());
    let c = b.h.c;
    let mut done = 0;
    for step in 1..=steps {
        match asked_again(b) {
            Ok(true) => {}
            Ok(false) => break,
            Err(why) => {
                fault("the clock", "the world stops".to_string(), why);
                break;
            }
        }
        let obs = b.h.e.observe(c).unwrap();
        let Some(deed) = choose(b, &obs, r) else {
            b.h.e.wait(c, Span::minutes(10)).unwrap();
            continue;
        };
        let cls = deed.cls.as_str();
        let words = format!("{cls} {} (step {step})", deed.words);
        *at.borrow_mut() = words.clone();
        if let Some(tell) = tell.as_mut() {
            tell(format!("{words} at {:?}", b.h.e.st.now));
        }
        let frame = Frame {
            class: deed.cls.clone(),
            roles: deed.about.iter().copied().collect(),
            amount: None,
            topic: None,
            due_days: None,
        };
        let intent = Intent {
            choice: Choice::Free(frame),
            ..Intent::wait()
        };
        match b.h.e.submit(c, intent) {
            Ok(issues) if issues.is_empty() => {}
            Ok(issues) => fault(cls, format!("not taken: {issues:?}"), words.clone()),
            Err(why) => {
                fault(
                    cls,
                    "the world stops".to_string(),
                    format!("{words}: {why}"),
                );
                break;
            }
        }
        done += 1;
        let stood = b.stands();
        let pause = Span::minutes(1 + r.below(90) as i64);
        if let Err(why) = b.h.e.run_until_decision(pause) {
            fault(
                cls,
                "the world stops".to_string(),
                format!("{words}: {why}"),
            );
            break;
        }
        let other = ActorId::Person(b.h.other);
        let other_named = deed.asked.people.contains(&other);
        let results = b.h.e.sessions.get(&c).map(|s| s.inbox.results.clone());
        for x in results.iter().flatten() {
            let Some(why) = x.refusal else { continue };
            if !lost_to_another(&deed.cls, other_named, why)
                && !b.stopped_by_the_world(&deed.asked, &stood, x)
            {
                fault(cls, format!("refused: {}", code_of(why)), words.clone());
            }
        }
        for (code, said) in books.look(&b.h.e) {
            fault(cls, code.to_string(), format!("{words}: {said}"));
        }
        if step % SAVED_EVERY == 0 {
            let by_log = step % (2 * SAVED_EVERY) != 0;
            if let Err(why) = saved_and_opened(b, by_log) {
                let how = if by_log { "the log" } else { "a snapshot" };
                fault(
                    cls,
                    format!("saved and opened by {how}: {why}"),
                    words.clone(),
                );
            }
        }
    }
    let st = b.h.e.god().state();
    let rows = sim_rows(&b.h.e);
    let mut who = roll(&rows);
    who.came.retain(|p| !first.contains(p));
    for said in faults_of_people(&first, st, &who) {
        fault("people", "come or go without a row".to_string(), said);
    }
    let rows = &rows[begun..];
    let mut flows = outside_flows(rows);
    flows.extend(net_of_outside(&owned, &money_and_goods(st)));
    // A thing is gone when an act of the log used it up. What has a weight of its own and is no good of the catalogue (food out of a
    // store, peelings, spilt broth) comes of other matter and goes into it without a row: there the book of matter has every grain.
    let used: BTreeSet<ItemId> = rows.iter().flat_map(|(_, row)| used_up(row)).collect();
    let (mut old, mut new) = (had.clone(), things(st));
    old.retain(|id, _| !used.contains(id) && (new.contains_key(id) || !was_weighed.contains(id)));
    let is_weighed = weighed(st);
    new.retain(|id, _| had.contains_key(id) || !is_weighed.contains(id));
    flows.extend(changed_things(&old, &new, made_things(rows)));
    // A good of the catalogue that is laid down or picked up goes over to the world or comes back; the thing itself is told of above.
    flows.retain(|f| {
        let name = f.strip_prefix("good ").and_then(|f| f.split(':').next());
        name.is_none_or(|name| gear::spec(name).is_none())
    });
    for flow in unknown(&flows) {
        fault(
            "things",
            format!("no known source: {flow}"),
            at.borrow().clone(),
        );
    }
    done
}
