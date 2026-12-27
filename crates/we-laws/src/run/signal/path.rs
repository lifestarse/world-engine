//! From a sender to a hearer.
use super::super::place::Places;
use super::super::store::{SlotId, Stores};
use super::super::world::GapNote;
use super::Wave;
use crate::book::scope::AXES;
use std::collections::BTreeMap;
use we_core::math;

/// A distance less than this counts as this when it is asked how much it has changed, m.
pub(in crate::run) const NEAR_M: f64 = 0.1;

/// Where a hearer stands, seen from a sender, and what the carrier reads there.
#[derive(Clone, Debug, PartialEq)]
pub struct Path {
    /// The distance, m.
    pub r_m: f64,
    /// From the sender to the hearer along x, y and z, m.
    pub to_m: [f64; 3],
    /// The words of [`Wave::reads`], in that order.
    pub words: Vec<f64>,
}

impl Path {
    /// The path between two nodes, from the stores as they are, but where `then` has a value of a store, from that (`dist`, `extra`: lines 1684-1696 and 1737-1738 of kernel.py).
    ///
    /// * x, y and z of each node are a state or a number of it. If one is lacking there is no path: the gap `no place <node>`,
    ///   `<node> has no <words>, so nothing can come from it or to it`. (The prototype says nothing.)
    /// * Two so far apart that f64 cannot hold the distance: no path, and the gap `distance <from> <to>`.
    /// * A word `a.` is that of the sender, `b.` that of the hearer: a state, a store or a number. A word `m.` is that of the first outside node
    ///   that a link joins to the hearer, else to the sender: links by name, ends in the order a, b, c.
    /// * A word that is not there: no path, and the gap `no word <node> <word>` (the word without its letter), `reads <word>, which <node> has not`; for
    ///   `m.` without such a node `no word <from> <to> <word>`, `reads <word>, but neither <from> nor <to> has a link to something outside`. (The
    ///   prototype takes 0 and says nothing.)
    ///
    /// All gaps stand at `carrier <id>`. All that is lacking is told at once, and the sort names it, because the world keeps one gap for each
    /// place and sort: otherwise the first who lacks something would hide all others.
    pub fn between(
        places: &Places,
        stores: &Stores,
        then: &BTreeMap<SlotId, f64>,
        wave: &Wave,
        from: &str,
        to: &str,
    ) -> Result<Path, Vec<GapNote>> {
        let gap = |sort: String, text: String| GapNote {
            at: format!("carrier {}", wave.carrier),
            sort,
            text,
        };
        // A state, a store or a number of a node.
        let given = |node: &str, word: &str| -> Option<f64> {
            let node = places.nodes.get(node)?;
            match node.state.get(word).or_else(|| node.energy.get(word)) {
                Some(slot) => {
                    let value = then.get(slot).copied();
                    Some(value.unwrap_or_else(|| stores.value(*slot)))
                }
                None => node.par.get(word).copied(),
            }
        };
        let spot = |node: &str| {
            let found = AXES.map(|axis| given(node, axis));
            if let [Some(x), Some(y), Some(z)] = found {
                return Ok([x, y, z]);
            }
            let all = AXES.into_iter().zip(found);
            let lacks: Vec<&str> = all.filter(|(_, x)| x.is_none()).map(|(n, _)| n).collect();
            let lacks = lacks.join(", ");
            let text = format!("{node} has no {lacks}, so nothing can come from it or to it");
            Err(gap(format!("no place {node}"), text))
        };
        let mut lacking = Vec::new();
        let [a, b] = [from, to].map(|node| spot(node).map_err(|gap| lacking.push(gap)).ok());
        let to_m = a
            .zip(b)
            .map(|([ax, ay, az], [bx, by, bz])| [bx - ax, by - ay, bz - az]);
        if to_m.is_some_and(|to_m| !length(to_m).is_finite()) {
            let text = format!("the distance from {from} to {to} is no finite number");
            lacking.push(gap(format!("distance {from} {to}"), text));
        }

        let mut words = Vec::new();
        for name in &wave.reads {
            let (node, word) = read_at(places, name, from, to);
            let Some(node) = node else {
                let text = format!(
                    "reads {name}, but neither {from} nor {to} has a link to something outside"
                );
                lacking.push(gap(format!("no word {from} {to} {name}"), text));
                continue;
            };
            match given(node, word) {
                Some(x) => words.push(x),
                None => {
                    let text = format!("reads {name}, which {node} has not");
                    lacking.push(gap(format!("no word {node} {word}"), text));
                }
            }
        }
        match to_m {
            Some(to_m) if lacking.is_empty() => Ok(Path {
                r_m: length(to_m),
                to_m,
                words,
            }),
            _ => Err(lacking),
        }
    }

    /// Has so much changed since `old` that a lasting signal must be told anew (line 1464 of kernel.py)? With s the `step` of the carrier: the distance
    /// or the direction by more than s x max(old distance, 0.1 m), or a word by more than s of the larger of its two values.
    pub fn is_other_than(&self, old: &Path, step: f64) -> bool {
        let much = step * old.r_m.max(NEAR_M);
        let [x, y, z] = self.to_m;
        let [ox, oy, oz] = old.to_m;
        let turned = length([x - ox, y - oy, z - oz]);
        let differs =
            |(new, old): (&f64, &f64)| (new - old).abs() > step * new.abs().max(old.abs());
        (self.r_m - old.r_m).abs() > much
            || turned > much
            || self.words.len() != old.words.len()
            || self.words.iter().zip(&old.words).any(differs)
    }
}

/// Worked out as `l.far`, so that a law and a carrier find the same bits.
pub(in crate::run) fn length([x, y, z]: [f64; 3]) -> f64 {
    math::sqrt(x * x + y * y + z * z)
}

/// The node at which a carrier reads this word of [`Wave::reads`] between two nodes, and the word without its letter. None: neither end has a link to
/// something outside. [`super::super::bind::ways::Ways::outside`] asks here too, so that whoever goes by it knows when a path becomes another one.
pub(in crate::run) fn read_at<'a>(
    places: &'a Places,
    name: &'a str,
    from: &'a str,
    to: &'a str,
) -> (Option<&'a str>, &'a str) {
    let (letter, word) = name.split_once('.').unwrap_or(("", name));
    let node = match letter {
        "a" => Some(from),
        "b" => Some(to),
        _ => outside(places, to).or_else(|| outside(places, from)),
    };
    (node, word)
}

/// The first outside node that a link joins to this one.
fn outside<'a>(places: &'a Places, node: &'a str) -> Option<&'a str> {
    let ends = places
        .links_of(node)
        .flat_map(|l| ["a", "b", "c"].map(|letter| l.end(letter)));
    ends.flatten()
        .find(|end| places.nodes.get(*end).is_some_and(|n| n.outside))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::Book;
    use crate::{check, Sources};
    use serde_json::{json, Value};

    /// A book whose carrier hum reads these words, and what the things put into a world.
    fn placed(reads: Value, things: &Value) -> (Wave, Places, Stores) {
        let book = json!({
            "world": {"T_air": "300 K"},
            "words": {"x": ["m", "east"], "y": ["m", "to the side"], "z": ["m", "up"], "ux": ["m s^-1", "speed of the air"],
                      "held": ["J", "what is stored"]},
            "carriers": {"hum": {"sends": {"v": "1"}, "reads": reads, "speed": "1 m s^-1"}}
        });
        let mut s = Sources::default();
        s.add("book", &book.to_string()).unwrap();
        s.add("things", &things.to_string()).unwrap();
        let c = check(&s, false);
        assert!(c.ok(), "{:?}", c.first_fault());
        let book: Book = c.book.unwrap();
        let (mut places, mut stores) = (Places::default(), Stores::default());
        for (id, thing) in &c.things {
            places.add(&book, &mut stores, id, thing, 0).unwrap();
        }
        let wave = Wave::of(&book, &book.carriers["hum"]).unwrap().unwrap();
        (wave, places, stores)
    }

    /// Sort and text of each gap; all stand at the carrier.
    fn lacks(e: Result<Path, Vec<GapNote>>) -> Vec<[String; 2]> {
        let told = e.unwrap_err().into_iter();
        told.map(|n| {
            assert_eq!(n.at, "carrier hum");
            [n.sort, n.text]
        })
        .collect()
    }

    #[test]
    fn a_path_goes_from_the_sender_to_the_hearer() {
        let things = json!({"t": {"nodes": {
            "p": {"par": {"x": "1 m", "y": "2 m", "z": "0 m", "ux": "5 m s^-1"}},
            "q": {"state": {"x": "4 m"}, "par": {"y": "-2 m", "z": "0 m", "ux": "7 m s^-1"}, "energy": {"held": "3 J"}}
        }}});
        let reads = json!({"b.held": "J", "a.ux": "m s^-1", "b.ux": "m s^-1"});
        let (wave, places, stores) = placed(reads, &things);
        assert_eq!(wave.reads, ["a.ux", "b.held", "b.ux"]);
        let path = Path::between(&places, &stores, &BTreeMap::new(), &wave, "t.p", "t.q").unwrap();
        assert_eq!((path.r_m, path.to_m), (5.0, [3.0, -4.0, 0.0]));
        assert_eq!(path.words, [5.0, 3.0, 7.0]);
        // What was worked out for another instant goes before what is in the stores.
        let [x, held] = ["t.q.x", "t.q.E.held"].map(|name| stores.find(name).unwrap());
        let then = BTreeMap::from([(x, 1.0), (held, 9.0)]);
        let path = Path::between(&places, &stores, &then, &wave, "t.p", "t.q").unwrap();
        assert_eq!(
            (path.to_m, path.words),
            ([0.0, -4.0, 0.0], vec![5.0, 9.0, 7.0])
        );
        // The other way p would have to hold a store, which it has not.
        assert_eq!(
            lacks(Path::between(
                &places,
                &stores,
                &BTreeMap::new(),
                &wave,
                "t.q",
                "t.p"
            )),
            [["no word t.p held", "reads b.held, which t.p has not"]]
        );
    }

    #[test]
    fn without_a_place_there_is_no_path() {
        let things = json!({"t": {"nodes": {
            "p": {"par": {"x": "1 m", "y": "2 m", "z": "0 m"}},
            "q": {"par": {"y": "2 m"}}
        }}});
        let (wave, places, stores) = placed(json!({}), &things);
        for (from, to) in [("t.p", "t.q"), ("t.q", "t.p")] {
            let want = "t.q has no x, z, so nothing can come from it or to it";
            let got = lacks(Path::between(
                &places,
                &stores,
                &BTreeMap::new(),
                &wave,
                from,
                to,
            ));
            assert_eq!(got, [["no place t.q", want]]);
        }
    }

    #[test]
    fn all_that_is_lacking_is_told_and_each_by_its_own_name() {
        let things = json!({"t": {"nodes": {
            "p": {"par": {"x": "1 m", "y": "2 m", "z": "0 m"}},
            "q": {}, "r": {}
        }}});
        let reads = json!({"a.ux": "m s^-1", "b.held": "J", "b.ux": "m s^-1", "m.ux": "m s^-1"});
        let (wave, places, stores) = placed(reads, &things);
        let sorts = |from, to| -> Vec<String> {
            let told = lacks(Path::between(
                &places,
                &stores,
                &BTreeMap::new(),
                &wave,
                from,
                to,
            ));
            told.into_iter().map(|[sort, _]| sort).collect()
        };
        assert_eq!(
            sorts("t.p", "t.q"),
            [
                "no place t.q",
                "no word t.p ux",
                "no word t.q held",
                "no word t.q ux",
                "no word t.p t.q m.ux"
            ]
        );
        // Of another hearer with the same faults only what the sender lacks is the same gap.
        let (q, r) = (sorts("t.p", "t.q"), sorts("t.p", "t.r"));
        let both: Vec<&String> = q.iter().filter(|sort| r.contains(sort)).collect();
        assert_eq!(both, ["no word t.p ux"]);
        // Neither end hides the other.
        assert_eq!(sorts("t.q", "t.r")[..2], ["no place t.q", "no place t.r"]);
    }

    #[test]
    fn a_distance_that_no_number_can_hold_is_no_path() {
        let things = json!({"t": {"nodes": {
            "p": {"par": {"x": "0 m", "y": "0 m", "z": "0 m"}},
            "q": {"par": {"x": "1e200 m", "y": "0 m", "z": "0 m"}}
        }}});
        let (wave, places, stores) = placed(json!({}), &things);
        assert_eq!(
            lacks(Path::between(
                &places,
                &stores,
                &BTreeMap::new(),
                &wave,
                "t.p",
                "t.q"
            )),
            [[
                "distance t.p t.q",
                "the distance from t.p to t.q is no finite number"
            ]]
        );
    }

    #[test]
    fn a_word_of_the_outside_is_that_of_the_first_link_of_the_hearer_else_of_the_sender() {
        let spot = json!({"x": "0 m", "y": "0 m", "z": "0 m"});
        let air = |ux: &str| json!({"outside": true, "par": {"ux": ux}});
        let things = json!({"t": {
            "nodes": {
                "p": {"par": spot}, "q": {"par": spot}, "alone": {"par": spot}, "still": {"par": spot},
                "o1": air("1 m s^-1"), "o2": air("2 m s^-1"), "o3": air("3 m s^-1"), "o4": {"outside": true}
            },
            "links": [
                {"a": "p", "b": "o1"}, {"a": "p", "b": "q"}, {"a": "o2", "b": "q", "c": "o3"}, {"a": "q", "b": "o3"},
                {"a": "still", "b": "o4"}
            ]
        }});
        let (wave, places, stores) = placed(json!({"m.ux": "m s^-1"}), &things);
        let between = |from, to| Path::between(&places, &stores, &BTreeMap::new(), &wave, from, to);
        let ux = |from, to| between(from, to).map(|p| p.words);
        assert_eq!(ux("t.p", "t.q"), Ok(vec![2.0]));
        assert_eq!(ux("t.q", "t.p"), Ok(vec![1.0]));
        assert_eq!(ux("t.q", "t.alone"), Ok(vec![2.0]));
        assert_eq!(
            lacks(between("t.p", "t.still")),
            [["no word t.o4 ux", "reads m.ux, which t.o4 has not"]]
        );
        assert_eq!(
            lacks(between("t.alone", "t.alone")),
            [[
                "no word t.alone t.alone m.ux",
                "reads m.ux, but neither t.alone nor t.alone has a link to something outside"
            ]]
        );
    }

    #[test]
    fn a_path_is_another_one_only_beyond_each_limit() {
        let path = |x: f64, y: f64, word: f64| Path {
            r_m: length([x, y, 0.0]),
            to_m: [x, y, 0.0],
            words: vec![word],
        };
        let old = path(100.0, 0.0, 8.0);
        let other = |new: Path| new.is_other_than(&old, 0.125);
        assert!(!other(old.clone()));
        // The distance: 12.5 m to either side.
        assert!(!other(path(112.5, 0.0, 8.0)) && other(path(112.6, 0.0, 8.0)));
        assert!(!other(path(87.5, 0.0, 8.0)) && other(path(87.4, 0.0, 8.0)));
        // The direction alone, at the same distance.
        let turned = |a: f64| path(100.0 * math::cos(a), 100.0 * math::sin(a), 8.0);
        assert!(!other(turned(0.12)) && other(turned(0.13)));
        // The word: an eighth of the larger of the two.
        assert!(!other(path(100.0, 0.0, 7.0)) && other(path(100.0, 0.0, 6.9)));
        assert!(!other(path(100.0, 0.0, 9.1)) && other(path(100.0, 0.0, 9.2)));
        let still = path(100.0, 0.0, 0.0);
        assert!(!still.is_other_than(&still, 0.125) && old.is_other_than(&still, 0.125));
        // Nearer than 0.1 m it is counted against 0.1 m.
        let near = path(0.0, 0.0, 8.0);
        assert!(!path(0.0124, 0.0, 8.0).is_other_than(&near, 0.125));
        assert!(path(0.0126, 0.0, 8.0).is_other_than(&near, 0.125));
    }
}
