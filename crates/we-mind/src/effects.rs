//! Routing of the mind-owned `Effect` variants to the stores of this crate (ARCHITECTURE.md 8.3, single
//! writer rule): Mood, Skill, Money, Thing, Tie and Obligation; food is only checked and told here. Money and goods
//! are applied first as one double-entry batch (nothing changes when it fails); the other variants follow in order. Effects owned by
//! other crates are skipped (they are routed elsewhere by the world).

use crate::config::MindConfig;
use crate::error::MindResult;
use crate::events::{
    FearChanged, IncomeSettled, Memory, MindEvent, MoodChanged, TieChanged, Transfer, Wage,
};
use crate::mind::mood::temper;
use crate::mind::MindState;
use crate::person::exchange::What;
use crate::person::money::{settle_income, Accounts};
use crate::person::obligations::ObligationStore;
use crate::person::ties::{TieAxis, TieBases, TieBook, TieChange};
use crate::person::work::{pay_due, PayMeans};
use crate::person::{apply_batch, EconTable};
use std::collections::BTreeMap;
use we_contracts::effect::{Effect, FoodAt, Party, StoreOwner};
use we_contracts::keys::VerbKey;
use we_contracts::scales::MoodAxis;
use we_core::id::PersonId;
use we_core::time::LocalDay;

/// Mutable access to minds (implemented by the world's person table).
pub trait MindTable {
    fn mind_mut(&mut self, p: PersonId) -> Option<&mut MindState>;
}

impl MindTable for BTreeMap<PersonId, MindState> {
    fn mind_mut(&mut self, p: PersonId) -> Option<&mut MindState> {
        self.get_mut(&p)
    }
}

/// The stores of this crate, borrowed together.
pub struct MindStores<'a, M: MindTable, E: EconTable> {
    pub minds: &'a mut M,
    pub econs: &'a mut E,
    pub accounts: &'a mut Accounts,
    pub ties: &'a mut TieBook,
    pub obligations: &'a mut ObligationStore,
}

/// The action that produced a batch of effects (s07 3.3 memory rule): the verb, its actor and its versus or
/// target person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffectSource {
    pub verb: VerbKey,
    pub actor: PersonId,
    pub target: Option<PersonId>,
}

impl EffectSource {
    /// s07 3.3: who = actor if X is not the actor, else the versus/target.
    pub fn who_for(&self, x: PersonId) -> Option<PersonId> {
        if x != self.actor {
            Some(self.actor)
        } else {
            self.target.filter(|t| *t != x)
        }
    }
}

/// The party of a transfer of food; a market and a sink are outside the people's purses.
fn food_party(at: FoodAt) -> Party {
    match at {
        FoodAt::Of(p) => p,
        FoodAt::Market(_) | FoodAt::Out(_) => Party::World,
    }
}

/// Apply every mind-owned effect at minute `now` without a known source action. Memories get kind
/// "effect" and no `who`; prefer [`apply_action_effects`] when the action is known.
#[allow(clippy::too_many_arguments)]
pub fn apply_mind_effects<M: MindTable, E: EconTable>(
    effects: &[Effect],
    st: &mut MindStores<'_, M, E>,
    now: i64,
    bases: &dyn TieBases,
    day_min: u32,
    cfg: &MindConfig,
) -> MindResult<Vec<MindEvent>> {
    apply_action_effects(effects, None, st, now, bases, day_min, cfg)
}

/// Apply the mind-owned effects of one action at minute `now`. Returns the events of the changes.
///
/// Atomic: every fallible part (unknown skills, the obligation ops, the money/goods batch) is checked
/// before anything is mutated, so an `Err` leaves every store unchanged. Mood deltas are summed per
/// person; each affected person gets one memory event with kind = verb and who = actor (or the
/// target when that person is the actor), s07 3.3.
#[allow(clippy::too_many_arguments)]
pub fn apply_action_effects<M: MindTable, E: EconTable>(
    effects: &[Effect],
    source: Option<&EffectSource>,
    st: &mut MindStores<'_, M, E>,
    now: i64,
    bases: &dyn TieBases,
    day_min: u32,
    cfg: &MindConfig,
) -> MindResult<Vec<MindEvent>> {
    // 1. Validate without mutating.
    for e in effects {
        if let Effect::Skill {
            skill, mark: true, ..
        } = e
        {
            crate::mind::skills::idx(*skill)?;
        }
    }
    let mut obligations = None;
    if effects
        .iter()
        .any(|e| matches!(e, Effect::Obligation { .. }))
    {
        let mut trial = st.obligations.clone();
        for e in effects {
            if let Effect::Obligation { op } = e {
                trial.apply_op(op, now)?;
            }
        }
        obligations = Some(trial);
    }
    let money: Vec<Effect> = effects
        .iter()
        .filter(|e| {
            matches!(
                e,
                Effect::Money { .. }
                    | Effect::Thing { .. }
                    | Effect::Food { .. }
                    | Effect::Cook { .. }
            )
        })
        .cloned()
        .collect();
    // apply_batch checks the whole batch first and changes nothing when it fails; it is the last
    // fallible step, so a failure here still leaves every store untouched.
    apply_batch(&money, st.econs, st.accounts)?;
    // 2. Commit.
    if let Some(o) = obligations {
        *st.obligations = o;
    }
    let mut out = Vec::new();
    for e in &money {
        match e {
            Effect::Money { from, to, amount } => out.push(MindEvent::Transfer(Transfer {
                from: *from,
                to: *to,
                what: What::Cash,
                amount: amount.0,
            })),
            Effect::Thing {
                from,
                to,
                good,
                count,
            } => out.push(MindEvent::Transfer(Transfer {
                from: *from,
                to: *to,
                what: What::Good(good.clone()),
                amount: i64::from(*count),
            })),
            Effect::Food {
                from,
                to,
                spec,
                grams,
            } => {
                let (from, to) = (food_party(*from), food_party(*to));
                if from != to {
                    out.push(MindEvent::Transfer(Transfer {
                        from,
                        to,
                        what: What::Food {
                            spec: spec.clone(),
                            grams: *grams,
                        },
                        amount: 1,
                    }));
                }
            }
            _ => {}
        }
    }
    let cause = source.map_or_else(|| "effect".to_string(), |s| s.verb.as_str().to_string());
    // Mood deltas summed per person (one change and one memory per person and action).
    let mut mood: BTreeMap<PersonId, (i32, i32, i32)> = BTreeMap::new();
    for e in effects {
        if e.owner() != StoreOwner::Mind {
            continue;
        }
        match e {
            Effect::Mood { who, axis, delta } => {
                let m = mood.entry(*who).or_default();
                match axis {
                    MoodAxis::Pleasure => m.0 += i32::from(*delta),
                    MoodAxis::Arousal => m.1 += i32::from(*delta),
                    MoodAxis::Stress => m.2 += i32::from(*delta),
                }
            }
            Effect::Skill { who, skill, mark } => {
                if *mark {
                    if let Some(mind) = st.minds.mind_mut(*who) {
                        mind.mark_used(*skill)?;
                    }
                }
            }
            Effect::Tie { a, b, scale, delta } => {
                let axis = TieAxis::from(*scale);
                let d = st.ties.shift_scale(
                    *a,
                    *b,
                    axis,
                    i32::from(*delta),
                    now,
                    bases,
                    day_min,
                    &cfg.ties,
                );
                if d != 0 {
                    out.push(MindEvent::TieChanged(TieChanged {
                        change: TieChange {
                            a: *a,
                            b: *b,
                            axis,
                            delta: d,
                        },
                        cause: cause.clone(),
                    }));
                }
            }
            _ => {}
        }
    }
    for (who, (dp, da, ds)) in mood {
        if let Some(mind) = st.minds.mind_mut(who) {
            let (kind, other) = match source {
                Some(s) => (s.verb.clone(), s.who_for(who)),
                None => (crate::person::verbs::vkey("effect"), None),
            };
            let (ch, ev) = mind.feel(
                temper(&mind.nature),
                now,
                kind,
                other,
                dp,
                da,
                ds,
                &cfg.mood,
            );
            out.push(MindEvent::MoodChanged(MoodChanged {
                pid: who,
                dp: ch.dp,
                da: ch.da,
                dstress: ch.dstress,
            }));
            if let Some(ev) = ev {
                out.push(MindEvent::Memory(Memory { pid: who, ev }));
            }
        }
    }
    Ok(out)
}

/// Raise fear from an appraisal and report it.
pub fn raise_fear(
    mind: &mut MindState,
    pid: PersonId,
    now: i64,
    intensity: f64,
    cfg: &MindConfig,
) -> MindEvent {
    mind.fear = mind.fear.raise(now, intensity, &cfg.morale);
    MindEvent::FearChanged(FearChanged {
        pid,
        fear: mind.fear.v,
    })
}

/// The economy part of a person's day: wages due from the employer and other incomes from their payers,
/// as balanced effects plus events. `pay` is what there is to pay him with, `shop` the market that food for work comes
/// from (`pay_due`).
pub fn econ_day(
    econ: &mut crate::person::Econ,
    pid: PersonId,
    day: LocalDay,
    (pay, shop): (&PayMeans, FoodAt),
) -> (Vec<Effect>, Vec<MindEvent>) {
    let mut fx = Vec::new();
    let mut ev = Vec::new();
    if let Some(job) = econ.job.as_mut() {
        if let Some(e) = pay_due(job, pay, shop) {
            if let Effect::Money { from, amount, .. } = &e {
                ev.push(MindEvent::Wage(Wage {
                    from: *from,
                    to: pid,
                    amount: *amount,
                }));
            }
            fx.push(e);
        }
    }
    for (kind, payer, amount) in settle_income(&mut econ.dues, day) {
        if payer != Party::Person(pid) {
            fx.push(Effect::Money {
                from: payer,
                to: Party::Person(pid),
                amount,
            });
            ev.push(MindEvent::IncomeSettled(IncomeSettled {
                pid,
                kind,
                from: payer,
                amount,
            }));
        }
    }
    (fx, ev)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::person::fixtures::{PLENTY, SHOP};
    use crate::person::money::{good, Wallet};
    use crate::person::ties::NoBases;
    use crate::person::Econ;
    use we_contracts::effect::ObligationOp;
    use we_contracts::keys::ObligationId;
    use we_contracts::scales::TieScale;
    use we_core::id::WorldSeed;
    use we_core::scale::SkillId;
    use we_core::units::Money;

    #[test]
    fn routes_mind_effects() {
        let cfg = MindConfig::default();
        let seed = WorldSeed(1);
        let (a, b) = (PersonId(1), PersonId(2));
        let mut minds: BTreeMap<PersonId, MindState> = [
            (a, MindState::fresh(seed, a, 0)),
            (b, MindState::fresh(seed, b, 0)),
        ]
        .into_iter()
        .collect();
        let mut econs: BTreeMap<PersonId, Econ> = [
            (
                a,
                Econ {
                    wallet: Wallet { cash: Money(50) },
                    ..Econ::default()
                },
            ),
            (b, Econ::default()),
        ]
        .into_iter()
        .collect();
        let mut acc = Accounts::default();
        let mut ties = TieBook::default();
        let mut obl = ObligationStore::default();
        let fx = vec![
            Effect::Money {
                from: Party::Person(a),
                to: Party::Person(b),
                amount: Money(20),
            },
            Effect::Thing {
                from: Party::World,
                to: Party::Person(b),
                good: good("bread"),
                count: 1,
            },
            Effect::Mood {
                who: a,
                axis: MoodAxis::Pleasure,
                delta: 30,
            },
            Effect::Mood {
                who: a,
                axis: MoodAxis::Arousal,
                delta: 10,
            },
            Effect::Skill {
                who: b,
                skill: SkillId::CRAFT,
                mark: true,
            },
            Effect::Tie {
                a,
                b,
                scale: TieScale::Grudge,
                delta: 5,
            },
            Effect::Obligation {
                op: ObligationOp::Create {
                    id: ObligationId(1),
                    debtor: Party::Person(b),
                    creditor: Party::Person(a),
                    amount: Money(10),
                    due: None,
                },
            },
            Effect::Need {
                who: a,
                need: we_contracts::scales::NeedKey::Hunger,
                delta: 5,
            },
        ];
        let mut st = MindStores {
            minds: &mut minds,
            econs: &mut econs,
            accounts: &mut acc,
            ties: &mut ties,
            obligations: &mut obl,
        };
        let ev = apply_mind_effects(&fx, &mut st, 100, &NoBases, 1440, &cfg).unwrap();
        assert_eq!(econs[&b].wallet.cash, Money(20));
        assert!(minds[&b].today[&SkillId::CRAFT] > 0.0, "practice of today");
        assert_eq!(minds[&a].events.len(), 1);
        assert_eq!(
            ties.value(a, b, TieAxis::Grudge, 100, &NoBases, 1440, &cfg.ties),
            5
        );
        assert_eq!(obl.open_of(a).len(), 1);
        assert!(ev.iter().any(|e| matches!(e, MindEvent::MoodChanged(_))));
        assert_eq!(
            ev.iter()
                .filter(|e| matches!(e, MindEvent::Transfer(_)))
                .count(),
            2
        );
        let bad = vec![Effect::Money {
            from: Party::Person(b),
            to: Party::Person(a),
            amount: Money(999),
        }];
        let mut st = MindStores {
            minds: &mut minds,
            econs: &mut econs,
            accounts: &mut acc,
            ties: &mut ties,
            obligations: &mut obl,
        };
        assert!(apply_mind_effects(&bad, &mut st, 100, &NoBases, 1440, &cfg).is_err());
        let mut m = MindState::fresh(seed, a, 0);
        let f = raise_fear(&mut m, a, 5, 40.0, &cfg);
        assert!(matches!(f, MindEvent::FearChanged(FearChanged { fear, .. }) if fear == 40.0));
    }

    #[test]
    fn stress_effect_moves_stress_and_weights_memory() {
        // w1 3.11: a mood effect keyed stress goes to mood.stress_add; s07 3.3 weights the memory by (dp, da, ds).
        let cfg = MindConfig::default();
        let seed = WorldSeed(1);
        let a = PersonId(1);
        let mut minds: BTreeMap<PersonId, MindState> =
            [(a, MindState::fresh(seed, a, 0))].into_iter().collect();
        let mut econs: BTreeMap<PersonId, Econ> = BTreeMap::new();
        let mut acc = Accounts::default();
        let mut ties = TieBook::default();
        let mut obl = ObligationStore::default();
        let fx = vec![
            Effect::Mood {
                who: a,
                axis: MoodAxis::Stress,
                delta: 300,
            },
            Effect::Mood {
                who: a,
                axis: MoodAxis::Stress,
                delta: 100,
            },
        ];
        let mut st = MindStores {
            minds: &mut minds,
            econs: &mut econs,
            accounts: &mut acc,
            ties: &mut ties,
            obligations: &mut obl,
        };
        let ev = apply_mind_effects(&fx, &mut st, 100, &NoBases, 1440, &cfg).unwrap();
        let want = crate::mind::mood::stress_at(
            &crate::mind::mood::stress_add(
                &crate::mind::mood::StressAnchor { m: 100, v: 0 },
                100,
                400,
                &cfg.mood,
            ),
            100,
            &cfg.mood,
        );
        assert!(want > 0);
        assert_eq!(minds[&a].stress_at(100, &cfg.mood), want);
        assert!(ev.iter().any(|e| matches!(e, MindEvent::MoodChanged(MoodChanged { dstress, .. }) if *dstress == i32::from(want))));
        assert_eq!(minds[&a].events.len(), 1);
        assert_eq!(
            minds[&a].events[0].weight,
            crate::mind::mood::weight(0, 0, 400, &cfg.mood)
        );
    }

    #[test]
    fn memory_names_verb_and_party() {
        let cfg = MindConfig::default();
        let seed = WorldSeed(1);
        let (a, b) = (PersonId(1), PersonId(2));
        let mut minds: BTreeMap<PersonId, MindState> = [
            (a, MindState::fresh(seed, a, 0)),
            (b, MindState::fresh(seed, b, 0)),
        ]
        .into_iter()
        .collect();
        let mut econs: BTreeMap<PersonId, Econ> = BTreeMap::new();
        let mut acc = Accounts::default();
        let mut ties = TieBook::default();
        let mut obl = ObligationStore::default();
        let fx = vec![
            Effect::Mood {
                who: a,
                axis: MoodAxis::Pleasure,
                delta: 40,
            },
            Effect::Mood {
                who: b,
                axis: MoodAxis::Pleasure,
                delta: -60,
            },
            Effect::Tie {
                a: b,
                b: a,
                scale: TieScale::Grudge,
                delta: 5,
            },
        ];
        let src = EffectSource {
            verb: crate::person::verbs::vkey("insult"),
            actor: a,
            target: Some(b),
        };
        let mut st = MindStores {
            minds: &mut minds,
            econs: &mut econs,
            accounts: &mut acc,
            ties: &mut ties,
            obligations: &mut obl,
        };
        let ev = apply_action_effects(&fx, Some(&src), &mut st, 100, &NoBases, 1440, &cfg).unwrap();
        // The actor remembers the target; the target remembers the actor; kind is the verb.
        assert_eq!(minds[&a].events[0].kind.as_str(), "insult");
        assert_eq!(minds[&a].events[0].who, Some(b));
        assert_eq!(minds[&b].events[0].kind.as_str(), "insult");
        assert_eq!(minds[&b].events[0].who, Some(a));
        assert!(ev
            .iter()
            .any(|e| matches!(e, MindEvent::TieChanged(t) if t.cause == "insult")));
        assert_eq!(src.who_for(PersonId(7)), Some(a));
        let alone = EffectSource {
            verb: crate::person::verbs::vkey("eat"),
            actor: a,
            target: None,
        };
        assert_eq!(alone.who_for(a), None);
    }

    #[test]
    fn failed_batch_changes_nothing() {
        let cfg = MindConfig::default();
        let seed = WorldSeed(1);
        let (a, b) = (PersonId(1), PersonId(2));
        let mut minds: BTreeMap<PersonId, MindState> = [
            (a, MindState::fresh(seed, a, 0)),
            (b, MindState::fresh(seed, b, 0)),
        ]
        .into_iter()
        .collect();
        let mut econs: BTreeMap<PersonId, Econ> = [
            (
                a,
                Econ {
                    wallet: Wallet { cash: Money(50) },
                    ..Econ::default()
                },
            ),
            (b, Econ::default()),
        ]
        .into_iter()
        .collect();
        let mut acc = Accounts::default();
        let mut ties = TieBook::default();
        let mut obl = ObligationStore::default();
        let (m0, e0, t0, o0) = (minds.clone(), econs.clone(), ties.clone(), obl.clone());
        let ok_part = vec![
            Effect::Money {
                from: Party::Person(a),
                to: Party::Person(b),
                amount: Money(20),
            },
            Effect::Mood {
                who: a,
                axis: MoodAxis::Pleasure,
                delta: 30,
            },
            Effect::Tie {
                a,
                b,
                scale: TieScale::Grudge,
                delta: 5,
            },
        ];
        let bad_tails = vec![
            Effect::Skill {
                who: b,
                skill: SkillId(99),
                mark: true,
            },
            Effect::Obligation {
                op: ObligationOp::Create {
                    id: ObligationId(1),
                    debtor: Party::Person(a),
                    creditor: Party::Person(a),
                    amount: Money(10),
                    due: None,
                },
            },
            Effect::Money {
                from: Party::Person(b),
                to: Party::Person(a),
                amount: Money(999),
            },
        ];
        for tail in bad_tails {
            let mut fx = ok_part.clone();
            fx.push(tail);
            let mut st = MindStores {
                minds: &mut minds,
                econs: &mut econs,
                accounts: &mut acc,
                ties: &mut ties,
                obligations: &mut obl,
            };
            assert!(apply_mind_effects(&fx, &mut st, 100, &NoBases, 1440, &cfg).is_err());
            assert_eq!(minds, m0);
            assert_eq!(econs, e0);
            assert_eq!(ties, t0);
            assert_eq!(obl, o0);
        }
    }

    #[test]
    fn econ_day_pays() {
        let mut e = Econ::default();
        e.dues.push(crate::person::money::Due {
            kind: crate::person::money::IncomeKind::Pension,
            day: LocalDay(0),
            amount: Money(100),
            payer: Party::Polity(we_core::id::PolityId(1)),
        });
        let (fx, ev) = econ_day(&mut e, PersonId(1), LocalDay(0), (&PLENTY, SHOP));
        assert_eq!(fx.len(), 1);
        assert_eq!(ev.len(), 1);
        assert!(we_contracts::effect::effects_errors(&fx).is_empty());
    }
}
