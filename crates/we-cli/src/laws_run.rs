//! `we laws run` and `we laws why`: described things in a world of their own (`we_laws::World`), with the shipped laws.
//! It touches no save of the engine.
use crate::commands::Outcome;
use crate::error::CliError;
use std::path::Path;

/// `we laws run FILE --for TIME [--at TIME]...`.
///
/// Reads the shipped library, book and things and `file` ([`crate::laws`]); any fault in them is a refusal with the first fault. Places
/// all things that `file` holds, in the order of their names, at instant 0; a file without things is refused. Runs with the
/// ordinary tolerance to each instant of `at` (sorted, doubles once; one after the end of `span` is refused) and to the end.
///
/// The answer:
/// `{"ok": true, "wakes": {<thing>: {"laws": [..], "at_once": [..]}}, "states": [{"at_ms": .., "nodes": {<node>: {<word>: {"value": .., "unit": ..}}}}],
/// "events": [{"at_ms", "law", "node", "done"}], "gaps": [{"at_ms", "at", "sort", "text"}], "outside": [{"name", "value", "unit"}],
/// "books": {"close": true, "off": {"J": "0", "kg": "0"}}}` (`off` in grains, with every part that is not 0).
/// The value of a word that has none now is null. Books that do not close give `"ok": false` and the exit code of a fault.
pub fn run(
    file: &Path,
    span: &str,
    at: &[String],
    laws_dir: Option<&Path>,
) -> Result<Outcome, CliError> {
    let _ = (file, span, at, laws_dir);
    todo!("task cli")
}

/// `we laws why THING LAW`: places the thing alone and tells for each place where the letters of the law fit whether it acts, whether its
/// condition holds now, and else every word that it lacks, with the unit and meaning of the word as the book has them:
/// `{"ok": true, "thing", "law", "places": [{"at": <key>, "acts": bool, "now": bool, "when": text, "lacks": [{"word", "unit", "meaning"}], "because": text or null}]}`.
/// If the letters fit nowhere, `places` is empty and `"hint"` says what the law needs (a link, a third end, a reaction).
pub fn why(
    thing: &str,
    law: &str,
    file: Option<&Path>,
    laws_dir: Option<&Path>,
) -> Result<Outcome, CliError> {
    let _ = (thing, law, file, laws_dir);
    todo!("task cli")
}

/// "2h", "30m", "1.5 h", "250ms" as whole ms, rounded half to even. Units: ms, s, m, min, h, d (86400 s), y (365 days). Refused: no
/// unit, below 0, not finite, beyond [`we_laws::run::MAX_MS`].
pub fn time_ms(text: &str) -> Result<i64, CliError> {
    let _ = text;
    todo!("task cli")
}
