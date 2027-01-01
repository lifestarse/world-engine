//! Millions of cases and no two the same: every class of act, on every sort of thing, on another and on nothing, with a second
//! thing in a second role, by a person in every condition and in every setting of his home. Each thread has worlds of its own.
//! It is on the slow list (.config/nextest.toml).
use super::super::tests::{native_planet, people_of};
use super::*;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use we_contracts::effect::{FoodAt, Party};
use we_contracts::keys::{SpeciesId, WoundId};
use we_contracts::scales::{PlaceSlot, Posture, WoundKind};
use we_core::scale::BodyPart;
use we_core::time::{Instant, Span};

/// The test is not worth its time with fewer cases.
const MILLIONS: usize = 3_000_000;
/// Of the allowed acts beside those of a healthy person by day about one thing, one in so many is done.
const DONE_OF: u64 = 12;
/// The roles a second thing stands in.
const SECOND: [Role; 3] = [Role::Instrument, Role::Material, Role::Destination];
/// Native peoples with a body unlike a human's, by species id.
pub(super) const PEOPLES: [(u64, &str); 4] = [
    (81, "flyer"),
    (82, "many_legged"),
    (83, "burrower"),
    (84, "plantlike"),
];
/// The conditions of a person before the peoples.
const CONDITIONS: [&str; 10] = [
    "healthy",
    "tired",
    "hungry",
    "hurt_hand",
    "lying",
    "asleep",
    "unconscious",
    "full_hands",
    "child",
    "illiterate",
];

/// How a person is and what is around him.
#[derive(Clone, Copy, Debug)]
struct State {
    /// A condition, or after them a people.
    who: usize,
    night: bool,
    frost: bool,
    fire: bool,
    /// The thing lies beside him and is not in his hand.
    beside: bool,
}

impl State {
    fn all() -> Vec<State> {
        let mut out = Vec::new();
        for who in 0..CONDITIONS.len() + PEOPLES.len() {
            for n in 0..16_u8 {
                out.push(State {
                    who,
                    night: n & 1 != 0,
                    frost: n & 2 != 0,
                    fire: n & 4 != 0,
                    beside: n & 8 != 0,
                });
            }
        }
        out
    }

    fn name(&self) -> &'static str {
        let people = || PEOPLES[self.who - CONDITIONS.len()].1;
        CONDITIONS.get(self.who).copied().unwrap_or_else(people)
    }

    /// The cases of `tests_every_act`: each allowed one of them is done.
    fn plain(&self) -> bool {
        self.who == 0 && !self.night && !self.frost && !self.fire && !self.beside
    }
}

/// What one thread found.
#[derive(Default)]
struct Found {
    cases: usize,
    allowed: usize,
    done: usize,
    /// The judge contradicts himself, gives no time, changes the world or lets the senseless act.
    wrong: BTreeMap<String, usize>,
    /// Allowed and then refused: by class and reason the number, the conditions and one case in words.
    refused: BTreeMap<(String, String), (usize, BTreeSet<&'static str>, String)>,
}

impl Found {
    fn add(&mut self, other: Found) {
        self.cases += other.cases;
        self.allowed += other.allowed;
        self.done += other.done;
        for (k, n) in other.wrong {
            *self.wrong.entry(k).or_default() += n;
        }
        for (k, (n, who, one)) in other.refused {
            let row = self.refused.entry(k).or_insert((0, BTreeSet::new(), one));
            row.0 += n;
            row.1.extend(who);
        }
    }

    fn refuse(&mut self, cls: &ClassId, why: RefuseReason, s: &State, what: &str) {
        let key = (cls.as_str().to_string(), format!("{why:?}"));
        let first = || (0, BTreeSet::new(), format!("{what}, {s:?}"));
        let row = self.refused.entry(key).or_insert_with(first);
        row.0 += 1;
        row.1.insert(s.name());
    }
}

/// The home of a seed with its head in this state.
fn home_in(s: &State, seed: u64, planet: &Arc<we_cosmos::PlanetModel>) -> Home {
    let mut h = home(seed);
    h.e.or.weather = Some(Arc::new(crate::genesis::ConstWeather(
        we_sim::oracles::WeatherSample {
            air_c: if s.frost { -20.0 } else { 16.0 },
            rh: 0.6,
            wind_m_s: 2.0,
            cloud: 0.4,
            precip_mm_h: 0.0,
            snow_mm_h: 0.0,
            fog: false,
        },
    )));
    h.e.or.bare_lux = Some(if s.night { 0.0 } else { 10_000.0 });
    let here = h.e.here_now(h.who).unwrap();
    if s.fire {
        put_fire(&mut h.e, h.who, here, true);
    }
    let people = PEOPLES.iter().any(|(_, people)| *people == s.name());
    let who = h.who;
    condition(&mut h, who, if people { "healthy" } else { s.name() });
    if people {
        h.e.st.now = native(&mut h, s.name(), planet)[usize::from(s.night)];
    }
    h
}

/// Makes the head of the home one of a native people of this planet. Gives the lightest hour of its next 24 and the darkest: a
/// world with a planet has the light of its own sky.
pub(super) fn native(
    h: &mut Home,
    people: &str,
    planet: &Arc<we_cosmos::PlanetModel>,
) -> [Instant; 2] {
    let id = PEOPLES.iter().find(|(_, name)| *name == people).unwrap().0;
    h.e.or.model = Some(Arc::clone(planet));
    let core = &mut h.e.st.people.get_mut(h.who).unwrap().core;
    core.species = Some(SpeciesId(id));
    let site = core.site;
    let hours = (0..24).map(|x| h.e.st.now.saturating_add(Span::minutes(60 * x)));
    let lit = |at: &Instant| h.e.lux_of(site, *at).unwrap();
    let by_light = |a: &Instant, b: &Instant| lit(a).total_cmp(&lit(b));
    let (day, night) = (hours.clone().max_by(by_light), hours.min_by(by_light));
    [day.unwrap(), night.unwrap()]
}

/// Brings a person into this condition.
pub(super) fn condition(h: &mut Home, who: PersonId, name: &str) {
    let now = h.e.st.now;
    let things: Vec<ItemId> = h.things.values().copied().collect();
    let ctx = h.e.st.step_ctx(who, now);
    let p = h.e.st.people.get_mut(who).unwrap();
    p.literacy = Some(2);
    let b = p.body.as_mut().unwrap();
    let t = b.now_min();
    let hurt = |b: &mut we_body::body::Body, part: BodyPart| {
        let id = WoundId(900 + part as u64);
        let mut w = we_body::types::Wound::new(id, part, WoundKind::Cut, 4, 5.0, now);
        w.limb_told = 2;
        b.wounds.push(w);
    };
    match name {
        "healthy" => {}
        "tired" => {
            b.effort.w_bal_j = 0.0;
            b.needs.sleep = we_body::needs::SleepAnchor::awake(t - 3_000.0, 0.2);
        }
        "sleepless" => b.needs.sleep = we_body::needs::SleepAnchor::awake(t - 6_000.0, 0.2),
        "hungry" => {
            b.needs.reserves.gut_kcal = 0.0;
            b.needs.reserves.store_kcal = -6_000.0;
        }
        "wasted" => {
            let r = &mut b.needs.reserves;
            (r.gut_kcal, r.store_kcal) = (0.0, -2_000.0);
            (r.fat_kg, r.lean_kg) = (0.1 * r.fat_kg, 0.7 * r.lean0_kg);
        }
        "thirsty" => b.needs.reserves.water_def_ml = 2_500.0,
        "parched" => b.needs.reserves.water_def_ml = 6_000.0,
        "drunk" => b.intox.bac_g_l = 2.0,
        "hurt_hand" => {
            hurt(b, BodyPart::RightArm);
            assert_eq!(b.hands_work(), [false, true]);
        }
        "hurt_hands" => {
            hurt(b, BodyPart::RightArm);
            hurt(b, BodyPart::LeftArm);
            assert_eq!(b.hands_work(), [false, false]);
        }
        "hurt_leg" => hurt(b, BodyPart::LeftLeg),
        "numb_hands" => b.thermal.hand_exposure = 1.0,
        "lying" => b.posture = Posture::LieDown,
        "asleep" => {
            b.fall_asleep(None, None, &ctx, &mut Vec::new());
            assert!(b.asleep());
        }
        "unconscious" => {
            b.vit.loc_cause = Some(we_body::types::LocCause::Shock);
            b.posture = Posture::LieDown;
            assert!(!b.vit.conscious());
        }
        "full_hands" => {
            for id in things.iter().take(2) {
                put(&mut h.e, *id, who, PersonSlot::Hand);
            }
        }
        "child" => {
            b.profile.age = 7.0;
            p.core.born = now - Span::years(7).unwrap();
        }
        "illiterate" => p.literacy = Some(0),
        _ => panic!("{name}"),
    }
}

/// A mixing of a number that spreads the sample evenly (splitmix64).
pub(super) fn mixed(n: u64) -> u64 {
    let z = n.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// Every act in one state.
fn through_state(nth: usize, s: &State, planet: &Arc<we_cosmos::PlanetModel>) -> Found {
    let mut out = Found::default();
    let mut h = home_in(s, SEEDS[nth % SEEDS.len()], planet);
    let here = h.e.here_now(h.who).unwrap();
    let classes: Vec<ClassId> = h.e.acts.catalog.class_ids().iter().cloned().collect();
    let things: Vec<(String, ItemId)> = h.things.clone().into_iter().collect();
    // Without a thing nothing lies beside him: that state is the one with the thing in the hand.
    let bare = [
        ("nothing", None),
        ("somebody", Some(ActorId::Person(h.other))),
    ];
    let bare = bare.into_iter().filter(|_| !s.beside);
    let bare = bare.map(|(name, a)| (name.to_string(), a.map(TargetRef::Actor)));
    let named = things
        .iter()
        .map(|(spec, i)| (spec.clone(), Some(TargetRef::Item(*i))));
    let abouts: Vec<(String, Option<TargetRef>)> = bare.chain(named).collect();
    let start = h.e.st.clone();
    let mut keys: BTreeSet<(String, Option<Role>, String)> = BTreeSet::new();
    for (k, (what, target)) in abouts.iter().enumerate() {
        h.e.st = start.clone();
        if let Some(TargetRef::Item(i)) = target {
            if s.beside {
                h.e.st.items.get_mut(*i).unwrap().at = ItemAt::Place {
                    slot: PlaceSlot::Place,
                    holder: here,
                    pos: None,
                };
            } else {
                put(&mut h.e, *i, h.who, PersonSlot::Hand);
            }
        }
        let stood = h.e.st.clone();
        // The second things go round all there are from state to state.
        let other = |r: usize| {
            let from = nth * SECOND.len() + k + r;
            let all = (0..things.len()).map(|x| &things[(from + x) % things.len()]);
            all.into_iter().find(|(spec, _)| spec != what).unwrap()
        };
        let seconds = SECOND
            .iter()
            .enumerate()
            .map(|(r, role)| Some((*role, other(r))));
        for second in std::iter::once(None).chain(seconds) {
            let named = second.map_or(String::new(), |(_, t)| t.0.clone());
            if !keys.insert((what.clone(), second.map(|x| x.0), named.clone())) {
                continue;
            }
            let mut ids: Vec<ItemId> = second.iter().map(|(_, t)| t.1).collect();
            let mut roles: Vec<(Role, TargetRef)> = Vec::new();
            roles.extend(target.clone().map(|t| (Role::Patient, t)));
            roles.extend(second.map(|(r, t)| (r, TargetRef::Item(t.1))));
            let mut people = Vec::new();
            match target {
                Some(TargetRef::Actor(a)) => people.push(*a),
                Some(TargetRef::Item(i)) => ids.push(*i),
                _ => {}
            }
            let mut may = Vec::new();
            // The acts done before have given names to what they were about.
            let before = h.e.fingerprint().unwrap();
            {
                let look = h.e.look_about(h.who, &people, &ids, None).unwrap();
                for (n, cls) in classes.iter().enumerate() {
                    let fills = roles.iter().map(|(r, t)| (*r, RoleFill::Entity(t.clone())));
                    let af = ActFrame {
                        cls: cls.clone(),
                        lemma: None,
                        roles: fills.collect(),
                        unbound: Vec::new(),
                        source: FrameSource::Menu,
                    };
                    let ask = || h.e.judge_free(h.who, &look, &af).map(|m| m.seconds());
                    let (one, two) = (ask(), ask());
                    out.cases += 1;
                    let sane = one.as_ref().map_or(true, |s| s.is_finite() && *s >= 0.0);
                    if one != two || !sane {
                        let row = format!("{}: {one:?}, then {two:?}", cls.as_str());
                        *out.wrong.entry(row).or_default() += 1;
                    }
                    if one.is_err() {
                        continue;
                    }
                    out.allowed += 1;
                    if s.name() == "unconscious" {
                        let row = format!("{} by the senseless", cls.as_str());
                        *out.wrong.entry(row).or_default() += 1;
                    }
                    let nr = ((nth as u64) << 40) | ((keys.len() as u64) << 20) | n as u64;
                    if (s.plain() && second.is_none()) || mixed(nr) % DONE_OF == 0 {
                        may.push(cls);
                    }
                }
            }
            if h.e.fingerprint().unwrap() != before {
                let row = format!("the world changed by looking at {what}");
                *out.wrong.entry(row).or_default() += 1;
            }
            let about: Vec<(Role, HKey)> = roles
                .iter()
                .map(|(r, t)| match t {
                    TargetRef::Actor(a) => (*r, HKey::Actor(*a)),
                    TargetRef::Item(i) => (*r, HKey::Item(*i)),
                    other => panic!("{other:?}"),
                })
                .collect();
            for cls in may {
                out.done += 1;
                if let Some(why) = refusal(&mut h, cls, &about) {
                    let second = second.map_or(String::new(), |(r, t)| format!(" {r:?} {}", t.0));
                    out.refuse(cls, why, s, &format!("{what}{second}"));
                }
                h.e.st = stood.clone();
            }
        }
    }
    if !s.beside {
        h.e.st = start;
        through_store(nth, s, &mut h, &classes, &mut out);
    }
    out
}

/// Every act in one state about the food in the store of his home.
fn through_store(nth: usize, s: &State, h: &mut Home, classes: &[ClassId], out: &mut Found) {
    let purse = we_sim::household::purse_head(&h.e.st, h.who).unwrap_or(h.who);
    let at = FoodAt::Of(Party::Person(purse));
    let larder = &h.e.st.people.get(purse).unwrap().econ.larder;
    let foods: BTreeSet<_> = larder.0.iter().map(|lot| lot.spec.clone()).collect();
    let stood = h.e.st.clone();
    for (k, food) in foods.iter().enumerate() {
        let no = we_contracts::makeup::spec_no(food.as_str()).unwrap();
        let before = h.e.fingerprint().unwrap();
        let mut may = Vec::new();
        for (n, cls) in classes.iter().enumerate() {
            let mut ask = || {
                let may = h.e.judge_stored(h.who, cls, at, food);
                may.map(|m| m.seconds())
            };
            let (one, two) = (ask(), ask());
            out.cases += 1;
            let sane = one.as_ref().map_or(true, |s| s.is_finite() && *s >= 0.0);
            if one != two || !sane {
                let row = format!("{} out of the store: {one:?}, then {two:?}", cls.as_str());
                *out.wrong.entry(row).or_default() += 1;
            }
            if one.is_err() {
                continue;
            }
            out.allowed += 1;
            if s.name() == "unconscious" {
                let row = format!("{} out of the store by the senseless", cls.as_str());
                *out.wrong.entry(row).or_default() += 1;
            }
            let nr = (1 << 60) | ((nth as u64) << 40) | ((k as u64) << 20) | n as u64;
            if mixed(nr) % DONE_OF == 0 {
                may.push(cls);
            }
        }
        if h.e.fingerprint().unwrap() != before {
            let row = format!(
                "the world changed by judging {} in the store",
                food.as_str()
            );
            *out.wrong.entry(row).or_default() += 1;
        }
        for cls in may {
            out.done += 1;
            if let Some(why) = refusal(h, cls, &[(Role::Patient, HKey::Lot { at, no })]) {
                out.refuse(cls, why, s, &format!("{} in the store", food.as_str()));
            }
            h.e.st = stood.clone();
        }
    }
}

/// The judge says the same twice, a time that is a time, and changes nothing; who is unconscious can do nothing; and what he
/// allows is not refused when it is done.
#[test]
fn millions_of_different_acts_are_judged_as_they_are_done() {
    let planet = native_planet(
        PEOPLES
            .iter()
            .map(|(id, plan)| people_of(*id, plan))
            .collect(),
    );
    let states = State::all();
    let (next, all) = (AtomicUsize::new(0), Mutex::new(Found::default()));
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| loop {
                let nth = next.fetch_add(1, Ordering::Relaxed);
                let Some(s) = states.get(nth) else { break };
                let found = through_state(nth, s, &planet);
                all.lock().unwrap().add(found);
            });
        }
    });
    let f = all.into_inner().unwrap();
    let said = format!(
        "{} cases in {} states, {} allowed, {} done",
        f.cases,
        states.len(),
        f.allowed,
        f.done
    );
    println!("{said}");
    assert!(f.cases >= MILLIONS, "{said}");
    let mut refused: Vec<_> = f.refused.into_iter().collect();
    refused.sort_by_key(|(key, (n, ..))| (std::cmp::Reverse(*n), key.clone()));
    let rows = refused.iter().map(|((cls, why), (n, who, one))| {
        format!("{cls}: {why}, {n} times, {who:?}, first: {one}")
    });
    let wrong = f.wrong.iter().map(|(row, n)| format!("{row}, {n} times"));
    let rows: Vec<String> = wrong.chain(rows).collect();
    assert!(
        rows.is_empty(),
        "{said}; {} sorts of fault:\n{}",
        rows.len(),
        rows.join("\n")
    );
}
