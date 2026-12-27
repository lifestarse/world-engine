//! What a row does.
use super::{bare_name, expression, under};
use crate::error::{LawsError, Result};
use crate::expr::Expr;
use crate::json::Row;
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
    /// The reaction of the row. Gases are taken from and given to the letter `gas`, else `a`. Nobody pays for gas that goes to a higher
    /// node, so the law then stands still with a gap; leave out `gas` and let a move with `by` take it up.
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

/// The actions of branch 2.
const LATER: [&str; 7] = ["make", "join", "cut", "end", "set", "split", "put"];

/// What a send of branch 2 may say besides, with its name in the refusal.
const SEND_LATER: [(&str, &str); 5] = [
    ("to", "send to one receiver (to)"),
    ("far", "send over a given way (far)"),
    ("of", "send a load (of)"),
    ("amount", "send a load (amount)"),
    ("says", "send a message (says)"),
];

/// The actions of this build with their keys. `send` stands first: it may hold the key `energy` too.
const ACTIONS: [(&str, &[&str]); 6] = [
    ("send", &["send", "with", "from", "energy"]),
    ("move", &["move", "of", "from", "to", "by"]),
    ("turn", &["turn", "gas"]),
    ("push", &["push", "along", "of", "by", "to", "against"]),
    ("state", &["state", "by", "pays"]),
    ("energy", &["energy", "from", "to"]),
];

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
        let row = Row::free(law, v)?;
        if let Some(Value::String(what)) = row.get("set") {
            if let Some(x) = what.strip_suffix(".in") {
                return Err(row.fault(placed(x)));
            }
        }
        if let Some(later) = LATER.iter().find(|k| row.has(k)) {
            return Err(LawsError::not_yet(*later).at(law));
        }
        let (name, keys) = which(&row)?;
        if name == "send" {
            if let Some((_, what)) = SEND_LATER.iter().find(|(k, _)| row.has(k)) {
                return Err(LawsError::not_yet(*what).at(law));
            }
        }
        Row::new(&format!("{law} {name}"), v, keys)?;
        match name {
            "send" => send(&row, carriers),
            "move" => moves(&row, carriers),
            "turn" => Ok(Act::Turn {
                amount: expr(&row, "turn")?,
                gas: letter(&row, "gas", "a")?,
            }),
            "push" => push(&row, carriers),
            "state" => state(&row, carriers),
            _ => match (end(&row, "from", carriers)?, end(&row, "to", carriers)?) {
                (Some(from), Some(to)) => Ok(Act::Energy {
                    amount: expr(&row, "energy")?,
                    from,
                    to,
                }),
                _ => Err(row.fault("energy needs a giver and a taker")),
            },
        }
    }

    /// All expressions in it, for the looks over a whole row.
    pub fn exprs(&self) -> Vec<&Expr> {
        match self {
            Act::Energy { amount, .. } | Act::Move { amount, .. } | Act::Turn { amount, .. } => {
                vec![amount]
            }
            Act::Push { force, .. } => vec![force],
            Act::State { by, .. } => vec![by],
            Act::Send { with, energy, .. } => {
                with.values().chain(energy.iter().map(|(e, _)| e)).collect()
            }
        }
    }
}

/// The one action a row names, with its keys.
fn which(row: &Row<'_>) -> Result<(&'static str, &'static [&'static str])> {
    let mut found = ACTIONS.iter().filter(|(name, _)| row.has(name));
    match (found.next(), found.next()) {
        (Some(&("send", keys)), _) => Ok(("send", keys)),
        (Some(&one), None) => Ok(one),
        _ => {
            let keys: Vec<&str> = row.entries().into_iter().map(|(k, _)| k).collect();
            Err(row.fault(format!("unknown action [{}]", keys.join(", "))))
        }
    }
}

/// Why no row may change where `x` stands.
fn placed(x: &str) -> String {
    format!("where a thing stands is changed by {{\"put\":\"{x}\",\"in\":...,\"at\":...}}, so that height and motion are booked")
}

fn moves(row: &Row<'_>, carriers: &[&str]) -> Result<Act> {
    let of = row.opt_str("of")?;
    let (Some(of), Some(from), Some(to)) =
        (of, end(row, "from", carriers)?, end(row, "to", carriers)?)
    else {
        return Err(row.fault("a move needs \"of\" (which kind), a giver and a taker"));
    };
    let by = end(row, "by", carriers)?;
    for e in [Some(&from), Some(&to), by.as_ref()].into_iter().flatten() {
        if let End::Carrier(x) = e {
            return Err(row.fault(format!(
                "a load of {x} is handed over when it arrives; no row can take it on the way"
            )));
        }
    }
    for e in [&from, &to] {
        if let End::Store { letter, store } = e {
            return Err(row.fault(format!(
                "a kind is moved from node to node; {letter}.{store} holds only energy"
            )));
        }
    }
    if from == End::World && to == End::World {
        return Err(row.fault(format!("moves {of} from the outside to the outside")));
    }
    Ok(Act::Move {
        amount: expr(row, "move")?,
        of: of.to_string(),
        from,
        to,
        by,
    })
}

fn push(row: &Row<'_>, carriers: &[&str]) -> Result<Act> {
    let (by, to) = (end(row, "by", carriers)?, end(row, "to", carriers)?);
    if by.is_none() && to.is_none() {
        return Err(
            row.fault("a push needs \"by\" (who pays for its work) or \"to\" (who takes the heat)")
        );
    }
    let against = match row.has("against") {
        true => Some(letter(row, "against", "")?),
        false => None,
    };
    Ok(Act::Push {
        force: expr(row, "push")?,
        along: row.opt_str("along")?.unwrap_or("x").to_string(),
        of: letter(row, "of", "a")?,
        by,
        to,
        against,
    })
}

fn state(row: &Row<'_>, carriers: &[&str]) -> Result<Act> {
    let what = row.str("state")?;
    let (letter, word) = match what.split_once('.') {
        Some((l, w)) if is_name(l) && !w.is_empty() => (l, w),
        _ => {
            return Err(row.fault(format!(
                "\"{what}\" is no state; write a letter, a dot and a word, such as a.x"
            )))
        }
    };
    if letter == "w" {
        return Err(row.fault(
            "the world row cannot be changed by a law; put the quantity in a node of the place",
        ));
    }
    if word == "in" {
        return Err(row.fault(placed(letter)));
    }
    Ok(Act::State {
        letter: letter.to_string(),
        word: word.to_string(),
        by: expr(row, "by")?,
        pays: end(row, "pays", carriers)?,
    })
}

fn send(row: &Row<'_>, carriers: &[&str]) -> Result<Act> {
    let mut with = BTreeMap::new();
    for (k, v) in row.pairs("with")? {
        with.insert(k.to_string(), to_expr(row.at, k, v)?);
    }
    let from = end(row, "from", carriers)?;
    let energy = match (row.has("energy"), from) {
        (true, from) => Some((
            expr(row, "energy")?,
            from.unwrap_or_else(|| End::Node("a".into())),
        )),
        (false, None) => None,
        (false, Some(_)) => {
            return Err(row.fault("\"from\" says who gives the energy; say how much (\"energy\")"))
        }
    };
    Ok(Act::Send {
        carrier: row.str("send")?.to_string(),
        with,
        energy,
    })
}

/// The expression under `key`: a text, or a plain number.
pub(super) fn expr(row: &Row<'_>, key: &str) -> Result<Expr> {
    to_expr(row.at, key, row.need(key)?)
}

pub(super) fn to_expr(at: &str, key: &str, v: &Value) -> Result<Expr> {
    expression(v).map_err(|e| under(key, e).at(at))
}

fn end(row: &Row<'_>, key: &str, carriers: &[&str]) -> Result<Option<End>> {
    row.opt_str(key)?
        .map(|text| End::read(row.at, carriers, text))
        .transpose()
}

/// The letter under `key`, or `other` if the key is not there.
fn letter(row: &Row<'_>, key: &str, other: &str) -> Result<String> {
    let l = row.opt_str(key)?.unwrap_or(other);
    if is_name(l) {
        Ok(l.to_string())
    } else {
        Err(row.fault(format!("{key} must be a letter of the row, not \"{l}\"")))
    }
}

/// A name without dots, as the expressions know it.
pub(super) fn is_name(s: &str) -> bool {
    bare_name(s).is_ok()
}

impl End {
    /// `w`, a carrier, `a` or `a.name`; anything else is refused.
    pub fn read(law: &str, carriers: &[&str], text: &str) -> Result<End> {
        if text == "w" {
            return Ok(End::World);
        }
        if carriers.contains(&text) {
            return Ok(End::Carrier(text.to_string()));
        }
        match text.split_once('.') {
            None if is_name(text) => Ok(End::Node(text.to_string())),
            Some((letter, store)) if is_name(letter) && is_name(store) => Ok(End::Store {
                letter: letter.to_string(),
                store: store.to_string(),
            }),
            _ => Err(LawsError::why(format!(
                "\"{text}\" gives and takes nothing; write a letter, a letter with a store such as a.x, a carrier or w"
            ))
            .at(law)),
        }
    }
}
