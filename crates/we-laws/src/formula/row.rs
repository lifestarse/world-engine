//! One formula as it is written in a file.
use crate::error::{LawsError, Result};
use crate::expr::code::Fn1;
use crate::expr::Expr;
use crate::json::Row;
use crate::quantity::Quantity;
use crate::unit::{Dim, Units};
use serde_json::Value;

/// How much a row is worth (summary of the library; `decided` is only for laws).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Status {
    Law,
    Fit,
    Model,
    Estimate,
    Decided,
}

impl Status {
    pub const ALL: [(&'static str, Status); 5] = [
        ("law", Status::Law),
        ("fit", Status::Fit),
        ("model", Status::Model),
        ("estimate", Status::Estimate),
        ("decided", Status::Decided),
    ];
    pub fn named(name: &str) -> Option<Status> {
        Status::ALL
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, s)| *s)
    }
    pub fn name(self) -> &'static str {
        Status::ALL
            .iter()
            .find(|(_, s)| *s == self)
            .map_or("?", |(n, _)| n)
    }
}

/// One input with its range; a side that is not given is infinite.
#[derive(Clone, Debug, PartialEq)]
pub struct Input {
    pub name: String,
    pub unit: String,
    pub dim: Dim,
    pub min: f64,
    pub max: f64,
    pub desc: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Constant {
    pub name: String,
    pub value: Quantity,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Example {
    /// In the order of [`FormulaRow::inputs`].
    pub inputs: Vec<f64>,
    pub out: f64,
    /// 0.02 if the file does not say (check.py).
    pub rel_tol: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FormulaRow {
    pub id: String,
    pub title: String,
    pub status: Status,
    pub expr: Expr,
    /// Sorted by name, so that the order of keys means nothing.
    pub inputs: Vec<Input>,
    pub consts: Vec<Constant>,
    pub out_name: String,
    pub out_unit: String,
    pub out: Dim,
    /// Where it holds, in words.
    pub valid: String,
    /// Title and year of each source, as one text each: `Hatton et al., ... (2019)`.
    pub sources: Vec<String>,
    pub examples: Vec<Example>,
    /// The kept formula, if this row is an alias (`same_as`).
    pub same_as: Option<String>,
}

/// The keys of a formula. The first twelve must be there; `const` is needed only if there are constants.
/// `same_as` and `own_expr` belong to an alias, see [`FormulaRow::read`]. The rest is told to people and read by
/// nobody.
pub const KEYS: [&str; 29] = [
    "id",
    "science",
    "title",
    "kind",
    "status",
    "expr",
    "in",
    "out",
    "valid",
    "source",
    "examples",
    "used_for",
    "const",
    "area",
    "error",
    "as_of",
    "changes",
    "symbols",
    "same_quantity_as",
    "own_expr",
    "same_as",
    "join_check",
    "aliases",
    "params",
    "narrowed",
    "groups",
    "note",
    "presets",
    "period_values",
];

/// How many of [`KEYS`] must be there.
const NEEDED: usize = 12;
/// The words of the language besides [`Fn1`].
const RESERVED: [&str; 7] = ["if", "and", "or", "pi", "min", "max", "atan2"];

/// Why an input or constant cannot have this name.
fn name_fault(name: &str) -> Option<String> {
    if name.contains('.') {
        return Some(format!("the name \"{name}\" has a dot"));
    }
    if RESERVED.contains(&name) || Fn1::named(name).is_some() {
        return Some(format!(
            "\"{name}\" is a word of the language; choose another name"
        ));
    }
    None
}

/// A number that must be there.
fn number(r: &Row<'_>, key: &str) -> Result<f64> {
    r.opt_num(key)?
        .ok_or_else(|| r.fault(format!("missing {key}")))
}

fn read_input(units: &Units, id: &str, name: &str, v: &Value) -> Result<Input> {
    let at = format!("{id}: in {name}");
    let r = Row::new(&at, v, &["unit", "desc", "min", "max"])?;
    let unit = r.str("unit")?;
    Ok(Input {
        name: name.to_string(),
        unit: unit.to_string(),
        dim: units.parse(unit).map_err(|e| e.at(&at))?,
        min: r.opt_num("min")?.unwrap_or(f64::NEG_INFINITY),
        max: r.opt_num("max")?.unwrap_or(f64::INFINITY),
        desc: r.opt_str("desc")?.unwrap_or("").to_string(),
    })
}

fn read_constant(units: &Units, id: &str, name: &str, v: &Value) -> Result<Constant> {
    let at = format!("{id}: const {name}");
    let r = Row::new(&at, v, &["value", "unit", "source", "note"])?;
    let dim = units.parse(r.str("unit")?).map_err(|e| e.at(&at))?;
    Ok(Constant {
        name: name.to_string(),
        value: Quantity {
            value: number(&r, "value")?,
            dim,
        },
    })
}

/// Title and year; None if there is no year.
fn read_source(id: &str, v: &Value) -> Result<Option<String>> {
    const KNOWN: [&str; 8] = [
        "title",
        "year",
        "url",
        "doi",
        "where",
        "note",
        "as_of",
        "year_note",
    ];
    let at = format!("{id}: source");
    let r = Row::new(&at, v, &KNOWN)?;
    let title = r.str("title")?;
    let year = r.get("year").and_then(Value::as_i64);
    Ok(year.map(|y| format!("{title} ({y})")))
}

/// One worked example, `i` from 1; None if a fault was put into `bad`.
fn read_example(
    id: &str,
    i: usize,
    v: &Value,
    inputs: &[Input],
    bad: &mut Vec<String>,
) -> Result<Option<Example>> {
    let at = format!("{id}: example {i}");
    let r = Row::new(&at, v, &["in", "out", "source", "rel_tol"])?;
    r.need("in")?;
    let given = r.pairs("in")?;
    // Both are sorted by name.
    if !given
        .iter()
        .map(|(k, _)| *k)
        .eq(inputs.iter().map(|x| x.name.as_str()))
    {
        bad.push(format!("example {i}: inputs differ from in"));
        return Ok(None);
    }
    let mut values = Vec::with_capacity(inputs.len());
    for ((name, v), input) in given.into_iter().zip(inputs) {
        let x = v
            .as_f64()
            .filter(|x| x.is_finite())
            .ok_or_else(|| r.fault(format!("{name} must be a number")))?;
        if x < input.min || x > input.max {
            bad.push(format!("example {i}: {name} outside its own range"));
        }
        values.push(x);
    }
    Ok(Some(Example {
        inputs: values,
        out: number(&r, "out")?,
        rel_tol: r.opt_num("rel_tol")?.unwrap_or(0.02),
    }))
}

impl FormulaRow {
    /// Reads one row and refuses what check.py `check` refuses without computing: `missing <key>`,
    /// `kind must be value or rate`, `status must be law, fit, model or estimate`, `no source`,
    /// `source without year`, `no worked example`, `never used: <name>` (an input or constant),
    /// `example <i>: inputs differ from in`, `example <i>: <name> outside its own range`; besides an unknown
    /// key at every level (known: [`KEYS`]; an input: unit desc min max; a constant: value
    /// unit source note; out: name unit; a source: title year url doi where note as_of year_note; an example:
    /// in out source rel_tol), a range whose min is above its max, one name as input and constant, a name
    /// with a dot, and an input or constant named like a function of the language.
    ///
    /// `own_expr` is the text that an alias had before it called the kept formula. It is never computed, but it
    /// must be sound, and a constant that only it reads counts as used: the row still tells what the old text
    /// meant. An input must stand in `expr` all the same, else a caller would give a value that changes nothing.
    /// `own_expr` without `same_as` is refused.
    ///
    /// Examples are counted from 1. Faults of the row as a whole are told together, joined by `; `. All errors
    /// carry the id of the row.
    pub fn read(units: &Units, v: &Value) -> Result<FormulaRow> {
        let id = Row::free("formula", v)?.str("id")?;
        let row = Row::new(id, v, &KEYS)?;
        let mut bad: Vec<String> = KEYS
            .iter()
            .take(NEEDED)
            .filter(|k| !row.has(k))
            .map(|k| format!("missing {k}"))
            .collect();
        if !bad.is_empty() {
            return Err(row.fault(bad.join("; ")));
        }
        if id.trim().is_empty() {
            return Err(LawsError::why("the id is empty").at("formula"));
        }
        if !["value", "rate"].contains(&row.str("kind")?) {
            bad.push("kind must be value or rate".into());
        }
        // `decided` is a word for laws only.
        let status = Status::named(row.str("status")?).filter(|s| *s != Status::Decided);
        if status.is_none() {
            bad.push("status must be law, fit, model or estimate".into());
        }

        let mut sources = Vec::new();
        for s in row.list("source")? {
            match read_source(id, s)? {
                Some(text) => sources.push(text),
                None => bad.push("source without year".into()),
            }
        }
        if row.list("source")?.is_empty() {
            bad.push("no source".into());
        }

        let mut inputs = Vec::new();
        for (name, v) in row.pairs("in")? {
            let x = read_input(units, id, name, v)?;
            if x.min > x.max {
                bad.push(format!("{name}: min {} is above max {}", x.min, x.max));
            }
            inputs.push(x);
        }
        let mut consts = Vec::new();
        for (name, v) in row.pairs("const")? {
            if inputs.iter().any(|x| x.name == name) {
                bad.push(format!("{name} is an input and a constant"));
            }
            consts.push(read_constant(units, id, name, v)?);
        }
        let expr = match Expr::parse(row.str("expr")?) {
            Ok(e) => Some(e),
            Err(e) => {
                bad.push(e.to_string());
                None
            }
        };
        let same_as = row.opt_str("same_as")?;
        let own_text = row.opt_str("own_expr")?;
        if own_text.is_some() && same_as.is_none() {
            bad.push("own_expr is the old text of an alias, but same_as is missing".into());
        }
        let own = match own_text.map(Expr::parse) {
            Some(Ok(e)) => Some(e),
            Some(Err(e)) => {
                bad.push(format!("own_expr: {e}"));
                None
            }
            None => None,
        };
        // What a broken text reads is not known, so nothing is called unused because of it.
        let own_broken = own_text.is_some() && own.is_none();
        let read = expr.as_ref().map(|e| e.node.names());
        let read_by_own = own.as_ref().map(|e| e.node.names()).unwrap_or_default();
        let names = inputs.iter().map(|x| (&x.name, false));
        for (name, constant) in names.chain(consts.iter().map(|c| (&c.name, true))) {
            let excused = constant && (own_broken || read_by_own.contains(name.as_str()));
            if let Some(fault) = name_fault(name) {
                bad.push(fault);
            } else if !excused && read.as_ref().is_some_and(|r| !r.contains(name.as_str())) {
                bad.push(format!("never used: {name}"));
            }
        }

        let out_at = format!("{id}: out");
        let out = Row::new(&out_at, row.need("out")?, &["name", "unit"])?;
        let out_unit = out.str("unit")?;
        let out_dim = units.parse(out_unit).map_err(|e| e.at(&out_at))?;

        let mut examples = Vec::new();
        for (i, v) in row.list("examples")?.iter().enumerate() {
            examples.extend(read_example(id, i + 1, v, &inputs, &mut bad)?);
        }
        if row.list("examples")?.is_empty() {
            bad.push("no worked example".into());
        }

        match (expr, status) {
            (Some(expr), Some(status)) if bad.is_empty() => Ok(FormulaRow {
                id: id.to_string(),
                title: row.str("title")?.to_string(),
                status,
                expr,
                inputs,
                consts,
                out_name: out.str("name")?.to_string(),
                out_unit: out_unit.to_string(),
                out: out_dim,
                valid: row.str("valid")?.to_string(),
                sources,
                examples,
                same_as: same_as.map(str::to_string),
            }),
            _ => {
                let mut once: Vec<String> = Vec::new();
                for b in bad {
                    if !once.contains(&b) {
                        once.push(b);
                    }
                }
                Err(row.fault(once.join("; ")))
            }
        }
    }
}

/// Formulas that give one quantity by different models; `prefer` is the default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub quantity: String,
    pub members: Vec<String>,
    pub prefer: String,
    pub why: String,
}

impl Group {
    /// Keys: quantity members prefer why. `prefer` must be one of the members.
    pub fn read(v: &Value) -> Result<Group> {
        let quantity = Row::free("group", v)?.str("quantity")?;
        let at = format!("group {quantity}");
        let r = Row::new(&at, v, &["quantity", "members", "prefer", "why"])?;
        let members = r.texts("members")?;
        let prefer = r.str("prefer")?;
        if members.is_empty() {
            return Err(r.fault("has no members"));
        }
        if let Some(m) = members
            .iter()
            .enumerate()
            .find_map(|(i, m)| members.iter().take(i).any(|x| x == m).then_some(m))
        {
            return Err(r.fault(format!("names {m} twice")));
        }
        if !members.iter().any(|m| m == prefer) {
            return Err(r.fault(format!("prefer {prefer} is not one of the members")));
        }
        Ok(Group {
            quantity: quantity.to_string(),
            prefer: prefer.to_string(),
            why: r.str("why")?.to_string(),
            members,
        })
    }
}
