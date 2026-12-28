//! Tests of signals when links, winds, values or the book change, of what a carrier may read, and of what happens in the ms of an arrival.

use super::*;

#[test]
pub(super) fn who_is_linked_to_something_outside_later_is_heard_from_then_on() {
    let carriers =
        json!({"hum": {"sends": {"v": "1"}, "reads": {"m.wind": "m s^-1"}, "speed": "m.wind"}});
    let open = json!({"open": {"outside": true, "par": {"wind": "5 m s^-1"}}});
    let turns = json!({"id": "turns", "on": ["a", "r"], "event": true, "when": "a.sway>5", "do": [{"turn": "left"}]});
    for end in ["t.p", "t.q"] {
        let things = json!({
            "t": {"nodes": {"p": sounder(0.0, "1"), "q": hearer(34.0)}},
            "u": {"nodes": open, "links": [{"a": "open", "b": end}]}
        });
        let c = sources(&carriers, &json!([sounds(), hears(0.5), turns]), &things);
        assert!(c.ok(), "{:?}", c.first_fault());
        let mut w = empty(&c);
        w.place("t", &c.things["t"]).unwrap();
        // Both are in the middle of long steps then.
        w.run_to(100_000).unwrap();
        let mut two = [again(&w), w];
        for w in &mut two {
            assert_eq!(gaps(w).len(), 1);
            w.place("u", &c.things["u"]).unwrap();
            w.check_kept().unwrap();
            // 34 m at 5 m/s.
            assert_eq!([106_799, 106_800].map(|t| felt(w, t)), [0.0, 1.0]);
            assert_eq!(dates(w, "hears"), [106_800]);
        }
        assert_eq!(two[0].save().unwrap(), two[1].save().unwrap());
        closes(&two[0]);
    }
}

#[test]
pub(super) fn a_link_that_leads_to_another_wind_is_felt_at_once() {
    let carriers = json!({"hum": {
        "sends": {"v": "1"}, "reads": {"m.wind": "m s^-1"}, "num": {"w1": "1 m s^-1"},
        "speed": "m.wind", "feel": {"v": "v", "blown": "v*m.wind/w1"}
    }});
    let air = |wind: &str| json!({"outside": true, "par": {"wind": wind}});
    let turns = json!({"id": "turns", "on": ["a", "r"], "event": true, "when": "a.sway>5", "do": [{"turn": "left"}]});
    let link = json!([{"a": "air", "b": "t.q"}]);
    let things = json!({
        "t": {
            "nodes": {"p": sounder(0.0, "1"), "q": hearer(34.0), "air": air("5 m s^-1")},
            "links": link
        },
        "s": {"nodes": {"air": air("50 m s^-1")}, "links": link},
        "u": {"nodes": {"air": air("0.5 m s^-1")}, "links": link}
    });
    let c = sources(&carriers, &json!([sounds(), hears(0.5), turns]), &things);
    assert!(c.ok(), "{:?}", c.first_fault());
    let mut w = empty(&c);
    w.place("t", &c.things["t"]).unwrap();
    assert_eq!([6_799, 6_800].map(|t| blown(&mut w, t)), [0.0, 5.0]);
    w.run_to(100_000).unwrap();
    // Of the links of a node the first by name counts: this one comes last and changes nothing.
    w.place("u", &c.things["u"]).unwrap();
    assert_eq!(blown(&mut w, 200_000), 5.0);
    // And this one first.
    w.place("s", &c.things["s"]).unwrap();
    w.check_kept().unwrap();
    assert_eq!([200_679, 200_680].map(|t| blown(&mut w, t)), [5.0, 50.0]);
    no_gaps(&w);
}

#[test]
pub(super) fn a_link_of_somebody_outside_changes_the_way_to_all_who_hear_him() {
    let carriers = json!({"hum": {
        "sends": {"v": "1"}, "reads": {"m.wind": "m s^-1"}, "num": {"w1": "1 m s^-1"},
        "speed": "m.wind", "feel": {"v": "v", "blown": "v*m.wind/w1"}
    }});
    // p is outside and sends because of r. q has no link, so what counts is the outside of p: himself, until a link that comes before leads elsewhere.
    let sounds = json!({"id": "sounds", "on": ["a", "b"], "when": "b.sway>0.5", "do": [{"send": "hum", "with": {"v": "a.loud"}}]});
    let turns = json!({"id": "turns", "on": ["a", "r"], "event": true, "when": "a.sway>5", "do": [{"turn": "left"}]});
    let p = json!({"outside": true, "par": {"loud": "1", "wind": "5 m s^-1"}});
    let r = json!({"state": {"sway": "1"}});
    let things = json!({
        "t": {
            "nodes": {"p": at(0.0, p), "q": hearer(34.0), "r": at(9.0, r)},
            "links": [{"a": "p", "b": "r"}]
        },
        "s": {
            "nodes": {"air": {"outside": true, "par": {"wind": "50 m s^-1"}}},
            "links": [{"a": "air", "b": "t.p"}]
        }
    });
    let c = sources(&carriers, &json!([sounds, hears(0.5), turns]), &things);
    assert!(c.ok(), "{:?}", c.first_fault());
    let mut w = empty(&c);
    w.place("t", &c.things["t"]).unwrap();
    assert_eq!([6_799, 6_800].map(|t| blown(&mut w, t)), [0.0, 5.0]);
    w.run_to(100_000).unwrap();
    w.place("s", &c.things["s"]).unwrap();
    w.check_kept().unwrap();
    assert_eq!([100_679, 100_680].map(|t| blown(&mut w, t)), [5.0, 50.0]);
    no_gaps(&w);
}

// ---- more than one thing at one ms ----

/// How it sounds at `t.q`, 34 m from `t.p`, goes with the air of the first outside node that is linked to q. In t that goes at 5 m/s, and
/// at 100000 ms the news that p is twice as loud is on its way for 3 s. Each of the other things brings an air that comes before: the later in the
/// alphabet, the later by name.
pub(super) fn airs() -> (Checked, World) {
    let carriers = json!({"hum": {
        "sends": {"v": "1"}, "reads": {"m.wind": "m s^-1"}, "num": {"w1": "1 m s^-1"},
        "speed": "m.wind", "feel": {"v": "v", "blown": "v*m.wind/w1"}
    }});
    let air = |wind: &str| json!({"outside": true, "par": {"wind": wind}});
    let link = json!([{"a": "air", "b": "t.q"}]);
    let turns = json!({"id": "turns", "on": ["a", "r"], "event": true, "when": "a.sway>5", "do": [{"turn": "left"}]});
    let things = json!({
        "t": {
            "nodes": {"p": sounder(0.0, "1"), "q": hearer(34.0), "air": air("5 m s^-1")},
            "links": link
        },
        "f": {"nodes": {"air": air("50 m s^-1")}, "links": link},
        "e": {"nodes": {"air": air("20 m s^-1")}, "links": link},
        "d": {"nodes": {"air": air("5 m s^-1")}, "links": link}
    });
    let c = sources(&carriers, &json!([sounds(), hears(0.5), turns]), &things);
    assert!(c.ok(), "{:?}", c.first_fault());
    let mut w = empty(&c);
    w.place("t", &c.things["t"]).unwrap();
    w.run_to(97_000).unwrap();
    w.set("t.p", "loud", &Quantity::plain(2.0)).unwrap();
    w.run_to(100_000).unwrap();
    (c, w)
}

/// What is felt just before and at each of these instants.
pub(super) fn steps_of(w: &mut World, at: &[Ms]) -> Vec<[f64; 2]> {
    let one = |t: &Ms| [t - 1, *t].map(|t| blown(w, t));
    at.iter().map(one).collect()
}

#[test]
pub(super) fn a_wind_that_lasted_no_time_is_not_felt() {
    let (c, w) = airs();
    // The last by name first: each thing but d brings another wind for no time.
    for (ids, at, want) in [
        // Nothing has changed in the end, so the news of before comes at its ms, 97 s and 34 m at 5 m/s.
        (
            "fd",
            vec![100_680, 103_800, 106_800],
            [[5.0, 5.0], [5.0, 10.0], [10.0, 10.0]],
        ),
        (
            "fed",
            vec![100_680, 103_800, 106_800],
            [[5.0, 5.0], [5.0, 10.0], [10.0, 10.0]],
        ),
        // 34 m at 20 m/s. It overtakes the news of before.
        (
            "fe",
            vec![100_680, 101_700, 103_800],
            [[5.0, 5.0], [5.0, 40.0], [40.0, 40.0]],
        ),
    ] {
        let place = |order: &str, reopened: bool| {
            let mut w = w.clone();
            for id in order.chars().map(String::from) {
                w.place(&id, &c.things[&id]).unwrap();
                w.check_kept().unwrap();
                if reopened {
                    w = again(&w);
                }
            }
            w
        };
        let back: String = ids.chars().rev().collect();
        let mut all = [place(ids, false), place(ids, true), place(&back, false)];
        for w in &mut all {
            assert_eq!(steps_of(w, &at), want, "{ids}");
        }
        let [one, opened, other] = &all;
        assert_eq!(one.save().unwrap(), opened.save().unwrap(), "{ids}");
        assert_eq!(one.save().unwrap(), other.save().unwrap(), "{ids}");
        // At the instant itself too.
        let [one, other] = [ids, &back].map(|order| place(order, false).save().unwrap());
        assert_eq!(one, other, "{ids}");
        no_gaps(&all[0]);
    }
}

#[test]
pub(super) fn what_a_hand_takes_back_at_the_same_ms_was_never_told() {
    // The louder, the faster: 34 m at 2 m/s, at 34 m/s and at 1 m/s.
    let carriers =
        json!({"hum": {"sends": {"v": "1"}, "num": {"v0": "1 m s^-1"}, "speed": "v*v0"}});
    let nodes = json!({"p": sounder(0.0, "2"), "q": hearer(34.0)});
    let mut start = world(&carriers, &json!([sounds(), hears(0.5)]), &nodes);
    start.run_to(10_000).unwrap();
    let set = |louds: &[f64], reopened: bool| {
        let mut w = start.clone();
        for loud in louds {
            w.set("t.p", "loud", &Quantity::plain(*loud)).unwrap();
            if reopened {
                w = again(&w);
            }
        }
        w
    };
    let saved = |w: &World| w.save().unwrap();
    // As loud as before: the news under way since the start, which the shout had overtaken, comes at its ms.
    let once = set(&[2.0], false);
    for reopened in [false, true] {
        let mut w = set(&[34.0, 2.0], reopened);
        assert_eq!(saved(&w), saved(&once));
        let all = [10_999, 11_000, 16_999, 17_000].map(|t| felt(&mut w, t));
        assert_eq!(all, [0.0, 0.0, 0.0, 2.0]);
    }
    // Softer, silent, and off by less than is told anew.
    for last in [1.0, 0.0, 2.01] {
        let mut want = set(&[last], false);
        let mut all = [
            set(&[34.0, last], false),
            set(&[0.0, 34.0, last], true),
            set(&[last, 0.0, last], false),
        ];
        for w in &all {
            assert_eq!(saved(w), saved(&want), "{last}");
        }
        want.run_to(100_000).unwrap();
        for w in &mut all {
            w.run_to(100_000).unwrap();
            assert_eq!(saved(w), saved(&want), "{last}");
        }
    }
    // An instant later it has lasted, and was heard.
    let mut w = set(&[34.0], false);
    w.run_to(10_001).unwrap();
    w.set("t.p", "loud", &Quantity::plain(2.0)).unwrap();
    let all = [10_999, 11_000, 27_000, 27_001].map(|t| felt(&mut w, t));
    assert_eq!(all, [0.0, 34.0, 34.0, 2.0]);
}

#[test]
pub(super) fn a_silence_goes_by_the_last_wind_of_its_ms() {
    let (c, start) = airs();
    let hush = |w: &mut World| w.set("t.p", "loud", &Quantity::plain(0.0)).unwrap();
    let mut first = start.clone();
    hush(&mut first);
    first.place("f", &c.things["f"]).unwrap();
    let mut last = start;
    last.place("f", &c.things["f"]).unwrap();
    hush(&mut last);
    assert_eq!(first.save().unwrap(), last.save().unwrap());
    for w in [&mut first, &mut last] {
        assert_eq!(steps_of(w, &[100_680, 103_800]), [[5.0, 0.0], [0.0, 0.0]]);
    }
    assert_eq!(first.save().unwrap(), last.save().unwrap());
}

#[test]
pub(super) fn a_carrier_cannot_read_what_a_node_may_get_later() {
    // Only a field can come to a node that is there, and no carrier may read one. So what it reads at a node is there from the start.
    for word in ["a.depth", "b.depth", "m.depth"] {
        let mut hum = json!({"sends": {"v": "1"}, "speed": "10 m s^-1", "feel": {"v": "v"}});
        hum["reads"][word] = json!("J");
        let mut s = Sources::default();
        let book = json!({"fields": ["depth"], "carriers": {"hum": hum}});
        s.add("book", &book.to_string()).unwrap();
        let c = check(&s, false);
        let fault = format!("{:?}", c.first_fault());
        assert!(!c.ok() && fault.contains("carrier hum"), "{fault}");
        assert!(
            fault.contains("no word \\\"depth\\\" in the book"),
            "{fault}"
        );
    }
    let mut w = world(
        &hum(),
        &json!([]),
        &json!({"p": {"par": {"wind": "1 m s^-1"}}}),
    );
    let some = Quantity::parse(&w.book().units, "3 J").unwrap();
    assert!(w.give("t.p", "held", &some).is_err());
}

// ---- in one ms ----

#[test]
pub(super) fn what_is_sent_in_the_ms_of_an_arrival_does_not_know_of_it() {
    // The call comes to q at 8 s, and q sends at 8 s what it has counted so far, and 1.
    let laws = json!([
        calls(),
        hears(0.5),
        {"id": "replies", "on": ["a"], "every": "10000 s", "at": "8 s", "do": [{"send": "hum", "with": {"v": "a.hits+1"}}]},
        {"id": "notes", "on": ["a"], "event": true, "when": "a.gets.hum.v>0.5", "do": [{"state": "a.ends", "by": "a.gets.hum.v"}]}
    ]);
    let mut p = caller(0.0);
    p["state"]["ends"] = json!("0");
    let nodes = json!({"p": p, "q": hearer(30.0)});
    let mut w = world(&hum(), &laws, &nodes);
    w.run_to(20_000).unwrap();
    let events: Vec<(Ms, &str)> = w
        .events()
        .iter()
        .map(|e| (e.at_ms, e.law.as_str()))
        .collect();
    let want = [
        (5_000, "calls"),
        (8_000, "replies"),
        (8_000, "hears"),
        (11_000, "notes"),
    ];
    assert_eq!(events, want);
    assert_eq!((get(&w, "t.p", "ends"), get(&w, "t.q", "hits")), (1.0, 1.0));
    no_gaps(&w);
}

#[test]
pub(super) fn an_input_or_an_opening_at_the_ms_of_an_arrival_loses_and_doubles_nothing() {
    let nodes = json!({"p": caller(0.0), "q": hearer(34.0)});
    let start = world(&hum(), &json!([calls(), hears(0.5)]), &nodes);
    // The ms before, the ms itself, and the one after it.
    for (t, hits) in [(8_399, 11.0), (8_400, 10.0), (8_401, 10.0)] {
        let mut w = start.clone();
        w.run_to(t).unwrap();
        w.set("t.q", "hits", &Quantity::plain(10.0)).unwrap();
        w.run_to(20_000).unwrap();
        assert_eq!(get(&w, "t.q", "hits"), hits, "input at {t} ms");
        assert_eq!(dates(&w, "hears"), [8_400]);
    }
    let mut once = start.clone();
    once.run_to(20_000).unwrap();
    let want = once.save().unwrap();
    for t in [4_999, 5_000, 5_001, 8_399, 8_400, 8_401] {
        let mut w = start.clone();
        w.run_to(t).unwrap();
        let text = w.save().unwrap();
        let mut again = World::load(Arc::new(w.book().clone()), &text).unwrap();
        assert_eq!(again.save().unwrap(), text, "at {t} ms");
        again.run_to(20_000).unwrap();
        assert_eq!(again.save().unwrap(), want, "opened at {t} ms");
        assert_eq!(dates(&w, "hears").len() + dates(&again, "hears").len(), 1);
    }
}

#[test]
pub(super) fn a_world_that_stopped_at_an_arrival_and_was_mended_by_hand_goes_on_and_opens() {
    // p calls and begins to sound at 5 s, so both come to q at 5.5 s, the call first. What q takes in then is more than the ledger can hold.
    let laws = json!([
        {"id": "calls", "on": ["a"], "every": "10000 s", "at": "5 s", "do": [
            {"send": "hum", "with": {"v": "a.tone"}}, {"state": "a.loud", "by": "1"}
        ]},
        sounds(),
        {"id": "fills", "on": ["a"], "event": true, "outside": "for the test", "when": "a.gets.hum.v>1.5", "do": [
            {"energy": "a.load", "from": "w", "to": "a.held"}, {"state": "a.hits", "by": "1"}
        ]}
    ]);
    let p = at(0.0, json!({"par": {"tone": "2"}, "state": {"loud": "0"}}));
    let q = at(
        5.0,
        json!({"state": {"load": "2e38 J", "hits": "0"}, "energy": {"held": "0 J"}}),
    );
    let mut w = world(&hum(), &laws, &json!({"p": p, "q": q}));
    let e = w.run_to(5_500).unwrap_err().to_string();
    assert!(e.contains("more than the ledger can hold"), "{e}");
    assert_eq!((w.now_ms(), on_the_way(&w)), (5_500, 2));
    let mut all = [w.clone(), again(&w)];
    for w in &mut all {
        let none = Quantity::parse(&w.book().units, "0 J").unwrap();
        w.set("t.q", "load", &none).unwrap();
        w.run_to(5_500).unwrap();
        assert_eq!((get(w, "t.q", "hits"), on_the_way(w)), (1.0, 0));
        assert_eq!(get(w, "t.q", "gets.hum.v"), 1.0);
        let mut opened = again(w);
        for w in [&mut opened, &mut *w] {
            w.run_to(20_000).unwrap();
            closes(w);
        }
        assert_eq!(opened.save().unwrap(), w.save().unwrap());
    }
    assert_eq!(all[0].save().unwrap(), all[1].save().unwrap());
}

// ---- another book ----

/// One that sounds and calls every 10 s, and one 34 m away.
pub(super) fn pair() -> Value {
    let mut p = sounder(0.0, "2");
    p["par"]["tone"] = json!("1");
    json!({"p": p, "q": hearer(34.0)})
}

pub(super) fn calls_often() -> Value {
    json!({"id": "calls", "on": ["a"], "every": "10 s", "at": "5 s", "do": [{"send": "hum", "with": {"v": "a.tone"}}]})
}

#[test]
pub(super) fn a_book_that_has_grown_by_a_hearer_or_a_sender_lets_it_begin_at_the_opening() {
    // The call of 45 s is under way at 48 s; who begins to hear then does not hear it, but all that lasts.
    let mut w = world(&hum(), &json!([sounds(), calls_often()]), &pair());
    w.run_to(48_000).unwrap();
    let laws = json!([sounds(), calls_often(), hears(0.5)]);
    let mut grown = opened(&w, &hum(), &laws).unwrap();
    assert!(grown.book_changed());
    assert_eq!([51_399, 51_400].map(|t| felt(&mut grown, t)), [0.0, 2.0]);
    assert_eq!(dates(&grown, "hears"), [51_400]);
    no_gaps(&grown);

    let mut w = world(&hum(), &json!([hears(0.5)]), &pair());
    w.run_to(48_000).unwrap();
    let mut grown = opened(&w, &hum(), &json!([sounds(), hears(0.5)])).unwrap();
    assert_eq!([51_399, 51_400].map(|t| felt(&mut grown, t)), [0.0, 2.0]);
    assert_eq!(dates(&grown, "hears"), [51_400]);
    no_gaps(&grown);
}

#[test]
pub(super) fn a_law_that_is_gone_is_heard_to_stop_and_its_pulse_still_comes() {
    let laws = json!([sounds(), calls_often(), hears(2.5)]);
    let mut w = world(&hum(), &laws, &pair());
    w.run_to(6_000).unwrap();
    let mut less = opened(&w, &hum(), &json!([hears(2.5)])).unwrap();
    assert_eq!(
        [8_400, 9_399, 9_400, 100_000].map(|t| felt(&mut less, t)),
        [2.0, 2.0, 0.0, 0.0]
    );
    assert_eq!(dates(&less, "hears"), [8_400]);
    assert_eq!(on_the_way(&less), 0);
    no_gaps(&less);
    closes(&less);
}

#[test]
pub(super) fn a_law_that_sends_another_carrier_is_heard_by_it_until_it_ends_and_wherever_it_goes() {
    // Both go at 10 m/s, and q, 40 m away, hears both. What is felt of the wail hangs on the distance.
    let carriers = json!({
        "hum": {"sends": {"v": "1"}, "speed": "10 m s^-1"},
        "wail": {"sends": {"v": "1"}, "speed": "10 m s^-1", "feel": {"near": "v*(10 m/r)"}}
    });
    let laws = |carrier: &str| {
        json!([
            {"id": "sounds", "on": ["a"], "do": [{"send": carrier, "with": {"v": "a.loud"}}]},
            hears(0.5),
            {"id": "winces", "on": ["a"], "event": true, "when": "a.gets.wail.near>1000", "do": [{"state": "a.hits", "by": "1"}]}
        ])
    };
    let p = json!({"par": {"y": "0 m", "z": "0 m"}, "state": {"loud": "2", "x": "0 m"}});
    let mut w = world(&carriers, &laws("hum"), &json!({"p": p, "q": hearer(40.0)}));
    w.run_to(10_000).unwrap();
    let both = |w: &mut World, t: Ms| {
        w.run_to(t).unwrap();
        ["gets.hum.v", "gets.wail.near"].map(|word| get(w, "t.q", word))
    };
    let hush = |w: &mut World| w.set("t.p", "loud", &Quantity::plain(0.0)).unwrap();
    let other = opened(&w, &carriers, &laws("wail")).unwrap();
    for mut other in [again(&other), other.clone()] {
        assert_eq!(both(&mut other, 13_999), [2.0, 0.0]);
        assert_eq!(both(&mut other, 14_000), [0.0, 0.5]);
        other.run_to(20_000).unwrap();

        let mut ends = other.clone();
        hush(&mut ends);
        assert_eq!(both(&mut ends, 23_999), [0.0, 0.5]);
        assert_eq!(both(&mut ends, 24_000), [0.0, 0.0]);

        // 20 m from q.
        let mut goes = other;
        let x = Quantity::parse(&goes.book().units, "20 m").unwrap();
        goes.set("t.p", "x", &x).unwrap();
        assert_eq!(both(&mut goes, 21_999), [0.0, 0.5]);
        assert_eq!(both(&mut goes, 22_000), [0.0, 1.0]);
        hush(&mut goes);
        assert_eq!(both(&mut goes, 23_999), [0.0, 1.0]);
        assert_eq!(both(&mut goes, 24_000), [0.0, 0.0]);
        for w in [&ends, &goes] {
            assert_eq!(on_the_way(w), 0);
            no_gaps(w);
        }
    }

    // The first book again at the same ms: the wail was never sent, and the hum has not ended.
    let mut back = opened(&other, &carriers, &laws("hum")).unwrap();
    assert_eq!(on_the_way(&back), 0);
    assert_eq!(both(&mut back, 20_000), [2.0, 0.0]);
    hush(&mut back);
    assert_eq!(both(&mut back, 23_999), [2.0, 0.0]);
    assert_eq!(both(&mut back, 24_000), [0.0, 0.0]);
    no_gaps(&back);
}

#[test]
pub(super) fn a_carrier_that_has_changed_is_taken_as_it_is_now_or_refused_by_name() {
    let laws = json!([calls_often(), hears(0.5)]);
    let mut w = world(&hum(), &laws, &pair());
    w.run_to(6_000).unwrap();
    // What is under way comes when it was to come. The next call goes twice as fast.
    let mut fast = opened(&w, &hum_with("20 m s^-1"), &laws).unwrap();
    fast.run_to(20_000).unwrap();
    assert_eq!(dates(&fast, "hears"), [8_400, 16_700]);

    let turned = json!({"hum": {"sends": {"v": "m"}, "speed": "10 m s^-1"}});
    let e = opened(&w, &turned, &json!([])).unwrap_err();
    assert!(
        e.contains("the carrier hum had other names or units"),
        "{e}"
    );
    let still = json!({"hum": {"sends": {"v": "1"}}});
    let e = opened(&w, &still, &json!([hears(0.5)])).unwrap_err();
    assert!(e.contains("carrier hum") && e.contains("no speed"), "{e}");
    let e = opened(&w, &json!({}), &json!([])).unwrap_err();
    assert!(
        e.contains("it needs the carrier hum, which is not in the book"),
        "{e}"
    );
}
