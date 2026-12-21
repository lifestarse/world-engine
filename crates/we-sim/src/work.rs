//! Work attendance bridge (w1 3.25): judges the previous local day from the persisted
//! `arrived_work` field (fixes w1 7.14) exactly once per day (fixes w1 7.5).
use crate::effects::apply_effects;
use crate::events::SimEvent;
use crate::oracles::WorldOracles;
use crate::state::WorldState;
use we_contracts::effect::{Effect, ObligationOp, Party};
use we_core::id::{ActorId, SiteId};
use we_core::time::{Instant, LocalDay};
use we_mind::person::work::{attendance, JobState, WorkEvent};

/// Judges local day `day` for every employed resident with a shift.
pub fn judge_day(st: &mut WorldState, or: &WorldOracles, site: SiteId, day: LocalDay, at: Instant) -> Vec<SimEvent> {
    let mut out = Vec::new();
    let cal = crate::time::week_calendar(st.seed);
    let day_min = st.sites.get(site).map(|s| s.day_min).unwrap_or(1440);
    let active = st.sites.get(site).is_some_and(|s| s.lod == we_core::sched::Lod::Active || s.lod == we_core::sched::Lod::Scene);
    if !active {
        // Off-screen days are lived by the background summary; attendance is not judged (no place events).
        return out;
    }
    for pid in st.residents(site) {
        let mut fx: Vec<Effect> = Vec::new();
        let mut row = None;
        let mut incidents = Vec::new();
        let mut unpaid: Option<(Party, i64)> = None;
        // Where the person is is known only through place events (w1 3.25, line 1215): a person
        // the world has not placed, or whose job has no workplace to arrive at, is "unknown": the
        // day is not judged (integration v2, spec-world:WSPEC-10).
        let placed = st.whereabouts.where_is(ActorId::Person(pid)).is_some();
        let mut unknown = false;
        if let Some(p) = st.people.get_mut(pid) {
            if p.ext.squad.is_some() || p.scene_held.is_some() {
                continue;
            }
            let Some(job) = p.econ.job.as_ref() else { continue };
            if job.shift.is_none() || job.state != JobState::Employed {
                continue;
            }
            let workday = cal.is_workday(day, job.workdays);
            if !workday {
                continue;
            }
            if job.place.is_none() || !placed {
                unknown = true;
            }
        }
        if unknown {
            out.extend(st.gap("sim.work.no_place_events", format!("{pid:?}")));
            continue;
        }
        if let Some(p) = st.people.get_mut(pid) {
            let arrived = match p.ext.arrived_work {
                Some((d, m)) if d == day => Some(m),
                _ => None,
            };
            // Cash on hand: a fine takes at most what the person holds (the engine refuses an
            // overdraft); the rest is owed (below).
            let mut cash = p.econ.wallet.cash.0.max(0);
            let Some(job) = p.econ.job.as_mut() else { continue };
            let workday = true;
            let hirer = job.hirer;
            let events = attendance(job, arrived, workday, hirer, day_min, &or.mind.work);
            let mut fired = false;
            for e in events {
                match &e {
                    WorkEvent::Deduction { effect: Effect::Money { from, to, amount }, .. } => {
                        let take = amount.0.min(cash);
                        if take > 0 {
                            cash -= take;
                            fx.push(Effect::Money { from: *from, to: *to, amount: we_core::units::Money(take) });
                        }
                        // The part of the fine the worker cannot pay is owed, not forgiven
                        // (integration v2, stubs:S8).
                        if amount.0 > take {
                            unpaid = Some((*to, amount.0 - take));
                        }
                    }
                    WorkEvent::Deduction { effect, .. } => fx.push(effect.clone()),
                    WorkEvent::Fired { .. } => fired = true,
                    _ => {}
                }
                // Late, absent, displeasure, deduction, warning, fired: every incident is in the journal.
                incidents.push(SimEvent::Mind(we_mind::events::MindEvent::WorkIncident(we_mind::events::WorkIncident { event: e })));
            }
            if fired {
                p.econ.dues.retain(|d| d.kind != we_mind::person::money::IncomeKind::Wage);
            }
            row = Some(SimEvent::Attendance { who: pid, day, arrived, strikes: job.strikes, fired });
        }
        if let Some((to, short)) = unpaid {
            // Owed to a boss who is a person: an obligation (s07 obligations); owed to the world
            // (a hirer outside the simulation): a recorded shortfall.
            if let Party::Person(boss) = to {
                if boss != pid {
                    let id = we_contracts::keys::ObligationId(st.obligations.next.max(1));
                    fx.push(Effect::Obligation { op: ObligationOp::Create { id, debtor: Party::Person(pid), creditor: to, amount: we_core::units::Money(short), due: None } });
                }
            }
            incidents.push(SimEvent::FineUnpaid { who: pid, to, amount: we_core::units::Money(short) });
        }
        if !fx.is_empty() {
            match apply_effects(st, or, &fx, None, at) {
                Ok(ev) => out.extend(ev),
                Err(e) => out.extend(st.gap("sim.work.deduction_failed", e)),
            }
        }
        out.extend(incidents);
        out.extend(row);
    }
    out
}
