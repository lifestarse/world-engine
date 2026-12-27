//! Laws: what acts, on whom, and when.
use super::act::Act;
use super::Settings;
use crate::error::Result;
use crate::expr::Expr;
use crate::formula::Status;
use crate::quantity::Quantity;
use crate::unit::Units;
use serde_json::Value;
use std::collections::BTreeMap;

/// When a row acts. `rate` and `ask` come with branch 2.
#[derive(Clone, Debug, PartialEq)]
pub enum Timing {
    /// All the time while `when` is true.
    Running,
    /// Once each time `when` becomes true.
    Event,
    /// On dates: `at`, then every `every` (seconds).
    Every { every: Expr, at: Option<Expr> },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Law {
    pub id: String,
    /// The letters it acts on. `a`, `b`, `c` are the ends of one link (only `a`: a node alone); any other letter but `r` must
    /// be found by a reference such as `a.ruler`, given as the value.
    pub on: BTreeMap<String, Option<String>>,
    /// It has `r` in `on`: it drives a reaction.
    pub reacts: bool,
    pub num: BTreeMap<String, Quantity>,
    /// In an order in which each uses only what stands before it.
    pub lets: Vec<(String, Expr)>,
    pub when: Option<Expr>,
    pub timing: Timing,
    pub acts: Vec<Act>,
    pub status: Option<Status>,
    /// The way of an exchange; two laws that exchange the same by the same path are refused when bound.
    pub path: Option<String>,
    /// By what heat becomes motion or stored energy.
    pub makes_work: Option<String>,
    /// Why something comes from or goes to nowhere.
    pub outside: Option<String>,
    /// Laws whose place this one takes.
    pub instead_of: Vec<String>,
    /// Things that are allowed but probably not meant; shown by `check`.
    pub notes: Vec<String>,
}

/// Keys of a law in this build.
pub const KEYS: [&str; 16] = [
    "id",
    "on",
    "num",
    "let",
    "when",
    "event",
    "every",
    "at",
    "do",
    "status",
    "source",
    "path",
    "makes_work",
    "outside",
    "note",
    "instead_of",
];

impl Law {
    /// Reads the form of one law (the loop over `s.laws` in `World.__init__`). Units are checked later, by [`super::verify::law`].
    /// Messages start with `law <id>` for an unknown key and with the id alone for all others.
    ///
    /// Not in this build: `near`, `rate`, `ask`, `choices`, each by name ([`crate::LawsError::NotYet`]), before unknown keys are looked for.
    ///
    /// Refused:
    /// * no `do`, or more than 16 actions; `on` without `a`, or with `c` but without `b`; a letter with a dot; a reference that is not `<letter>.<name>`;
    ///   `event` together with `every`; `at` without `every`; a `status` that is none; an empty `makes_work`, `outside` or `path`;
    /// * `draw(` anywhere in `when`: `draw() in a condition would be thrown at every instant; ...` (text of the prototype), and else
    ///   `not_yet("draw()")`;
    /// * a row on `a` and `b` that moves or exchanges and never says `l.`: `acts between two things but reads nothing of what joins them`;
    /// * with `paths` in the book: an energy or move between two ends without one of them: `say with "path" which way it goes, one of air, rays`
    ///   (`end_of`: the letter before the dot counts; `send` does not);
    /// * a let that uses itself, directly or through others, and a let or number called like a letter of `on`, `w`, `l`, `left`, `q` or a number.
    ///
    /// A note: `one push holds a drive and a brake; only their difference is paid. Write two rows`, if some but not all
    /// [`crate::expr::Node::terms`] of a push read the speed of the pushed thing.
    ///
    /// `carriers` are the names of all carriers, for [`Act::read`].
    pub fn read(units: &Units, settings: &Settings, carriers: &[&str], v: &Value) -> Result<Law> {
        todo!(
            "task law: {units:?} {} {carriers:?} {v}",
            settings.words.len()
        )
    }
}

/// Sorts named expressions so that each uses only what stands before it; among those that are free, by name. So the order of keys in a file
/// means nothing. A circle is refused: `x is worked out from itself`. (The prototype takes the order of the file.)
pub fn in_order(lets: BTreeMap<String, Expr>) -> Result<Vec<(String, Expr)>> {
    todo!("task law: {}", lets.len())
}
