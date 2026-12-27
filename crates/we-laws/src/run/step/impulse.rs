//! Pushes, moved mass and changed inertia become speeds and grains (the part of `post` from line 1168 on, `meet` and the loop over `spin`, lines
//! 1168-1209 of kernel.py).
//!
//! The energy of motion has no store, so every joule that a speed gains or loses is booked here on a store: what goes out of the stores is exactly, to the
//! grain, what [`super::super::motion::Mover::energy`] finds more afterwards.
use super::super::bind::Island;
use super::super::grains::Grains;
use super::super::store::SlotId;
use super::post::{Deed, Manner};
use super::Ctx;
use crate::error::Result;

/// What the motion of a step comes to.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Settled {
    /// The new speeds and places.
    pub states: Vec<(SlotId, f64)>,
    /// Work, heat of braking and of meeting, and the rests, in the order in which they were found; a store may come more than once.
    pub moved: Vec<(SlotId, Grains)>,
}

/// Why a step cannot be settled as it stands, and what is to be done.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Cut {
    /// A push that heat pays would drive: the deed with this number does only this share (that at which the mean speed it works at is 0).
    Drives { deed: usize, share: f64 },
    /// The inertia of a node would not stay above 0. These deeds change it.
    Inertia { node: String, deeds: Vec<usize> },
}

/// Settles all motion of an island.
///
/// `start` are the values at the start; `values` those after everything else (states and grains) was posted, speeds and places still as at the start.
/// `deeds` have their final shares.
///
/// Notation, for one mover: m0 and m1 its inertia in `start` and in `values`, v0 its speed, A the sum over all flows of all deeds that change the speed
/// ([`super::eval::reach`]) of amount x share, w = v0 + A/2 the mean speed.
/// * **Impulse.** Of a push with amount a: running P = a (m0 + m1)/2, in an event P = a m0. The node `against` gets -P.
/// * **Moved mass** ([`super::super::bind::Load`]), x kg from giver to taker (the sign turns them round): it leaves with the mean speed of the giver, in an event
///   with v0 + (sum of P)/m0; one that stands still or is outside has 0. It takes x v out of the giver and brings it to the taker.
/// * **New speed**: m1 v1 = m0 v0 + sum of P + what came - what went. An inertia that changes by a state keeps m v in the same way. A node without anything that
///   changes its speed or inertia keeps the bits of its speed.
/// * **Work** of a push: W = P (w - w of the node against), with w = (v0 + v1)/2 if neither node has moved mass or a changed inertia (then it is exact). W > 0 comes out of
///   `by`, else -W goes into `to`.
/// * **Rest**: for each mover, energy before + work + 0.5 |x| v^2 of what came - that of what went - energy after. The packets of moved mass that reach a side that
///   stands still go into its heat. The rest goes, in grains, to the heat of the node if mass was moved; to `pays` if the inertia is a state that changed; else it is
///   rounding and goes to the store of the push with the largest |W| on this mover (the first by key if equal).
/// * **Place**: + (v0 + v1)/2 x length, in a running step only.
///
/// [`super::super::bind::What::Follow`] and [`super::super::bind::What::Work`] are never booked.
pub(super) fn settle(
    ctx: &Ctx<'_>,
    isl: &Island,
    start: &[f64],
    values: &[f64],
    deeds: &[Deed<'_>],
    manner: Manner,
) -> Result<std::result::Result<Settled, Cut>> {
    todo!("commit 3, task stepper")
}
