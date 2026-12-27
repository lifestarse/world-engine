//! All formulas of a book, compiled.
use super::row::{Constant, FormulaRow, Group, Input, Status};
use crate::error::{Gap, LawsError, Result};
use crate::expr::code::{Op, MAX_COST};
use crate::expr::run::run_formula;
use crate::expr::{compile, Code, Named, Node, Scope, Stop, Ty};
use crate::quantity::Quantity;
use crate::text::g;
use crate::unit::{Dim, Units};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

/// \[NEW\] Most formulas that may stand inside each other (a calls b calls c is three): the interpreter goes one
/// level down the stack for each.
pub const MAX_NESTED: usize = 64;
/// Most ids named for an unknown one.
const SUGGESTIONS: usize = 5;

/// The place of a formula in its [`Library`]. Never saved: a save names formulas by id.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct FormulaId(pub u32);

/// What a caller must give and what comes back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signature {
    pub inputs: Vec<(String, Dim)>,
    pub out: Dim,
}

/// The range of one input.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Limit {
    pub lo: f64,
    pub hi: f64,
}

#[derive(Clone, Debug)]
pub struct Formula {
    pub row: FormulaRow,
    pub signature: Signature,
    pub limits: Vec<Limit>,
    pub code: Code,
    /// Operations with those of all called formulas counted in.
    pub cost: usize,
}

/// The answer of [`Library::calc`].
#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub id: String,
    pub title: String,
    pub name: String,
    pub value: f64,
    pub unit: String,
    pub status: Status,
    pub valid: String,
    /// `M: 1e-17..inf kg` for each input.
    pub ranges: Vec<String>,
    pub sources: Vec<String>,
    /// The kept formula behind an alias.
    pub same_as: Option<String>,
    /// For a member of a group: the quantity, the preferred formula and why.
    pub group: Option<Group>,
    /// Constants of the formula that the world replaced: `g = 3.71`; of a formula it calls: `g = 3.71 in <id>`.
    pub world: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Library {
    /// Sorted by id.
    formulas: Vec<Formula>,
    groups: Vec<Group>,
    /// Names and new values of the constants the world replaced, by formula id.
    replaced: BTreeMap<String, Vec<(String, f64)>>,
}

/// The names inside one formula, while it is compiled. Ids of called formulas are places in the sorted list of
/// all rows; [`renumbered`] turns them into places of the library.
struct RowScope<'a> {
    units: &'a Units,
    inputs: &'a [Input],
    consts: &'a [Constant],
    replaced: &'a [(String, f64)],
    ids: &'a BTreeMap<String, usize>,
    built: &'a [Option<Built>],
}

impl Scope for RowScope<'_> {
    fn name(&mut self, name: &str) -> Result<Named> {
        if let Some(i) = self.inputs.iter().position(|x| x.name == name) {
            let n = u16::try_from(i).map_err(|_| LawsError::why("has too many inputs"))?;
            return Ok(Named {
                ops: vec![Op::Arg(n)],
                ty: Ty::Num(self.inputs[i].dim.clone()),
            });
        }
        let Some(c) = self.consts.iter().find(|c| c.name == name) else {
            return Err(LawsError::why(format!("unknown name {name}")));
        };
        let new = self.replaced.iter().find(|(n, _)| n == name);
        Ok(Named {
            ops: vec![Op::Const(new.map_or(c.value.value, |(_, x)| *x))],
            ty: Ty::Num(c.value.dim.clone()),
        })
    }
    fn formula(&self, id: &str) -> Option<(FormulaId, &Signature)> {
        let i = *self.ids.get(id)?;
        let b = self.built.get(i)?.as_ref()?;
        Some((FormulaId(u32::try_from(i).ok()?), &b.signature))
    }
    fn units(&self) -> &Units {
        self.units
    }
}

/// What compiling a row gives.
struct Built {
    signature: Signature,
    code: Code,
    cost: usize,
    /// 1 for a formula that calls none.
    nested: usize,
    replaced: Vec<(String, f64)>,
}

/// The rows that are called in `node`, by their places.
fn called(node: &Node, ids: &BTreeMap<String, usize>) -> BTreeSet<usize> {
    let mut out = BTreeSet::new();
    let mut todo = vec![node];
    while let Some(n) = todo.pop() {
        if let Node::Call { name, .. } = n {
            out.extend(ids.get(name).copied());
        }
        todo.extend(n.parts());
    }
    out
}

/// All places that can be reached from `from` by calls; `from` itself only if it is in a circle.
fn reached(calls: &[BTreeSet<usize>], from: usize) -> BTreeSet<usize> {
    let mut out = BTreeSet::new();
    let mut todo = vec![from];
    while let Some(i) = todo.pop() {
        for &next in calls.get(i).into_iter().flatten() {
            if out.insert(next) {
                todo.push(next);
            }
        }
    }
    out
}

/// Compiles one row whose called rows are all in `built`.
fn build_row(
    units: &Units,
    row: &FormulaRow,
    calls: &BTreeSet<usize>,
    ids: &BTreeMap<String, usize>,
    built: &[Option<Built>],
    world: &BTreeMap<String, Quantity>,
) -> Result<Built> {
    if let Some(kept) = &row.same_as {
        if !ids.get(kept).is_some_and(|i| calls.contains(i)) {
            return Err(LawsError::why(format!(
                "same_as names {kept}, but the expression does not call it"
            )));
        }
    }
    // A constant that the world names too, with the same unit, takes the value of the world.
    let mut replaced = Vec::new();
    for c in &row.consts {
        if let Some(w) = world.get(&c.name) {
            if w.dim == c.value.dim && w.value != c.value.value {
                replaced.push((c.name.clone(), w.value));
            }
        }
    }
    let mut scope = RowScope {
        units,
        inputs: &row.inputs,
        consts: &row.consts,
        replaced: &replaced,
        ids,
        built,
    };
    let (code, ty) = compile(&row.expr.node, &mut scope)?;
    match ty {
        Ty::Num(d) if d == row.out => {}
        Ty::Num(d) => {
            return Err(LawsError::why(format!(
                "unit is {}, declared {}",
                units.show(&d),
                units.show(&row.out)
            )))
        }
        Ty::Truth => return Err(LawsError::why("gives a condition, not a number")),
    }
    let mut cost = code.ops().len();
    for op in code.ops() {
        if let Op::Call(FormulaId(n)) = op {
            let inner = usize::try_from(*n)
                .ok()
                .and_then(|i| built.get(i)?.as_ref())
                .ok_or_else(|| LawsError::why("calls a formula that is not compiled"))?;
            cost = cost.saturating_add(inner.cost);
        }
    }
    if cost > MAX_COST {
        return Err(LawsError::why(format!(
            "is too long: {cost} operations with those of the formulas it calls, at most {MAX_COST}"
        )));
    }
    let inner = calls
        .iter()
        .filter_map(|i| built.get(*i)?.as_ref())
        .map(|b| b.nested)
        .max();
    let nested = 1 + inner.unwrap_or(0);
    if nested > MAX_NESTED {
        return Err(LawsError::why(format!(
            "has more than {MAX_NESTED} formulas inside each other"
        )));
    }
    Ok(Built {
        signature: Signature {
            inputs: row
                .inputs
                .iter()
                .map(|x| (x.name.clone(), x.dim.clone()))
                .collect(),
            out: row.out.clone(),
        },
        code,
        cost,
        nested,
        replaced,
    })
}

/// The code with each called formula at its place in the library.
fn renumbered(code: &Code, places: &[Option<FormulaId>]) -> Result<Code> {
    let one = |op: &Op| match op {
        Op::Call(FormulaId(n)) => usize::try_from(*n)
            .ok()
            .and_then(|i| places.get(i).copied().flatten())
            .map(Op::Call)
            .ok_or_else(|| LawsError::why("calls a formula that is not in the library")),
        other => Ok(*other),
    };
    Code::new(code.ops().iter().map(one).collect::<Result<Vec<Op>>>()?)
}

/// A limit in the fewest digits that say it exactly, as far as 12 do.
fn limit_text(x: f64) -> String {
    let short = g(x, 6);
    if short.parse::<f64>().is_ok_and(|y| y == x) {
        short
    } else {
        g(x, 12)
    }
}

/// `M: 1e-17..inf kg`.
fn range_text(x: &Input) -> String {
    let range = format!("{}: {}..{}", x.name, limit_text(x.min), limit_text(x.max));
    if x.unit == "1" {
        range
    } else {
        format!("{range} {}", x.unit)
    }
}

impl Library {
    /// Compiles all rows (`lang.load`, `World.__init__`: the loop over `LIB`). A row that is refused is left out
    /// and named in the second part of the result, and so is every row that calls it.
    ///
    /// * A constant whose name and unit are also in `world` takes the value of the world.
    /// * Formulas may call formulas (an alias calls the kept one). A circle is refused: `calls itself`. A cost above
    ///   `expr::code::MAX_COST` is refused.
    /// * The unit of the result must be the declared one: `unit is m, declared s`. Two rows with one id are the
    ///   caller's fault ([`crate::Sources`] refuses them earlier); here the second is refused too.
    /// * An alias must call the formula that it names as the kept one. More than [`MAX_NESTED`] formulas inside each
    ///   other are refused.
    /// * The members of a group must exist; else the group is refused, under `group <quantity>`; so is a second group
    ///   for one quantity, and a group with a member of another group.
    ///
    /// The order of the rows does not matter, and the refusals are sorted by id.
    pub fn build(
        units: &Units,
        rows: Vec<FormulaRow>,
        groups: Vec<Group>,
        world: &BTreeMap<String, Quantity>,
    ) -> (Library, Vec<(String, LawsError)>) {
        let mut bad: Vec<(String, LawsError)> = Vec::new();
        let mut sorted = rows;
        sorted.sort_by(|a, b| a.id.cmp(&b.id));
        let mut rows: Vec<FormulaRow> = Vec::with_capacity(sorted.len());
        for row in sorted {
            if rows.last().is_some_and(|last| last.id == row.id) {
                let e = LawsError::why("another formula has this id").at(&row.id);
                bad.push((row.id, e));
            } else {
                rows.push(row);
            }
        }
        let ids: BTreeMap<String, usize> = rows
            .iter()
            .enumerate()
            .map(|(i, r)| (r.id.clone(), i))
            .collect();
        let calls: Vec<BTreeSet<usize>> = rows.iter().map(|r| called(&r.expr.node, &ids)).collect();
        let built = Library::compile_all(units, &rows, &ids, &calls, world, &mut bad);

        let mut places: Vec<Option<FormulaId>> = Vec::with_capacity(rows.len());
        let mut next = 0u32;
        for b in &built {
            places.push(b.as_ref().map(|_| FormulaId(next)));
            next += u32::from(b.is_some());
        }
        let mut lib = Library::default();
        for (row, b) in rows.into_iter().zip(built) {
            let Some(b) = b else { continue };
            let code = match renumbered(&b.code, &places) {
                Ok(code) => code,
                // Without this formula every later place would be wrong, so there is no library at all.
                Err(e) => {
                    bad.push((row.id.clone(), e.at(&row.id)));
                    return (Library::default(), bad);
                }
            };
            if !b.replaced.is_empty() {
                lib.replaced.insert(row.id.clone(), b.replaced);
            }
            lib.formulas.push(Formula {
                limits: row
                    .inputs
                    .iter()
                    .map(|x| Limit {
                        lo: x.min,
                        hi: x.max,
                    })
                    .collect(),
                signature: b.signature,
                code,
                cost: b.cost,
                row,
            });
        }

        let mut groups = groups;
        groups.sort_by(|a, b| a.quantity.cmp(&b.quantity));
        for group in groups {
            let at = format!("group {}", group.quantity);
            match lib.group_fault(&group, &ids) {
                Some(why) => bad.push((at.clone(), LawsError::why(why).at(&at))),
                None => lib.groups.push(group),
            }
        }
        bad.sort_by(|a, b| a.0.cmp(&b.0));
        (lib, bad)
    }

    /// Compiles every row after the rows it calls. A place without a result is a refused row, told in `bad`.
    fn compile_all(
        units: &Units,
        rows: &[FormulaRow],
        ids: &BTreeMap<String, usize>,
        calls: &[BTreeSet<usize>],
        world: &BTreeMap<String, Quantity>,
        bad: &mut Vec<(String, LawsError)>,
    ) -> Vec<Option<Built>> {
        let mut built: Vec<Option<Built>> = rows.iter().map(|_| None).collect();
        let mut users: Vec<Vec<usize>> = vec![Vec::new(); rows.len()];
        for (i, c) in calls.iter().enumerate() {
            for &d in c {
                users[d].push(i);
            }
        }
        // How many called rows are still to be done, and the rows that wait for nothing.
        let mut open: Vec<usize> = calls.iter().map(BTreeSet::len).collect();
        let mut ready: BTreeSet<usize> = (0..rows.len()).filter(|i| open[*i] == 0).collect();
        // The first fault behind each refused row. Only it is told on, so a long chain makes no long text.
        let mut roots: BTreeMap<usize, String> = BTreeMap::new();
        while let Some(i) = ready.pop_first() {
            let id = &rows[i].id;
            let refused = calls[i]
                .iter()
                .find_map(|d| roots.get(d).map(|root| (*d, root.clone())));
            let result = match refused {
                Some((d, root)) => {
                    let why = format!("calls {}, which is refused: {root}", rows[d].id);
                    roots.insert(i, root);
                    Err(LawsError::why(why).at(id))
                }
                None => build_row(units, &rows[i], &calls[i], ids, &built, world).map_err(|e| {
                    let e = e.at(id);
                    roots.insert(i, e.to_string());
                    e
                }),
            };
            match result {
                Ok(b) => built[i] = Some(b),
                Err(e) => bad.push((id.clone(), e)),
            }
            for &u in &users[i] {
                open[u] -= 1;
                if open[u] == 0 {
                    ready.insert(u);
                }
            }
        }
        // What still waits is in a circle, or calls something that is.
        let stuck: Vec<(usize, BTreeSet<usize>)> = (0..rows.len())
            .filter(|i| open[*i] > 0)
            .map(|i| (i, reached(calls, i)))
            .collect();
        let circle: BTreeSet<usize> = stuck
            .iter()
            .filter(|(i, all)| all.contains(i))
            .map(|(i, _)| *i)
            .collect();
        for (i, all) in &stuck {
            let why = match all.iter().find(|d| circle.contains(*d)) {
                Some(d) if !circle.contains(i) => {
                    format!("leads to {}, which calls itself", rows[*d].id)
                }
                _ => "calls itself".to_string(),
            };
            let id = &rows[*i].id;
            bad.push((id.clone(), LawsError::why(why).at(id)));
        }
        built
    }

    /// Why the group cannot be taken. `ids` are all rows, also the refused ones.
    fn group_fault(&self, group: &Group, ids: &BTreeMap<String, usize>) -> Option<String> {
        if self.groups.iter().any(|g| g.quantity == group.quantity) {
            return Some("another group has this quantity".into());
        }
        for m in &group.members {
            if self.find(m).is_none() {
                return Some(if ids.contains_key(m) {
                    format!("its member {m} is refused")
                } else {
                    format!("no formula {m}")
                });
            }
            if let Some(other) = self.groups.iter().find(|g| g.members.contains(m)) {
                return Some(format!("{m} is already in group {}", other.quantity));
            }
        }
        None
    }

    pub fn len(&self) -> usize {
        self.formulas.len()
    }
    pub fn is_empty(&self) -> bool {
        self.formulas.is_empty()
    }
    pub fn formulas(&self) -> &[Formula] {
        &self.formulas
    }
    /// The formula with this id.
    pub fn find(&self, id: &str) -> Option<(FormulaId, &Formula)> {
        let i = self
            .formulas
            .binary_search_by(|f| f.row.id.as_str().cmp(id))
            .ok()?;
        Some((FormulaId(u32::try_from(i).ok()?), self.formulas.get(i)?))
    }
    /// The formula at a place; None only for a place of another library.
    pub fn at(&self, id: FormulaId) -> Option<&Formula> {
        self.formulas.get(usize::try_from(id.0).ok()?)
    }

    /// A [`Stop`] in words: a [`crate::Gap`] for a range, `cannot be computed: <operation>` else.
    pub fn explain(&self, stop: Stop) -> LawsError {
        match stop {
            Stop::Range {
                formula,
                input,
                value,
            } => {
                let input = usize::from(input);
                let place = self.at(formula).and_then(|f| {
                    Some((&f.row.id, f.row.inputs.get(input)?, f.limits.get(input)?))
                });
                match place {
                    Some((id, x, limit)) => LawsError::Gap(Gap {
                        id: id.clone(),
                        name: x.name.clone(),
                        value,
                        lo: limit.lo,
                        hi: limit.hi,
                    }),
                    None => LawsError::why(format!(
                        "{} is outside the range of a formula of another library",
                        g(value, 4)
                    )),
                }
            }
            Stop::Math(what) => LawsError::why(format!("cannot be computed: {what}")),
            Stop::Unsure => LawsError::why("cannot be told for the whole stretch"),
        }
    }

    /// `we laws calc`: the value of one formula for inputs with units.
    ///
    /// Inputs that are missing, unknown or in a wrong unit are refused with the list of what is needed; an unknown
    /// id names up to five ids that contain a part of it. A value outside a range is a gap. A plain number is taken
    /// only for an input whose unit is 1: `M needs a unit: kg`.
    pub fn calc(
        &self,
        units: &Units,
        id: &str,
        given: &BTreeMap<String, Quantity>,
    ) -> Result<Answer> {
        let Some((place, f)) = self.find(id) else {
            let near = self.similar(id);
            let hint = if near.is_empty() {
                String::new()
            } else {
                format!("; perhaps {}", near.join(", "))
            };
            return Err(LawsError::why(format!("no formula \"{id}\"{hint}")));
        };
        let row = &f.row;
        let mut bad: Vec<String> = given
            .keys()
            .filter(|k| !row.inputs.iter().any(|x| x.name == **k))
            .map(|k| format!("has no input \"{k}\""))
            .collect();
        let mut args = Vec::with_capacity(row.inputs.len());
        for x in &row.inputs {
            match given.get(&x.name) {
                None => bad.push(format!("missing {}", x.name)),
                Some(q) if q.dim == x.dim => args.push(q.value),
                Some(q) if q.dim.is_none() => {
                    bad.push(format!("{} needs a unit: {}", x.name, x.unit));
                }
                Some(q) => bad.push(format!(
                    "{} has unit {}, needs {}",
                    x.name,
                    units.show(&q.dim),
                    x.unit
                )),
            }
        }
        if !bad.is_empty() {
            let needs: Vec<String> = row
                .inputs
                .iter()
                .map(|x| format!("{} in {}", x.name, x.unit))
                .collect();
            let needs = if needs.is_empty() {
                "no inputs".to_string()
            } else {
                needs.join(", ")
            };
            return Err(LawsError::why(format!("{}; needs {needs}", bad.join("; "))).at(id));
        }
        let value = run_formula::<f64>(self, place, &args, &mut Vec::new())
            .map_err(|stop| self.explain(stop).at(id))?;
        Ok(Answer {
            id: row.id.clone(),
            title: row.title.clone(),
            name: row.out_name.clone(),
            value,
            unit: row.out_unit.clone(),
            status: row.status,
            valid: row.valid.clone(),
            ranges: row.inputs.iter().map(range_text).collect(),
            sources: row.sources.clone(),
            same_as: row.same_as.clone(),
            group: self
                .groups
                .iter()
                .find(|g| g.members.contains(&row.id))
                .cloned(),
            world: self.world_constants(place),
        })
    }

    /// Ids that contain a part of `id`, those with the most parts first.
    fn similar(&self, id: &str) -> Vec<&str> {
        let id = id.to_lowercase();
        let parts: Vec<&str> = id
            .split(|c: char| !c.is_alphanumeric())
            .filter(|p| p.chars().count() > 2)
            .collect();
        let mut hits: Vec<(Reverse<usize>, &str)> = self
            .formulas
            .iter()
            .map(|f| {
                let other = f.row.id.to_lowercase();
                let n = parts.iter().filter(|p| other.contains(**p)).count();
                (Reverse(n), f.row.id.as_str())
            })
            .filter(|(n, _)| n.0 > 0)
            .collect();
        hits.sort();
        hits.into_iter()
            .take(SUGGESTIONS)
            .map(|(_, id)| id)
            .collect()
    }

    /// The constants that the world replaced in a formula, and then in those it calls: `g = 3.71 in <id>`.
    fn world_constants(&self, id: FormulaId) -> Vec<String> {
        let mut inside: BTreeSet<FormulaId> = BTreeSet::new();
        let mut todo = vec![id];
        while let Some(f) = todo.pop().and_then(|i| self.at(i)) {
            for op in f.code.ops() {
                if let Op::Call(next) = op {
                    if inside.insert(*next) {
                        todo.push(*next);
                    }
                }
            }
        }
        let mut out = Vec::new();
        for i in std::iter::once(id).chain(inside) {
            let Some(f) = self.at(i) else { continue };
            for (name, value) in self.replaced.get(&f.row.id).into_iter().flatten() {
                let value = limit_text(*value);
                out.push(if i == id {
                    format!("{name} = {value}")
                } else {
                    format!("{name} = {value} in {}", f.row.id)
                });
            }
        }
        out
    }
}
