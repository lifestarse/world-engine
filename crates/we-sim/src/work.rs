//! Work attendance bridge (w1 3.25): judges the previous local day from the persisted
//! `arrived_work` field (fixes w1 7.14) exactly once per day (fixes w1 7.5).
use crate::effects::apply_effects;
use crate::events::SimEvent;
use crate::oracles::WorldOracles;
use crate::state::WorldState;
use we_contracts::effect::Effect;
use we_core::id::SiteId;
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
        if let Some(p) = st.people.get_mut(pid) {
            if p.ext.squad.is_some() || p.scene_held.is_some() {
                continue;
            }
            let arrived = match p.ext.arrived_work {
                Some((d, m)) if d == day => Some(m),
                _ => None,
            };
            // Cash on hand: a fine takes at most what the person holds (the engine refuses an
            // overdraft, and a whole-batch refusal used to drop the day as the gap
            // `sim.work.deduction_failed`).
            let mut cash = p.econ.wallet.cash.0.max(0);
            let Some(job) = p.econ.job.as_mut() else { continue };
            if job.shift.is_none() || job.state != JobState::Employed {
                continue;
            }
            let workday = cal.is_workday(day, job.workdays);
            if !workday {
                continue;
            }
            let hirer = job.hirer;
            let events = attendance(job, arrived, workday, hirer, day_min, &or.mind.work);
            let mut fired = false;
            for e in events {
                match e {
                    WorkEvent::Deduction { effect: Effect::Money { from, to, amount }, .. } => {
                        let take = amount.0.min(cash);
                        if take > 0 {
                            cash -= take;
                            fx.push(Effect::Money { from, to, amount: we_core::units::Money(take) });
                        }
                    }
                    WorkEvent::Deduction { effect, .. } => fx.push(effect),
                    WorkEvent::Fired { .. } => fired = true,
                    _ => {}
                }
            }
            if fired {
                p.econ.dues.retain(|d| d.kind != we_mind::person::money::IncomeKind::Wage);
            }
            row = Some(SimEvent::Attendance { who: pid, day, arrived, strikes: job.strikes, fired });
        }
        if !fx.is_empty() {
            match apply_effects(st, or, &fx, None, at) {
                Ok(ev) => out.extend(ev),
                Err(e) => out.extend(st.gap("sim.work.deduction_failed", e)),
            }
        }
        out.extend(row);
    }
    out
}
