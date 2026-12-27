//! What holds for the whole world: constants, cycles, words, motions, paths.
use super::{expression, under};
use crate::error::{LawsError, Result};
use crate::expr::Expr;
use crate::json::Row;
use crate::quantity::Quantity;
use crate::unit::{Dim, Units};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

/// A free word: a number that a thing or a link may give.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Word {
    pub dim: Dim,
    pub meaning: String,
}

/// Which state is the speed of a place, and which quantity is its inertia.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Motion {
    pub speed: String,
    /// `m` (the mass of the node) or a word.
    pub inertia: String,
}

/// What a moved kg brings with it, such as height.
#[derive(Clone, Debug, PartialEq)]
pub struct WithMass {
    /// One of [`Settings::fields`].
    pub store: String,
    /// J per kg, from the giver `a` and the taker `b`.
    pub energy: Expr,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub world: BTreeMap<String, Quantity>,
    /// Length of each cycle in whole ms.
    pub cycles: BTreeMap<String, i64>,
    /// Stores of energy that every node may have and that may be negative, such as height.
    pub fields: BTreeSet<String>,
    pub motions: BTreeMap<String, Motion>,
    pub with_mass: Vec<WithMass>,
    /// The ways by which something is exchanged; None: a law need not name one.
    pub paths: Option<BTreeSet<String>>,
    pub words: BTreeMap<String, Word>,
    /// False: in this world cold may warm the hot.
    pub law_of_heat: bool,
}

/// Words that the kernel works out itself; a book that explains one of them would never be read, so it is
/// refused: `"T" is worked out by the kernel; choose another word`.
pub const FIXED_NODE: [&str; 9] = [
    "T", "m", "C", "heat", "gas", "gaskg", "age", "count", "aboard",
];
/// The same for links.
pub const FIXED_LINK: [&str; 2] = ["far", "age"];
/// The word for how fast time runs in a node. Time runs everywhere alike in this build, so nothing may give it
/// another value than 1.
pub const PACE: &str = "time_rate";

impl Settings {
    /// Reads the keys `world cycles fields motions with_mass paths words law_of_heat` of a merged book. The rows
    /// are read one by one; each fault is put into `faults` with its row (`word x`, `world x`, `motion x`, `cycle x`)
    /// and the row is left out.
    ///
    /// Refused: a word that is also a field (one name, two meanings: only one would be read; told under the word); [`PACE`] as a field, or as a
    /// word in another unit than 1 (it would pass as a store of energy); a word that is [`FIXED_NODE`] or [`FIXED_LINK`], has a dot, or has another form than `[unit, meaning]`; an
    /// empty meaning; a world constant or a cycle with a dot in its name; one name as constant and cycle; a
    /// cycle that is no whole number of ms above 0; a motion whose speed or place has no word, whose speed is not its place per second, or
    /// whose inertia is neither `m` nor a word (keys: speed inertia), or for which inertia x speed^2 is no energy, or that
    /// shares its speed with another motion; a motion whose inertia is the place or the speed of a motion, or whose speed
    /// is the place of one (the kernel itself changes such words, and nobody would pay for it); a `with_mass` row whose store is no
    /// field (keys: store energy). The unit of its energy is checked in [`super::verify::with_mass`].
    /// A non-empty `shapes` is `not_yet("shapes (things made during play)")`, a motion whose place or speed is [`PACE`]
    /// is `not_yet("time_rate other than 1")`.
    ///
    /// `with_mass` may be a list or an object of rows. A key that has a wrong form as a whole is a fault under its
    /// own name (`fields`, `paths`, `law_of_heat`, `words`, ...), a row of `with_mass` under `with_mass <store>`.
    pub fn read(
        units: &Units,
        book: &Map<String, Value>,
        faults: &mut Vec<(String, LawsError)>,
    ) -> Settings {
        let mut out = Settings {
            world: BTreeMap::new(),
            cycles: BTreeMap::new(),
            fields: BTreeSet::new(),
            motions: BTreeMap::new(),
            with_mass: Vec::new(),
            paths: None,
            words: BTreeMap::new(),
            law_of_heat: true,
        };
        let mut note = |row: String, e: LawsError| {
            let e = e.at(&row);
            faults.push((row, e));
        };

        for (name, v) in rows(book, "world", &mut note) {
            match dotless(name).and_then(|()| Quantity::from_json(units, v)) {
                Ok(q) => {
                    out.world.insert(name.to_string(), q);
                }
                Err(e) => note(format!("world {name}"), e),
            }
        }
        for (name, v) in rows(book, "cycles", &mut note) {
            match out.cycle(units, name, v) {
                Ok(ms) => {
                    out.cycles.insert(name.to_string(), ms);
                }
                Err(e) => note(format!("cycle {name}"), e),
            }
        }
        for (name, v) in rows(book, "words", &mut note) {
            match word(units, name, v) {
                Ok(w) => {
                    out.words.insert(name.to_string(), w);
                }
                Err(e) => note(format!("word {name}"), e),
            }
        }
        for name in names(book, "fields", &mut note).unwrap_or_default() {
            match field(&name) {
                Ok(()) => {
                    if out.words.remove(&name).is_some() {
                        let why = "is also among the \"fields\" of the book; choose another name";
                        note(format!("word {name}"), LawsError::why(why));
                    }
                    out.fields.insert(name);
                }
                Err(e) => note("fields".into(), e),
            }
        }
        out.paths = names(book, "paths", &mut note).map(|p| p.into_iter().collect());
        for (place, v) in rows(book, "motions", &mut note) {
            match out.motion(units, place, v) {
                Ok(m) => {
                    out.motions.insert(place.to_string(), m);
                }
                Err(e) => note(format!("motion {place}"), e),
            }
        }
        for (place, e) in out.chained() {
            out.motions.remove(&place);
            note(format!("motion {place}"), e);
        }

        let carried: Vec<&Value> = match book.get("with_mass") {
            None => Vec::new(),
            Some(Value::Array(a)) => a.iter().collect(),
            Some(_) => rows(book, "with_mass", &mut note)
                .into_iter()
                .map(|(_, v)| v)
                .collect(),
        };
        for v in carried {
            match out.carried(v) {
                Ok(w) => out.with_mass.push(w),
                Err(e) => {
                    let store = v.get("store").and_then(Value::as_str).unwrap_or("?");
                    note(format!("with_mass {store}"), e);
                }
            }
        }
        out.with_mass.sort_by(|a, b| a.store.cmp(&b.store));

        match book.get("law_of_heat") {
            None => {}
            Some(Value::Bool(b)) => out.law_of_heat = *b,
            Some(_) => note(
                "law_of_heat".into(),
                LawsError::why("must be true or false"),
            ),
        }
        let shapes = match book.get("shapes") {
            None => false,
            Some(Value::Object(m)) => !m.is_empty(),
            Some(_) => true,
        };
        if shapes {
            note(
                "shapes".into(),
                LawsError::not_yet("shapes (things made during play)"),
            );
        }
        out
    }

    /// The word `name`, or `no word "x" in the book; add it to "words" with its unit and meaning`. A name of [`FIXED_NODE`] or
    /// [`FIXED_LINK`] can never be added, so there the refusal says that the kernel works it out.
    pub fn word(&self, name: &str) -> Result<&Word> {
        find_word(&self.words, name)
    }

    /// \[NEW\] The words, and the constants and cycles of the world under `w.<name>`: what [`super::Carrier::read`] must know,
    /// since the speed of a carrier may be a constant of the world. No word has a dot, so nothing is hidden.
    pub fn names(&self) -> BTreeMap<String, Word> {
        let mut out = self.words.clone();
        let constants = self.world.iter().map(|(n, q)| (n, q.dim.clone()));
        let cycles = self.cycles.keys().map(|n| (n, Dim::none()));
        for (name, dim) in constants.chain(cycles) {
            let meaning = "of the world".to_string();
            out.insert(format!("w.{name}"), Word { dim, meaning });
        }
        out
    }

    fn cycle(&self, units: &Units, name: &str, v: &Value) -> Result<i64> {
        dotless(name)?;
        if self.world.contains_key(name) {
            return Err(LawsError::why("is also a constant of the world"));
        }
        let ms = Quantity::from_json(units, v)?.in_unit(units, &units.parse("s")?)? * 1000.0;
        let whole = ms.round();
        // 1.001 s times 1000 is a hair off a whole number; more than that is a part of a ms.
        let hair = (ms.abs() * 1e-15).max(1e-9);
        if !((1.0..=MAX_CYCLE_MS).contains(&whole) && (ms - whole).abs() <= hair) {
            return Err(LawsError::why(
                "must be a whole number of ms above 0 (and below 9e12 s)",
            ));
        }
        Ok(whole as i64)
    }

    fn motion(&self, units: &Units, place: &str, v: &Value) -> Result<Motion> {
        let row = Row::new("", v, &["speed", "inertia"])?;
        let (speed, inertia) = (row.str("speed")?, row.str("inertia")?);
        // A push, or the motion itself, would change the pace of time.
        if place == PACE || speed == PACE {
            return Err(LawsError::not_yet(format!("{PACE} other than 1")));
        }
        let way = &self.word(place)?.dim;
        let fast = &self.word(speed)?.dim;
        let want = way.over(&units.parse("s")?)?;
        if *fast != want {
            return Err(LawsError::why(format!(
                "its speed {speed} has unit {}, needs {}",
                units.show(fast),
                units.show(&want)
            )));
        }
        let much = if inertia == "m" {
            units.parse("kg")?
        } else {
            self.word(inertia)?.dim.clone()
        };
        let energy = much.times(fast)?.times(fast)?;
        if energy != units.parse("J")? {
            return Err(LawsError::why(format!(
                "inertia {inertia} times {speed}^2 must be an energy, but has unit {}",
                units.show(&energy)
            )));
        }
        if let Some((other, _)) = self.motions.iter().find(|(_, m)| m.speed == speed) {
            return Err(LawsError::why(format!(
                "{speed} is already the speed of {other}"
            )));
        }
        Ok(Motion {
            speed: speed.to_string(),
            inertia: inertia.to_string(),
        })
    }

    /// The motions that hang on what another motion changes, and why each is refused. A motion moves its place, and
    /// pushes change its speed. If one of these is the inertia of a motion, the energy of that motion changes and no
    /// row says who pays; if a speed is a place too, two changes meet in one number.
    fn chained(&self) -> Vec<(String, LawsError)> {
        let mut out = Vec::new();
        for (place, m) in &self.motions {
            let (speed, inertia) = (&m.speed, &m.inertia);
            let why = if self.motions.contains_key(inertia) {
                format!("its inertia {inertia} is the place of a motion; nobody would pay for its change")
            } else if let Some((other, _)) = self.motions.iter().find(|(_, o)| o.speed == *inertia)
            {
                format!("its inertia {inertia} is the speed of {other}; nobody would pay for its change")
            } else if self.motions.contains_key(speed) {
                format!("its speed {speed} is also the place of a motion; only a push may change a speed")
            } else {
                continue;
            };
            out.push((place.clone(), LawsError::why(why)));
        }
        out
    }

    fn carried(&self, v: &Value) -> Result<WithMass> {
        let row = Row::new("", v, &["store", "energy"])?;
        let store = row.str("store")?;
        if !self.fields.contains(store) {
            return Err(LawsError::why(format!(
                "\"{store}\" is not among the \"fields\" of the book"
            )));
        }
        if self.with_mass.iter().any(|w| w.store == store) {
            return Err(LawsError::why("is given twice"));
        }
        Ok(WithMass {
            store: store.to_string(),
            energy: expression(row.need("energy")?).map_err(|e| under("energy", e))?,
        })
    }
}

/// Whole numbers up to here are exact in f64.
const MAX_CYCLE_MS: f64 = 9e15;

/// The word `name` among `words`, or the refusal of [`Settings::word`].
pub(super) fn find_word<'a>(words: &'a BTreeMap<String, Word>, name: &str) -> Result<&'a Word> {
    words.get(name).ok_or_else(|| {
        LawsError::why(if is_fixed(name) {
            format!("\"{name}\" is worked out by the kernel and cannot be used here; give a word of your own for it")
        } else {
            format!("no word \"{name}\" in the book; add it to \"words\" with its unit and meaning")
        })
    })
}

/// A dot parts names in expressions, so no name may have one.
pub(super) fn dotless(name: &str) -> Result<()> {
    if name.is_empty() || name.contains('.') {
        return Err(LawsError::why("a name must not be empty or have a dot"));
    }
    Ok(())
}

fn is_fixed(name: &str) -> bool {
    FIXED_NODE.contains(&name) || FIXED_LINK.contains(&name)
}

fn not_fixed(name: &str) -> Result<()> {
    if is_fixed(name) {
        return Err(LawsError::why(format!(
            "\"{name}\" is worked out by the kernel; choose another word"
        )));
    }
    Ok(())
}

/// May a store of energy have this name?
fn field(name: &str) -> Result<()> {
    dotless(name)?;
    not_fixed(name)?;
    if name == PACE {
        return Err(LawsError::why(format!(
            "\"{name}\" is how fast time runs, not a store of energy; choose another name"
        )));
    }
    Ok(())
}

fn word(units: &Units, name: &str, v: &Value) -> Result<Word> {
    dotless(name)?;
    not_fixed(name)?;
    let pair = v.as_array().map(Vec::as_slice);
    let Some([Value::String(unit), Value::String(meaning)]) = pair else {
        return Err(LawsError::why("must be [unit, meaning], two texts"));
    };
    if meaning.trim().is_empty() {
        return Err(LawsError::why("say what it means"));
    }
    let dim = units.parse(unit)?;
    if name == PACE && !dim.is_none() {
        return Err(LawsError::why(
            "is how fast time runs, a plain number; its unit must be 1",
        ));
    }
    Ok(Word {
        dim,
        meaning: meaning.clone(),
    })
}

/// The rows of one key of the book, sorted by name.
fn rows<'a>(
    book: &'a Map<String, Value>,
    key: &str,
    note: &mut impl FnMut(String, LawsError),
) -> Vec<(&'a str, &'a Value)> {
    let Some(v) = book.get(key) else {
        return Vec::new();
    };
    match Row::free("", v) {
        Ok(r) => r.entries(),
        Err(e) => {
            note(key.to_string(), e);
            Vec::new()
        }
    }
}

/// A list of names; None if the key is not there or has another form.
fn names(
    book: &Map<String, Value>,
    key: &str,
    note: &mut impl FnMut(String, LawsError),
) -> Option<Vec<String>> {
    let v = book.get(key)?;
    let texts = v.as_array().and_then(|a| {
        a.iter()
            .map(|x| x.as_str().map(str::to_string))
            .collect::<Option<Vec<String>>>()
    });
    if texts.is_none() {
        note(key.to_string(), LawsError::why("must be a list of texts"));
    }
    texts
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The places of the motions that are kept, and the faults.
    fn read(motions: Value) -> (Vec<String>, Vec<String>) {
        let book = json!({
            "words": {
                "p": ["m", "a place"], "u": ["m s^-1", "its speed"],
                "acc": ["m s^-2", "how fast the speed changes"],
                "ang": ["1", "how far it has turned"], "om": ["s^-1", "how fast it turns"],
                "moi": ["kg m^2", "what resists turning"],
                "dmoi": ["kg m^2 s^-1", "how fast that changes"],
                "wt": ["kg", "what resists a push"], "wts": ["kg s", "the sum of it over time"],
                "k1": ["kg^-1 m^-2", "for the tests"], "k2": ["kg^-1 m^2 s^-2", "for the tests"],
                "k3": ["kg s^2", "for the tests"]
            },
            "motions": motions,
        });
        let mut faults = Vec::new();
        let book = book.as_object().unwrap();
        let s = Settings::read(&Units::default(), book, &mut faults);
        let faults = faults.iter().map(|(_, e)| e.to_string()).collect();
        (s.motions.into_keys().collect(), faults)
    }

    /// The settings of a book, and its faults.
    fn settings(book: Value) -> (Settings, Vec<String>) {
        let mut faults = Vec::new();
        let s = Settings::read(&Units::default(), book.as_object().unwrap(), &mut faults);
        (s, faults.iter().map(|(_, e)| e.to_string()).collect())
    }

    #[test]
    fn one_name_is_not_both_a_field_and_a_word() {
        let (s, faults) = settings(json!({
            "fields": ["up", "down"],
            "words": {"up": ["m", "a height"], "wide": ["m", "a width"]},
        }));
        let want = "word up: is also among the \"fields\" of the book; choose another name";
        assert_eq!(faults, [want]);
        assert!(s.words.keys().eq(["wide"]) && s.fields.contains("up"));
    }

    #[test]
    fn the_pace_of_time_is_no_store_of_energy() {
        let (s, faults) = settings(json!({"fields": [PACE]}));
        let want = "fields: \"time_rate\" is how fast time runs, not a store of energy; choose another name";
        assert_eq!(faults, [want]);
        assert!(s.fields.is_empty());

        let (s, faults) = settings(json!({"words": {PACE: ["J", "for the tests"]}}));
        let want = "word time_rate: is how fast time runs, a plain number; its unit must be 1";
        assert_eq!(faults, [want]);
        assert!(s.words.is_empty());

        let (s, faults) = settings(json!({"words": {PACE: ["1", "for the tests"]}}));
        assert_eq!((faults.len(), s.words.len()), (0, 1));
    }

    #[test]
    fn nobody_is_told_to_add_a_word_that_would_be_refused() {
        let (s, _) = settings(json!({}));
        for name in FIXED_NODE.into_iter().chain(FIXED_LINK) {
            let e = s.word(name).unwrap_err().to_string();
            let want = format!("\"{name}\" is worked out by the kernel and cannot be used here");
            assert!(e.starts_with(&want), "{e}");
        }
        let e = s.word("odd").unwrap_err().to_string();
        assert!(e.starts_with("no word \"odd\" in the book"), "{e}");
    }

    #[test]
    fn a_carrier_that_reads_what_the_kernel_works_out_is_told_so() {
        let hum = json!({"sends": {"v": "1"}, "speed": "300 m s^-1", "reads": {"m.T": "K"}});
        let mut sources = crate::Sources::default();
        let book = json!({"carriers": {"hum": hum}}).to_string();
        sources.add("book", &book).unwrap();
        let rows = crate::check(&sources, false).rows;
        let faults: Vec<String> = rows
            .iter()
            .flat_map(|r| r.faults.iter().map(ToString::to_string))
            .collect();
        let want = "carrier hum: \"T\" is worked out by the kernel and cannot be used here; give a word of your own for it";
        assert_eq!(faults, [want]);
    }

    #[test]
    fn a_motion_must_not_hang_on_what_another_motion_changes() {
        for (motions, kept, want) in [
            (
                json!({"ang": {"speed": "om", "inertia": "moi"},
                       "moi": {"speed": "dmoi", "inertia": "k1"}}),
                "moi",
                "motion ang: its inertia moi is the place of a motion",
            ),
            (
                json!({"p": {"speed": "u", "inertia": "wt"},
                       "wts": {"speed": "wt", "inertia": "k2"}}),
                "wts",
                "motion p: its inertia wt is the speed of wts",
            ),
            (
                json!({"p": {"speed": "u", "inertia": "m"},
                       "u": {"speed": "acc", "inertia": "k3"}}),
                "u",
                "motion p: its speed u is also the place of a motion",
            ),
        ] {
            let (places, faults) = read(motions);
            assert_eq!(places, [kept], "{faults:?}");
            assert_eq!(faults.len(), 1, "{faults:?}");
            assert!(faults[0].starts_with(want), "{faults:?}");
        }
    }

    #[test]
    fn motions_with_an_inertia_that_no_motion_changes_are_kept() {
        let (places, faults) = read(json!({
            "ang": {"speed": "om", "inertia": "moi"},
            "p": {"speed": "u", "inertia": "wt"},
        }));
        assert!(faults.is_empty(), "{faults:?}");
        assert_eq!(places, ["ang", "p"]);
    }
}
