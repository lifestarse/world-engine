use super::super::bind::Send;
use super::*;
use crate::{check, Sources};
use std::sync::Arc;

const ONE: &str = "l1@x.n!0";
const GONE: &str = "l2@x.n!0";
const BELL: &str = "l1@x.n!1";

fn book(change: &dyn Fn(&mut Value)) -> (Arc<Book>, crate::thing::Thing) {
    let mut book = json!({
        "words": {"tick": ["1", "how often"], "tilt": ["1", "how it stands"]},
        "carriers": {
            "puff": {"sends": {"vim": "J"}, "num": {"v0": "10 m s^-1"}, "speed": "v0",
                     "feel": {"lean": "zest*b.tilt", "zest": "vim/r^2"}, "reads": {"b.tilt": "1"}},
            "hum": {"sends": {"tone": "s^-1"}, "num": {"v0": "10 m s^-1"}, "speed": "v0"}
        },
        "laws": [{"id": "l1", "on": ["a"], "every": "60 s", "do": [{"state": "a.tick", "by": "1"}]}]
    });
    change(&mut book);
    let things = json!({"x": {"nodes": {
        "n": {"state": {"tick": 0}},
        "o": {"par": {"tilt": "0.5"}},
        "p": {"par": {"tilt": "0.5"}},
        "yard": {"outside": true}
    }}});
    let mut s = Sources::default();
    s.add("book", &book.to_string()).unwrap();
    s.add("things", &things.to_string()).unwrap();
    let c = check(&s, false);
    assert!(c.ok(), "{:?}", c.first_fault());
    (Arc::new(c.book.unwrap()), c.things["x"].clone())
}

/// Two hearers and no signals, at 1000 ms.
fn quiet() -> World {
    let (book, thing) = book(&|_| {});
    let mut w = World::new(Arc::clone(&book), World::TOLERANCE).unwrap();
    w.place("x", &thing).unwrap();
    for (node, id) in [("x.o", "puff"), ("x.o", "hum"), ("x.p", "puff")] {
        w.places.ear(&book, &mut w.stores, node, id).unwrap();
    }
    w.now_ms = 1000;
    w
}

fn two(a: &str, b: &str) -> (String, String) {
    (a.to_string(), b.to_string())
}

fn comes(id: &str, number: u64, emitter: &str, pulse: bool, felt: &[f64]) -> (Due, Arrival) {
    let due = Due {
        at_ms: 1500,
        node: "x.o".to_string(),
        carrier: id.to_string(),
        number,
    };
    let arrival = Arrival {
        emitter: emitter.to_string(),
        pulse,
        felt: felt.to_vec(),
    };
    (due, arrival)
}

/// After the signals were written past their methods.
fn list_again(w: &mut World) {
    let s = &w.signals;
    let (senders, hearers) = (&s.senders_before, &s.hearers_before);
    w.signals.lists = Lists::of(&w.places, &s.air, &s.way, senders, hearers);
}

/// Something in every part: what lasts, a pulse, one whose law is gone and whose end is on its way.
fn loud() -> World {
    let mut w = quiet();
    let air = |id: &str, sent: f64, pulse_ms: Option<Ms>, peak: f64| Air {
        carrier: id.to_string(),
        from: "x.n".to_string(),
        sent: vec![sent],
        pulse_ms,
        peak: vec![peak],
    };
    let path = Path {
        r_m: 2.5,
        to_m: [-0.0, 2.5, 0.0],
        words: vec![0.5],
    };
    let puff_at = |node: &str| (ONE.to_string(), node.to_string(), "puff".to_string());
    let heard = |path: Option<Path>, loud: bool| Heard {
        path,
        loud,
        delay_ms: 250,
    };
    w.signals = Signals {
        next: u64::MAX,
        air: BTreeMap::from([
            (ONE.to_string(), air("puff", 5.0, None, 7.0)),
            (BELL.to_string(), air("hum", 3.0, Some(1000), 0.0)),
        ])
        .into(),
        way: BTreeMap::from([
            comes("puff", 3, ONE, false, &[2.0, 1.0]),
            comes("puff", 4, GONE, false, &[0.0, -0.0]),
            comes("hum", 5, BELL, true, &[-0.0]),
            comes("hum", u64::MAX - 1, BELL, true, &[3.0]),
        ])
        .into(),
        heard: BTreeMap::from([
            (puff_at("x.o"), heard(Some(path), true)),
            (puff_at("x.p"), heard(None, false)),
        ])
        .into(),
        got: BTreeMap::from([(
            two("x.o", "puff"),
            BTreeMap::from([
                (ONE.to_string(), vec![1.0, 2.0]),
                (GONE.to_string(), vec![0.5, -1.0]),
            ]),
        )])
        .into(),
        strides: BTreeMap::from([("x.o".to_string(), 0.25)]).into(),
        // The end was told at this very instant, and news that would come later went for it.
        senders_before: BTreeMap::from([
            (
                two(GONE, "puff"),
                SenderBefore {
                    at_ms: 1000,
                    air: Some(air("puff", 4.0, None, 6.0)),
                },
            ),
            (
                two(ONE, "puff"),
                SenderBefore {
                    at_ms: 1000,
                    air: None,
                },
            ),
        ])
        .into(),
        hearers_before: BTreeMap::from([(
            (GONE.to_string(), "x.o".to_string(), "puff".to_string()),
            HearerBefore {
                at_ms: 1000,
                heard: Some(heard(None, true)),
                due_ms: Some(1500),
                overtaken: vec![(
                    Due {
                        at_ms: 1600,
                        node: "x.o".to_string(),
                        carrier: "puff".to_string(),
                        number: 2,
                    },
                    vec![0.25, 0.5],
                )],
            },
        )])
        .into(),
        lists: Lists::default(),
    };
    list_again(&mut w);
    set_words(&mut w).unwrap();
    w
}

/// Only what is left of a law that is gone, so that the book itself sends nothing.
fn ending() -> World {
    let mut w = loud();
    w.signals.air.clear();
    w.signals.heard.clear();
    w.signals.strides.clear();
    let way = w.signals.way.iter().filter(|(_, a)| a.emitter != ONE);
    let way: BTreeMap<Due, Arrival> = way.map(|(d, a)| (d.clone(), a.clone())).collect();
    w.signals.way = way.into();
    w.signals.got = BTreeMap::from([(
        two("x.o", "puff"),
        BTreeMap::from([(GONE.to_string(), vec![0.5, -1.0])]),
    )])
    .into();
    list_again(&mut w);
    set_words(&mut w).unwrap();
    w
}

fn saved(w: &World) -> Value {
    serde_json::from_str(&w.save().unwrap()).unwrap()
}

fn read_again(w: &World, v: &Value) -> Result<Signals> {
    let told = BTreeSet::from(["puff".to_string(), "hum".to_string()]);
    read(&w.book, &told, &w.places, w.now_ms, v)
}

#[test]
fn all_parts_come_back_with_the_same_bits() {
    let w = loud();
    let v = saved(&w);
    let back = read_again(&w, &v["signals"]).unwrap();
    assert_eq!(back, w.signals);
    // 0 and -0 are equal as numbers, but not as texts.
    assert_eq!(to_json(&w.book, &back).unwrap(), v["signals"]);
    assert_eq!(v["signals"]["heard"][0]["path"]["to"]["x"], hex(-0.0));
    // The pair of equal instants stands in the order in which it arrives.
    let numbers = v["signals"]["way"].as_array().unwrap().iter();
    let numbers: Vec<u64> = numbers.map(|a| a["number"].as_u64().unwrap()).collect();
    assert_eq!(numbers, [5, u64::MAX - 1, 3, 4]);
    // By name, whatever the order in the carrier.
    let felt = json!({"zest": hex(1.0), "lean": hex(2.0)});
    assert_eq!(v["signals"]["got"][0]["of"][0]["felt"], felt);
    let show = |text: &str| w.book.units.show(&w.book.units.parse(text).unwrap());
    let told = json!({
        "sends": {"vim": show("J")}, "reads": {"b.tilt": "1"},
        "feels": {"zest": show("J m^-2"), "lean": show("J m^-2")}
    });
    assert_eq!(v["carriers"]["puff"], told);
    assert_eq!(v["nodes"]["x.o"]["gets"], json!(["hum", "puff"]));
}

#[test]
fn what_was_heard_of_a_carrier_that_is_not_sent_any_more_is_not_saved() {
    let mut w = loud();
    let mut told = w.signals.heard.keys().next().cloned().unwrap();
    told.2 = "hum".to_string();
    let row = w.signals.heard.values().next().cloned().unwrap();
    w.signals.heard.insert(told, row);
    let why = w.save().unwrap_err().to_string();
    assert!(why.contains("which does not send it any more"), "{why}");
}

#[test]
fn a_world_with_signals_opens_and_is_the_same() {
    let w = ending();
    let text = w.save().unwrap();
    let back = World::load(Arc::clone(&w.book), &text).unwrap();
    assert_eq!(back.signals, w.signals);
    assert_eq!(back.save().unwrap(), text);
}

#[test]
fn signals_that_do_not_fit_each_other_are_refused() {
    let w = loud();
    let good = saved(&w)["signals"].clone();
    let broken = |says: &str, change: &dyn Fn(&mut Value)| {
        let mut v = good.clone();
        change(&mut v);
        let why = read_again(&w, &v).unwrap_err().to_string();
        assert!(why.contains(says), "{says}: {why}");
    };
    let remove = |v: &mut Value, key: &str| {
        v.as_object_mut().unwrap().remove(key);
    };
    // In the order of the maps: 0 and 1 are pulses of hum, 2 lasts, 3 is an end.
    broken("missing heard", &|v| remove(v, "heard"));
    broken("next must be a whole number", &|v| v["next"] = json!(-1));
    broken("colour", &|v| v["way"][0]["colour"] = json!(1));
    broken("missing lean", &|v| {
        remove(&mut v["way"][2]["felt"], "lean")
    });
    broken("does not know \"wet\"", &|v| {
        v["air"][0]["sent"]["wet"] = json!(hex(1.0));
    });
    broken("16 hex digits", &|v| {
        v["air"][0]["peak"]["vim"] = json!("1")
    });
    broken("missing b.tilt", &|v| {
        remove(&mut v["heard"][0]["path"]["words"], "b.tilt");
    });
    broken("r must not be below 0", &|v| {
        v["heard"][0]["path"]["r"] = json!(hex(-1.0));
    });
    broken("which is no node", &|v| v["way"][0]["node"] = json!("x.q"));
    broken("which is no node", &|v| v["air"][0]["from"] = json!("x.q"));
    broken("does not hear hum", &|v| {
        v["way"][0]["node"] = json!("x.p");
    });
    broken("does not hear puff", &|v| {
        v["heard"][1]["node"] = json!("x.n");
    });
    broken("whose units are not told", &|v| {
        v["way"][0]["carrier"] = json!("smoke");
    });
    for name in ["l1@x.n", "!0", "l1@x.n!", "l1@x.n!+1", "l1@x.n!01"] {
        broken("is no name of a sender", &|v| {
            v["way"][0]["emitter"] = json!(name);
        });
    }
    broken("it is 1000 ms already", &|v| {
        v["way"][0]["at_ms"] = json!(999);
    });
    let mut now = good.clone();
    now["way"][0]["at_ms"] = json!(1000);
    assert_eq!(read_again(&w, &now).unwrap().way.len(), 4);
    broken("pulse_ms must be a whole number", &|v| {
        v["air"][1]["pulse_ms"] = json!(1001);
    });
    broken("the next one gets 5", &|v| v["next"] = json!(5));
    broken("two signals on their way have the number 3", &|v| {
        v["way"][0]["number"] = json!(3);
    });
    for (part, says) in [
        ("air", "is in the air twice"),
        ("heard", "twice"),
        ("got", "stands there twice"),
    ] {
        broken(says, &|v| {
            let first = v[part][0].clone();
            v[part].as_array_mut().unwrap().push(first);
        });
    }
    broken("feels l1@x.n!0 twice", &|v| {
        let first = v["got"][0]["of"][0].clone();
        v["got"][0]["of"].as_array_mut().unwrap().push(first);
    });
    broken("missing strides", &|v| remove(v, "strides"));
    broken("how far x.q may go", &|v| {
        v["strides"]["x.q"] = json!(hex(1.0));
    });
    broken("must be above 0", &|v| {
        v["strides"]["x.o"] = json!(hex(0.0));
    });
    broken("of nobody", &|v| v["got"][0]["of"] = json!([]));
    broken("missing senders_before", &|v| remove(v, "senders_before"));
    broken("missing hearers_before", &|v| remove(v, "hearers_before"));
    for (part, says) in [
        ("senders_before", "sent before stands there twice"),
        ("hearers_before", "is not free"),
    ] {
        broken(says, &|v| {
            let first = v[part][0].clone();
            v[part].as_array_mut().unwrap().push(first);
        });
    }
    broken("at_ms must be a whole number from 0 to 1000", &|v| {
        v["senders_before"][0]["at_ms"] = json!(1001);
    });
    broken("at_ms must be a whole number from 0 to 1000", &|v| {
        v["hearers_before"][0]["at_ms"] = json!(1001);
    });
    broken("sent from x.q, which is no node", &|v| {
        v["senders_before"][1]["air"]["from"] = json!("x.q");
    });
    broken("but that is not on its way", &|v| {
        v["hearers_before"][0]["due_ms"] = json!(1501);
    });
    broken("nothing overtook what comes to x.o at 1499 ms", &|v| {
        v["hearers_before"][0]["overtaken"][0]["at_ms"] = json!(1499);
    });
    broken("has the number 3, which is not free", &|v| {
        v["hearers_before"][0]["overtaken"][0]["number"] = json!(3);
    });
    broken("sends nothing that lasts", &|v| {
        v["heard"][0]["emitter"] = json!(BELL);
    });
    broken("sends nothing that lasts", &|v| {
        v["heard"][0]["emitter"] = json!(GONE);
    });
    broken("no end is on its way", &|v| {
        v["way"].as_array_mut().unwrap().pop();
    });
    broken("never ends", &|v| {
        v["way"][3]["felt"]["lean"] = json!(hex(1.0));
    });
}

#[test]
fn a_text_that_does_not_fit_its_world_is_refused() {
    let w = ending();
    let good = saved(&w);
    let refused = |book: &Arc<Book>, says: &str, change: &dyn Fn(&mut Value)| {
        let mut v = good.clone();
        change(&mut v);
        match World::load(Arc::clone(book), &v.to_string()) {
            Err(LawsError::Save(why)) => assert!(why.contains(says), "{says}: {why}"),
            Err(other) => panic!("{says}: {other}"),
            Ok(_) => panic!("{says}: it was opened"),
        }
    };
    let broken = |says: &str, change: &dyn Fn(&mut Value)| refused(&w.book, says, change);
    broken("is not what the signals there make", &|v| {
        v["stores"]["x.o.gets.puff.zest"]["value"] = json!(hex(9.0));
    });
    broken("has no limits", &|v| {
        v["stores"]["x.o.gets.puff.zest"]["hi"] = json!(hex(9.0));
    });
    broken("the store x.o.gets.puff.lean is missing", &|v| {
        let stores = v["stores"].as_object_mut().unwrap();
        stores.remove("x.o.gets.puff.lean");
    });
    broken("a store of nothing that is there", &|v| {
        v["nodes"]["x.p"]["gets"] = json!([]);
    });
    broken("is named twice", &|v| {
        v["nodes"]["x.p"]["gets"] = json!(["puff", "puff"]);
    });
    broken("x.yard is outside", &|v| {
        v["nodes"]["x.yard"]["gets"] = json!(["puff"]);
    });
    broken("whose units are not told", &|v| {
        v["carriers"].as_object_mut().unwrap().remove("puff");
    });
    broken("other names or units under sends: vim in kg", &|v| {
        v["carriers"]["puff"]["sends"]["vim"] = json!("kg");
    });
    broken("the stride of x.o is missing, or it needs none", &|v| {
        v["signals"]["strides"]["x.o"] = json!(hex(1.0));
    });
    for (pulse_ms, says) in [
        (Value::Null, "a lasting puff from x.n, but no law does"),
        (json!(1000), "a pulse of puff from x.n, but no law does"),
    ] {
        broken(says, &|v| {
            v["signals"]["air"] = json!([{
                "emitter": ONE, "carrier": "puff", "from": "x.n", "sent": {"vim": hex(5.0)},
                "pulse_ms": pulse_ms, "peak": {"vim": hex(0.0)}
            }]);
        });
    }

    let (other, _) = book(&|b| {
        b["carriers"].as_object_mut().unwrap().remove("puff");
    });
    let says = "it needs the carrier puff, which is not in the book";
    refused(&other, says, &|_| {});
    let (other, _) = book(&|b| b["carriers"]["puff"]["sends"]["vim"] = json!("W"));
    refused(&other, "the carrier puff had other names or units", &|_| {});
    let (other, _) = book(&|b| {
        b["carriers"]["puff"]["feel"]["more"] = json!("vim");
    });
    refused(&other, "other names or units under feels", &|_| {});
    let (other, _) = book(&|b| {
        b["carriers"]["puff"]
            .as_object_mut()
            .unwrap()
            .remove("speed");
    });
    refused(&other, "has no speed in the book", &|_| {});
}

#[test]
fn a_sender_is_known_by_its_law_carrier_node_and_sort() {
    let mut w = loud();
    let one = w.signals.air[ONE].clone();
    // The law of this book sends nothing.
    assert!(!still_sends(&w.binding, ONE, &one));
    assert_eq!(
        changed(&w.binding, &w.signals),
        BTreeSet::from(["l1".to_string()])
    );

    w.signals.air.remove(&BELL.to_string());
    let mut law = Bound::clone(w.binding.laws.named("l1@x.n").unwrap());
    law.pulse = Pulse::Running;
    law.sends.push(Send {
        carrier: "puff".to_string(),
        with: Vec::new(),
    });
    let laws = &mut Arc::make_mut(&mut w.binding).laws;
    laws.put("l1@x.n", Arc::new(law));
    assert!(still_sends(&w.binding, ONE, &one));
    assert!(changed(&w.binding, &w.signals).is_empty());
    assert!(!still_sends(&w.binding, BELL, &one));
    assert!(!still_sends(&w.binding, GONE, &one));
    for other in [
        Air {
            carrier: "hum".to_string(),
            ..one.clone()
        },
        Air {
            from: "x.o".to_string(),
            ..one.clone()
        },
        Air {
            pulse_ms: Some(1),
            ..one
        },
    ] {
        assert!(!still_sends(&w.binding, ONE, &other));
    }
    // A law that is gone changes nothing: its signals are ended when all is bound.
    let air = w.signals.air[ONE].clone();
    w.signals.air.remove(&ONE.to_string());
    w.signals.air.insert(GONE.to_string(), air);
    assert!(changed(&w.binding, &w.signals).is_empty());
}

#[test]
fn words_are_the_sum_or_the_strongest() {
    let mut w = loud();
    let read = |w: &World| {
        let word = |felt: &str| {
            let name = format!("x.o.gets.puff.{felt}");
            w.stores.value(w.stores.find(&name).unwrap())
        };
        (word("zest"), word("lean"))
    };
    assert_eq!(read(&w), (1.5, 1.0));
    w.book = book(&|b| b["carriers"]["puff"]["joins"] = json!("max")).0;
    set_words(&mut w).unwrap();
    assert_eq!(read(&w), (1.0, 2.0));
    w.signals.got.clear();
    set_words(&mut w).unwrap();
    assert_eq!(read(&w), (0.0, 0.0));
}

#[test]
fn who_hears_only_since_the_opening_is_a_new_hearer() {
    let mut w = quiet();
    let before = w.places.clone();
    let book = Arc::clone(&w.book);
    w.places.ear(&book, &mut w.stores, "x.p", "hum").unwrap();
    assert_ne!(w.places, before);
    forget_new_ears(&mut w.places, &before).unwrap();
    assert_eq!(w.places, before);
    // The store is found again.
    let stores = w.stores.len();
    w.places.ear(&book, &mut w.stores, "x.p", "hum").unwrap();
    assert_eq!(w.stores.len(), stores);
}
