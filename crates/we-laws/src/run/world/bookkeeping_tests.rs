//! Tests that a world keeps its lists, event order, bindings and waiting steps right, takes back failed deeds and finds who owes.

use super::*;
use crate::quantity::Quantity;
use crate::{check, Checked, Sources};
use serde_json::json;

/// An empty world with this book, and the things.
fn empty(book: &serde_json::Value, things: &serde_json::Value) -> (World, Checked) {
    let mut s = Sources::default();
    s.add("book", &book.to_string()).unwrap();
    s.add("things", &things.to_string()).unwrap();
    let c = check(&s, false);
    assert!(c.ok(), "{:?}", c.first_fault());
    let book = Arc::new(c.book.clone().unwrap());
    (World::new(book, World::TOLERANCE).unwrap(), c)
}

/// In the things p sounds, and q, which is linked to it and names it, hears that.
fn world() -> (World, Checked) {
    let book = json!({
        "words": {
            "x": ["m", "east"], "y": ["m", "to the side"], "z": ["m", "up"],
            "loud": ["1", "how loud it is"], "hits": ["1", "how often it was heard"]
        },
        "kinds": {"k1": {"of": {"e": 1}}, "k2": {"of": {"e": 1}}},
        "carriers": {"hum": {"sends": {"v": "1"}, "speed": "10 m s^-1"}},
        "laws": [
            {"id": "m1", "on": ["a"], "do": [{"send": "hum", "with": {"v": "a.loud"}}]},
            {"id": "m2", "on": ["a"], "event": true, "when": "a.gets.hum.v>0.5", "do": [{"state": "a.hits", "by": "1"}]}
        ]
    });
    let things = json!({
        "p": {"nodes": {"n": {
            "stuff": {"k1": "1 kg"}, "par": {"x": "0 m", "y": "0 m", "z": "0 m"}, "state": {"loud": "1"}
        }}},
        "q": {
            "nodes": {"n": {
                "par": {"x": "10 m", "y": "0 m", "z": "0 m"}, "state": {"hits": "0"}, "ref": {"lord": "p.n"}
            }},
            "links": [{"a": "n", "b": "p.n"}]
        }
    });
    empty(&book, &things)
}

/// The same nodes and links with lists that are made from nothing.
fn made_anew(places: &Places) -> Places {
    let mut out = Places::default();
    for (name, node) in &places.nodes {
        out.put_node(node.clone(), places.paces[name]);
    }
    for link in places.links.values() {
        out.put_link(link.clone());
    }
    out
}

#[test]
fn the_lists_of_places_are_those_that_would_be_made_from_nothing() {
    let (mut w, c) = world();
    let hearers = |w: &World| -> Vec<String> {
        let all = w.places.hearers("hum");
        all.map(|n| n.name.clone()).collect()
    };
    for id in ["p", "q"] {
        w.place(id, &c.things[id]).unwrap();
        assert!(made_anew(&w.places) == w.places, "{id}");
    }
    assert_eq!(hearers(&w), ["q.n"]);
    assert_eq!(w.places.naming("p.n").count(), 1);
    assert_eq!(w.places.links_of("p.n").count(), 1);

    let some = Quantity::parse(&w.book.units, "1 kg").unwrap();
    w.give("p.n", "k2", &some).unwrap();
    assert!(made_anew(&w.places) == w.places);
    w.run_to(6_000).unwrap();
    let opened = World::load(Arc::clone(&w.book), &w.save().unwrap()).unwrap();
    assert!(made_anew(&opened.places) == opened.places);
    // Its stores have other numbers, for a save names stores.
    assert_eq!(opened.save().unwrap(), w.save().unwrap());
    assert_eq!(opened.places.paces, w.places.paces);
    assert_eq!(hearers(&opened), ["q.n"]);

    w.places.deafen("q.n", "hum").unwrap();
    assert!(made_anew(&w.places) == w.places && hearers(&w).is_empty());
}

#[test]
fn events_stand_as_a_stable_sort_by_time_would_put_them() {
    let (mut w, _) = world();
    let mut want: Vec<Event> = Vec::new();
    let mut x: u64 = 9;
    for i in 0..300 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let event = Event {
            at_ms: Ms::try_from(x % 20).unwrap(),
            key: format!("{i}"),
            law: String::new(),
            node: String::new(),
            done: true,
        };
        w.tell_event(event.clone());
        want.push(event);
        want.sort_by_key(|e| e.at_ms);
        assert_eq!(w.events(), want);
    }
}

#[test]
fn a_deed_that_fails_inside_another_is_taken_back_alone() {
    let (mut w, c) = world();
    w.place("p", &c.things["p"]).unwrap();
    let before = w.clone();
    let tells = |w: &mut World, sort: &str| {
        let note = GapNote {
            at: "here".to_string(),
            sort: sort.to_string(),
            text: String::new(),
        };
        w.steps += 1;
        w.note(0, note);
    };
    let mut twice = |ends: Result<()>| {
        let done = w.deed(|w| {
            tells(w, "one");
            let inner = w.deed(|w| {
                tells(w, "two");
                w.place("q", &c.things["q"])?;
                Err::<(), _>(LawsError::why("inside"))
            });
            assert!(inner.is_err());
            assert!(w.places == before.places && w.stores == before.stores);
            ends.clone()
        });
        assert_eq!(done, ends);
        let sorts: Vec<String> = w.gaps().map(|g| g.note.sort.clone()).collect();
        assert!(w.places == before.places && w.signals == before.signals);
        assert!(w.gaps.is_settled() && w.places.is_settled());
        // Numbers and all.
        assert!(w.binding == before.binding && w.binding.is_settled());
        (sorts, w.steps - before.steps)
    };
    assert_eq!(twice(Err(LawsError::why("outside"))), (Vec::new(), 0));
    assert_eq!(twice(Ok(())), (vec!["one".to_string()], 1));
    // Nobody else is there, so q can come now, and p has kept its place.
    w.place("q", &c.things["q"]).unwrap();
    w.check_kept().unwrap();
}

#[test]
fn who_stands_before_now_is_not_bound_anew() {
    let (mut w, c) = world();
    w.place("p", &c.things["p"]).unwrap();
    // Its first step ends at 1024 ms.
    w.run_to(500).unwrap();
    let before = w.clone();
    let p = BTreeSet::from(["p.n".to_string()]);
    let more = |w: &mut World| {
        let made = w.places.stuff(&w.book, &mut w.stores, "p.n", "k2");
        made.map(|_| ())
    };
    let e = w.deed(|w| {
        more(w)?;
        w.bind_touched(&p)
    });
    let e = e.unwrap_err().to_string();
    assert_eq!(e, "p.n: stands at 0 ms, but is bound anew at 500 ms");
    assert!(w.places == before.places && w.stores == before.stores);
    assert!(w.binding == before.binding);

    // Brought to now first it goes on from there.
    w.deed(|w| {
        w.bring_touched(&p, more)?;
        more(w)?;
        w.bind_touched(&p)
    })
    .unwrap();
    assert_eq!(w.places.paces["p.n"].at_ms, 500);
    w.check_kept().unwrap();
}

#[test]
fn a_step_that_waits_too_long_or_not_at_all_is_found() {
    let (mut w, c) = world();
    w.place("p", &c.things["p"]).unwrap();
    w.run_to(500).unwrap();
    w.check_kept().unwrap();
    // The state changes, and the step from before still waits.
    let mut stale = w.clone();
    let loud = stale.stores.find("p.n.loud").unwrap();
    stale.stores.set_state(loud, 5.0).unwrap();
    let e = stale.check_kept().unwrap_err().to_string();
    assert!(e.starts_with("p.n: the step that waits"), "{e}");
    w.waiting = Waiting::default();
    let e = w.check_kept().unwrap_err().to_string();
    assert_eq!(e, "p.n: nobody works out its next step");
}

#[test]
fn who_owes_is_judged_with_those_who_can_book_as_with_all() {
    let at = |x: &str, mut node: serde_json::Value| {
        let par = node["par"].as_object_mut().unwrap();
        for (axis, far) in [("x", x), ("y", "0 m"), ("z", "0 m")] {
            par.insert(axis.to_string(), json!(far));
        }
        node
    };
    let book = json!({
        "world": {"T_air": "300 K"},
        "words": {
            "x": ["m", "east"], "y": ["m", "to the side"], "z": ["m", "up"],
            "loud": ["1", "how loud it is"], "gain": ["1", "share that is taken"],
            "held": ["J", "what is stored"], "hits": ["1", "a number that is counted"]
        },
        "carriers": {"rays": {"sends": {"P": "W"}, "speed": "10 m s^-1", "carries": "energy"}},
        "laws": [
            {"id": "m1", "on": ["a"], "do": [
                {"send": "rays", "with": {"P": "a.loud*1 W"}, "energy": "a.loud*1 W", "from": "a.held"}
            ]},
            {"id": "m2", "on": ["a"], "do": [
                {"energy": "a.gain*a.gets.rays.P", "from": "rays", "to": "a.held"}
            ]},
            {"id": "m3", "on": ["a"], "every": "5 s", "do": [{"state": "a.hits", "by": "1"}]}
        ]
    });
    // The two who take want 1.1 W of 1 W. The first of them counts too, so his steps are short, while the sender takes long ones. The last one
    // books nothing.
    let things = json!({"t": {"nodes": {
        "p": at("0 m", json!({"par": {"loud": "1"}, "energy": {"held": "1e6 J"}})),
        "q": at("10 m", json!({"par": {"gain": "0.6"}, "energy": {"held": "0 J"}, "state": {"hits": "0"}})),
        "r": at("20 m", json!({"par": {"gain": "0.5"}, "energy": {"held": "0 J"}})),
        "s": at("30 m", json!({"par": {}, "state": {"hits": "0"}}))
    }}});
    let (mut w, c) = empty(&book, &things);
    w.place("t", &c.things["t"]).unwrap();

    let (mut asked, mut told) = (0, 0);
    while w.now_ms < 200_000 {
        w.look_ahead_everywhere().unwrap();
        let mut then = w.clone();
        let step = then.waiting.take_first().unwrap();
        let comes = w.signals.way.first_key_value().map(|(due, _)| due.at_ms);
        let next = comes.into_iter().chain([step.pace.at_ms]).min().unwrap();
        if next == step.pace.at_ms {
            let binding = Arc::clone(&then.binding);
            let island = binding.islands.get(step.island).unwrap();
            then.fill(island, &step).unwrap();
            let owing = then.owing(&step);
            asked += owing.len();
            let all = then.all_islands();
            let all = then.still_owing(&step, owing, &all).unwrap();
            assert_eq!(then.overdrawn(&step).unwrap(), all, "{next} ms");
            told += all.len();
        }
        w.run_to(next).unwrap();
    }
    // Often only the sender stood earlier.
    assert!(told > 0 && asked > told, "{asked} {told}");
}
