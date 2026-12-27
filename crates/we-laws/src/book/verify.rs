//! Everything about a law that can be told before there is a world (`World.build` of kernel.py without a place).
use super::scope::{counted_in, no_node, turned_in, LawScope};
use super::settings::{FIXED_LINK, FIXED_NODE, PACE};
use super::{under, Act, Book, End, Law, Names, Reaction, Settings, Timing};
use crate::error::{LawsError, Result};
use crate::expr::code::{Code, Op};
use crate::expr::compile::{compile_in, compile_truth};
use crate::expr::{run, Expr, NoEnv};
use crate::formula::Library;
use crate::unit::{Dim, Units};

/// Checks a law against the rest of the book: once without a reaction, or once for each reaction that names it.
///
/// Units: `when` is a truth; `every` and `at` are seconds; an amount is what it must be, in a running row per second:
/// energy J, move and turn the unit of the kind (turn: of what is used up), push force = inertia x speed per second (an event row: without the per
/// second), state the unit of the word, a sent value the unit of the carrier.
///
/// Refused, with the texts of `build`:
/// * `turn` or `r.` without `r` in `on`; `r` in `on` and no reaction that names the law: `no reaction names it under "by"` (the
///   prototype never wakes such a law and says nothing); a reaction that names a law without `r`;
/// * energy from or to `w` without `outside`: `energy from or to the outside needs a reason under "outside"`; a move from or to `w` without it:
///   `makes or ends <kind>; say why under "outside"`;
/// * heat of a node into a named store without `makes_work`: `turns heat of a into b.spring; say under "makes_work" by what (an expanding gas, a cell)`;
/// * energy from a carrier when no expression of the row reads `<letter>.gets.<carrier>.`: `takes energy from x without reading how much of it arrived
///   (a.gets.x...)`; energy into a carrier by a law without a send of it: `gives energy to x, but no send of this law takes it along`; a
///   carrier that carries no energy as a giver or a taker;
/// * a store or letter that is not on the row; a store whose word is not in J and is no field; a kind or tag that nobody has;
/// * a state that the kernel works out or keeps (`T m C heat gas`, `kg.x`, `n.x`, a field, a kind): `a.x is conserved or follows from what is conserved;
///   use energy, move or turn with a giver and a taker`; a place or a speed of a motion: `a.x is motion; only a push changes it`; the inertia of a motion
///   without `pays`, and `pays` for anything else;
/// * `no motion "x" in the book`; `unknown carrier x`; a carrier without a speed; `<carrier> sends P, eta` if other values are given; `<carrier> carries energy; say how
///   much ("energy") and out of which store ("from")`, and energy in one that carries none;
/// * a law in `instead_of` that does not exist, or the law itself;
/// * a change of the pace of time: `time_rate other than 1 is not in this build yet`;
/// * an `every` that reads nothing of the world and is below 1 ms, or has no value (`every: cannot be computed: a division by zero`),
///   and an `at` of that sort without a value;
/// * a tag as what comes from the outside; `left` of a reaction that uses up only gases.
///
/// Not told here: a `state` on a word in J. Such a word may be a plain number of one node and a store of energy of another, so
/// only the binding to a node can refuse the change of a store.
pub fn law(book: &Book, law: &Law) -> Result<()> {
    check_law(book, law).map_err(|e| e.at(&law.id))
}

fn check_law(book: &Book, law: &Law) -> Result<()> {
    for other in &law.instead_of {
        if *other == law.id {
            return Err(LawsError::why("instead_of names the law itself"));
        }
        if !book.laws.contains_key(other) {
            return Err(LawsError::why(format!(
                "instead_of: no law \"{other}\" in the book"
            )));
        }
    }
    let mut named = book.reactions.values().filter(|r| r.by.contains(&law.id));
    if law.reacts {
        let named: Vec<&Reaction> = named.collect();
        if named.is_empty() {
            return Err(LawsError::why("no reaction names it under \"by\""));
        }
        for r in named {
            Check::new(book, law, Some(r))?.all()?;
        }
        return Ok(());
    }
    if let Some(r) = named.next() {
        return Err(LawsError::why(format!(
            "reaction {} names it under \"by\", but it has no r in \"on\"",
            r.id
        )));
    }
    Check::new(book, law, None)?.all()
}

/// A law with one of its reactions.
struct Check<'a> {
    book: &'a Book,
    law: &'a Law,
    reaction: Option<&'a Reaction>,
    scope: LawScope<'a>,
}

impl<'a> Check<'a> {
    fn new(book: &'a Book, law: &'a Law, reaction: Option<&'a Reaction>) -> Result<Check<'a>> {
        Ok(Check {
            book,
            law,
            reaction,
            scope: LawScope::new(book, law, reaction)?,
        })
    }

    fn all(&mut self) -> Result<()> {
        let law = self.law;
        if let Some(e) = &law.when {
            compile_truth(&e.text, &e.node, &mut self.scope)?;
        }
        if let Timing::Every { every, at } = &law.timing {
            let second = self.unit("s")?;
            let code = compile_in(&every.text, &every.node, &second, &mut self.scope)?;
            let fixed = self.fixed(&code).map_err(|e| under("every", e))?;
            if fixed.is_some_and(|x| x < 0.001) {
                return Err(LawsError::why("\"every\" must be at least 0.001 s"));
            }
            if let Some(at) = at {
                let code = compile_in(&at.text, &at.node, &second, &mut self.scope)?;
                self.fixed(&code).map_err(|e| under("at", e))?;
            }
        }
        for a in &law.acts {
            self.act(a)?;
        }
        Ok(())
    }

    fn act(&mut self, a: &Act) -> Result<()> {
        match a {
            Act::Energy { amount, from, to } => {
                self.amount(amount, &self.unit("J")?)?;
                self.end(from, true)?;
                self.end(to, false)?;
                self.no_free_work(from, to)
            }
            Act::Move {
                amount,
                of,
                from,
                to,
                by,
            } => {
                self.amount(amount, counted_in(self.book, of)?)?;
                self.moved(of, from)?;
                self.moved(of, to)?;
                if *from == End::World && !self.book.kinds.contains_key(of) {
                    return Err(LawsError::why(format!(
                        "says only the tag {of} of what comes from the outside; name the kind"
                    )));
                }
                by.iter().try_for_each(|e| self.end(e, true))
            }
            Act::Turn { amount, gas } => {
                let Some(r) = self.reaction else {
                    return Err(LawsError::why("turn needs r in \"on\""));
                };
                self.amount(amount, &turned_in(self.book, r)?)?;
                self.node(gas)
            }
            Act::Push {
                force,
                along,
                of,
                by,
                to,
                against,
            } => {
                let settings = &self.book.settings;
                let Some(m) = settings.motions.get(along) else {
                    return Err(LawsError::why(format!("no motion \"{along}\" in the book")));
                };
                let inertia = match m.inertia.as_str() {
                    "m" => self.unit("kg")?,
                    word => settings.word(word)?.dim.clone(),
                };
                let dim = inertia.times(&settings.word(&m.speed)?.dim)?;
                self.amount(force, &dim)?;
                self.node(of)?;
                against.iter().try_for_each(|l| self.node(l))?;
                by.iter().try_for_each(|e| self.end(e, true))?;
                to.iter().try_for_each(|e| self.end(e, false))
            }
            Act::State {
                letter,
                word,
                by,
                pays,
            } => self.state(letter, word, by, pays.as_ref()),
            Act::Send {
                carrier,
                with,
                energy,
            } => {
                let book = self.book;
                let Some(c) = book.carriers.get(carrier) else {
                    return Err(LawsError::why(format!("unknown carrier {carrier}")));
                };
                if c.speed.is_none() {
                    return Err(LawsError::why(format!(
                        "{carrier} has no speed, so it would never arrive"
                    )));
                }
                if !with.keys().eq(c.sends.keys()) {
                    let all: Vec<&str> = c.sends.keys().map(String::as_str).collect();
                    return Err(LawsError::why(format!(
                        "{carrier} sends {}",
                        all.join(", ")
                    )));
                }
                for (e, dim) in with.values().zip(c.sends.values()) {
                    compile_in(&e.text, &e.node, dim, &mut self.scope)?;
                }
                match energy {
                    None if c.carries_energy => Err(LawsError::why(format!(
                        "{carrier} carries energy; say how much (\"energy\") and out of which store (\"from\")"
                    ))),
                    None => Ok(()),
                    Some(_) if !c.carries_energy => {
                        Err(LawsError::why(format!("{carrier} carries no energy")))
                    }
                    Some((e, from)) => {
                        self.amount(e, &self.unit("J")?)?;
                        self.end(from, true)
                    }
                }
            }
        }
    }

    /// The value of code that reads nothing of the world; None if it does. No finite value is a refusal.
    fn fixed(&self, code: &Code) -> Result<Option<f64>> {
        if code.ops().iter().any(|op| matches!(op, Op::Slot(_))) {
            return Ok(None);
        }
        let lib = &self.book.library;
        run(lib, code, &NoEnv, &[], &mut Vec::new())
            .map(Some)
            .map_err(|stop| lib.explain(stop))
    }

    fn unit(&self, text: &str) -> Result<Dim> {
        self.book.units.parse(text)
    }

    /// An amount in `dim`; in a running row per second.
    fn amount(&mut self, e: &Expr, dim: &Dim) -> Result<()> {
        let want = match self.law.timing {
            Timing::Running => dim.over(&self.unit("s")?)?,
            Timing::Event | Timing::Every { .. } => dim.clone(),
        };
        compile_in(&e.text, &e.node, &want, &mut self.scope).map(|_| ())
    }

    fn node(&self, letter: &str) -> Result<()> {
        if letter != "r" && self.law.on.contains_key(letter) {
            return Ok(());
        }
        Err(no_node(letter))
    }

    /// A giver or a taker of energy (`box` of `World.build`).
    fn end(&self, e: &End, gives: bool) -> Result<()> {
        match e {
            End::Node(letter) => self.node(letter),
            End::Store { letter, store } => {
                self.node(letter)?;
                let settings = &self.book.settings;
                let joule = self.unit("J")?;
                if settings.fields.contains(store) || settings.word(store)?.dim == joule {
                    return Ok(());
                }
                Err(LawsError::why(format!(
                    "{letter}.{store} is no store of energy; its unit is not J"
                )))
            }
            End::Carrier(id) => {
                if !self.book.carriers.get(id).is_some_and(|c| c.carries_energy) {
                    return Err(LawsError::why(format!("{id} carries no energy")));
                }
                if gives && !self.reads_arrival(id) {
                    return Err(LawsError::why(format!(
                        "takes energy from {id} without reading how much of it arrived (a.gets.{id}...)"
                    )));
                }
                if !gives && !self.sends(id) {
                    return Err(LawsError::why(format!(
                        "gives energy to {id}, but no send of this law takes it along"
                    )));
                }
                Ok(())
            }
            End::World if self.law.outside.is_none() => Err(LawsError::why(
                "energy from or to the outside needs a reason under \"outside\"",
            )),
            End::World => Ok(()),
        }
    }

    /// Does the row send this carrier? Else energy given to it would wait under way and nobody would ever hear of it.
    fn sends(&self, id: &str) -> bool {
        let mut acts = self.law.acts.iter();
        acts.any(|a| matches!(a, Act::Send { carrier, .. } if carrier == id))
    }

    /// Does any expression of the row read `<letter>.gets.<carrier>.`?
    fn reads_arrival(&self, id: &str) -> bool {
        let of_it = |name: &str| {
            name.split_once('.')
                .and_then(|(_, what)| what.strip_prefix("gets."))
                .and_then(|what| what.strip_prefix(id))
                .is_some_and(|rest| rest.starts_with('.'))
        };
        let exprs = self.law.exprs();
        exprs.iter().any(|e| e.node.names().into_iter().any(of_it))
    }

    /// One side of a move; `Act::read` lets only nodes and the outside through.
    fn moved(&self, of: &str, e: &End) -> Result<()> {
        match e {
            End::World if self.law.outside.is_none() => Err(LawsError::why(format!(
                "makes or ends {of}; say why under \"outside\""
            ))),
            End::World => Ok(()),
            End::Node(letter) => self.node(letter),
            End::Store { .. } | End::Carrier(_) => {
                Err(LawsError::why(format!("{of} is moved from node to node")))
            }
        }
    }

    fn no_free_work(&self, from: &End, to: &End) -> Result<()> {
        if let (End::Node(a), End::Store { letter, store }, None) = (from, to, &self.law.makes_work)
        {
            return Err(LawsError::why(format!(
                "turns heat of {a} into {letter}.{store}; say under \"makes_work\" by what (an expanding gas, a cell)"
            )));
        }
        Ok(())
    }

    fn state(&mut self, letter: &str, word: &str, by: &Expr, pays: Option<&End>) -> Result<()> {
        let book = self.book;
        let settings = &book.settings;
        let what = format!("{letter}.{word}");
        if letter == "l" {
            if !self.law.on.contains_key("b") {
                return Err(LawsError::why(format!(
                    "{what} needs a link: a row with b in \"on\""
                )));
            }
            if FIXED_LINK.contains(&word) {
                return Err(LawsError::why(format!(
                    "{what} is worked out by the kernel"
                )));
            }
        } else {
            self.node(letter)?;
            if FIXED_NODE.contains(&word)
                || ["kg.", "n.", "gets."].iter().any(|p| word.starts_with(p))
                || settings.fields.contains(word)
                || book.kinds.contains_key(word)
            {
                return Err(LawsError::why(format!("{what} is conserved or follows from what is conserved; use energy, move or turn with a giver and a taker")));
            }
        }
        if word == PACE {
            return Err(LawsError::not_yet(format!("{PACE} other than 1")));
        }
        let moves = |(place, m): (&String, &super::Motion)| place == word || m.speed == word;
        if settings.motions.iter().any(moves) {
            return Err(LawsError::why(format!(
                "{what} is motion; only a push changes it"
            )));
        }
        self.amount(by, &settings.word(word)?.dim)?;
        let inertia = letter != "l" && settings.motions.values().any(|m| m.inertia == word);
        match pays {
            None if inertia => Err(LawsError::why(format!("{what} is the inertia of a motion; say with \"pays\" which store gives or takes the work of changing it"))),
            Some(_) if !inertia => Err(LawsError::why(format!(
                "{what} is no inertia of a motion; nobody has to pay for its change (\"pays\")"
            ))),
            None => Ok(()),
            Some(e) => self.end(e, true),
        }
    }
}

/// The energy of each `with_mass` row is in J kg^-1 and reads only `w.` and words of `a.` and `b.`; else `with_mass <store>: ...`.
pub fn with_mass(units: &Units, lib: &Library, settings: &Settings) -> Result<()> {
    let mut names = Names::new(units, lib);
    for (name, word) in &settings.names() {
        if name.starts_with("w.") {
            names.place(name, &word.dim)?;
        } else {
            names.place(&format!("a.{name}"), &word.dim)?;
            names.place(&format!("b.{name}"), &word.dim)?;
        }
    }
    let per_kg = units.parse("J kg^-1")?;
    for row in &settings.with_mass {
        compile_in(&row.energy.text, &row.energy.node, &per_kg, &mut names)
            .map_err(|e| under("energy", e).at(&format!("with_mass {}", row.store)))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::{check, LawsError, Sources};
    use serde_json::{json, Value};

    /// The faults of one law in a book of a few words and two carriers.
    fn faults(law: Value) -> Vec<LawsError> {
        let mut row = law;
        row["id"] = json!("t");
        let book = json!({
            "words": {
                "time_rate": ["1", "how fast time runs"],
                "mark": ["1", "for the tests"],
                "wait": ["s", "for the tests"],
                "held": ["J", "for the tests"],
            },
            "carriers": {
                "rays": {"sends": {"v": "1"}, "speed": "10 m s^-1", "carries": "energy"},
                "beams": {"sends": {"v": "1"}, "speed": "10 m s^-1", "carries": "energy"}
            },
            "laws": [row],
        });
        let mut s = Sources::default();
        s.add("book", &book.to_string()).unwrap();
        let rows = check(&s, false).rows;
        rows.into_iter().flat_map(|r| r.faults).collect()
    }

    fn texts(law: Value) -> Vec<String> {
        faults(law).iter().map(ToString::to_string).collect()
    }

    fn dated(every: &str) -> Vec<String> {
        let act = json!({"state": "a.mark", "by": "1"});
        texts(json!({"on": ["a"], "num": {"p": "1 s"}, "every": every, "do": [act]}))
    }

    #[test]
    fn no_law_changes_the_pace_of_time() {
        let does = |word: &str| {
            let act = json!({"state": word, "by": "1"});
            json!({"on": ["a", "b"], "event": true, "do": [act]})
        };
        assert_eq!(texts(does("a.mark")), [""; 0]);
        for word in ["a.time_rate", "b.time_rate"] {
            let found = faults(does(word));
            assert!(
                matches!(found.as_slice(), [LawsError::NotYet { .. }]),
                "{found:?}"
            );
            assert_eq!(
                found[0].to_string(),
                "t: time_rate other than 1 is not in this build yet"
            );
        }
        // To read it is no change.
        let act = json!({"state": "a.mark", "by": "a.time_rate"});
        let reads = json!({"on": ["a"], "event": true, "do": [act]});
        assert_eq!(texts(reads), [""; 0]);
    }

    #[test]
    fn energy_goes_into_a_carrier_only_with_a_send() {
        let gives = |more: Option<&str>| {
            let mut acts = vec![json!({"energy": "1 J", "from": "a.held", "to": "rays"})];
            acts.extend(more.map(|carrier| {
                json!({"send": carrier, "with": {"v": "1"}, "energy": "2 J", "from": "a"})
            }));
            json!({"on": ["a"], "event": true, "do": acts})
        };
        let want = "t: gives energy to rays, but no send of this law takes it along";
        assert_eq!(texts(gives(None)), [want]);
        assert_eq!(texts(gives(Some("beams"))), [want]);
        // A second store may give to what is sent.
        assert_eq!(texts(gives(Some("rays"))), [""; 0]);
    }

    #[test]
    fn a_date_step_that_is_worked_out_is_checked_too() {
        for good in [
            "1 s", "0.001 s", "1 s/1000", "-(-5 s)", "p", "a.wait", "p-a.wait",
        ] {
            assert_eq!(dated(good), [""; 0], "{good}");
        }
        for short in [
            "0 s",
            "-5 s",
            "0*1 s",
            "1 s/5000",
            "p-p",
            "if(p>2 s, p, 0 s)",
        ] {
            let want = "t: \"every\" must be at least 0.001 s";
            assert_eq!(dated(short), [want], "{short}");
        }
        assert_eq!(
            dated("1 s/0"),
            ["t: every: cannot be computed: a division by zero"]
        );
        let at = json!({"on": ["a"], "every": "1 s", "at": "1 s/0", "do": [{"state": "a.mark", "by": 1}]});
        assert_eq!(texts(at), ["t: at: cannot be computed: a division by zero"]);
    }
}
