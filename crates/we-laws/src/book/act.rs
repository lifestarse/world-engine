//! What a row does.
use crate::error::Result;
use crate::expr::Expr;
use serde_json::Value;
use std::collections::BTreeMap;

/// A giver or a taker (`box` of `World.build`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum End {
    /// `a`: the heat of a node, or the node itself in a `move`.
    Node(String),
    /// `a.held`: a named store of energy.
    Store { letter: String, store: String },
    /// The energy of a carrier that is under way.
    Carrier(String),
    /// `w`: the outside.
    World,
}

/// One action. Amounts are per second in a running row, and whole amounts in an event row. The actions that only change
/// what exists (make, join, cut, end, set, split, put) come with branch 2.
#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    /// Joules from one store to another.
    Energy { amount: Expr, from: End, to: End },
    /// A kind, or all kinds with a tag (`gas` is one). `by` pays when it is lifted.
    Move {
        amount: Expr,
        of: String,
        from: End,
        to: End,
        by: Option<End>,
    },
    /// The reaction of the row. Gases are taken from and given to the letter `gas`, else `a`.
    Turn { amount: Expr, gas: String },
    /// A force on the letter `of`, else `a`. At least one of `by` (pays the work) and `to` (takes the heat) is there.
    Push {
        force: Expr,
        along: String,
        of: String,
        by: Option<End>,
        to: Option<End>,
        against: Option<String>,
    },
    /// A plain number changes: `a.lit` is `("a", "lit")`. `pays`: who gives or takes the work, if it is an inertia.
    State {
        letter: String,
        word: String,
        by: Expr,
        pays: Option<End>,
    },
    /// A signal to all around. `energy` leaves the store beside it.
    Send {
        carrier: String,
        with: BTreeMap<String, Expr>,
        energy: Option<(Expr, End)>,
    },
}

impl Act {
    /// Reads one action (the loop over `acts` in `World.__init__`). `law` begins the messages, `carriers` are the names of all carriers.
    ///
    /// Which action it is: `make join cut end set split put` first, then `send`, then exactly one of `move turn push state energy`;
    /// else `unknown action [keys]`. Keys: energy: energy from to; move: move of from to by; turn: turn gas; push: push along of by to
    /// against; state: state by pays; send: send with from energy.
    ///
    /// Not in this build: each of the seven, by name (`make`, ...); `to`, `far`, `of`, `amount`, `says` of a send:
    /// `send to one receiver (to)` and so on. A `set` of `x.in` is refused before that:
    /// `where a thing stands is changed by {"put":"x","in":...,"at":...}, so that height and motion are booked`.
    ///
    /// Refused, with the texts of the prototype: `energy needs a giver and a taker`; a move without from, to or of; a push
    /// without `by` and `to`: `a push needs "by" (who pays for its work) or "to" (who takes the heat)`; a move from or to a carrier:
    /// `a load of x is handed over when it arrives; no row can take it on the way`; a state of the world row:
    /// `the world row cannot be changed by a law; put the quantity in a node of the place`; a `from` without `energy` in a send.
    pub fn read(law: &str, carriers: &[&str], v: &Value) -> Result<Act> {
        todo!("task law: {law} {carriers:?} {v}")
    }

    /// All expressions in it, for the looks over a whole row.
    pub fn exprs(&self) -> Vec<&Expr> {
        todo!("task law")
    }
}

impl End {
    /// `w`, a carrier, `a` or `a.name`; anything else is refused.
    pub fn read(law: &str, carriers: &[&str], text: &str) -> Result<End> {
        todo!("task law: {law} {carriers:?} {text}")
    }
}
