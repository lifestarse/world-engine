//! Turn budgets of one moment: lazily the state's turn or 'start_turn', shared across phases (s10 5.5.5,
//! 9 #11: one budget per actor, spent metres tracked).

use crate::ctx::Cx;
use std::collections::BTreeMap;
use we_contracts::fight::*;
use we_contracts::scales::MoveMode;
use we_core::gap::{Gap, Known};
use we_core::id::ActorId;

/// Budgets of a moment.
pub type Budgets = BTreeMap<ActorId, TurnBudget>;

/// The actor's budget, created on first use.
#[allow(clippy::map_entry)]
pub fn budget<'b>(cx: &Cx, st: &FightState, b: &'b mut Budgets, a: ActorId) -> Known<&'b mut TurnBudget> {
    if !b.contains_key(&a) {
        let t = match st.turns.get(&a) {
            Some(t) => t.clone(),
            None => {
                let Some(s) = st.bodies.get(&a) else { return Known::Gap(Gap::new("fight.no_sheet").about(a)) };
                match cx.p.start_turn(s, cx.ctx.step_s) {
                    Known::Value(t) => t,
                    Known::Gap(g) => return Known::Gap(g),
                }
            }
        };
        b.insert(a, t);
    }
    Known::from_option(b.get_mut(&a), || Gap::new("fight.no_turn").about(a))
}

/// Spend from the budget; false when short or unknown.
pub fn spend(cx: &Cx, st: &FightState, b: &mut Budgets, a: ActorId, what: TurnSpend, amount: f64) -> bool {
    match budget(cx, st, b, a) {
        Known::Value(t) => cx.p.spend(t, what, amount),
        Known::Gap(_) => false,
    }
}

/// Metres an actor can cover this moment in a gait: move_speed * step_s, capped by what is left of the turn's
/// movement; the locomotion port missing falls back to the turn budget (s10 5.8, fix 9 #11).
pub fn move_budget(cx: &Cx, st: &FightState, b: &mut Budgets, a: ActorId, mode: MoveMode) -> Known<f64> {
    let left = match budget(cx, st, b, a) {
        Known::Value(t) => t.move_m,
        Known::Gap(g) => return Known::Gap(g),
    };
    let Some(s) = st.bodies.get(&a) else { return Known::Gap(Gap::new("fight.no_sheet").about(a)) };
    match cx.p.move_speed_m_s(s, mode) {
        Known::Value(v) => Known::Value((v * cx.ctx.step_s).max(0.0).min(left.max(0.0))),
        Known::Gap(_) => Known::Value(left.max(0.0)),
    }
}

/// Record metres spent.
pub fn spend_move(cx: &Cx, st: &FightState, b: &mut Budgets, a: ActorId, m: f64) {
    if let Known::Value(t) = budget(cx, st, b, a) {
        if !cx.p.spend(t, TurnSpend::Move, m.min(t.move_m).max(0.0)) {
            t.move_m = 0.0;
        }
    }
}
