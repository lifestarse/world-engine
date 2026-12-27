//! A carrier made ready to run.
use super::super::world::GapNote;
use super::super::Ms;
use super::Path;
use crate::book::{Book, Carrier};
use crate::error::{LawsError, Result};
use crate::expr::code::{Code, Op};
use crate::expr::compile::{compile_in, Named, Scope, Ty};
use crate::expr::run::{run, Arith, NoEnv, Stop};
use crate::expr::Expr;
use crate::formula::{FormulaId, Library, Signature};
use crate::run::MAX_MS;
use crate::text::g;
use crate::unit::{Dim, Units};
use std::collections::BTreeMap;
use std::ops::Range;
use we_core::math;

/// Nearer than this nothing is asked, m: the speed on the first mm of the way is that at its end, and who stands nearer feels what is felt
/// there.
pub const NEAREST_M: f64 = 1e-3;

/// The way beyond the first mm is cut into so many parts, each as many times as long as the one before it.
const PARTS: u32 = 32;
/// The last of them is halved towards who hears so many times, because a speed that ends near there falls to 0 within a short way.
const ENDS: u32 = 16;
/// The places in each part at which the speed is asked: distance from the middle in half lengths, to both sides, and weight (the rule of Gauss
/// with 8 places).
const PLACES: [(f64, f64); 4] = [
    (0.183_434_642_495_649_8, 0.362_683_783_378_362),
    (0.525_532_409_916_329, 0.313_706_645_877_887_3),
    (0.796_666_477_413_626_7, 0.222_381_034_453_374_5),
    (0.960_289_856_497_536_3, 0.101_228_536_290_376_3),
];
/// So near to a whole number of ms, as a part of it, a delay is that number: what is left over comes from the rounding of f64.
const HAIR: f64 = 1e-12;

/// A carrier of the book, compiled. The inputs of its codes (`Op::Arg`) are: what is sent, r, dx, dy, dz, the words, then what is felt, each
/// in the order given here. Constants of the world are numbers in the code.
#[derive(Clone, Debug, PartialEq)]
pub struct Wave {
    pub carrier: String,
    /// The names of what is sent, sorted, each with the range in which `feel` is true.
    pub sends: Vec<(String, Option<(f64, f64)>)>,
    /// The names of what is felt, in the order of [`Carrier::feel`], each with the value below which nothing is felt.
    pub felt: Vec<(String, Option<f64>)>,
    /// Words with their letter: `a.`, `b.` or `m.`, sorted.
    pub reads: Vec<String>,
    /// Does it read dx, dy or dz?
    pub directed: bool,
    /// Of several signals the strongest counts, not the sum.
    pub strongest: bool,
    /// [`Carrier::step`].
    pub step: f64,
    pub speed: Code,
    /// In the order of `felt`.
    pub feel: Vec<Code>,
}

/// What a signal is at the end of a path.
#[derive(Clone, Debug, PartialEq)]
pub enum Felt {
    /// `faint`: at least one value is below its `least`, so nobody feels it. A value that could not be worked out is 0, and `gaps` says why.
    Comes {
        delay_ms: Ms,
        values: Vec<f64>,
        faint: bool,
        gaps: Vec<GapNote>,
    },
    /// Somewhere on the way its speed is 0 or less: against the wind, or past its reach. Or it is so slow that it would come only after
    /// [`MAX_MS`], which no world reaches. No gap.
    Never,
    /// It cannot be told: something sent is outside its range, or the speed has no value somewhere on the way.
    Unknown(GapNote),
}

impl Wave {
    /// Compiles a carrier (`feelfn`, lines 1671-1683 of kernel.py). None: it has no speed, so no law may send it.
    pub fn of(book: &Book, carrier: &Carrier) -> Result<Option<Wave>> {
        let at = format!("carrier {}", carrier.id);
        Wave::made(book, carrier).map_err(|e| e.at(&at))
    }

    /// All carriers of the book that have a speed, by name.
    pub fn all(book: &Book) -> Result<BTreeMap<String, Wave>> {
        let mut out = BTreeMap::new();
        for (id, carrier) in &book.carriers {
            if let Some(wave) = Wave::of(book, carrier)? {
                out.insert(id.clone(), wave);
            }
        }
        Ok(out)
    }

    /// What is felt of `sent` at the end of the path, and after how many ms it comes (`feel`, lines 1698-1717 of kernel.py).
    ///
    /// * Something sent that is not 0 and outside its range: `Unknown` with the sort `range <name>` and the text of the prototype,
    ///   `<carrier>: E = 1e+30 is outside 1..1.6e+18`.
    /// * All gaps stand at `carrier <id>`.
    /// * **The time on the way** is the integral of dr / speed from 0 to the distance, rounded up to whole ms (a rounding error of f64 is no ms).
    ///   On the way r, dx, dy and dz grow together from 0: at the share s of the way they are s r and s dx. (The prototype
    ///   leaves dx whole and loses the first e^-9 of the way; neither is copied.) A speed that reads none of these is r / speed exactly. The
    ///   integral is good to 1e-9 of itself for a speed that falls as a power of r, and for one that reads only the direction dx/r. The speed is
    ///   asked at a fixed number of places and at both ends, so where it jumps, the place of the jump is known only to the next of them.
    /// * The values are worked out at the distance, but not nearer than [`NEAREST_M`]. Each may read those before it.
    pub fn feel(&self, book: &Book, sent: &[f64], path: &Path) -> Felt {
        if let Some(gap) = self.no_input(sent, path) {
            return Felt::Unknown(gap);
        }
        let at = self.places();
        let mut inputs = sent.to_vec();
        inputs.extend([0.0; 4]);
        inputs.extend(&path.words);
        let mut stack = Vec::new();

        let seconds = match self.seconds(&book.library, &mut inputs, path, &mut stack) {
            Ok(seconds) => seconds,
            Err(stop) => return Felt::Unknown(self.stopped(&book.library, "speed", stop)),
        };
        let Some(delay_ms) = seconds.and_then(whole_ms) else {
            return Felt::Never;
        };

        stand(&mut inputs, &at, path, path.r_m.max(NEAREST_M));
        let (mut values, mut gaps, mut faint) = (Vec::new(), Vec::new(), false);
        for ((name, least), code) in self.felt.iter().zip(&self.feel) {
            let x = match value(&book.library, code, &inputs, &mut stack) {
                Ok(x) => x,
                Err(stop) => {
                    gaps.push(self.stopped(&book.library, name, stop));
                    0.0
                }
            };
            faint |= least.is_some_and(|least| x < least);
            inputs.push(x);
            values.push(x);
        }
        Felt::Comes {
            delay_ms,
            values,
            faint,
            gaps,
        }
    }

    fn made(book: &Book, c: &Carrier) -> Result<Option<Wave>> {
        let Some(speed) = &c.speed else {
            return Ok(None);
        };
        let units = &book.units;
        let metre = units.parse("m")?;
        let mut names = Inputs::new(book);
        for (name, dim) in &c.sends {
            names.input(name, dim)?;
        }
        for name in ["r", "dx", "dy", "dz"] {
            names.input(name, &metre)?;
        }
        for (name, dim) in &c.reads {
            names.input(name, dim)?;
        }
        for (name, q) in &c.num {
            names.constant(name.clone(), q.value, &q.dim);
        }
        for (name, q) in &book.settings.world {
            names.constant(format!("w.{name}"), q.value, &q.dim);
        }

        let code =
            |e: &Expr, dim: &Dim, names: &mut Inputs<'_>| compile_in(&e.text, &e.node, dim, names);
        let speed = code(speed, &units.parse("m s^-1")?, &mut names)?;
        let (mut felt, mut feel) = (Vec::new(), Vec::new());
        for (name, e, dim) in &c.feel {
            feel.push(code(e, dim, &mut names)?);
            felt.push((name.clone(), c.least.get(name).copied()));
            names.input(name, dim)?;
        }
        let mut wave = Wave {
            carrier: c.id.clone(),
            sends: c
                .sends
                .keys()
                .map(|name| (name.clone(), c.within.get(name).copied()))
                .collect(),
            felt,
            reads: c.reads.keys().cloned().collect(),
            directed: false,
            strongest: c.joins_max,
            step: c.step,
            speed,
            feel,
        };
        let r = wave.places();
        let direction = r.start + 1..r.end;
        wave.directed = std::iter::once(&wave.speed)
            .chain(&wave.feel)
            .any(|code| reads(code, &direction));
        Ok(Some(wave))
    }

    /// Where r, dx, dy and dz stand among the inputs.
    fn places(&self) -> Range<usize> {
        self.sends.len()..self.sends.len() + 4
    }

    fn gap(&self, sort: String, text: String) -> GapNote {
        GapNote {
            at: format!("carrier {}", self.carrier),
            sort,
            text,
        }
    }

    /// Why nothing can be worked out with these inputs.
    fn no_input(&self, sent: &[f64], path: &Path) -> Option<GapNote> {
        let id = &self.carrier;
        let (have, want) = (
            (sent.len(), path.words.len()),
            (self.sends.len(), self.reads.len()),
        );
        if have != want {
            let text = format!("{id}: got {have:?} values and words, needs {want:?}");
            return Some(self.gap("inputs".to_string(), text));
        }
        for ((name, range), x) in self.sends.iter().zip(sent) {
            let Some((lo, hi)) = *range else {
                continue;
            };
            if *x != 0.0 && !(lo..=hi).contains(x) {
                let (x, lo, hi) = (g(*x, 3), g(lo, 6), g(hi, 6));
                let text = format!("{id}: {name} = {x} is outside {lo}..{hi}");
                return Some(self.gap(format!("range {name}"), text));
            }
        }
        if !path.r_m.is_finite() {
            let text = format!("{id}: the distance is no finite number");
            return Some(self.gap("distance".to_string(), text));
        }
        None
    }

    /// Why `what` (the speed, or something felt) has no value.
    fn stopped(&self, lib: &Library, what: &str, stop: Stop) -> GapNote {
        match lib.explain(stop) {
            LawsError::Gap(gap) => {
                self.gap(format!("range {}.{}", gap.id, gap.name), gap.to_string())
            }
            other => self.gap(format!("math {what}"), format!("{what}: {other}")),
        }
    }

    /// Seconds on the way. None: at one of the places that were asked it does not go on. Infinite if they are more than f64 can hold.
    fn seconds(
        &self,
        lib: &Library,
        inputs: &mut [f64],
        path: &Path,
        stack: &mut Vec<f64>,
    ) -> std::result::Result<Option<f64>, Stop> {
        let at = self.places();
        let far = path.r_m;
        let mut speed = |r: f64| -> std::result::Result<Option<f64>, Stop> {
            stand(inputs, &at, path, r);
            let v = value(lib, &self.speed, inputs, stack)?;
            Ok((v > 0.0).then_some(v))
        };
        let Some(last) = speed(far.max(NEAREST_M))? else {
            return Ok(None);
        };
        if far <= NEAREST_M || !reads(&self.speed, &at) {
            return Ok(Some(far / last));
        }
        let Some(first) = speed(NEAREST_M)? else {
            return Ok(None);
        };
        // With r = e^u the integral of dr / speed is that of r / speed over u.
        let (mut from, end) = (math::ln(NEAREST_M), math::ln(far));
        let whole = (end - from) / f64::from(PARTS);
        let mut sum = 0.0;
        for part in 1..=PARTS + ENDS {
            let left = end - from;
            let half = if part < PARTS {
                whole / 2.0
            } else if part < PARTS + ENDS {
                left / 4.0
            } else {
                left / 2.0
            };
            let middle = from + half;
            for (off, weight) in PLACES {
                for u in [middle - half * off, middle + half * off] {
                    let r = math::exp(u);
                    let Some(v) = speed(r)? else {
                        return Ok(None);
                    };
                    sum += weight * half * (r / v);
                }
            }
            from += 2.0 * half;
        }
        Ok(Some(NEAREST_M / first + sum))
    }
}

/// Puts who hears on the straight way from the sender, `r` metres from it.
fn stand(inputs: &mut [f64], at: &Range<usize>, path: &Path, r: f64) {
    let along = |d: f64| {
        if r == path.r_m || path.r_m == 0.0 {
            d
        } else {
            d / path.r_m * r
        }
    };
    let [dx, dy, dz] = path.to_m.map(along);
    let here = inputs.iter_mut().skip(at.start);
    for (place, x) in here.zip([r, dx, dy, dz]) {
        *place = x;
    }
}

/// Does the code read one of these inputs?
fn reads(code: &Code, places: &Range<usize>) -> bool {
    let one = |op: &Op| matches!(op, Op::Arg(n) if places.contains(&usize::from(*n)));
    code.ops().iter().any(one)
}

fn value(
    lib: &Library,
    code: &Code,
    inputs: &[f64],
    stack: &mut Vec<f64>,
) -> std::result::Result<f64, Stop> {
    let x = run(lib, code, &NoEnv, inputs, stack)?;
    // An input that is handed on has gone through no operation that would have looked at it.
    Arith::add(x, 0.0)
}

/// Rounded up. None: later than [`MAX_MS`].
fn whole_ms(seconds: f64) -> Option<Ms> {
    let ms = seconds * 1000.0;
    if !(ms <= MAX_MS as f64) {
        return None;
    }
    let near = math::round(ms);
    let whole = if (ms - near).abs() <= HAIR * ms {
        near
    } else {
        math::ceil(ms)
    };
    // As f64 the last instant is one ms more than it is.
    Some((whole as Ms).min(MAX_MS))
}

/// What the names in the expressions of a carrier mean. The book has checked them all, also that none has two meanings.
struct Inputs<'a> {
    book: &'a Book,
    known: BTreeMap<String, Named>,
    next: u16,
}

impl<'a> Inputs<'a> {
    fn new(book: &'a Book) -> Inputs<'a> {
        Inputs {
            book,
            known: BTreeMap::new(),
            next: 0,
        }
    }

    /// The next input. What is sent may be felt under the same name, without `feel` or handed on in it as it is: the name keeps its first place, the number is the same.
    fn input(&mut self, name: &str, dim: &Dim) -> Result<()> {
        let meaning = Named {
            ops: vec![Op::Arg(self.next)],
            ty: Ty::Num(dim.clone()),
        };
        self.known.entry(name.to_string()).or_insert(meaning);
        let next = self.next.checked_add(1);
        self.next = next.ok_or_else(|| LawsError::why("has too many names"))?;
        Ok(())
    }

    fn constant(&mut self, name: String, value: f64, dim: &Dim) {
        let meaning = Named {
            ops: vec![Op::Const(value)],
            ty: Ty::Num(dim.clone()),
        };
        self.known.entry(name).or_insert(meaning);
    }
}

impl Scope for Inputs<'_> {
    fn name(&mut self, name: &str) -> Result<Named> {
        let known = self.known.get(name).cloned();
        known.ok_or_else(|| LawsError::why(format!("\"{name}\" means nothing here")))
    }
    fn formula(&self, id: &str) -> Option<(FormulaId, &Signature)> {
        self.book.library.find(id).map(|(i, f)| (i, &f.signature))
    }
    fn units(&self) -> &Units {
        &self.book.units
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{check, Sources};
    use serde_json::{json, Value};

    /// The book with one carrier, called hum, and that carrier compiled.
    fn hum(carrier: Value) -> (Book, Wave) {
        let formula = json!([{
            "id": "t.upto", "science": "test", "title": "a number up to ten", "kind": "value", "status": "model",
            "expr": "a", "in": {"a": {"unit": "1", "desc": "made up", "max": 10}},
            "out": {"name": "y", "unit": "1"}, "valid": "in tests", "source": [{"title": "Tests", "year": 2026}],
            "examples": [{"in": {"a": 1}, "out": 1}], "used_for": "tests"
        }]);
        let book = json!({
            "world": {"fast": "340 m s^-1"},
            "words": {"ux": ["m s^-1", "speed of the air"], "dim": ["1", "a share"]},
            "carriers": {"hum": carrier}
        });
        let mut s = Sources::default();
        s.add("formulas", &formula.to_string()).unwrap();
        s.add("book", &book.to_string()).unwrap();
        let c = check(&s, true);
        let book = c
            .book
            .clone()
            .unwrap_or_else(|| panic!("{:?}", c.first_fault()));
        let wave = Wave::of(&book, &book.carriers["hum"]).unwrap().unwrap();
        (book, wave)
    }

    fn along(r_m: f64) -> Path {
        Path {
            r_m,
            to_m: [r_m, 0.0, 0.0],
            words: Vec::new(),
        }
    }

    fn windy(to_m: [f64; 3], wind: f64) -> Path {
        let [x, y, z] = to_m;
        Path {
            r_m: math::sqrt(x * x + y * y + z * z),
            to_m,
            words: vec![wind],
        }
    }

    fn delay(felt: &Felt) -> Ms {
        match felt {
            Felt::Comes { delay_ms, gaps, .. } if gaps.is_empty() => *delay_ms,
            other => panic!("{other:?}"),
        }
    }

    fn gap(felt: Felt) -> (String, String, String) {
        match felt {
            Felt::Unknown(n) => (n.at, n.sort, n.text),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_constant_speed_gives_the_exact_ms() {
        let (book, wave) = hum(json!({"sends": {"v": "1"}, "speed": "w.fast"}));
        assert!(!wave.directed && !wave.strongest && wave.reads.is_empty());
        for (r, ms) in [
            (0.0, 0),
            (17.0, 50),
            (340.0, 1000),
            (3.4, 10),
            (3.41, 11),
            (1e-6, 1),
            (340e6, 1_000_000_000),
        ] {
            assert_eq!(delay(&wave.feel(&book, &[1.0], &along(r))), ms, "{r} m");
        }
        // Whole tenths of a second, whatever f64 makes of them.
        for n in 1..=1000_i32 {
            let felt = wave.feel(&book, &[1.0], &along(34.0 * f64::from(n)));
            assert_eq!(delay(&felt), 100 * Ms::from(n));
        }
    }

    #[test]
    fn a_speed_that_falls_as_a_power_of_the_distance_gives_the_closed_integral() {
        for (speed, k, p) in [
            ("2000 m^2 s^-1/r", 2000.0, 1.0),
            ("2e6 m^3 s^-1/r^2", 2e6, 2.0),
            ("3e4 m s^-1/(r/1 m)^0.5", 3e4, 0.5),
            ("5e12 m^5 s^-1/r^4", 5e12, 4.0),
        ] {
            let (book, wave) = hum(json!({"sends": {"v": "1"}, "speed": speed}));
            for far in [0.002_f64, 1.0, 30.0, 5000.0, 1e7] {
                // On the first mm the speed is that at its end.
                let whole = (math::powf(far, p + 1.0) - math::powf(NEAREST_M, p + 1.0)) / (p + 1.0);
                let want = (whole + math::powf(NEAREST_M, p + 1.0)) / k;
                let mut inputs = vec![1.0, 0.0, 0.0, 0.0, 0.0];
                let got = wave
                    .seconds(&book.library, &mut inputs, &along(far), &mut Vec::new())
                    .unwrap()
                    .unwrap();
                let off = (got / want - 1.0).abs();
                assert!(off < 1e-9, "{speed} at {far} m: {got} s, not {want} s");
            }
        }
    }

    #[test]
    fn a_speed_that_reads_only_the_direction_is_the_same_all_the_way() {
        let (book, wave) =
            hum(json!({"sends": {"v": "1"}, "reads": {"b.ux": "m s^-1"}, "speed": "b.ux*dx/r"}));
        assert!(wave.directed);
        assert_eq!(wave.reads, ["b.ux"]);
        let ms = |to_m, wind| delay(&wave.feel(&book, &[1.0], &windy(to_m, wind)));
        assert_eq!(ms([200.0, 0.0, 0.0], 3.0), 66_667);
        assert_eq!(ms([300.0, 0.0, 0.0], 3.0), 100_000);
        assert_eq!(ms([-300.0, 0.0, 0.0], -3.0), 100_000);
        // 500 m, of which the wind goes 0.6 m for each: 500 / (3 x 0.6) s.
        assert_eq!(ms([300.0, 400.0, 0.0], 3.0), 277_778);
        // Nearer than a mm.
        assert_eq!(ms([1e-4, 0.0, 0.0], 0.01), 10);

        // Against the wind, across it, and without wind.
        for (to_m, wind) in [
            ([-200.0, 0.0, 0.0], 3.0),
            ([0.0, 200.0, 0.0], 3.0),
            ([200.0, 0.0, 0.0], 0.0),
            ([0.0; 3], 3.0),
        ] {
            let felt = wave.feel(&book, &[1.0], &windy(to_m, wind));
            assert!(!matches!(felt, Felt::Comes { .. }), "{to_m:?}: {felt:?}");
        }
        let against = wave.feel(&book, &[1.0], &windy([-200.0, 0.0, 0.0], 3.0));
        assert_eq!(against, Felt::Never);
    }

    #[test]
    fn past_its_reach_or_after_the_last_instant_it_never_comes() {
        let (book, wave) = hum(json!({"sends": {"v": "1"}, "speed": "10 m s^-1-0.1 s^-1*r"}));
        // Before that it gets ever slower: t = 10 s x ln(1 / (1 - r / 100 m)).
        for far in [50.0, 99.0, 99.99] {
            let want = -10_000.0 * math::ln(1.0 - far / 100.0);
            let got = delay(&wave.feel(&book, &[1.0], &along(far)));
            assert_eq!(got, math::ceil(want) as Ms, "{far} m");
        }
        assert_eq!(wave.feel(&book, &[1.0], &along(100.0)), Felt::Never);
        assert_eq!(wave.feel(&book, &[1.0], &along(1e4)), Felt::Never);

        let (book, wave) = hum(json!({"sends": {"v": "m s^-1"}, "speed": "v"}));
        for v in [0.0, -1.0, 1e-20, 1e-300] {
            let felt = wave.feel(&book, &[v], &along(1000.0));
            assert_eq!(felt, Felt::Never, "{v} m/s");
        }
        assert_eq!(whole_ms(f64::INFINITY), None);
        assert_eq!(whole_ms(f64::NAN), None);
        assert_eq!(whole_ms(MAX_MS as f64 / 1000.0), Some(MAX_MS));
    }

    #[test]
    fn what_is_sent_outside_its_range_is_a_gap_and_nothing_sent_is_none() {
        let (book, wave) = hum(json!({"sends": {"E": "J", "eta": "1"}, "speed": "w.fast",
            "within": {"E": [1, 1.6e18], "eta": [0.5, 1]}, "feel": {"near": "E/r^2"}}));
        let at = || "carrier hum".to_string();
        assert_eq!(
            gap(wave.feel(&book, &[1e30, 0.0], &along(3.0))),
            (
                at(),
                "range E".into(),
                "hum: E = 1e+30 is outside 1..1.6e+18".into()
            )
        );
        assert_eq!(
            gap(wave.feel(&book, &[5.0, -2.0], &along(3.0))),
            (
                at(),
                "range eta".into(),
                "hum: eta = -2 is outside 0.5..1".into()
            )
        );
        // Both ends belong to the range, and 0 is silence.
        for sent in [[1.0, 0.5], [1.6e18, 1.0], [0.0, 0.0]] {
            let felt = wave.feel(&book, &sent, &along(3.0));
            assert!(matches!(felt, Felt::Comes { .. }), "{sent:?}: {felt:?}");
        }
        let (_, sort, _) = gap(wave.feel(&book, &[1.0], &along(3.0)));
        assert_eq!(sort, "inputs");
        let (_, sort, _) = gap(wave.feel(&book, &[1.0, 1.0], &along(f64::INFINITY)));
        assert_eq!(sort, "distance");
    }

    #[test]
    fn below_its_least_it_is_faint() {
        let (book, wave) = hum(
            json!({"sends": {"P": "W"}, "speed": "w.fast", "joins": "max",
            "feel": {"near": "P/r^2", "twice": "near*2"}, "least": {"near": 0.5}}),
        );
        assert!(wave.strongest);
        for (r, want) in [(1.0, [2.0, 4.0]), (2.0, [0.5, 1.0]), (4.0, [0.125, 0.25])] {
            let felt = wave.feel(&book, &[2.0], &along(r));
            let Felt::Comes { values, faint, .. } = felt else {
                panic!("{felt:?}")
            };
            assert_eq!(values, want);
            assert_eq!(faint, r > 2.0, "{r} m");
        }
        // Who stands nearer than a mm feels what is felt there.
        let near = wave.feel(&book, &[2.0], &along(0.0));
        let edge = wave.feel(&book, &[2.0], &along(NEAREST_M));
        let values = |f: Felt| match f {
            Felt::Comes { values, .. } => values,
            other => panic!("{other:?}"),
        };
        assert_eq!(values(near), values(edge));
    }

    #[test]
    fn what_cannot_be_worked_out_is_nothing_and_says_why() {
        let (book, wave) = hum(json!({"sends": {"v": "1"}, "speed": "w.fast",
            "feel": {"high": "t.upto(a=v)", "odd": "1/(v-20)", "same": "v"}}));
        let feel = |v| match wave.feel(&book, &[v], &along(3.4)) {
            Felt::Comes {
                delay_ms: 10,
                values,
                faint: false,
                gaps,
            } => (values, gaps),
            other => panic!("{other:?}"),
        };
        assert_eq!(feel(10.0).0, [10.0, -0.1, 10.0]);
        assert!(feel(10.0).1.is_empty());
        let (values, gaps) = feel(20.0);
        assert_eq!(values, [0.0, 0.0, 20.0]);
        let gaps: Vec<[&str; 3]> = gaps
            .iter()
            .map(|n| [n.at.as_str(), n.sort.as_str(), n.text.as_str()])
            .collect();
        assert_eq!(
            gaps,
            [
                [
                    "carrier hum",
                    "range t.upto.a",
                    "t.upto: a = 20 is outside -inf..10"
                ],
                [
                    "carrier hum",
                    "math odd",
                    "odd: cannot be computed: a division by zero"
                ],
            ]
        );
    }

    #[test]
    fn a_speed_without_a_value_is_a_gap() {
        let (book, wave) = hum(json!({"sends": {"v": "1"}, "speed": "w.fast*t.upto(a=r/1 m)"}));
        assert!(matches!(
            wave.feel(&book, &[1.0], &along(9.0)),
            Felt::Comes { .. }
        ));
        let (_, sort, text) = gap(wave.feel(&book, &[1.0], &along(11.0)));
        assert_eq!(sort, "range t.upto.a");
        assert_eq!(text, "t.upto: a = 11 is outside -inf..10");
        let (book, wave) = hum(json!({"sends": {"v": "1"}, "speed": "w.fast/v"}));
        let (_, sort, text) = gap(wave.feel(&book, &[0.0], &along(1.0)));
        assert_eq!(sort, "math speed");
        assert_eq!(text, "speed: cannot be computed: a division by zero");
    }

    #[test]
    fn without_feel_what_is_sent_is_felt() {
        let (book, wave) = hum(json!({"sends": {"b1": "kg", "a1": "J"}, "speed": "w.fast"}));
        let sends: Vec<&str> = wave.sends.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(sends, ["a1", "b1"]);
        let felt = wave.feel(&book, &[3.0, 4.0], &along(3.4));
        assert_eq!(
            felt,
            Felt::Comes {
                delay_ms: 10,
                values: vec![3.0, 4.0],
                faint: false,
                gaps: Vec::new()
            }
        );
    }

    #[test]
    fn a_carrier_without_a_speed_is_no_wave() {
        let (mut book, _) = hum(json!({"sends": {"v": "1"}, "speed": "w.fast"}));
        assert_eq!(Wave::all(&book).unwrap().len(), 1);
        let c = book.carriers.get_mut("hum").unwrap();
        c.speed = None;
        assert_eq!(Wave::of(&book, &book.carriers["hum"]), Ok(None));
        assert!(Wave::all(&book).unwrap().is_empty());
    }

    #[test]
    fn every_call_gives_the_same_bits() {
        let (book, wave) = hum(json!({"sends": {"v": "1"}, "num": {"k": "7 m^3/2 s^-1"},
            "reads": {"a.dim": "1"}, "speed": "k/r^0.5*exp(-a.dim*dx/r)",
            "feel": {"near": "v*exp(-r/300 m)*a.dim"}}));
        let path = Path {
            r_m: 123.4,
            to_m: [100.0, 60.0, 39.0],
            words: vec![0.3],
        };
        let first = wave.feel(&book, &[2.0], &path);
        assert!(matches!(first, Felt::Comes { .. }), "{first:?}");
        for _ in 0..3 {
            let again = Wave::of(&book, &book.carriers["hum"]).unwrap().unwrap();
            assert_eq!(again, wave);
            assert_eq!(again.feel(&book, &[2.0], &path), first);
        }
    }
}
