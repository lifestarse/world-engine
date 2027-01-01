//! One law at one place (`build`, `places`, `missing` of kernel.py).
use super::super::gauge::Gauge;
use super::super::place::{Link, Node, Places};
use super::super::store::{Owner, Sort, Stores};
use super::super::{Ms, MAX_MS};
use super::acts::{act, reactants};
use super::conditions::{gate, ifs};
use super::draft::Draft;
use super::scope::{Gauges, Number, PlaceScope, Want};
use super::{Asleep, Bound, Flow, Gate, Leaf, Pulse, Site, What};
use crate::book::{Book, Law, Timing};
use crate::error::{LawsError, Result};
use crate::expr::code::{Code, Op};
use crate::expr::{compile, run, Expr, NoEnv};
use crate::formula::Library;
use std::collections::BTreeSet;

/// Why a law sleeps where nothing can change. What is constant, such as a `par`, has no part that can change.
const OUTSIDE: &str = "no node inside has a part in it that can change";
/// A step is not longer than this part of a cycle that a rate or a sent value reads, and of one that only a condition reads. The condition of an
/// `if` inside a rate counts as read by the rate, as in the prototype: steps are shorter than they must be there, never too long.
const PARTS_FOR_A_RATE: Ms = 16;
const PARTS_FOR_A_CONDITION: Ms = 2;

/// What moves between two nodes by a path, to find laws that do the same: nodes in the order of their names.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Way {
    pub one: String,
    pub other: String,
    /// `heat`, a kind or a tag.
    pub what: String,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Built {
    /// It acts here.
    Awake {
        bound: Box<Bound>,
        ways: Vec<Way>,
    },
    Asleep(Asleep),
    /// These stores must be there first.
    Wants(Vec<Want>),
}

/// The places among these nodes and links where the letters of a law fit (`places`): each node that is not outside for a law on `a`
/// alone; else each link, which must have `c` if the law has. With `r`: once for each reaction that names the law.
pub fn sites<'a>(
    book: &Book,
    law: &Law,
    nodes: impl Iterator<Item = &'a Node>,
    links: impl Iterator<Item = &'a Link>,
) -> Vec<Site> {
    let mut found = Vec::new();
    if law.on.contains_key("b") {
        let three = law.on.contains_key("c");
        for l in links.filter(|l| l.c.is_some() || !three) {
            found.push(Site {
                a: l.a.clone(),
                b: Some(l.b.clone()),
                c: l.c.clone(),
                link: Some(l.name.clone()),
                reaction: None,
            });
        }
    } else {
        for n in nodes.filter(|n| !n.outside) {
            found.push(Site {
                a: n.name.clone(),
                b: None,
                c: None,
                link: None,
                reaction: None,
            });
        }
    }
    if !law.reacts {
        return found;
    }
    let mut out = Vec::new();
    for site in &found {
        for r in book.reactions.values().filter(|r| r.by.contains(&law.id)) {
            out.push(Site {
                reaction: Some(r.id.clone()),
                ..site.clone()
            });
        }
    }
    out
}

/// Binds one law at one place. `seen` gets the nodes beyond the ends of the place on which the answer hangs ([`PlaceScope::seen`]) and `numbers` the numbers
/// of nodes and links ([`PlaceScope::numbers`]), also where the law sleeps or is refused.
///
/// **Flows**, in the order of `do`:
/// * energy: one pair. Ends: a letter is the heat of the node; `a.store` an energy or a field of it (a field that is not there yet is
///   wanted); `w` the account `~out.E.given/<law>`; a carrier the account `~out.E.under way/<carrier>`. With a [`super::HeatPass`].
/// * move: a pair for the kind, and at once a pair of heat with rate x (h + c_p (T - T0)), T of the side that gives:
///   `from` while the amount is not below 0, else `to`; of the one node there is if the other side is the outside; for every kind that has h or c_p. (The prototype forgets the heat of a kind with h and without c_p.) The taker's store of the kind
///   is wanted if it is not there; the giver must have it, else it is lacking. A tag: every kind with it at either
///   end (`from` must have at least one, else it is lacking), each with its share max(x, 0) / (sum + 1e-30) of what is at the side that gives.
/// * turn: one turn; gases belong to the letter `gas`, all else to `a`; stores of products are wanted. If gases belong to another node, a pair of heat
///   from `a` to it: rate x sum of n (h + c_p (T - T0)) over those gases, T of `a` for what is made and of the gas node for what is used up;
///   the other way round while a turn with `reverse` runs back.
/// * state: of a node or of the link. A state of an outside node cannot be changed: refused with `x.n is outside; nothing changes it`.
///   If it is the inertia of a motion of the node, `pays` gives or gets the work ([`super::Spin`]).
/// * push: see [`super::What`] and push.rs. A move or a turn that brings mass to another node: what goes with it, height and motion.
/// * send: a [`super::Send`] with the values in the order of their names. If energy goes with it, a pair as above from its store to the account
///   `~out.E.under way/<carrier>`. A law that only sends has no flows and acts all the same.
///
/// **What arrives**: a law that reads `<letter>.gets.<carrier>.<felt>` wants the node of the letter to hear the carrier
/// ([`Want::Ear`]). An outside node hears nothing, so there the word is lacking.
///
/// **Dates**: `every` and `at` must come out as constants, else a save would change them: `every reads something that can change`. They are rounded to whole ms;
/// `every` is at least 1 ms, `at` not before the start of the world.
///
/// A law sleeps with `no node inside has a part in it that can change` if its `a` is outside and it reads and changes no store of a node inside: also one that only
/// sends from an outside node along a link to a node inside. If a word is lacking, all words that it lacks are listed
/// (`missing`): every name of `exprs` that cannot be read, the stores of its ends, the kinds of its reaction (`a.kg.<kind>`), and the words of
/// `with_mass` that only one of two nodes has between which it moves mass. If it lacks only such words, that is a gap ([`Asleep::gaps`]).
pub fn law(
    book: &Book,
    places: &Places,
    stores: &mut Stores,
    gauges: &mut Gauges,
    law: &Law,
    site: &Site,
    seen: &mut BTreeSet<String>,
    numbers: &mut BTreeSet<Number>,
) -> Result<Built> {
    let id = site.reaction.as_ref();
    let reaction = id.and_then(|r| book.reactions.get(r));
    let lib = &book.library;
    let plan = {
        let mut scope = PlaceScope::new(book, places, stores, law, reaction, site, gauges)
            .map_err(|e| e.at(&law.id))?;
        let made = draft(&mut scope).map_err(|e| asleep_or(&mut scope, e));
        seen.append(&mut scope.seen);
        numbers.append(&mut scope.numbers);
        match made {
            Ok(plan) => plan,
            Err(answer) => return answer.map_err(|e| e.at(&law.id)),
        }
    };
    finish(lib, places, stores, gauges, law, site, plan).map_err(|e| e.at(&law.id))
}

/// A law that was worked out, before its accounts are opened.
struct Plan {
    leaves: Vec<Leaf>,
    when: Gate,
    ifs: Vec<Gate>,
    pulse: Pulse,
    draft: Draft,
}

fn draft(s: &mut PlaceScope<'_>) -> Result<Plan> {
    let law = s.law;
    s.prepare()?;
    reactants(s)?;
    let mut leaves = Vec::new();
    let when = match &law.when {
        Some(e) => gate(s, &e.node, &mut leaves)?,
        None => Gate::Fixed(true),
    };
    if law.timing == Timing::Running {
        // One that reads only a clock, or what is told of a room, passes its threshold once and does not hover there.
        for l in leaves.iter_mut().filter(|l| l.strict) {
            l.ramp = s
                .gauges
                .of(&l.margin)
                .any(|g| !g.is_clock() && !g.is_told());
        }
    }
    let pulse = pulse(s)?;
    let mut draft = Draft::default();
    for a in &law.acts {
        act(s, a, &mut draft)?;
    }
    let ifs = ifs(s, &draft.masses, &mut leaves)?;
    Ok(Plan {
        leaves,
        when,
        ifs,
        pulse,
        draft,
    })
}

/// The answer for a law that could not be worked out: it lacks words, needs stores, or is refused with `e`. All its words are asked
/// for, because the first failure hides the rest.
fn asleep_or(s: &mut PlaceScope<'_>, e: LawsError) -> Result<Built> {
    let law = s.law;
    // What each of these notes is all that is of interest; the first error is known.
    drop(reactants(s));
    for e in law.exprs() {
        s.look(&e.node, false);
    }
    for a in &law.acts {
        drop(act(s, a, &mut Draft::default()));
    }
    let sleeps = |lacks: BTreeSet<String>, because: Option<String>| {
        Ok(Built::Asleep(Asleep {
            law: law.id.clone(),
            site: s.site.clone(),
            lacks: lacks.into_iter().collect(),
            because,
            gaps: s.untold(),
        }))
    };
    if !s.lacks.is_empty() {
        return sleeps(s.lacks.iter().cloned().collect(), None);
    }
    if s.all_outside() {
        return sleeps(BTreeSet::new(), Some(OUTSIDE.to_string()));
    }
    if !s.wants.is_empty() {
        let wants: BTreeSet<Want> = std::mem::take(&mut s.wants).into_iter().collect();
        return Ok(Built::Wants(wants.into_iter().collect()));
    }
    Err(e)
}

fn pulse(s: &mut PlaceScope<'_>) -> Result<Pulse> {
    let law = s.law;
    let (every, at) = match &law.timing {
        Timing::Running => return Ok(Pulse::Running),
        Timing::Event => return Ok(Pulse::Event),
        Timing::Every { every, at } => (every, at),
    };
    let every_s = seconds(s, "every", every)?;
    if every_s < 0.001 {
        return Err(LawsError::why("\"every\" must be at least 0.001 s"));
    }
    let first_s = match at {
        Some(at) => seconds(s, "at", at)?,
        None => 0.0,
    };
    if first_s < 0.0 {
        return Err(LawsError::why("\"at\" lies before the start of the world"));
    }
    Ok(Pulse::Dated {
        every_ms: whole_ms("every", every_s)?,
        first_ms: whole_ms("at", first_s)?,
    })
}

/// The value of a date, which must never change.
fn seconds(s: &mut PlaceScope<'_>, key: &str, e: &Expr) -> Result<f64> {
    let (code, _) = compile(&e.node, s)?;
    if code.ops().iter().any(|op| matches!(op, Op::Slot(_))) {
        return Err(LawsError::why(format!(
            "{key} reads something that can change"
        )));
    }
    let lib = &s.book.library;
    let value = run(lib, &code, &NoEnv, &[], &mut Vec::new());
    value.map_err(|stop| match lib.explain(stop) {
        LawsError::Refused { why, .. } => LawsError::why(format!("{key}: {why}")),
        other => other,
    })
}

fn whole_ms(key: &str, seconds: f64) -> Result<Ms> {
    let ms = (seconds * 1000.0).round();
    if ms <= MAX_MS as f64 {
        return Ok(ms as Ms);
    }
    Err(LawsError::why(format!(
        "\"{key}\" is later than the last instant that can be reached"
    )))
}

fn finish(
    lib: &Library,
    places: &Places,
    stores: &mut Stores,
    gauges: &Gauges,
    law: &Law,
    site: &Site,
    plan: Plan,
) -> Result<Built> {
    let Draft {
        flows,
        heat,
        ways,
        lifts,
        loads: planned,
        sends,
        masses: _,
    } = plan.draft;
    let mut open = Vec::new();
    for (rate, fade, task) in flows {
        let what = task.open(stores)?;
        open.push(Flow { rate, fade, what });
    }
    let mut loads = Vec::new();
    for load in planned {
        loads.push(load.open(stores)?);
    }
    let flows = open;
    let running = plan.pulse == Pulse::Running;
    let fixed = |s| stores.row(s).is_none_or(|r| r.fixed);

    let mut eats = Vec::new();
    for f in flows.iter().filter(|_| running) {
        if let What::Turn {
            parts,
            reverse: false,
        } = &f.what
        {
            let used = parts.iter().filter(|p| p.n < 0.0 && !fixed(p.slot));
            eats.extend(used.map(|p| p.slot));
        }
    }

    let touched: BTreeSet<_> = flows.iter().flat_map(|f| f.what.slots()).collect();
    let mut stock = BTreeSet::new();
    let mut reads: BTreeSet<_> = eats.iter().copied().collect();
    for s in touched.iter().copied().filter(|s| !fixed(*s)) {
        let Some(row) = stores.row(s) else { continue };
        let runs_out = match row.sort {
            Sort::Kind(_) => true,
            Sort::Energy => row.lo.is_some(),
            Sort::State => false,
        };
        if runs_out {
            stock.insert(s);
            if running && row.sort == Sort::Energy {
                reads.insert(s);
            }
        }
    }

    // What is sent is followed in time like a rate.
    let told = sends.iter().flat_map(|s| &s.with);
    let rates: Vec<&Code> = flows.iter().map(|f| &f.rate).chain(told).collect();
    let conditions: Vec<&Code> = plan
        .leaves
        .iter()
        .flat_map(|l| [&l.margin, &l.size])
        .collect();
    let warm = heat.iter().flat_map(|h| [h.from.as_ref(), h.to.as_ref()]);
    let mut reads_time = false;
    let codes = rates.iter().chain(&conditions).copied().chain(&lifts);
    for code in codes.chain(warm.flatten()) {
        for g in gauges.of(code) {
            reads.extend(g.stores());
            reads_time |= g.is_clock();
        }
    }

    let longest_ms = match plan.pulse {
        Pulse::Dated { .. } => None,
        Pulse::Event => part_of_cycle(gauges, &conditions, PARTS_FOR_A_CONDITION),
        Pulse::Running => {
            let by_rate = part_of_cycle(gauges, &rates, PARTS_FOR_A_RATE);
            let by_condition = part_of_cycle(gauges, &conditions, PARTS_FOR_A_CONDITION);
            [by_rate, by_condition].into_iter().flatten().min()
        }
    };

    let mut nodes = BTreeSet::from([site.a.clone()]);
    for s in reads.iter().chain(&touched) {
        if let Some(Owner::Node(n)) = stores.row(*s).map(|r| &r.owner) {
            nodes.insert(n.clone());
        }
    }
    nodes.retain(|n| places.nodes.get(n).is_some_and(|n| !n.outside));
    if nodes.is_empty() {
        return Ok(Built::Asleep(Asleep {
            law: law.id.clone(),
            site: site.clone(),
            lacks: Vec::new(),
            because: Some(OUTSIDE.to_string()),
            gaps: Vec::new(),
        }));
    }
    let mut bound = Bound {
        key: site.key(law),
        law: law.id.clone(),
        site: site.clone(),
        pulse: plan.pulse,
        leaves: plan.leaves,
        when: plan.when,
        ifs: plan.ifs,
        flows,
        heat,
        lifts,
        loads,
        sends,
        eats,
        stock,
        reads,
        reads_time,
        longest_ms,
        nodes,
        gauges: Vec::new(),
    };
    bound.list_gauges(lib);
    Ok(Built::Awake {
        bound: Box::new(bound),
        ways,
    })
}

/// The shortest cycle that these codes read, divided by `parts`.
fn part_of_cycle(gauges: &Gauges, codes: &[&Code], parts: Ms) -> Option<Ms> {
    let read = codes.iter().copied().flat_map(|c| gauges.of(c));
    read.filter_map(|g| match g {
        Gauge::Phase { length_ms } => Some((length_ms / parts).max(1)),
        _ => None,
    })
    .min()
}
