//! What a law moves at a place while it is being bound: its accounts are named, but not open yet.
use super::super::store::{SlotId, Stores};
use super::build::Way;
use super::{HeatPass, Load, LoadEnd, Send, Spin, What};
use crate::book::Grain;
use crate::error::Result;
use crate::expr::code::{Code, Op};
use std::collections::BTreeSet;

/// One side of a pair. Accounts are opened when it is sure that the law acts.
#[derive(Clone)]
pub(super) enum Side {
    Store(SlotId),
    Energy(String),
    Kind(String, Grain),
}

impl Side {
    pub(super) fn open(self, stores: &mut Stores) -> Result<SlotId> {
        match self {
            Side::Store(s) => Ok(s),
            Side::Energy(name) => stores.energy_account(&name),
            Side::Kind(name, grain) => stores.kind_account(&name, grain),
        }
    }
}

/// A [`What`] whose accounts are not open yet.
pub(super) enum Task {
    Pair {
        from: Side,
        to: Side,
        grain: Grain,
    },
    /// The state, and the speed and who pays for each motion whose inertia it is.
    State {
        slot: SlotId,
        spins: Vec<(SlotId, Side)>,
    },
    Push {
        speed: SlotId,
        other: Option<SlotId>,
        by: Side,
        to: Side,
        from_heat: bool,
    },
    Work {
        store: Side,
        gives: bool,
    },
    Ready(What),
}

impl Task {
    pub(super) fn open(self, stores: &mut Stores) -> Result<What> {
        Ok(match self {
            Task::Pair { from, to, grain } => What::Pair {
                from: from.open(stores)?,
                to: to.open(stores)?,
                grain,
            },
            Task::State { slot, spins } => {
                let mut open = Vec::new();
                for (speed, pays) in spins {
                    let pays = pays.open(stores)?;
                    open.push(Spin { speed, pays });
                }
                What::State { slot, spins: open }
            }
            Task::Push {
                speed,
                other,
                by,
                to,
                from_heat,
            } => What::Push {
                speed,
                other,
                by: by.open(stores)?,
                to: to.open(stores)?,
                from_heat,
            },
            Task::Work { store, gives } => What::Work {
                store: store.open(stores)?,
                gives,
            },
            Task::Ready(what) => what,
        })
    }
}

/// A [`Load`] whose accounts are not open yet. Of each end the speed, if it moves on this way, and the heat.
pub(super) struct LoadTask {
    pub flow: usize,
    pub kg: f64,
    pub from: (Option<SlotId>, Side),
    pub to: (Option<SlotId>, Side),
}

impl LoadTask {
    pub(super) fn open(self, stores: &mut Stores) -> Result<Load> {
        let mut end = |(speed, heat): (Option<SlotId>, Side)| -> Result<LoadEnd> {
            let heat = heat.open(stores)?;
            Ok(LoadEnd { speed, heat })
        };
        Ok(Load {
            flow: self.flow,
            kg: self.kg,
            from: end(self.from)?,
            to: end(self.to)?,
        })
    }
}

/// What the actions looked at so far move.
#[derive(Default)]
pub(super) struct Draft {
    /// Rate, fading (see [`super::Flow`]), and what is done.
    pub flows: Vec<(Code, bool, Task)>,
    pub heat: Vec<HeatPass>,
    pub ways: Vec<Way>,
    /// As [`super::Bound::lifts`].
    pub lifts: Vec<Code>,
    /// As [`super::Bound::unbooked`]. A set, so that a move by tag says it once.
    pub unbooked: BTreeSet<String>,
    pub loads: Vec<LoadTask>,
    /// As [`super::Bound::sends`].
    pub sends: Vec<Send>,
    /// The energies of `with_mass` that a move reads: place in the list of the book, who gives and who takes. An `if` in one is looked for
    /// like one of the law ([`super::conditions::ifs`]).
    pub masses: BTreeSet<(usize, String, String)>,
}

impl Draft {
    /// Adds energy that does not go with stuff. `from` and `to` are the temperatures of the ends that are the heat of a node; if there is one, a
    /// [`HeatPass`] says so, for else this heat would be taken for heat that goes with stuff.
    pub(super) fn passes(
        &mut self,
        ops: Vec<Op>,
        task: Task,
        (from, to): (Option<Code>, Option<Code>),
        free: bool,
    ) -> Result<()> {
        let code = Code::new(ops)?;
        if from.is_some() || to.is_some() {
            self.heat.push(HeatPass {
                flow: self.flows.len(),
                from,
                to,
                free,
                sent: false,
            });
        }
        let fade = matches!(task, Task::Pair { .. });
        self.flows.push((code, fade, task));
        Ok(())
    }
}
