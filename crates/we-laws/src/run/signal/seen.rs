//! What is felt at a distance from everybody who sends (`seen`, lines 1911-1916 of kernel.py).
use super::super::world::World;
use super::super::Ms;
use crate::error::Result;
use crate::quantity::Quantity;

/// One signal, as it is at a distance from its sender.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub carrier: String,
    pub from: String,
    /// The law that sends it.
    pub law: String,
    /// The instant of a pulse; None: it lasts.
    pub sent_at_ms: Option<Ms>,
    /// By name, in the unit of the carrier.
    pub sent: Vec<(String, Quantity)>,
    /// How long it is on its way. None: it never comes there, or `gaps` says why that cannot be told.
    pub delay_ms: Option<Ms>,
    /// Empty if it does not come. What is `faint` is told all the same.
    pub felt: Vec<(String, Quantity)>,
    /// Below the `least` of the carrier: no hearer would feel it.
    pub faint: bool,
    /// What cannot be told, as texts.
    pub gaps: Vec<String>,
}

impl World {
    /// What everybody who sends now, and the last pulse of every law at every place, is `r_m` metres away, in the order of the emitters. Asked of a world at
    /// rest at now ([`World::look`]).
    ///
    /// There is no hearer, so a carrier that reads a direction or a word cannot be told: `hangs on the direction` or `hangs on <words>`, `; put a
    /// node there that hears it`. (The prototype takes 0 for them and says nothing.) Refused: a distance that is not above 0 and finite.
    pub fn seen(&self, r_m: f64) -> Result<Vec<Seen>> {
        let _ = (self, r_m);
        todo!("task: carriers")
    }
}
