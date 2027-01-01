//! What the names in a law stand for at one place (`World.read`, `World.refer`, the calls in `World.tr` of kernel.py).
//! The table of names is [`LawScope`] itself: it is asked first, says what is no name at all and gives the unit; here
//! the number is found that belongs to it.
//!
//! It also keeps which nodes were looked at beyond the ends of the place ([`PlaceScope::seen`]): if one of them changes, or comes, the law is bound
//! anew here.
use super::super::gauge::{Gauge, Reader, Warmth, EMPTY};
use super::super::host;
use super::super::kept::{Kept, List, Undo};
use super::super::place::{Node as Spot, Places};
use super::super::store::{SlotId, Stores};
use super::super::world::GapNote;
use super::super::Ms;
use super::Site;
use crate::book::scope::{has_tag, over, LawScope, Met, Over, AXES};
use crate::book::{Book, Law, Reaction};
use crate::error::{LawsError, Result};
use crate::expr::code::{Code, Fn1, Op};
use crate::expr::{compile, Expr, Named, Node, Scope, Stop, Ty};
use crate::formula::{FormulaId, Signature};
use crate::unit::Units;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// The stores of what was told of the room of a node, by kind.
type Told = Option<Rc<BTreeMap<String, SlotId>>>;

/// A number of a thing (`par`): the node or link, and the word.
pub(super) type Number = (String, String);

/// A store that must be made before a law can be bound.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Want {
    Kind {
        node: String,
        kind: String,
    },
    Field {
        node: String,
        field: String,
    },
    /// The node must hear the carrier ([`Places::ear`]).
    Ear {
        node: String,
        carrier: String,
    },
}

impl Want {
    /// Makes the store, with nothing in it.
    pub(super) fn open(&self, book: &Book, places: &mut Places, stores: &mut Stores) -> Result<()> {
        match self {
            Want::Kind { node, kind } => places.stuff(book, stores, node, kind).map(drop),
            Want::Field { node, field } => places.field(book, stores, node, field).map(drop),
            Want::Ear { node, carrier } => places.ear(book, stores, node, carrier),
        }
    }
}

/// The gauges of a binding, shared by its laws. The same word of the same node is the same gauge as long as it reads the same: a node with one store more
/// has another temperature, under another number, and who still holds the old one reads the old one. A gauge that no law holds any more is
/// given up, and its number is used again.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Gauges {
    /// By number: name (`<node or link> <word>`) and gauge; None: free.
    rows: List<Option<(String, Gauge)>>,
    /// Name and number of each. In the middle of a change one name may stand here twice.
    named: Kept<(String, u32), ()>,
    /// How many laws hold a number; none is not written.
    held: Kept<u32, usize>,
    free: Kept<u32, ()>,
    /// Numbers that perhaps nobody holds. Empty between two changes, so it needs no notes.
    loose: BTreeSet<u32>,
}

impl Undo for Gauges {
    /// Rows, names, holders, free numbers.
    type Mark = [usize; 4];
    fn mark(&self) -> [usize; 4] {
        [
            self.rows.mark(),
            self.named.mark(),
            self.held.mark(),
            self.free.mark(),
        ]
    }
    fn back(&mut self, [rows, named, held, free]: [usize; 4]) {
        self.rows.back(rows);
        self.named.back(named);
        self.held.back(held);
        self.free.back(free);
        self.loose.clear();
    }
    fn settle(&mut self) {
        self.rows.settle();
        self.named.settle();
        self.held.settle();
        self.free.settle();
    }
    fn is_settled(&self) -> bool {
        self.rows.is_settled()
            && self.named.is_settled()
            && self.held.is_settled()
            && self.free.is_settled()
    }
}

impl Gauges {
    /// The number of the gauge with this name that reads what `make` gives. It is made if there is none; then somebody must hold it
    /// ([`Gauges::hold`]) before the next [`Gauges::sweep`].
    pub fn number(&mut self, name: String, make: impl FnOnce() -> Gauge) -> Result<u32> {
        let gauge = make();
        let first = (name, 0);
        let its = self.named.range(&first..);
        let mut its = its.map_while(|((of, n), ())| (*of == first.0).then_some(*n));
        if let Some(n) = its.find(|n| self.get(*n) == Some(&gauge)) {
            return Ok(n);
        }
        let (name, _) = first;
        let row = Some((name.clone(), gauge));
        let free = self.free.keys().next().copied();
        let n = match free {
            Some(n) => {
                self.free.remove(&n);
                self.rows.set(place(n)?, row);
                n
            }
            None => {
                let n = u32::try_from(self.rows.len()).map_err(|_| too_many())?;
                self.rows.push(row);
                n
            }
        };
        self.named.insert((name, n), ());
        self.loose.insert(n);
        Ok(n)
    }

    /// Did a number never mean anything here?
    pub(super) fn is_untouched(&self) -> bool {
        self.rows.is_empty()
    }

    /// Writes all of others into these, in which there is nothing, each under its number, and nobody holds them yet; `warm` is done to every warmth on
    /// the way.
    pub(super) fn take_over(&mut self, from: &Gauges, warm: impl Fn(&mut Warmth)) {
        self.rows.take_over(&from.rows, |row| {
            if let Some(w) = row.as_mut().and_then(|(_, gauge)| gauge.warmth()) {
                warm(w);
            }
        });
        self.named.take_over(&from.named);
        self.free.take_over(&from.free);
        self.loose.extend(from.held.keys());
    }

    /// None: nothing has this number now.
    pub fn get(&self, n: u32) -> Option<&Gauge> {
        let row = self.rows.get(usize::try_from(n).ok()?)?;
        row.as_ref().map(|(_, gauge)| gauge)
    }

    /// All gauges, by number.
    pub fn iter(&self) -> impl Iterator<Item = &Gauge> + '_ {
        self.rows.iter().flatten().map(|(_, gauge)| gauge)
    }

    /// One more law reads these.
    pub(super) fn hold(&mut self, numbers: &[u32]) {
        for n in numbers {
            let held = self.held.get(n).copied().unwrap_or(0);
            self.held.insert(*n, held + 1);
        }
    }

    /// One law less reads these. They stay until [`Gauges::sweep`], so within one change no number gets another meaning.
    pub(super) fn let_go(&mut self, numbers: &[u32]) {
        for n in numbers {
            match self.held.get(n).copied() {
                Some(held) if held > 1 => self.held.insert(*n, held - 1),
                _ => {
                    self.held.remove(n);
                    self.loose.insert(*n);
                }
            }
        }
    }

    /// Gives up every gauge that no law holds.
    pub(super) fn sweep(&mut self) -> Result<()> {
        for n in std::mem::take(&mut self.loose) {
            let at = place(n)?;
            if self.held.contains_key(&n) {
                continue;
            }
            let Some((name, _)) = self.rows.get(at).and_then(Option::as_ref) else {
                continue;
            };
            let name = name.clone();
            self.rows.set(at, None);
            self.named.remove(&(name, n));
            self.free.insert(n, ());
        }
        Ok(())
    }

    /// The gauges that a code reads.
    pub(super) fn of<'g>(&'g self, code: &'g Code) -> impl Iterator<Item = &'g Gauge> + 'g {
        code.ops().iter().filter_map(move |op| match op {
            Op::Slot(n) => self.get(*n),
            _ => None,
        })
    }
}

fn too_many() -> LawsError {
    LawsError::why("the laws read too many different words")
}

fn place(n: u32) -> Result<usize> {
    usize::try_from(n).map_err(|_| too_many())
}

/// Somebody that `sum`, `most` or `least` goes over.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Neighbour {
    node: String,
    /// None: it names `a` under a reference.
    link: Option<String>,
}

/// The names of one law at one place.
///
/// * Everything kept in an outside node, every `par` and every constant is an `Op::Const` (but for the temperature of a side that
///   gives only when a flow runs back, see `content` in acts.rs, and for what is told in a hosted world: `T`, and the stuff and words of its room). The rest is `Op::Slot(n)`,
///   n a number of [`Gauges`].
/// * A word that the place does not have is put into `lacks` with the letter it was asked with, and the name is an error;
///   the builder sees `lacks` and lets the law sleep. An error with empty `lacks` and `wants` is a real refusal.
/// * `a.T` and `a.C` of an outside node without heat capacity: `T` is lacking. In a hosted world `T` is told all the same, `C` is lacking, and
///   to read `heat` of an outside node is refused.
/// * `a.kg.<kind>` that the node does not hold is 0; a tag nobody there has is 0.
/// * `l.far` needs x, y and z of both ends; they may be states or numbers. The one that is missing is lacking, such as `b.z`.
/// * `sum(x)`, `most(x)`, `least(x)` go over the links at `a` in the order of their names; `b` is the other end (a or b of the
///   link, not c), `l` the link. With `b.<reference>` as the second input they go over all nodes that name `a` under it, in the
///   order of names. A neighbour that lacks a word of `x` is left out, and its words are not lacking (those of the other letters
///   are). No neighbour: `sum` is 0; `most` and `least` give the second input, or lack `<call>: no neighbour has <words of x>`.
/// * `same` and `known` are settled here: references do not change in this build. A reference that names no node here is unknown.
/// * `a.gets.<carrier>.<felt>` is a state that only an arrival changes. A node that does not hear the carrier yet is made to hear it
///   ([`Want::Ear`]). An outside node hears nothing: there the word is lacking. That nobody can send a carrier without a speed is no fault.
pub struct PlaceScope<'a> {
    pub book: &'a Book,
    pub places: &'a Places,
    pub stores: &'a Stores,
    pub law: &'a Law,
    pub reaction: Option<&'a Reaction>,
    pub site: &'a Site,
    /// The node of each letter of `on` (but `r`), references followed.
    pub letters: BTreeMap<String, String>,
    pub gauges: &'a mut Gauges,
    /// Lets already worked out, in order.
    pub lets: Vec<(String, Named)>,
    pub lacks: Vec<String>,
    pub wants: Vec<Want>,
    /// The nodes that were looked at: named by a reference (also if no such node is there), or a neighbour of a `sum`. The ends of the place may be
    /// missing in it.
    pub(super) seen: BTreeSet<String>,
    /// The numbers of nodes and links that went into the code as constants, or were asked for how much they are.
    pub(super) numbers: BTreeSet<Number>,
    /// What [`host::told_stuff`] said of each node that was asked about. No store comes while a law is worked out.
    told: BTreeMap<&'a str, Told>,
    /// The names of the law without a place.
    table: LawScope<'a>,
    /// Who `b` and `l` are inside a `sum`.
    neighbour: Option<Neighbour>,
    /// Words that the law lacks only because mass must not move without them ([`PlaceScope::one_sided`]), each with the gap that tells it.
    uncounted: BTreeMap<String, GapNote>,
    /// Inside an energy of `with_mass`: the letters of the row that give and take the mass. It calls them `a` and `b`.
    carried: Option<[String; 2]>,
}

impl<'a> PlaceScope<'a> {
    pub fn new(
        book: &'a Book,
        places: &'a Places,
        stores: &'a Stores,
        law: &'a Law,
        reaction: Option<&'a Reaction>,
        site: &'a Site,
        gauges: &'a mut Gauges,
    ) -> Result<PlaceScope<'a>> {
        let mut letters = BTreeMap::new();
        for letter in law.on.keys() {
            let node = match letter.as_str() {
                "a" => Some(&site.a),
                "b" => site.b.as_ref(),
                "c" => site.c.as_ref(),
                _ => None,
            };
            if let Some(node) = node {
                letters.insert(letter.clone(), node.clone());
            }
        }
        Ok(PlaceScope {
            book,
            places,
            stores,
            law,
            reaction,
            site,
            letters,
            gauges,
            lets: Vec::new(),
            lacks: Vec::new(),
            wants: Vec::new(),
            seen: BTreeSet::new(),
            numbers: BTreeSet::new(),
            told: BTreeMap::new(),
            table: LawScope::kept(book, law, reaction)?,
            neighbour: None,
            uncounted: BTreeMap::new(),
            carried: None,
        })
    }

    /// Finds the node of every letter that is a reference (first lines of `build`), then works out the lets. A
    /// reference to a node that is not here is lacking.
    pub fn prepare(&mut self) -> Result<()> {
        self.find_letters()?;
        let law = self.law;
        for (name, e) in &law.lets {
            let (code, ty) = compile(&e.node, self)?;
            let ops = code.ops().to_vec();
            self.lets.push((name.clone(), Named { ops, ty }));
        }
        Ok(())
    }

    /// A reference may start at a letter that is a reference itself, so it is gone round until nothing new is found.
    fn find_letters(&mut self) -> Result<()> {
        let law = self.law;
        let mut fault = None;
        let mut waiting: Vec<(&str, &str)> = Vec::new();
        for (letter, from) in &law.on {
            waiting.extend(from.as_ref().map(|f| (letter.as_str(), f.as_str())));
        }
        loop {
            let before = waiting.len();
            let mut rest = Vec::new();
            for (letter, from) in waiting {
                let (base, name) = from.split_once('.').unwrap_or((from, ""));
                let Some(node) = self.letters.get(base).cloned() else {
                    rest.push((letter, from));
                    continue;
                };
                match self.referred(&node, name) {
                    Some(whom) => {
                        self.letters.insert(letter.to_string(), whom);
                    }
                    None => fault = Some(self.lacking(from.to_string())),
                }
            }
            if rest.len() == before || rest.is_empty() {
                break;
            }
            waiting = rest;
        }
        fault.map_or(Ok(()), Err)
    }

    /// The node here that a node names under a reference.
    fn referred(&mut self, node: &str, name: &str) -> Option<String> {
        let places = self.places;
        let whom = places.nodes.get(node)?.refs.get(name)?;
        self.seen.insert(whom.clone());
        places.nodes.contains_key(whom).then(|| whom.clone())
    }

    /// Notes a word that the place does not have.
    pub(super) fn lacking(&mut self, what: String) -> LawsError {
        let e = LawsError::why(format!("lacks {what}"));
        self.lacks.push(what);
        e
    }

    /// Notes a store that must be made first.
    pub(super) fn wanting(&mut self, what: Want) -> LawsError {
        self.wants.push(what);
        LawsError::why("needs a store that is not there yet")
    }

    /// The node of a letter.
    pub(super) fn spot(&mut self, letter: &str) -> Result<&'a Spot> {
        let places = self.places;
        let name = match &self.neighbour {
            Some(n) if letter == "b" => Some(&n.node),
            _ => self.letters.get(letter),
        };
        if let Some(spot) = name.and_then(|n| places.nodes.get(n)) {
            return Ok(spot);
        }
        let from = self.law.on.get(letter).cloned().flatten();
        Err(self.lacking(from.unwrap_or_else(|| letter.to_string())))
    }

    /// Is there nothing here that could change?
    pub(super) fn all_outside(&self) -> bool {
        let places = self.places;
        let link = self.site.link.as_ref().and_then(|l| places.links.get(l));
        // A state of the link may belong to its third end, which the law need not name.
        link.is_none_or(|l| l.state.is_empty())
            && self
                .letters
                .values()
                .all(|n| places.nodes.get(n).is_some_and(|n| n.outside))
    }

    /// Goes to a neighbour, or with None back to the row; gives where it was before.
    pub(super) fn enter(&mut self, to: Option<Neighbour>) -> Option<Neighbour> {
        self.table.meet(to.as_ref().map(|n| match n.link {
            Some(_) => Met::Link,
            None => Met::Reference,
        }));
        std::mem::replace(&mut self.neighbour, to)
    }

    /// Goes into an energy of `with_mass` between a giver and a taker, or with None back to the row; gives where it was before.
    pub(super) fn carry(&mut self, to: Option<[String; 2]>) -> Option<[String; 2]> {
        std::mem::replace(&mut self.carried, to)
    }

    /// What a kg takes along from `giver` to `taker`, by an energy of `with_mass`. Else the words of it that the two do not have, each with the
    /// letter of the law. Whether the law lacks them is for [`super::push::counted`] to say.
    pub(super) fn with_mass(
        &mut self,
        energy: &Expr,
        giver: &str,
        taker: &str,
    ) -> Result<std::result::Result<Vec<Op>, Vec<String>>> {
        let before = self.carry(Some([giver.to_string(), taker.to_string()]));
        let (lacks, wants) = (self.lacks.len(), self.wants.len());
        // Every name is asked for, so that it does not matter which one is lacking. Only what this notes is of interest.
        for name in energy.node.names() {
            drop(self.name(name));
        }
        let made = if self.lacks.len() > lacks {
            self.wants.truncate(wants);
            Ok(Err(self.lacks.split_off(lacks)))
        } else {
            compile(&energy.node, self).map(|(code, _)| Ok(code.ops().to_vec()))
        };
        self.carry(before);
        made
    }

    /// Notes as lacking each word of an energy of `with_mass` that exactly one of two nodes has. `without`: the words that they do not have, each with
    /// its letter. None: there is no such word, and what neither has is not known here.
    pub(super) fn one_sided(
        &mut self,
        field: &str,
        (giver, taker): (&str, &str),
        without: &BTreeSet<String>,
    ) -> Result<Option<LawsError>> {
        let (from, to) = (&self.spot(giver)?.name, &self.spot(taker)?.name);
        let mut fault = None;
        for (letter, name, other) in [(giver, from, taker), (taker, to, giver)] {
            let start = format!("{letter}.");
            for word in without.iter().filter_map(|w| w.strip_prefix(&start)) {
                if without.contains(&format!("{other}.{word}")) {
                    continue;
                }
                let lacking = format!("{letter}.{word}");
                let gap = GapNote {
                    at: self.site.key(self.law),
                    sort: format!("no word {name} {word}"),
                    text: format!(
                        "does nothing: it moves mass between {from} and {to}, and its {field} cannot be counted, because {name} has no {word}"
                    ),
                };
                self.uncounted.entry(lacking.clone()).or_insert(gap);
                fault = Some(self.lacking(lacking));
            }
        }
        Ok(fault)
    }

    /// The gaps of a law that lacks nothing but words without which mass must not move. It would act here, so its sleep is told. Empty if it lacks
    /// another word too: then it is not meant for this place. Empty also where nothing can change.
    pub(super) fn untold(&self) -> Vec<GapNote> {
        let mut gaps: Vec<GapNote> = Vec::new();
        for word in &self.lacks {
            match self.uncounted.get(word) {
                Some(gap) if !gaps.contains(gap) => gaps.push(gap.clone()),
                Some(_) => {}
                None => return Vec::new(),
            }
        }
        if self.all_outside() {
            gaps.clear();
        }
        gaps
    }

    /// A name in an energy of `with_mass`. Numbers and lets of the law mean nothing there.
    fn of_mass(&mut self, [giver, taker]: &[String; 2], name: &str) -> Result<Named> {
        let book = self.book;
        let (letter, what) = match name.split_once('.') {
            Some(("w", what)) => {
                let known = self.table.name(name)?;
                if !known.ops.iter().any(|op| matches!(op, Op::Slot(_))) {
                    return Ok(known);
                }
                let ops = self.cycle(what)?;
                return Ok(Named { ops, ty: known.ty });
            }
            Some(("a", what)) => (giver, what),
            Some(("b", what)) => (taker, what),
            _ => {
                return Err(LawsError::why(format!(
                    "{name} means nothing in an energy of \"with_mass\""
                )))
            }
        };
        let ty = Ty::Num(book.settings.word(what)?.dim.clone());
        let ops = self.of_node(letter, what)?;
        Ok(Named { ops, ty })
    }

    /// A gauge of a node. What an outside node keeps never changes, so it is worked out now; but what is told of its room does.
    fn gauge(&mut self, letter: &str, spot: &Spot, word: &str, gauge: Gauge) -> Result<Vec<Op>> {
        if !spot.outside || gauge.is_clock() || gauge.is_told() {
            let name = format!("{} {word}", spot.name);
            return Ok(vec![Op::Slot(self.gauges.number(name, || gauge)?)]);
        }
        let value: std::result::Result<f64, Stop> = gauge.read(&AsTheyAre(self.stores));
        match value {
            Ok(x) => Ok(vec![Op::Const(x)]),
            Err(Stop::Math(EMPTY)) => Err(self.lacking(format!("{letter}.{word}"))),
            Err(stop) => Err(self.book.library.explain(stop)),
        }
    }

    fn told_stuff(&mut self, spot: &'a Spot) -> Told {
        spot.room.as_ref()?;
        let stores = self.stores;
        let told = self.told.entry(&spot.name);
        told.or_insert_with(|| host::told_stuff(stores, spot).map(Rc::new))
            .clone()
    }

    /// How much there is of a kind in a node, or of all kinds with a tag. None: nothing in it is that.
    fn holding(&mut self, spot: &'a Spot, name: &str) -> Option<Gauge> {
        let told = self.told_stuff(spot);
        let stuff = told.as_deref().unwrap_or(&spot.stuff);
        let kinds = &self.book.kinds;
        let held: Vec<SlotId> = if kinds.contains_key(name) {
            stuff.get(name).copied().into_iter().collect()
        } else {
            let tagged = |id: &str| kinds.get(id).is_some_and(|k| has_tag(k, name));
            let all = stuff.iter().filter(|(id, _)| tagged(id));
            all.map(|(_, s)| *s).collect()
        };
        let gauge = (!held.is_empty()).then_some(Gauge::Amount(held))?;
        Some(of_room(told.is_some(), gauge))
    }

    /// `C`, `m`, `gas` and `gaskg`: sums over all the stuff of a node, in a room whose stuff was told over that.
    fn of_stuff(&mut self, letter: &str, spot: &'a Spot, what: &str) -> Result<Vec<Op>> {
        let book = self.book;
        let told = self.told_stuff(spot);
        let stuff = told.as_deref().unwrap_or(&spot.stuff);
        let gases = stuff
            .iter()
            .filter_map(|(id, s)| Some((*s, book.kinds.get(id)?)))
            .filter(|(_, k)| k.gas);
        let gauge = match what {
            "C" => {
                let warmth = Warmth::with(book, spot, stuff);
                if told.is_some() {
                    if !warmth.can_hold_heat() {
                        return Err(self.lacking(format!("{letter}.C")));
                    }
                } else if spot.outside {
                    // Is there anything that holds heat? With a told T only the capacity can be lacking.
                    let word = if spot.room.is_some() { "C" } else { "T" };
                    self.gauge(letter, spot, word, Gauge::Temperature(warmth.clone()))?;
                }
                Gauge::Capacity(warmth)
            }
            "m" => Gauge::mass_of(book, stuff),
            "gaskg" => Gauge::Amount(gases.map(|(s, _)| s).collect()),
            _ => Gauge::Moles(gases.filter_map(|(s, k)| Some((s, k.molar?))).collect()),
        };
        self.gauge(letter, spot, what, of_room(told.is_some(), gauge))
    }

    /// `<letter>.<what>`.
    pub(super) fn of_node(&mut self, letter: &str, what: &str) -> Result<Vec<Op>> {
        let book = self.book;
        let spot = self.spot(letter)?;
        if let Some(kind) = what.strip_prefix("kg.").or_else(|| what.strip_prefix("n.")) {
            let Some(gauge) = self.holding(spot, kind) else {
                return Ok(vec![Op::Const(0.0)]);
            };
            return self.gauge(letter, spot, &format!("kg.{kind}"), gauge);
        }
        if let Some(arrived) = what.strip_prefix("gets.") {
            return self.heard(letter, spot, arrived);
        }
        let gauge = match what {
            "T" => Gauge::temperature(book, spot),
            "C" | "m" | "gas" | "gaskg" => return self.of_stuff(letter, spot, what),
            "heat" if spot.room.is_some() => {
                return Err(LawsError::why(format!(
                    "reads {letter}.heat, but {} is outside in a hosted world; its T is told, its heat is not known",
                    spot.name
                )));
            }
            "heat" => Gauge::Heat(Warmth::of(book, spot)),
            "age" => Gauge::Age {
                born_ms: spot.born_ms,
                start_s: spot.age_s,
            },
            _ => return self.given(letter, spot, what),
        };
        self.gauge(letter, spot, what, gauge)
    }

    /// `<carrier>.<felt>` of what arrives at a node.
    fn heard(&mut self, letter: &str, spot: &Spot, what: &str) -> Result<Vec<Op>> {
        if spot.outside {
            return Err(self.lacking(format!("{letter}.gets.{what}")));
        }
        let (carrier, felt) = what.split_once('.').unwrap_or((what, ""));
        let Some(words) = spot.gets.get(carrier) else {
            return Err(self.wanting(Want::Ear {
                node: spot.name.clone(),
                carrier: carrier.to_string(),
            }));
        };
        match words.get(felt) {
            Some(slot) => {
                let word = format!("gets.{what}");
                self.gauge(letter, spot, &word, Gauge::Level(*slot))
            }
            None => Err(LawsError::why(format!(
                "\"{felt}\" is not felt of {carrier} at {}",
                spot.name
            ))),
        }
    }

    /// A word that was told of the room of the node or that its description gave, or a field.
    fn given(&mut self, letter: &str, spot: &Spot, what: &str) -> Result<Vec<Op>> {
        if let Some(s) = host::told_word(self.stores, spot, what) {
            return self.gauge(letter, spot, what, Gauge::Told(s));
        }
        if let Some(s) = spot.state.get(what).or_else(|| spot.energy.get(what)) {
            return self.gauge(letter, spot, what, Gauge::Level(*s));
        }
        if let Some(x) = spot.par.get(what) {
            self.numbers.insert((spot.name.clone(), what.to_string()));
            return Ok(vec![Op::Const(*x)]);
        }
        if !self.book.settings.fields.contains(what) {
            return Err(self.lacking(format!("{letter}.{what}")));
        }
        if spot.outside {
            return Ok(vec![Op::Const(0.0)]);
        }
        Err(self.wanting(Want::Field {
            node: spot.name.clone(),
            field: what.to_string(),
        }))
    }

    /// The state of the link that the row stands on.
    pub(super) fn link_state(&mut self, word: &str) -> Result<SlotId> {
        let places = self.places;
        let link = self.site.link.as_ref().and_then(|l| places.links.get(l));
        match link.and_then(|l| l.state.get(word)) {
            Some(s) => Ok(*s),
            None => Err(self.lacking(format!("l.{word}"))),
        }
    }

    /// `l.<what>`.
    fn of_link(&mut self, what: &str) -> Result<Vec<Op>> {
        if what == "far" {
            return self.far();
        }
        let places = self.places;
        let name = match &self.neighbour {
            Some(n) => n.link.as_ref(),
            None => self.site.link.as_ref(),
        };
        let Some(link) = name.and_then(|n| places.links.get(n)) else {
            return Err(self.lacking(format!("l.{what}")));
        };
        let gauge = if what == "age" {
            Gauge::Age {
                born_ms: link.born_ms,
                start_s: 0.0,
            }
        } else if let Some(s) = link.state.get(what) {
            Gauge::Level(*s)
        } else if let Some(x) = link.par.get(what) {
            self.numbers.insert((link.name.clone(), what.to_string()));
            return Ok(vec![Op::Const(*x)]);
        } else {
            return Err(self.lacking(format!("l.{what}")));
        };
        let name = format!("{} {what}", link.name);
        Ok(vec![Op::Slot(self.gauges.number(name, || gauge)?)])
    }

    /// The distance between `a` and `b`.
    fn far(&mut self) -> Result<Vec<Op>> {
        let (a, b) = (self.spot("a")?, self.spot("b")?);
        let mut ops = Vec::new();
        let mut fault = None;
        for axis in AXES {
            // Both are asked before either is an error, so that every lacking word is noted.
            let (p, q) = (self.given("a", a, axis), self.given("b", b, axis));
            match (p, q) {
                (Ok(p), Ok(q)) => {
                    let first = ops.is_empty();
                    ops.extend(p);
                    ops.extend(q);
                    ops.extend([Op::Sub, Op::PowI(2)]);
                    if !first {
                        ops.push(Op::Add);
                    }
                }
                (Err(e), _) | (_, Err(e)) => fault = Some(e),
            }
        }
        ops.push(Op::Fn1(Fn1::Sqrt));
        fault.map_or(Ok(ops), Err)
    }

    /// What can still react.
    fn left(&mut self, r: &Reaction) -> Result<Vec<Op>> {
        let spot = self.spot("a")?;
        let told = self.told_stuff(spot);
        let stuff = told.as_deref().unwrap_or(&spot.stuff);
        let mut kinds = Vec::new();
        let mut fault = None;
        for (id, n) in used_up(self.book, r) {
            match stuff.get(id) {
                Some(s) => kinds.push((*s, n)),
                None => fault = Some(self.lacking(format!("a.kg.{id}"))),
            }
        }
        match fault {
            Some(e) => Err(e),
            None => {
                let gauge = of_room(told.is_some(), Gauge::Left(kinds));
                self.gauge("a", spot, &format!("left {}", r.id), gauge)
            }
        }
    }

    /// Everybody that `over` means and who has all words of `x`, with the code of `x` for each. All are asked before the first failure is
    /// given back, so that the stores that many neighbours need are wanted in one round.
    pub(super) fn neighbours(
        &mut self,
        x: &Node,
        over: Over<'_>,
    ) -> Result<Vec<(Neighbour, Vec<Op>)>> {
        let me = &self.spot("a")?.name;
        let places = self.places;
        let mut all = Vec::new();
        match over {
            Over::Links(_) => {
                for l in places.links_of(me) {
                    for (here, there) in [(&l.a, &l.b), (&l.b, &l.a)] {
                        if here == me && there != me {
                            all.push(Neighbour {
                                node: there.clone(),
                                link: Some(l.name.clone()),
                            });
                        }
                    }
                }
            }
            Over::Naming(reference) => {
                let names_me = |n: &&Spot| n.refs.get(reference) == Some(me);
                all.extend(places.naming(me).filter(names_me).map(|n| Neighbour {
                    node: n.name.clone(),
                    link: None,
                }));
            }
        }
        self.seen.extend(all.iter().map(|n| n.node.clone()));
        let mut out = Vec::new();
        let mut fault = None;
        for n in all {
            let before = self.enter(Some(n.clone()));
            let made = self.of_neighbour(x);
            self.enter(before);
            match made {
                Ok(ops) => out.extend(ops.map(|ops| (n, ops))),
                Err(e) => fault = fault.or(Some(e)),
            }
        }
        fault.map_or(Ok(out), Err)
    }

    /// `x` for the neighbour that was entered. None: it lacks a word, and so does not count.
    fn of_neighbour(&mut self, x: &Node) -> Result<Option<Vec<Op>>> {
        let (lacks, wants) = (self.lacks.len(), self.wants.len());
        let e = match compile(x, self) {
            Ok((code, _)) => return Ok(Some(code.ops().to_vec())),
            Err(e) => e,
        };
        if self.wants.len() > wants || self.lacks.len() == lacks {
            return Err(e);
        }
        // What the row itself lacks is lacking all the same: else the sum would be 0 without a word.
        self.lacks.truncate(lacks);
        self.look(x, true);
        if self.lacks.len() > lacks {
            Err(e)
        } else {
            Ok(None)
        }
    }

    /// Asks for every name in `node` and goes on after a failure, so that `lacks` and `wants` become whole. `of_row`: `b` and
    /// `l` are left out, because they are a neighbour.
    pub(super) fn look(&mut self, node: &Node, of_row: bool) {
        let mut todo = vec![node];
        while let Some(n) = todo.pop() {
            match n {
                Node::Name(name) => {
                    let theirs = name.starts_with("b.") || name.starts_with("l.");
                    // A name without a dot is a number or a let; lets are looked at themselves.
                    if name.contains('.') && !(of_row && theirs) {
                        // Only what it notes is of interest.
                        drop(self.name(name));
                    }
                }
                Node::Call { name, .. } if matches!(name.as_str(), "same" | "known") => {}
                Node::Call { name, plain, .. } if goes_over(name) && !of_row => {
                    drop(self.call(name, plain));
                    if let Ok((_, Over::Links(Some(other)))) = over(name, plain) {
                        todo.push(other);
                    }
                }
                other => todo.extend(other.parts()),
            }
        }
    }

    fn over_neighbours(&mut self, name: &str, plain: &[Node]) -> Result<Vec<Op>> {
        let (x, over) = over(name, plain)?;
        let join = match name {
            "sum" => Op::Add,
            "most" => Op::Max,
            _ => Op::Min,
        };
        let mut parts: Vec<Vec<Op>> = Vec::new();
        for (_, ops) in self.neighbours(x, over)? {
            parts.push(ops);
        }
        if let Over::Links(Some(other)) = over {
            parts.push(compile(other, self)?.0.ops().to_vec());
        }
        let mut parts = parts.into_iter();
        let Some(mut ops) = parts.next() else {
            if name == "sum" {
                return Ok(vec![Op::Const(0.0)]);
            }
            let words: Vec<&str> = x.names().into_iter().collect();
            let what = match words.is_empty() {
                true => format!("{name}: no neighbour"),
                false => format!("{name}: no neighbour has {}", words.join(", ")),
            };
            return Err(self.lacking(what));
        };
        for part in parts {
            ops.extend(part);
            ops.push(join);
        }
        Ok(ops)
    }

    /// The node that `a` or `a.x` names.
    fn whom(&mut self, x: &Node) -> Result<Option<String>> {
        let Node::Name(x) = x else {
            return Ok(None);
        };
        let (letter, reference) = match x.split_once('.') {
            Some((l, r)) => (l, Some(r)),
            None => (x.as_str(), None),
        };
        let node = &self.spot(letter)?.name;
        Ok(match reference {
            Some(r) => self.referred(node, r),
            None => Some(node.clone()),
        })
    }

    fn compare(&mut self, plain: &[Node]) -> Result<Vec<Op>> {
        let mut found = Vec::new();
        for x in plain {
            found.push(self.whom(x)?);
        }
        let yes = match found.as_slice() {
            [one] => one.is_some(),
            [one, other] => one.is_some() && one == other,
            _ => false,
        };
        Ok(vec![Op::Const(if yes { 1.0 } else { 0.0 })])
    }

    fn cycle(&mut self, name: &str) -> Result<Vec<Op>> {
        let Some(length_ms) = self.book.settings.cycles.get(name).copied() else {
            return Err(LawsError::why(format!("no cycle \"{name}\" in the book")));
        };
        let make = || Gauge::Phase { length_ms };
        Ok(vec![Op::Slot(
            self.gauges.number(format!("w {name}"), make)?,
        )])
    }
}

/// A gauge over stuff; `told`: over that of a room, which no step changes.
fn of_room(told: bool, gauge: Gauge) -> Gauge {
    match told {
        true => Gauge::OfRoom(Box::new(gauge)),
        false => gauge,
    }
}

/// Is this one of the calls over neighbours?
pub(super) fn goes_over(name: &str) -> bool {
    matches!(name, "sum" | "most" | "least")
}

/// The kinds that a reaction uses up and that are no gas, with the amount for one unit of turnover, above 0.
pub(super) fn used_up<'r>(book: &'r Book, r: &'r Reaction) -> impl Iterator<Item = (&'r str, f64)> {
    let solid = move |id: &str| book.kinds.get(id).is_some_and(|k| !k.gas);
    r.turn
        .iter()
        .filter(move |(id, n)| **n < 0.0 && solid(id))
        .map(|(id, n)| (id.as_str(), -n))
}

/// The stores as they stand, for what never changes. Clocks are not read here.
pub(in crate::run) struct AsTheyAre<'a>(pub(in crate::run) &'a Stores);

impl Reader<f64> for AsTheyAre<'_> {
    fn level(&self, s: SlotId) -> std::result::Result<f64, Stop> {
        Ok(self.0.value(s))
    }
    fn since(&self, _: Ms) -> std::result::Result<f64, Stop> {
        Err(Stop::Math("a clock without an instant"))
    }
    fn phase(&self, _: Ms) -> std::result::Result<f64, Stop> {
        Err(Stop::Math("a clock without an instant"))
    }
}

impl Scope for PlaceScope<'_> {
    fn name(&mut self, name: &str) -> Result<Named> {
        if let Some(ends) = self.carried.clone() {
            return self.of_mass(&ends, name);
        }
        if let Some((_, worked_out)) = self.lets.iter().find(|(n, _)| n == name) {
            return Ok(worked_out.clone());
        }
        let known = self.table.name(name)?;
        if !known.ops.iter().any(|op| matches!(op, Op::Slot(_))) {
            return Ok(known);
        }
        let ops = match (name.split_once('.'), self.reaction) {
            (None, Some(r)) if name == "left" => self.left(r)?,
            (None, _) => {
                return Err(LawsError::why(format!("{name} has not been worked out")));
            }
            (Some(("w", what)), _) => self.cycle(what)?,
            (Some(("l", what)), _) => self.of_link(what)?,
            (Some((letter, what)), _) => self.of_node(letter, what)?,
        };
        Ok(Named { ops, ty: known.ty })
    }
    fn call(&mut self, name: &str, plain: &[Node]) -> Result<Option<Named>> {
        // This also refuses what is wrong at every place, and gives the unit of a sum over nobody.
        let Some(Named { ty, .. }) = self.table.call(name, plain)? else {
            return Ok(None);
        };
        let ops = match ty {
            Ty::Truth => self.compare(plain)?,
            Ty::Num(_) => self.over_neighbours(name, plain)?,
        };
        Ok(Some(Named { ops, ty }))
    }
    fn formula(&self, id: &str) -> Option<(FormulaId, &Signature)> {
        self.book.library.find(id).map(|(i, f)| (i, &f.signature))
    }
    fn units(&self) -> &Units {
        &self.book.units
    }
    fn may_jump(&self) -> bool {
        self.law.timing != crate::book::Timing::Running
    }
    fn jumps(&self, id: FormulaId) -> bool {
        self.book.library.at(id).is_some_and(|f| f.jumps)
    }
}
