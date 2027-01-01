//! A toy household world driving the NPC queue end to end with the real verb table, the double-entry books
//! and the mind (integration test of the daily policy).

use crate::agency::choose::AgentView;
use crate::agency::queue::{
    default_verbs, step_people, AgencyEvent, DailyDecision, DailyWorld, Plan, PlanInputs,
};
use crate::agency::schedule::{Role, Waking};
use crate::config::MindConfig;
use crate::mind::mood::temper;
use crate::mind::MindState;
use crate::person::fixtures::{move_food, SITE};
use crate::person::money::{rent_owed, Accounts, SitePrices};
use crate::person::verbs::{finish_verb, outcome_effects, precheck, NeedGain, OpenCtx, VerbArgs};
use crate::person::work::{start_econ, StartEcon};
use crate::person::{apply_batch, total_cash, Econ};
use std::borrow::Cow;
use std::collections::BTreeMap;
use we_body::needs::plate_kcal;
use we_contracts::actions::ActionRequest;
use we_contracts::effect::{Effect, Party};
use we_contracts::keys::VerbKey;
use we_core::id::{PersonId, PlaceId, WorldSeed};
use we_core::time::LocalDay;
use we_core::units::Money;

struct Person {
    econ: Econ,
    mind: MindState,
    slept_until: i64,
    awake_since: i64,
    food_m: i64,
    drink_m: i64,
    wash_m: i64,
    talk_m: i64,
}

struct Toy {
    seed: WorldSeed,
    people: BTreeMap<PersonId, Person>,
    acc: Accounts,
    cfg: MindConfig,
    shop: Party,
    external: Option<PersonId>,
}

impl Toy {
    fn new(seed: u64, n: u64, cfg: MindConfig) -> Toy {
        let seed = WorldSeed(seed);
        let mut people = BTreeMap::new();
        for i in 1..=n {
            let s = StartEcon {
                seed,
                pid: PersonId(i),
                day: LocalDay(0),
                day_minutes: 1440,
                median: Money(9000),
                occupation: Some("cook"),
                workplace: Some(PlaceId(9)),
                hirer: Party::Place(PlaceId(9)),
                landlord: Party::World,
                home: None,
                money: true,
                given: None,
            };
            let mut econ = start_econ(&s, &cfg.work).expect("econ");
            // Every home rents and falls due within the run (rent day 3 + i), so the rent path of the
            // planner is exercised end to end (s07 7.11).
            if let Some(h) = econ.home.as_mut() {
                if h.rent.0 == 0 {
                    h.rent = Money(2000);
                    h.housing = crate::person::money::Housing::Rented;
                }
                h.paid_to = LocalDay(2 + i as i64);
            }
            people.insert(
                PersonId(i),
                Person {
                    econ,
                    mind: MindState::fresh(seed, PersonId(i), 0),
                    slept_until: 0,
                    awake_since: -60,
                    food_m: -60,
                    drink_m: -60,
                    wash_m: -60,
                    talk_m: -60,
                },
            );
        }
        let mut acc = Accounts::default();
        acc.cash.insert(Party::Place(PlaceId(9)), Money(10_000_000));
        Toy {
            seed,
            people,
            acc,
            cfg,
            shop: Party::Place(PlaceId(7)),
            external: None,
        }
    }
    fn day(pm: i64) -> LocalDay {
        LocalDay(pm.div_euclid(1440))
    }
    fn econs(&mut self) -> BTreeMap<PersonId, Econ> {
        self.people
            .iter()
            .map(|(k, p)| (*k, p.econ.clone()))
            .collect()
    }
}

impl DailyWorld for Toy {
    fn view(&self, pid: PersonId, pm: i64) -> AgentView {
        let p = &self.people[&pid];
        let job = p.econ.job.as_ref();
        let mut v = AgentView::new(pid, self.seed, pm, 1440);
        v.shift_std = job.and_then(|j| j.shift).map(|s| s.to_std(1440));
        v.awake_min = Some(if pm < p.slept_until {
            0
        } else {
            (pm - p.awake_since).max(0) as u32
        });
        v.food_min = Some((pm - p.food_m).max(0) as u32);
        v.drink_min = Some((pm - p.drink_m).max(0) as u32);
        v.wash_min = Some((pm - p.wash_m).max(0) as u32);
        v.talk_min = Some((pm - p.talk_m).max(0) as u32);
        let t = temper(&p.mind.nature);
        v.mood_p = p.mind.mood_at(t, pm, &self.cfg.mood).0;
        v.stress = p.mind.stress_at(pm, &self.cfg.mood);
        v.rent_overdue_min = p
            .econ
            .home
            .as_ref()
            .filter(|h| rent_owed(h, Toy::day(pm)).0 > 0)
            .map(|h| (pm - h.paid_to.0 * 1440).max(1) as u32);
        // Who is awake can be talked to.
        v.partners = self
            .people
            .iter()
            .filter(|(k, o)| **k != pid && pm >= o.slept_until)
            .map(|(k, _)| *k)
            .collect();
        v
    }
    fn local_minute(&self, _pid: PersonId, pm: i64) -> u32 {
        pm.rem_euclid(1440) as u32
    }
    fn verbs(&self, _pid: PersonId) -> BTreeMap<VerbKey, Role> {
        default_verbs(self.cfg.agency.planner)
    }
    fn econ(&self, pid: PersonId) -> Option<Cow<'_, Econ>> {
        self.people.get(&pid).map(|p| Cow::Borrowed(&p.econ))
    }
    fn plan_inputs(&self, pid: PersonId, pm: i64) -> PlanInputs {
        let m = pm.rem_euclid(1440) as u32;
        let sh = self.people[&pid].econ.job.as_ref().and_then(|j| j.shift);
        let waking = Waking::default();
        let w = u32::from(waking.wake);
        // He lays the work down at the end of his hours and for the meals in between (`Waking::work_hours`).
        let to = |t: u32| (t + 1440 - m) % 1440;
        let meals = waking.meals_at().map(|t| to(t as u32)).filter(|t| *t > 0);
        PlanInputs {
            prices: SitePrices::normal(Money(9000)),
            light: crate::agency::schedule::EVEN_LIGHT,
            raw: false,
            day: Toy::day(pm),
            minute: m,
            day_minutes: 1440,
            to_wake: Some((w + 1440 - m) % 1440),
            to_shift_end: sh.map(|s| meals.fold(to(s.end), u32::min)),
            sleep_min: 480,
            stall: None,
            meal_kcal: plate_kcal(),
            coming: false,
        }
    }
    fn run(&mut self, pid: PersonId, req: &ActionRequest, at: i64) -> Result<u32, String> {
        let args = VerbArgs::from_simple(&req.args).map_err(|e| e.to_string())?;
        let day = Toy::day(at);
        let ctx = OpenCtx {
            who: pid,
            site: Some(SITE),
            minute: at.rem_euclid(1440) as u32,
            day_minutes: 1440,
            day,
            light: crate::agency::schedule::EVEN_LIGHT,
            raw: false,
            prices: SitePrices::normal(Money(9000)),
            meal_kcal: plate_kcal(),
        };
        let plan = {
            let p = &self.people[&pid];
            precheck(&req.verb, &args, Some(&p.econ), 0, &ctx).map_err(|l| l.key().to_string())?
        };
        let stock = self.people[&pid].econ.stock.clone();
        let o = finish_verb(&plan, Some(1), &stock).map_err(|e| e.to_string())?;
        let (source, payee) = match req.verb.as_str() {
            "buy" => (self.shop, self.shop),
            "pay_rent" => (
                Party::World,
                self.people[&pid]
                    .econ
                    .home
                    .as_ref()
                    .map_or(Party::World, |h| h.landlord),
            ),
            "work" => (Party::World, Party::World),
            _ => (Party::World, Party::World),
        };
        let fx = outcome_effects(pid, &plan, &o, source, payee);
        let mut econs = self.econs();
        apply_batch(&fx, &mut econs, &mut self.acc).map_err(|e| e.to_string())?;
        if req.verb.as_str() == "pay_rent" {
            if let Some(h) = econs.get_mut(&pid).and_then(|e| e.home.as_mut()) {
                h.paid_to = LocalDay(h.paid_to.0 + 30);
            }
        }
        let mcfg = self.cfg.mood.clone();
        let p = self.people.get_mut(&pid).expect("person");
        let t = temper(&p.mind.nature);
        p.econ = econs.remove(&pid).expect("econ");
        move_food(&mut p.econ.larder, &fx);
        let end = at + i64::from(o.minutes);
        for n in &o.needs {
            match n {
                NeedGain::Kcal(_) => p.food_m = end,
                NeedGain::Ml(_) => p.drink_m = end,
                NeedGain::SleepMin(_) => {
                    p.slept_until = end;
                    p.awake_since = end;
                }
                NeedGain::MetMin(_) => {}
            }
        }
        match req.verb.as_str() {
            "wash" => p.wash_m = end,
            "talk" => p.talk_m = end,
            "eat" => p.drink_m = p.drink_m.max(end - 120),
            _ => {}
        }
        let mood: Vec<_> = fx
            .iter()
            .filter_map(|f| {
                if let Effect::Mood { delta, .. } = f {
                    Some(*delta)
                } else {
                    None
                }
            })
            .collect();
        if !mood.is_empty() {
            p.mind.feel(
                t,
                end,
                req.verb.clone(),
                None,
                i32::from(o.mood.0),
                i32::from(o.mood.1),
                0,
                &mcfg,
            );
        }
        Ok(o.minutes)
    }
    fn external(&mut self, pid: PersonId, _view: &AgentView) -> Option<DailyDecision> {
        (Some(pid) == self.external).then_some(DailyDecision::Wait(45))
    }
}

fn run_days(
    seed: u64,
    cfg: MindConfig,
    days: i64,
) -> (Toy, Vec<AgencyEvent>, BTreeMap<PersonId, Plan>) {
    let mut toy = Toy::new(seed, 4, cfg.clone());
    let mut plans: BTreeMap<PersonId, Plan> =
        toy.people.keys().map(|k| (*k, Plan::default())).collect();
    let mut events = Vec::new();
    let mut clock = 0;
    while clock < days * 1440 {
        clock += 60;
        let r = step_people(&mut toy, &mut plans, clock, 10_000, &cfg);
        events.extend(r.events);
    }
    (toy, events, plans)
}

fn count(ev: &[AgencyEvent], verb: &str) -> usize {
    ev.iter()
        .filter(|e| matches!(e, AgencyEvent::Chosen { verb: v, .. } if v.as_str() == verb))
        .count()
}

#[test]
fn planner_feeds_and_houses_people() {
    let cfg = MindConfig::default();
    let (toy, ev, plans) = run_days(3, cfg, 12);
    for v in ["sleep", "eat", "work", "cook", "buy"] {
        assert!(count(&ev, v) > 0, "never chose {v}");
    }
    assert!(plans.values().all(|p| p.busy_until >= 12 * 1440 - 1440));
    // Money is conserved by every committed verb.
    let econs: BTreeMap<PersonId, Econ> = toy
        .people
        .iter()
        .map(|(k, p)| (*k, p.econ.clone()))
        .collect();
    let start = Toy::new(3, 4, MindConfig::default());
    let econs0: BTreeMap<PersonId, Econ> = start
        .people
        .iter()
        .map(|(k, p)| (*k, p.econ.clone()))
        .collect();
    assert_eq!(
        total_cash(&econs, &toy.acc),
        total_cash(&econs0, &start.acc)
    );
    // Nobody starved: each person ate at least twice a day on average.
    let eats = count(&ev, "eat");
    assert!(eats >= 4 * 12 * 2, "eats {eats}");
    // Rent is paid when due (the parity brain never paid, s07 7.11).
    assert!(start.people.values().all(|p| p
        .econ
        .home
        .as_ref()
        .is_some_and(|h| h.rent.0 > 0 && h.paid_to.0 <= 11)));
    let paid = count(&ev, "pay_rent");
    // At the end of the run only he still owes it who has less than the rent before his pay day (`start_econ`).
    let mut owing = 0;
    for p in toy.people.values() {
        let h = p.econ.home.as_ref().expect("home");
        if rent_owed(h, LocalDay(11)).0 > 0 {
            let cash = p.econ.wallet.cash;
            assert!(cash < h.rent, "rent still owed: {h:?}, he has {cash:?}");
            owing += 1;
        }
    }
    assert!(paid >= 3 && paid + owing == 4, "paid {paid}, owing {owing}");
}

#[test]
fn queue_is_deterministic() {
    let (_, a, pa) = run_days(5, MindConfig::default(), 3);
    let (_, b, pb) = run_days(5, MindConfig::default(), 3);
    assert_eq!(a, b);
    assert_eq!(pa, pb);
    let (_, c, _) = run_days(6, MindConfig::default(), 3);
    assert_ne!(a, c);
}

#[test]
fn parity_brain_runs_and_starves_of_portions() {
    let (_, ev, _) = run_days(3, MindConfig::python_parity(), 4);
    assert_eq!(count(&ev, "cook"), 0);
    assert_eq!(count(&ev, "buy"), 0);
    assert!(ev
        .iter()
        .any(|e| matches!(e, AgencyEvent::Refused { verb, .. } if verb.as_str() == "eat")));
}

#[test]
fn external_controller_waits() {
    let cfg = MindConfig::default();
    let mut toy = Toy::new(3, 2, cfg.clone());
    toy.external = Some(PersonId(1));
    let mut plans: BTreeMap<PersonId, Plan> =
        toy.people.keys().map(|k| (*k, Plan::default())).collect();
    let r = step_people(&mut toy, &mut plans, 0, 10, &cfg);
    assert!(!r
        .events
        .iter()
        .any(|e| matches!(e, AgencyEvent::Chosen { pid, .. } if *pid == PersonId(1))));
    assert_eq!(plans[&PersonId(1)].busy_until, 45);
}
