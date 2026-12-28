//! `we laws check` and `we laws calc`: the library of formulas, the book and described things as files
//! (DECISIONS.md 72). `we_laws` opens no file; the texts are read here, and for the shipped files of
//! `we laws run` and `we laws why` ([`crate::laws_run`]) and for the new world of `we new` too.
use crate::commands::Outcome;
use crate::error::{CliError, EXIT_OK, EXIT_USAGE};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use we_laws::formula::{Answer, Group};
use we_laws::source::FileKind;
use we_laws::{LawsError, Quantity, RowReport, Sources, Units};
use we_world::LawFile;

/// Where the shipped files stand if `--laws-dir` does not name another place.
const PLACE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../laws");

/// A shipped file: its name and what it must be.
pub(crate) type Shipped = (&'static str, FileKind);
pub(crate) const LIBRARY: Shipped = ("library.json", FileKind::Library);
pub(crate) const BOOK: Shipped = ("book.json", FileKind::Book);
pub(crate) const THINGS: Shipped = ("things.json", FileKind::Things);
/// Pieces of matter, and the pattern by which the engine runs every lump.
pub(crate) const MATTER: Shipped = ("matter.json", FileKind::Things);

pub(crate) fn refuse(why: impl Into<String>) -> CliError {
    CliError::usage("laws", why)
}

fn kind_name(kind: FileKind) -> &'static str {
    match kind {
        FileKind::Formulas => "formulas",
        FileKind::Library => "library",
        FileKind::Book => "book",
        FileKind::Things => "things",
        FileKind::Bundle => "bundle",
    }
}

/// Reads shipped files. One that is missing or wrong is an error; no other place is tried.
pub(crate) fn shipped(dir: Option<&Path>, files: &[Shipped]) -> Result<Sources, CliError> {
    let dir = dir.unwrap_or(Path::new(PLACE));
    let hint = "--laws-dir DIR names the directory of the shipped files";
    if !dir.is_dir() {
        return Err(refuse(format!(
            "{} is not a directory; {hint}",
            dir.display()
        )));
    }
    let mut sources = Sources::default();
    for (name, want) in files {
        let path = dir.join(name);
        let label = path.display().to_string();
        let text = std::fs::read_to_string(&path)
            .map_err(|e| refuse(format!("{label} cannot be read: {e}; {hint}")))?;
        let kind = sources
            .add(&label, &text)
            .map_err(|e| refuse(format!("{label} is refused: {e}; {hint}")))?;
        if kind != *want {
            return Err(refuse(format!(
                "{label} has the form \"{}\", but must be \"{}\"; {hint}",
                kind_name(kind),
                kind_name(*want)
            )));
        }
    }
    Ok(sources)
}

/// The files that `we new` describes to a world: the library, the book and the pieces of matter. The world checks them itself
/// (`Engine::describe_matter`) and keeps their texts in its log, so a save needs no file of this directory again.
pub(crate) fn matter_files(dir: Option<&Path>) -> Result<Vec<LawFile>, CliError> {
    let dir = dir.unwrap_or(Path::new(PLACE));
    [LIBRARY, BOOK, MATTER]
        .iter()
        .map(|(name, _)| {
            let path = dir.join(name);
            let text = std::fs::read_to_string(&path).map_err(|e| {
                refuse(format!(
                    "{} cannot be read: {e}; a new world needs the shipped laws",
                    path.display()
                ))
            })?;
            Ok(LawFile {
                name: name.to_string(),
                text,
            })
        })
        .collect()
}

/// `we laws check`: a verdict for each row of the given files. A file that cannot be read is told with its
/// reason and gives no rows; the other files are checked all the same.
pub fn check(files: &[PathBuf], alone: bool, dir: Option<&Path>) -> Result<Outcome, CliError> {
    let mut sources = if alone {
        shipped(dir, &[LIBRARY])?
    } else {
        shipped(dir, &[LIBRARY, BOOK, THINGS, MATTER])?
    };
    let mut ok = true;
    let mut told: Vec<Value> = Vec::new();
    let mut given: BTreeSet<String> = BTreeSet::new();
    for path in files {
        let file = path.display().to_string();
        let read = std::fs::read_to_string(path)
            .map_err(|e| format!("{file}: {e}"))
            .and_then(|text| sources.add(&file, &text).map_err(|e| e.to_string()));
        told.push(match read {
            Ok(kind) => json!({"file": file, "kind": kind_name(kind)}),
            Err(fault) => {
                ok = false;
                json!({"file": file, "kind": null, "fault": fault})
            }
        });
        given.insert(file);
    }
    let checked = we_laws::check(&sources, true);
    let ok = ok && checked.ok();
    let rows: Vec<Value> = checked
        .rows
        .iter()
        .filter(|r| given.contains(&r.file) || !r.faults.is_empty())
        .map(row_json)
        .collect();
    let mut v = json!({
        "ok": ok,
        "files": told,
        "rows": rows,
        "changed": sources.changed(),
    });
    if let Some(book) = &checked.book {
        v["hash"] = json!(book.hash.hex());
    }
    Ok(Outcome {
        value: Some(v),
        exit: if ok { EXIT_OK } else { EXIT_USAGE },
    })
}

fn row_json(r: &RowReport) -> Value {
    let faults: Vec<String> = r.faults.iter().map(LawsError::to_string).collect();
    json!({
        "file": r.file,
        "sort": r.sort,
        "id": r.id,
        "ok": faults.is_empty(),
        "faults": faults,
        "notes": r.notes,
    })
}

/// `we laws calc`: the value of one formula, with the constants of the shipped world. A value outside a
/// range is told under the code `gap`: nothing is known there.
pub fn calc(id: &str, given: &[String], dir: Option<&Path>) -> Result<Outcome, CliError> {
    let checked = we_laws::check(&shipped(dir, &[LIBRARY, BOOK])?, false);
    let Some(book) = &checked.book else {
        let why = checked.first_fault().map(LawsError::to_string);
        return Err(refuse(format!(
            "the shipped book has a fault: {}",
            why.unwrap_or_else(|| "it is not accepted".to_string())
        )));
    };
    let inputs = quantities(&book.units, given)?;
    match book.library.calc(&book.units, id, &inputs) {
        Ok(answer) => Ok(Outcome::value(answer_json(&answer))),
        Err(LawsError::Gap(gap)) => Err(CliError::usage("gap", gap.to_string())),
        Err(e) => Err(refuse(e.to_string())),
    }
}

/// Reads `NAME=VALUE` texts; each name may come once.
fn quantities(units: &Units, given: &[String]) -> Result<BTreeMap<String, Quantity>, CliError> {
    let mut out = BTreeMap::new();
    for text in given {
        let (name, value) = match text.split_once('=') {
            Some((name, value)) if !name.trim().is_empty() => (name.trim(), value),
            _ => {
                return Err(refuse(format!(
                    "\"{text}\" is not NAME=VALUE; put quotes around a value with a unit, like \"M=70 kg\""
                )))
            }
        };
        let q = Quantity::parse(units, value).map_err(|e| {
            refuse(format!(
                "{name}: {e}; a value is a number, a blank and a unit, like \"M=70 kg\""
            ))
        })?;
        if out.insert(name.to_string(), q).is_some() {
            return Err(refuse(format!("{name} is given twice")));
        }
    }
    Ok(out)
}

fn answer_json(a: &Answer) -> Value {
    json!({
        "ok": true,
        "id": a.id,
        "title": a.title,
        "name": a.name,
        "value": a.value,
        "unit": a.unit,
        "status": a.status.name(),
        "valid": a.valid,
        "ranges": a.ranges,
        "sources": a.sources,
        "same_as": a.same_as,
        "group": a.group.as_ref().map(|g| group_json(g, &a.id)),
        "world": a.world,
    })
}

fn group_json(g: &Group, id: &str) -> Value {
    json!({
        "quantity": g.quantity,
        "members": g.members,
        "prefer": g.prefer,
        "preferred": g.prefer == id,
        "why": g.why,
    })
}
