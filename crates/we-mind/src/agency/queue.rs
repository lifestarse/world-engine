//! The NPC action queue (s07 3.10; Py world/life_agents.py, "the stepper").
//!
//! Everyone ready (busy_until <= clock) acts in (busy_until, id) order; a person lagging behind the clock
//! acts several times in a row. Each turn: up to TRIES = 3 choices, each judged by the world without
//! advancing the clock; a refusal adds the verb to the refused set and the next choice avoids it. The slot
//! is at least MIN_MINUTES = 30, but for who bleeds or helps one who does (`DailyWorld::urgent`): his ends with the
//! act, and whom a cry for help reaches (`DailyWorld::roused`) decides anew at once. No MAX_PEOPLE cap (fixes s07 7.10): a per-call turn budget instead.
//! Who cannot decide now (`DailyWorld::hold`: he lies unconscious) waits and is asked again.
//! [NEW] 8.6: an external decision hook (`DailyWorld::external`) may act, wait, or defer to this policy.

use crate::agency::choose::{
    best_roles, choose, help_target, talk_target, AgentView, Chosen, HelpNeed,
};
use crate::agency::planner::{
    expand, refusal_key, PlanCtx, Stall, BANDAGE, GO_TO_PLACE, SEEK_CARE,
};
use crate::agency::schedule::Light;
use crate::agency::schedule::Role;
use crate::config::MindConfig;
use crate::person::money::SitePrices;
use crate::person::verbs::{too_tired, vkey, VerbArgs};
use crate::person::Econ;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::actions::{ActionRequest, TargetRef};
use we_contracts::keys::VerbKey;
use we_core::id::{ActorId, PersonId, PlaceId};
use we_core::time::LocalDay;

/// Where a person is during a slot.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WhereLabel {
    #[default]
    Home,
    Work,
    Squad,
    Place(PlaceId),
}

/// The stored plan of an NPC.
#[derive(Clone, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Plan {
    pub busy_until: i64,
    #[serde(rename = "where")]
    pub where_: WhereLabel,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<Role>,
}

/// A decision from outside the built-in brain [NEW 8.6].
#[derive(Clone, Debug, PartialEq)]
pub enum DailyDecision {
    Act(ActionRequest),
    Defer,
    Wait(u32),
}

/// Planner inputs the world supplies.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanInputs {
    pub prices: SitePrices,
    /// \[NEW\] The part of the day the sun is up in.
    pub light: Light,
    /// \[NEW\] His kind eats raw (`PlanCtx.raw`).
    pub raw: bool,
    pub day: LocalDay,
    pub minute: u32,
    pub day_minutes: u32,
    pub to_wake: Option<u32>,
    pub to_shift_end: Option<u32>,
    /// \[NEW\] A full sleep of his age, local minutes (`schedule::sleep_len`).
    pub sleep_min: u32,
    /// \[NEW\] The stall he would buy at. None = not known: he goes and sees.
    pub stall: Option<Stall>,
    /// \[NEW\] What he eats at a meal, kcal.
    pub meal_kcal: f64,
    /// \[NEW\] Somebody of his household cooks now or has gone to buy food (`PlanCtx.coming`).
    pub coming: bool,
}

/// What the queue needs from the world.
pub trait DailyWorld {
    /// The view at personal minute pm (refusals are filled by the queue). The world fills `partners` with whoever the
    /// person can talk to now; empty = nobody, and Talk is not chosen.
    /// `AgentView.last` must come from the live plan the queue is advancing, not from a stored
    /// copy of it: reading a stored plan makes the result depend on how the run was cut into
    /// steps (requests/we-sim.md 8).
    fn view(&self, pid: PersonId, pm: i64) -> AgentView;
    /// Local minute of the day at pm.
    fn local_minute(&self, pid: PersonId, pm: i64) -> u32;
    /// Selectable verbs and their roles.
    fn verbs(&self, pid: PersonId) -> BTreeMap<VerbKey, Role>;
    /// The person's economy as it is at this very moment: between two questions he or another of his household may have
    /// eaten or paid. For the planner, who reads neither its goods nor its dues: they may be left out.
    fn econ(&self, pid: PersonId) -> Option<Cow<'_, Econ>>;
    /// Planner inputs at pm.
    fn plan_inputs(&self, pid: PersonId, pm: i64) -> PlanInputs;
    /// Road minutes to where the request is done (0 = here) for a person who sets out at personal minute
    /// `pm`. The road may depend on the weather: read it at `pm`, never at the world clock, which
    /// depends on how the run was cut into steps.
    fn road_minutes(&self, _pid: PersonId, _req: &ActionRequest, _pm: i64) -> u32 {
        0
    }
    /// Called once at the start of a turn. Some(m) = he cannot decide now; he is asked again after m minutes.
    fn hold(&mut self, _pid: PersonId, _pm: i64) -> Option<u32> {
        None
    }
    /// \[NEW\] Asked at the end of a turn: does a need that cannot wait keep him from idling out the shortest slot?
    fn urgent(&self, _pid: PersonId, _pm: i64) -> bool {
        false
    }
    /// \[NEW\] Taken at the end of a turn: whom something in it (a cry, a messenger) calls away from what he does, and at
    /// which personal minute.
    fn roused(&mut self) -> Vec<(PersonId, i64)> {
        Vec::new()
    }
    /// Judge (and, if the world wants, commit) a request starting at `at`; Ok(minutes) or Err(law key).
    fn run(&mut self, pid: PersonId, req: &ActionRequest, at: i64) -> Result<u32, String>;
    /// External controller hook; None or Defer = built-in policy.
    fn external(&mut self, _pid: PersonId, _view: &AgentView) -> Option<DailyDecision> {
        None
    }
}

/// Queue events.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgencyEvent {
    Chosen {
        pid: PersonId,
        verb: VerbKey,
        role: Option<Role>,
        target: Option<PersonId>,
        pm: i64,
        minutes: u32,
    },
    Refused {
        pid: PersonId,
        verb: VerbKey,
        law: String,
        pm: i64,
    },
    Idle {
        pid: PersonId,
        pm: i64,
    },
}

/// One call's report.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct StepReport {
    pub turns: usize,
    pub events: Vec<AgencyEvent>,
}

/// A candidate of one attempt.
struct Candidate {
    req: ActionRequest,
    role: Role,
    key: VerbKey,
}

fn pick(
    world: &dyn DailyWorld,
    pid: PersonId,
    view: &AgentView,
    cfg: &MindConfig,
) -> Option<Candidate> {
    let minute = world.local_minute(pid, view.pm);
    let verbs = world.verbs(pid);
    if !cfg.agency.planner {
        let c: Chosen = choose(view, minute, &verbs, cfg)?;
        return Some(Candidate {
            req: c.request(pid),
            role: c.role,
            key: c.verb,
        });
    }
    let inp = world.plan_inputs(pid, view.pm);
    let econ = world.econ(pid).unwrap_or_default();
    let partner = talk_target(view, cfg);
    let hurt = help_target(view);
    let ctx = PlanCtx {
        econ: &econ,
        prices: inp.prices,
        day: inp.day,
        minute: inp.minute,
        day_minutes: inp.day_minutes,
        light: inp.light,
        raw: inp.raw,
        to_wake: inp.to_wake,
        to_shift_end: inp.to_shift_end,
        wound: view.body.wound,
        bleeds: view.body.bleeds,
        healer: view.healer.is_some(),
        help: hurt.map(|(_, need)| need),
        sleep_min: inp.sleep_min,
        stall: inp.stall.as_ref(),
        meal_kcal: inp.meal_kcal,
        coming: inp.coming,
    };
    let walk = vkey(GO_TO_PLACE);
    let by_him = hurt.is_some_and(|(_, need)| need == HelpNeed::Bleeding);
    // Where help takes him: to who cried, or, when he has no cloth himself, to the healer.
    let errand = if by_him {
        view.fetch.filter(|_| !verbs.contains_key(&vkey(BANDAGE)))
    } else {
        view.called.map(|(_, place)| place)
    }
    .filter(|_| !view.refused.contains(&walk) && !too_tired(GO_TO_PLACE, view.exhausted));
    for (role, _) in best_roles(view, minute, cfg) {
        if let (Role::Help, Some(place)) = (role, errand) {
            let mut req = ActionRequest::new(ActorId::Person(pid), walk.clone());
            req.target = Some(TargetRef::Place(place));
            return Some(Candidate {
                req,
                role,
                key: walk,
            });
        }
        // Whom the role is about.
        let aim = match role {
            Role::Talk => partner,
            Role::Help => hurt.map(|(p, _)| p),
            _ => None,
        };
        if matches!(role, Role::Talk | Role::Help) && aim.is_none() {
            continue;
        }
        for st in expand(role, &ctx, &view.refused) {
            // What he is too exhausted for costs him no try: else he would only be refused all day.
            if !verbs.contains_key(&st.verb) || too_tired(st.verb.as_str(), view.exhausted) {
                continue;
            }
            let mut req = ActionRequest::new(ActorId::Person(pid), st.verb.clone());
            if st.args != VerbArgs::default() {
                req.args = st.args.to_simple();
            }
            let aim = if st.verb.as_str() == SEEK_CARE {
                view.healer
            } else {
                aim
            };
            req.target = aim.map(|t| TargetRef::Actor(ActorId::Person(t)));
            let key = refusal_key(&st);
            return Some(Candidate { req, role, key });
        }
    }
    None
}

/// Run the queue until nobody is ready at `clock` or `limit` turns were taken.
pub fn step_people(
    world: &mut dyn DailyWorld,
    plans: &mut BTreeMap<PersonId, Plan>,
    clock: i64,
    limit: usize,
    cfg: &MindConfig,
) -> StepReport {
    let mut rep = StepReport::default();
    let mut ready: BTreeSet<(i64, PersonId)> = plans
        .iter()
        .filter(|(_, p)| p.busy_until <= clock)
        .map(|(id, p)| (p.busy_until, *id))
        .collect();
    while rep.turns < limit {
        let Some((pm, pid)) = ready.pop_first() else {
            break;
        };
        rep.turns += 1;
        let mut refused: BTreeSet<VerbKey> = BTreeSet::new();
        let mut done: Option<(Role, u32)> = None;
        let held: Option<u32> = world.hold(pid, pm);
        let mut waited: Option<u32> = None;
        let last = plans.get(&pid).and_then(|p| p.goal);
        let tries = match held {
            Some(_) => 0,
            // A need that cannot wait is worth every way there is.
            None if world.urgent(pid, pm) => cfg.agency.tries.max(Role::ALL.len() as u32),
            None => cfg.agency.tries.max(1),
        };
        for _ in 0..tries {
            let mut view = world.view(pid, pm);
            view.pm = pm;
            view.refused.extend(refused.iter().cloned());
            if view.last.is_none() {
                view.last = last;
            }
            let cand = match world.external(pid, &view) {
                Some(DailyDecision::Act(req)) => Some(Candidate {
                    key: req.verb.clone(),
                    req,
                    role: Role::Rest,
                }),
                Some(DailyDecision::Wait(m)) => {
                    waited = Some(m);
                    break;
                }
                _ => pick(world, pid, &view, cfg),
            };
            let Some(c) = cand else { break };
            let road = world.road_minutes(pid, &c.req, pm);
            match world.run(pid, &c.req, pm + i64::from(road)) {
                Ok(min) => {
                    let target = c
                        .req
                        .target
                        .as_ref()
                        .and_then(|t| t.actor())
                        .and_then(|a| a.person());
                    rep.events.push(AgencyEvent::Chosen {
                        pid,
                        verb: c.req.verb.clone(),
                        role: Some(c.role),
                        target,
                        pm,
                        minutes: road + min,
                    });
                    done = Some((c.role, road + min));
                    break;
                }
                Err(law) => {
                    rep.events.push(AgencyEvent::Refused {
                        pid,
                        verb: c.req.verb.clone(),
                        law,
                        pm,
                    });
                    refused.insert(c.key);
                }
            }
        }
        let minutes = match (done, held.or(waited)) {
            (Some((_, m)), _) => m,
            (None, Some(w)) => w,
            (None, None) => {
                rep.events.push(AgencyEvent::Idle { pid, pm });
                0
            }
        };
        // Who could do nothing about it looks again after a while; else the need waits for nothing but his act.
        // Who cannot decide says himself when he can.
        let least = match (world.urgent(pid, pm), done.is_some()) {
            _ if held.is_some() => 1,
            (true, true) => cfg.agency.urgent_minutes,
            (true, false) => cfg.agency.press_minutes,
            (false, _) => cfg.agency.min_minutes,
        };
        let plan = plans.entry(pid).or_default();
        plan.busy_until = pm.saturating_add(i64::from(minutes.max(least)));
        if let Some((role, _)) = done {
            plan.goal = Some(role);
            plan.where_ = if role == Role::Work {
                WhereLabel::Work
            } else {
                WhereLabel::Home
            };
        }
        if plan.busy_until <= clock {
            ready.insert((plan.busy_until, pid));
        }
        for (who, at) in world.roused() {
            let Some(plan) = plans.get_mut(&who).filter(|p| p.busy_until > at) else {
                continue;
            };
            ready.remove(&(plan.busy_until, who));
            plan.busy_until = at;
            if at <= clock {
                ready.insert((at, who));
            }
        }
    }
    rep
}

/// The verb menu of the Python parity brain (7 selectable verbs) plus, for the planner, cook, buy and
/// pay_rent (fixes s07 7.11).
pub fn default_verbs(planner: bool) -> BTreeMap<VerbKey, Role> {
    let mut m: BTreeMap<VerbKey, Role> = [
        ("sleep", Role::Sleep),
        ("eat", Role::Eat),
        ("drink", Role::Drink),
        ("work", Role::Work),
        ("rest", Role::Rest),
        ("talk", Role::Talk),
        ("wash", Role::Wash),
    ]
    .into_iter()
    .map(|(k, r)| (vkey(k), r))
    .collect();
    if planner {
        m.insert(vkey("cook"), Role::Eat);
        m.insert(vkey("buy"), Role::Eat);
        m.insert(vkey("pay_rent"), Role::Housing);
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::WorldSeed;

    /// A world whose road gets longer at minute `snow_from`; it records when each request starts.
    struct SnowyRoad {
        snow_from: i64,
        starts: Vec<i64>,
    }

    impl DailyWorld for SnowyRoad {
        fn view(&self, pid: PersonId, pm: i64) -> AgentView {
            AgentView::new(pid, WorldSeed(1), pm, 1440)
        }
        fn local_minute(&self, _pid: PersonId, pm: i64) -> u32 {
            pm.rem_euclid(1440) as u32
        }
        fn verbs(&self, _pid: PersonId) -> BTreeMap<VerbKey, Role> {
            default_verbs(false)
        }
        fn econ(&self, _pid: PersonId) -> Option<Cow<'_, Econ>> {
            None
        }
        fn plan_inputs(&self, _pid: PersonId, _pm: i64) -> PlanInputs {
            unreachable!("the external controller decides every turn")
        }
        fn road_minutes(&self, _pid: PersonId, _req: &ActionRequest, pm: i64) -> u32 {
            if pm < self.snow_from {
                7
            } else {
                40
            }
        }
        fn run(&mut self, _pid: PersonId, _req: &ActionRequest, at: i64) -> Result<u32, String> {
            self.starts.push(at);
            Ok(30)
        }
        fn external(&mut self, pid: PersonId, _view: &AgentView) -> Option<DailyDecision> {
            Some(DailyDecision::Act(ActionRequest::new(
                ActorId::Person(pid),
                vkey("rest"),
            )))
        }
    }

    /// The road of a turn is that of the minute the person sets out, not of the clock the queue runs to:
    /// somebody who lags behind walks his earlier turns before the snow, however the run is cut.
    #[test]
    fn the_road_is_read_at_the_departure_minute_of_each_turn() {
        let cfg = MindConfig::default();
        let pid = PersonId(1);
        let go = |clocks: &[i64]| {
            let mut world = SnowyRoad {
                snow_from: 100,
                starts: Vec::new(),
            };
            let mut plans: BTreeMap<PersonId, Plan> = [(
                pid,
                Plan {
                    busy_until: 50,
                    ..Plan::default()
                },
            )]
            .into_iter()
            .collect();
            let events: Vec<AgencyEvent> = clocks
                .iter()
                .flat_map(|c| step_people(&mut world, &mut plans, *c, 100, &cfg).events)
                .collect();
            let turns: Vec<(i64, u32)> = events
                .iter()
                .map(|e| match e {
                    AgencyEvent::Chosen { pm, minutes, .. } => (*pm, *minutes),
                    other => panic!("{other:?}"),
                })
                .collect();
            (world.starts, turns, plans[&pid].busy_until)
        };
        // Sets out at 50 and 87 on the dry road (7 minutes) and at 124 in the snow (40).
        let want = (vec![57, 94, 164], vec![(50, 37), (87, 37), (124, 70)], 194);
        assert_eq!(go(&[140]), want, "one call");
        assert_eq!(go(&[60, 110, 140]), want, "the same run in three calls");
    }

    /// A world that holds everybody until minute 90; it records when each request starts.
    struct Held {
        starts: Vec<i64>,
    }

    impl DailyWorld for Held {
        fn view(&self, pid: PersonId, pm: i64) -> AgentView {
            AgentView::new(pid, WorldSeed(1), pm, 1440)
        }
        fn local_minute(&self, _pid: PersonId, pm: i64) -> u32 {
            pm.rem_euclid(1440) as u32
        }
        fn verbs(&self, _pid: PersonId) -> BTreeMap<VerbKey, Role> {
            default_verbs(false)
        }
        fn econ(&self, _pid: PersonId) -> Option<Cow<'_, Econ>> {
            None
        }
        fn plan_inputs(&self, _pid: PersonId, _pm: i64) -> PlanInputs {
            unreachable!("the external controller decides every turn")
        }
        fn hold(&mut self, _pid: PersonId, pm: i64) -> Option<u32> {
            (pm < 90).then_some(30)
        }
        fn run(&mut self, _pid: PersonId, _req: &ActionRequest, at: i64) -> Result<u32, String> {
            self.starts.push(at);
            Ok(30)
        }
        fn external(&mut self, pid: PersonId, _view: &AgentView) -> Option<DailyDecision> {
            Some(DailyDecision::Act(ActionRequest::new(
                ActorId::Person(pid),
                vkey("rest"),
            )))
        }
    }

    #[test]
    fn who_is_held_waits_and_runs_nothing() {
        let cfg = MindConfig::default();
        let pid = PersonId(1);
        let mut world = Held { starts: Vec::new() };
        let mut plans: BTreeMap<PersonId, Plan> = [(pid, Plan::default())].into_iter().collect();
        let rep = step_people(&mut world, &mut plans, 60, 100, &cfg);
        assert_eq!(
            (rep.turns, rep.events.len()),
            (3, 0),
            "turns at 0, 30 and 60 do nothing"
        );
        assert!(world.starts.is_empty());
        assert_eq!((plans[&pid].busy_until, plans[&pid].goal), (90, None));
        let rep = step_people(&mut world, &mut plans, 90, 100, &cfg);
        assert_eq!((rep.turns, rep.events.len()), (1, 1));
        assert_eq!(world.starts, [90]);
    }
}
