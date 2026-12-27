//! What is felt at a distance from everybody who sends (`seen`, lines 1911-1916 of kernel.py).
use super::super::world::{GapNote, World};
use super::super::Ms;
use super::{Air, Felt, Path, Wave};
use crate::book::Carrier;
use crate::error::{LawsError, Result};
use crate::quantity::Quantity;
use crate::text::g;
use crate::unit::Dim;

/// One signal, as it is at a distance from its sender.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub carrier: String,
    pub from: String,
    /// The law that sends it.
    pub law: String,
    /// The instant of a pulse; None: it lasts.
    pub sent_at_ms: Option<Ms>,
    /// By name, in the unit of the carrier.
    pub sent: Vec<(String, Quantity)>,
    /// How long it is on its way. None: it never comes there, or `gaps` says why that cannot be told.
    pub delay_ms: Option<Ms>,
    /// Empty if it does not come. What is `faint` is told all the same.
    pub felt: Vec<(String, Quantity)>,
    /// Below the `least` of the carrier: no hearer would feel it.
    pub faint: bool,
    /// What cannot be told, as texts.
    pub gaps: Vec<String>,
}

impl World {
    /// What everybody who sends now, and the last pulse of every law at every place, is `r_m` metres away, in the order of the emitters. Asked of a world at
    /// rest at now ([`World::look`]).
    ///
    /// There is no hearer, so a carrier that reads a direction or a word `b.` cannot be told: `hangs on the direction` or `hangs on <words>`, `; put a
    /// node there that hears it`. (The prototype takes 0 for them and says nothing.) A word `a.` is that of the sender. A word `m.` is that of the first
    /// outside node that a link joins to the sender, as for a hearer who has no such link; if there is none, it is told as a word `b.`. Refused: a distance that is not above 0 and finite.
    pub fn seen(&self, r_m: f64) -> Result<Vec<Seen>> {
        if !(r_m > 0.0 && r_m.is_finite()) {
            let why = format!("a distance must be above 0 m, not {}", g(r_m, 6));
            return Err(LawsError::why(why));
        }
        let mut out = Vec::new();
        for (emitter, air) in &self.signals.air {
            if air.pulse_ms.is_none() && air.sent.iter().all(|x| *x == 0.0) {
                continue;
            }
            let wave = self.binding.waves.get(&air.carrier);
            let carrier = self.book.carriers.get(&air.carrier);
            let (Some(wave), Some(carrier)) = (wave, carrier) else {
                let why = format!("sends {}, which is no carrier with a speed", air.carrier);
                return Err(LawsError::why(why).at(emitter));
            };
            out.push(self.seen_of(emitter, air, wave, carrier, r_m));
        }
        Ok(out)
    }

    fn seen_of(&self, emitter: &str, air: &Air, wave: &Wave, carrier: &Carrier, r_m: f64) -> Seen {
        let sent = carrier.sends.iter().zip(&air.sent);
        // An emitter is `<law>@<place>!<number>`, and no name of a place has an @.
        let law = emitter.rsplit_once('@').map_or(emitter, |(law, _)| law);
        let mut seen = Seen {
            carrier: air.carrier.clone(),
            from: air.from.clone(),
            law: law.to_string(),
            sent_at_ms: air.pulse_ms,
            sent: sent
                .map(|((name, dim), x)| (name.clone(), quantity(*x, dim)))
                .collect(),
            delay_ms: None,
            felt: Vec::new(),
            faint: false,
            gaps: Vec::new(),
        };
        if let Some(gap) = hangs(wave, self.is_by_the_outside(&air.from)) {
            seen.gaps.push(gap);
            return seen;
        }
        let words = match self.words_of_sender(wave, &air.from) {
            Ok(words) => words,
            Err(lacking) => {
                seen.gaps.extend(lacking.into_iter().map(|n| n.text));
                return seen;
            }
        };
        let path = Path {
            r_m,
            to_m: [0.0; 3],
            words,
        };
        match wave.feel(&self.book, &air.sent, &path) {
            Felt::Comes {
                delay_ms,
                values,
                faint,
                gaps,
            } => {
                let felt = carrier.feel.iter().zip(values);
                seen.felt = felt
                    .map(|((name, _, dim), x)| (name.clone(), quantity(x, dim)))
                    .collect();
                seen.delay_ms = Some(delay_ms);
                seen.faint = faint;
                seen.gaps.extend(gaps.into_iter().map(|n| n.text));
            }
            Felt::Never => {}
            Felt::Unknown(gap) => seen.gaps.push(gap.text),
        }
        seen
    }

    /// Does a link join the node to something outside?
    fn is_by_the_outside(&self, node: &str) -> bool {
        let outside = |end: &str| self.places.nodes.get(end).is_some_and(|n| n.outside);
        let mut links = self.places.links_of(node);
        links.any(|l| {
            ["a", "b", "c"]
                .iter()
                .any(|e| l.end(e).is_some_and(outside))
        })
    }

    /// What a carrier without a word `b.` reads, as on the way from the sender to himself.
    fn words_of_sender(
        &self,
        wave: &Wave,
        from: &str,
    ) -> std::result::Result<Vec<f64>, Vec<GapNote>> {
        if wave.reads.is_empty() {
            return Ok(Vec::new());
        }
        Path::between(&self.places, &self.stores, wave, from, from).map(|path| path.words)
    }
}

fn quantity(value: f64, dim: &Dim) -> Quantity {
    Quantity {
        value,
        dim: dim.clone(),
    }
}

/// What a carrier must know of who hears it. `outside`: the sender is linked to something outside, so the words `m.` are known.
fn hangs(wave: &Wave, outside: bool) -> Option<String> {
    let direction = wave.directed.then_some("the direction");
    let words = wave.reads.iter().map(String::as_str);
    let unknown = words.filter(|w| !w.starts_with("a.") && !(outside && w.starts_with("m.")));
    let all: Vec<&str> = direction.into_iter().chain(unknown).collect();
    if all.is_empty() {
        return None;
    }
    let all = all.join(", ");
    Some(format!("hangs on {all}; put a node there that hears it"))
}

#[cfg(test)]
mod tests {
    use super::super::super::bind::Binding;
    use super::*;
    use crate::{check, Sources};
    use serde_json::json;
    use std::sync::Arc;

    /// An empty world in which this is in the air: emitter, carrier, values, instant of a pulse.
    fn world(air: &[(&str, &str, &[f64], Option<Ms>)]) -> World {
        let book = json!({
            "words": {"ux": ["m s^-1", "speed of the air"]},
            "carriers": {
                "hum": {"sends": {"P": "W"}, "num": {"v": "10 m s^-1"}, "speed": "v", "within": {"P": [1, 1000]},
                        "feel": {"near": "P/r^2", "odd": "1 W/(P-7 W)"}, "least": {"near": 0.5}},
                "drift": {"sends": {"s": "1"}, "reads": {"b.ux": "m s^-1"}, "speed": "b.ux*dx/r"},
                "word": {"sends": {"s": "1"}, "reads": {"b.ux": "m s^-1", "a.ux": "m s^-1"}, "speed": "b.ux+a.ux"},
                "short": {"sends": {"s": "1"}, "speed": "1 m s^-1-0.1 s^-1*r"}
            }
        });
        let mut s = Sources::default();
        s.add("book", &book.to_string()).unwrap();
        let c = check(&s, false);
        assert!(c.book.is_some(), "{:?}", c.first_fault());
        let book = Arc::new(c.book.unwrap());
        let mut w = World::new(Arc::clone(&book), 0.1).unwrap();
        w.binding = Arc::new(Binding {
            waves: Wave::all(&book).unwrap(),
            ..Binding::default()
        });
        for (emitter, carrier, sent, pulse_ms) in air {
            let one = Air {
                carrier: (*carrier).to_string(),
                from: "t.p".to_string(),
                sent: sent.to_vec(),
                pulse_ms: *pulse_ms,
                peak: vec![0.0; sent.len()],
            };
            w.signals.air.insert((*emitter).to_string(), one);
        }
        w
    }

    fn values(all: &[(String, Quantity)]) -> Vec<(&str, f64)> {
        all.iter().map(|(n, q)| (n.as_str(), q.value)).collect()
    }

    #[test]
    fn everything_in_the_air_is_told_in_the_order_of_the_emitters() {
        let w = world(&[
            ("t.two@t.p!0", "hum", &[80.0], Some(500)),
            ("t.one@t.p!1", "hum", &[4.0], None),
            // Silence that lasts is nothing.
            ("t.one@t.p!0", "hum", &[0.0], None),
        ]);
        let seen = w.seen(4.0).unwrap();
        let [one, two] = seen.as_slice() else {
            panic!("{seen:?}")
        };
        assert_eq!((one.law.as_str(), two.law.as_str()), ("t.one", "t.two"));
        assert_eq!((one.carrier.as_str(), one.from.as_str()), ("hum", "t.p"));
        assert_eq!((one.sent_at_ms, two.sent_at_ms), (None, Some(500)));
        assert_eq!((one.delay_ms, two.delay_ms), (Some(400), Some(400)));
        assert_eq!(values(&one.sent), [("P", 4.0)]);
        assert_eq!(values(&two.felt), [("near", 5.0), ("odd", 1.0 / 73.0)]);
        let units = &w.book.units;
        assert_eq!(two.sent[0].1.dim, units.parse("W").unwrap());
        assert_eq!(two.felt[0].1.dim, units.parse("W m^-2").unwrap());
        // What is too weak to be felt is told all the same.
        assert_eq!(values(&one.felt)[0], ("near", 0.25));
        assert!(one.faint && !two.faint);
        assert!(one.gaps.is_empty() && two.gaps.is_empty());
    }

    #[test]
    fn what_cannot_be_told_says_why() {
        let w = world(&[
            ("a1@t.p!0", "hum", &[1e4], None),
            ("a2@t.p!0", "hum", &[7.0], None),
            ("a3@t.p!0", "drift", &[1.0], None),
            ("a4@t.p!0", "word", &[1.0], None),
            ("a5@t.p!0", "short", &[1.0], None),
        ]);
        let seen = w.seen(20.0).unwrap();
        let gaps: Vec<Vec<&str>> = seen
            .iter()
            .map(|s| s.gaps.iter().map(String::as_str).collect())
            .collect();
        assert_eq!(
            gaps,
            [
                vec!["hum: P = 1e+04 is outside 1..1000"],
                vec!["odd: cannot be computed: a division by zero"],
                vec!["hangs on the direction, b.ux; put a node there that hears it"],
                vec!["hangs on b.ux; put a node there that hears it"],
                vec![],
            ]
        );
        let delays: Vec<Option<Ms>> = seen.iter().map(|s| s.delay_ms).collect();
        assert_eq!(delays, [None, Some(2000), None, None, None]);
        assert!(seen
            .iter()
            .all(|s| s.felt.is_empty() == s.delay_ms.is_none()));
        assert_eq!(values(&seen[1].felt)[1], ("odd", 0.0));
    }

    #[test]
    fn the_words_of_the_sender_and_of_the_air_around_him_are_known() {
        let seen = |air: serde_json::Value, links: serde_json::Value| {
            let book = json!({
                "world": {"T_air": "300 K"},
                "words": {
                    "x": ["m", "east"], "y": ["m", "to the side"], "z": ["m", "up"],
                    "ux": ["m s^-1", "how fast it goes"], "loud": ["1", "how loud it is"]
                },
                "carriers": {"hum": {
                    "sends": {"v": "1"}, "reads": {"a.ux": "m s^-1", "m.ux": "m s^-1"},
                    "speed": "a.ux+m.ux", "feel": {"near": "v*m.ux/a.ux"}
                }},
                "laws": [{"id": "sounds", "on": ["a"], "do": [{"send": "hum", "with": {"v": "a.loud"}}]}]
            });
            let p =
                json!({"par": {"x": "0 m", "y": "0 m", "z": "0 m", "loud": "4", "ux": "2 m s^-1"}});
            let thing = json!({"nodes": {"p": p, "air": air}, "links": links});
            let mut s = Sources::default();
            s.add("book", &book.to_string()).unwrap();
            s.add("things", &json!({ "t": thing }).to_string()).unwrap();
            let c = check(&s, false);
            assert!(c.ok(), "{:?}", c.first_fault());
            let mut w = World::new(Arc::new(c.book.unwrap()), World::TOLERANCE).unwrap();
            w.place("t", &c.things["t"]).unwrap();
            let mut seen = w.look(1000).unwrap().seen(20.0).unwrap();
            assert_eq!(seen.len(), 1);
            seen.remove(0)
        };
        let windy = json!({"outside": true, "par": {"ux": "3 m s^-1"}});
        let linked = json!([{"a": "p", "b": "air"}]);

        let there = seen(windy.clone(), linked.clone());
        assert_eq!(there.gaps, Vec::<String>::new());
        assert_eq!(there.delay_ms, Some(4000));
        assert_eq!(values(&there.felt), [("near", 6.0)]);

        let alone = seen(windy, json!([]));
        assert_eq!(
            alone.gaps,
            ["hangs on m.ux; put a node there that hears it"]
        );
        let still = seen(json!({"outside": true}), linked);
        assert_eq!(still.gaps, ["reads m.ux, which t.air has not"]);
        assert!(alone.felt.is_empty() && still.felt.is_empty());
    }

    #[test]
    fn a_distance_must_be_above_zero_and_finite() {
        let w = world(&[]);
        assert_eq!(w.seen(1.0), Ok(Vec::new()));
        for r in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            let e = w.seen(r).unwrap_err().to_string();
            assert!(e.starts_with("a distance must be above 0 m"), "{e}");
        }
    }

    #[test]
    fn a_carrier_that_is_not_there_is_an_error() {
        let e = world(&[("a1@t.p!0", "gone", &[1.0], None)])
            .seen(1.0)
            .unwrap_err();
        assert_eq!(
            e.to_string(),
            "a1@t.p!0: sends gone, which is no carrier with a speed"
        );
    }
}
