//! Tests of the serve protocol: repeatable replies, stopped scenes, events, store errors, rollback, deferrals and god rights.

use super::*;
use crate::observe::fixture::engine_with_a_failing_scene;
use crate::unreadable::Unreadable;
use std::cell::Cell;
use we_core::canon::{self, Versions};
use we_core::id::ActorId;
use we_core::record::{Head, MemStore, Record, Row, Shared, SnapshotWrite, StoreError};
use we_links::{Link, LinkId, LinkRegistry, Point, Scene};
use we_world::engine::SNAPSHOT_FORMAT;
use we_world::{EngineConfig, WorldEvent};

/// A store that fails one append, after `fail_after` more successful ones.
#[derive(Default)]
struct FailsLater {
    inner: MemStore,
    fail_after: Cell<Option<u32>>,
}

impl EventStore for FailsLater {
    fn head(&self) -> Head {
        self.inner.head()
    }
    fn append(
        &mut self,
        rows: &[Row],
        snapshot: Option<&SnapshotWrite>,
    ) -> Result<Head, StoreError> {
        let left = self.fail_after.get();
        self.fail_after.set(left.and_then(|n| n.checked_sub(1)));
        if left == Some(0) {
            return Err(StoreError::Io("injected append failure".into()));
        }
        self.inner.append(rows, snapshot)
    }
    fn rows(&self, from: EventSeq, to: EventSeq) -> Result<Vec<Row>, StoreError> {
        self.inner.rows(from, to)
    }
    fn current_snapshot(&self) -> Result<Option<Vec<u8>>, StoreError> {
        self.inner.current_snapshot()
    }
    fn kept_snapshot(&self, seq: EventSeq) -> Result<Option<Vec<u8>>, StoreError> {
        self.inner.kept_snapshot(seq)
    }
    fn kept_seqs(&self) -> Result<Vec<EventSeq>, StoreError> {
        self.inner.kept_seqs()
    }
    fn put_checkpoint(&mut self, seq: EventSeq, bytes: &[u8]) -> Result<(), StoreError> {
        self.inner.put_checkpoint(seq, bytes)
    }
    fn checkpoint(&self, seq: EventSeq) -> Result<Option<Vec<u8>>, StoreError> {
        self.inner.checkpoint(seq)
    }
    fn anchor(&self) -> Result<Option<Head>, StoreError> {
        self.inner.anchor()
    }
    fn manifest(&self) -> Result<Option<Versions>, StoreError> {
        self.inner.manifest()
    }
}

fn server(seed: u64, god: bool) -> Server<MemStore> {
    server_on(seed, god, MemStore::new())
}

fn server_on<S: EventStore>(seed: u64, god: bool, store: S) -> Server<S> {
    let spec = we_contracts::genesis::GenesisSpec {
        persons: 3,
        ..Default::default()
    };
    let e = Engine::genesis(
        we_core::id::WorldSeed(seed),
        &spec,
        EngineConfig::bare(),
        store,
    )
    .unwrap();
    Server::new(e, god)
}

fn set_broken(s: &Server<Unreadable>, on: bool) {
    s.engine().record().store().broken.set(on);
}

fn script(s: &mut Server<MemStore>, reqs: &[Value]) -> Vec<Value> {
    reqs.iter().flat_map(|r| s.handle(&r.to_string())).collect()
}

#[test]
fn the_same_requests_give_the_same_lines() {
    let reqs = [
        json!({"id": 1, "op": "candidates", "filter": {"limit": 1}}),
        json!({"id": 2, "op": "subscribe"}),
        json!({"id": 3, "op": "advance", "span_ms": 5_400_000}),
        json!({"id": 4, "op": "save_point"}),
        json!({"id": 5, "op": "advance", "until": "m300"}),
        json!({"id": 6, "op": "fingerprint"}),
    ];
    let a = script(&mut server(3, true), &reqs);
    let b = script(&mut server(3, true), &reqs);
    assert_eq!(a, b);
    assert!(a.iter().any(|v| v.get("event").is_some()));
    let c = script(&mut server(4, true), &reqs);
    assert_ne!(a.last(), c.last());
}

/// The code of the failure is the engine's, not a flat "store".
#[test]
fn a_failed_close_at_the_end_of_the_input_keeps_the_engine_error() {
    let mut s = server(8, false);
    s.engine_mut().close().unwrap();
    let e = Engine::open_read_only(s.engine.into_store(), None).unwrap();
    let mut s = Server::new(e, false);
    let mut out: Vec<u8> = Vec::new();
    let err = run(&mut s, &mut std::io::empty(), &mut out).unwrap_err();
    assert_eq!(err.code, "read_only", "{err}");
    assert!(out.is_empty());
    // The same failure of the operation itself: the protocol code of the engine error.
    let got = s.handle(r#"{"op": "close"}"#);
    assert_eq!(got[0]["ok"], false, "{got:?}");
    assert_eq!(got[0]["error"]["code"], "store", "{got:?}");
}

/// Attaches a controller to `who` and steps to its decision; returns the controller.
fn at_the_decision<S: EventStore>(s: &mut Server<S>, who: PersonId) -> Value {
    let got = s.handle(&json!({"op": "attach", "person": person_text(who)}).to_string());
    assert_eq!(got[0]["ok"], true, "{got:?}");
    let c = got[0]["controller"].clone();
    let got = s.handle(&json!({"op": "step"}).to_string());
    assert_eq!(got[0]["waiting"], json!([c]), "{got:?}");
    assert!(got[0].get("failed").is_none(), "{got:?}");
    c
}

/// The decision itself resolves the moment, whose link error stops the scene: the response to
/// that request names it, whether or not the operation has a step report, and only that one.
#[test]
fn the_response_to_a_decision_names_the_scene_it_stopped() {
    for req in [
        json!({"op": "submit", "intent": {"choice": "wait"}}),
        json!({"op": "wait", "span_ms": 60_000}),
        json!({"op": "defer"}),
        // Defers the waiting controller first.
        json!({"op": "step"}),
    ] {
        let (e, want, people) = engine_with_a_failing_scene(MemStore::new(), Point::Resolve);
        let mut s = Server::new(e, false);
        let c = at_the_decision(&mut s, people[0]);
        let mut decision = req.clone();
        if req["op"] != "step" {
            decision["controller"] = c;
        }
        let got = s.handle(&decision.to_string());
        assert_eq!(got[0]["ok"], true, "{req}: {got:?}");
        assert_eq!(got[0]["failed"], json!([val(&want)]), "{req}: {got:?}");
        let got = s.handle(r#"{"op": "quit"}"#);
        assert_eq!(got[0]["ok"], true, "{req}: {got:?}");
        assert!(got[0].get("failed").is_none(), "{req}: {got:?}");
    }
}

/// The input ends right after the decision: the scene it stopped was already named.
#[test]
fn a_session_that_ends_after_a_decision_has_named_the_scene_it_stopped() {
    let (e, want, people) = engine_with_a_failing_scene(MemStore::new(), Point::Resolve);
    let mut s = Server::new(e, false);
    let c = at_the_decision(&mut s, people[0]);
    let input = json!({"op": "defer", "controller": c}).to_string();
    let mut out: Vec<u8> = Vec::new();
    run(&mut s, &mut input.as_bytes(), &mut out).unwrap();
    let lines: Vec<Value> = String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(
        lines,
        [json!({"id": null, "ok": true, "failed": [val(&want)]})]
    );
    assert!(s.engine_mut().take_failures().is_empty());
}

/// The intent stops the scene and its commit fails: the error does not hide the scene.
#[test]
fn a_failed_request_names_the_scene_it_stopped() {
    let store = we_core::record::Shared::new(MemStore::new());
    let (e, want, people) = engine_with_a_failing_scene(store.clone(), Point::Resolve);
    let mut s = Server::new(e, false);
    let c = at_the_decision(&mut s, people[0]);
    store.0.borrow_mut().fail_next_appends(1);
    let req = json!({"op": "submit", "controller": c, "intent": {"choice": "wait"}});
    let got = s.handle(&req.to_string());
    assert_eq!(got[0]["error"]["code"], "commit_failed", "{got:?}");
    assert_eq!(got[0]["failed"], json!([val(&want)]), "{got:?}");
}

/// Leaves a number in the open scene that no snapshot can hold.
struct SpoilsTheScene;

impl Link for SpoilsTheScene {
    fn id(&self) -> LinkId {
        LinkId::Perception
    }
    fn before_inputs(&self, s: &mut Scene) -> Result<(), String> {
        s.air_bar = Some(f64::NAN);
        Ok(())
    }
}

/// A close refused by the snapshot, not by the store, says so.
#[test]
fn a_close_without_a_snapshot_has_the_snapshot_code() {
    let (mut e, _, people) = engine_with_a_failing_scene(MemStore::new(), Point::Resolve);
    // The scene is open but has run no moment yet: it runs on this registry instead.
    let links: Vec<Box<dyn Link>> = vec![Box::new(SpoilsTheScene)];
    e.set_links(Box::leak(Box::new(LinkRegistry::build(links).unwrap())));
    let mut s = Server::new(e, false);
    at_the_decision(&mut s, people[0]);
    for op in ["close", "quit"] {
        let got = s.handle(&json!({"op": op}).to_string());
        assert_eq!(got[0]["ok"], false, "{op}: {got:?}");
        assert_eq!(got[0]["error"]["code"], "snapshot", "{op}: {got:?}");
        assert!(!s.is_done(), "{op}: a session that did not close goes on");
    }
    let mut out: Vec<u8> = Vec::new();
    let err = run(&mut s, &mut std::io::empty(), &mut out).unwrap_err();
    assert_eq!(err.code, "snapshot", "{err}");
}

#[test]
fn events_of_an_unreadable_log_are_reported_and_delivered_later() {
    let subscribe = json!({"id": 1, "op": "subscribe"}).to_string();
    let advance = json!({"id": 2, "op": "advance", "span_ms": 5_400_000}).to_string();
    let waiting = json!({"id": 3, "op": "waiting"}).to_string();
    // The same session on a sound store.
    let mut sound = server(3, true);
    sound.handle(&subscribe);
    let want = sound.handle(&advance);
    assert!(want.len() > 1, "the advance commits events: {want:?}");

    let mut s = server_on(3, true, Unreadable::default());
    s.handle(&subscribe);
    let before = s.engine().head().0;
    set_broken(&s, true);
    let out = s.handle(&advance);
    let gap = json!({"event_error": {
        "code": "store",
        "detail": StoreError::Io("injected read failure".into()).to_string(),
        "from": before + 1,
        "to": s.engine().head().0,
    }});
    assert_eq!(out, [want[0].clone(), gap.clone()]);
    // Still due, and still reported, while the log stays unreadable.
    let out = s.handle(&waiting);
    assert_eq!(out[0]["ok"], true, "{out:?}");
    assert_eq!(out[1..], [gap]);
    // Readable again: every event of the range, once.
    set_broken(&s, false);
    assert_eq!(s.handle(&waiting)[1..], want[1..]);
    assert_eq!(s.handle(&waiting).len(), 1);
}

#[test]
fn a_subscribe_during_a_subscription_keeps_the_undelivered_rows_due() {
    let subscribe = json!({"id": 1, "op": "subscribe"}).to_string();
    let advance = json!({"id": 2, "op": "advance", "span_ms": 5_400_000}).to_string();
    let waiting = json!({"id": 3, "op": "waiting"}).to_string();
    // The same session on a sound store.
    let mut sound = server(3, true);
    sound.handle(&subscribe);
    let all = sound.handle(&advance);
    assert!(all.len() > 1, "the advance commits events: {all:?}");
    let kind = all[1]["event"]["kind"].as_str().unwrap();
    let want: Vec<Value> = all[1..]
        .iter()
        .filter(|v| v["event"]["kind"].as_str().unwrap().starts_with(kind))
        .cloned()
        .collect();

    let mut s = server_on(3, true, Unreadable::default());
    s.handle(&subscribe);
    let before = s.engine().head().0;
    set_broken(&s, true);
    let gap = s.handle(&advance)[1].clone();
    assert_eq!(gap["event_error"]["from"], before + 1, "{gap}");
    // New kinds: the rows are still due, and the response says from where.
    let narrow = json!({"id": 4, "op": "subscribe", "kinds": [kind]}).to_string();
    let out = s.handle(&narrow);
    assert_eq!(out[0]["from"], before + 1, "{out:?}");
    assert_eq!(out[1..], [gap]);
    // Readable again: the events of the range under the new kinds, once.
    set_broken(&s, false);
    assert_eq!(s.handle(&waiting)[1..], want[..]);
    assert_eq!(s.handle(&waiting).len(), 1);

    // An `unsubscribe` gives the undelivered rows up: the next subscription starts at the head.
    set_broken(&s, true);
    let out = s.handle(&advance);
    assert!(out[1].get("event_error").is_some(), "{out:?}");
    s.handle(&json!({"id": 5, "op": "unsubscribe"}).to_string());
    set_broken(&s, false);
    let out = s.handle(&subscribe);
    assert_eq!(out.len(), 1, "{out:?}");
    assert_eq!(out[0]["from"], s.engine().head().0 + 1);
}

#[test]
fn unreadable_save_points_are_a_store_error_not_an_empty_list() {
    let mut s = server_on(6, false, Unreadable::default());
    let made = s.handle(&json!({"op": "save_point"}).to_string());
    let seq = made[0]["seq"].as_u64().unwrap();
    for op in ["info", "save_points"] {
        let req = json!({"id": op, "op": op}).to_string();
        set_broken(&s, true);
        let out = s.handle(&req);
        assert_eq!(out[0]["ok"], false, "{op}: {out:?}");
        assert_eq!(out[0]["error"]["code"], "store", "{op}: {out:?}");
        set_broken(&s, false);
        let out = s.handle(&req);
        assert_eq!(out[0]["save_points"], json!([seq]), "{op}: {out:?}");
    }
}

/// The rows of a commit whose anchor could not be written are durable, so the request succeeds;
/// `info`, `close` and `quit` name the lag until a commit writes the anchor.
#[test]
fn an_anchor_that_could_not_be_written_is_named_until_it_catches_up() {
    let store = we_core::record::Shared::new(MemStore::new());
    let mut s = server_on(6, false, store.clone());
    let lag = json!("injected anchor write failure");
    let info = ask(&mut s, json!({"op": "info"}));
    assert_eq!(info.get("anchor_lag"), Some(&Value::Null), "{info}");
    store.0.borrow_mut().fail_next_anchor_writes(2);
    ask(&mut s, json!({"op": "save_point"}));
    assert_eq!(ask(&mut s, json!({"op": "info"}))["anchor_lag"], lag);
    assert_eq!(ask(&mut s, json!({"op": "close"}))["anchor_lag"], lag);
    let quit = ask(&mut s, json!({"op": "quit"}));
    assert_eq!(quit.get("anchor_lag"), Some(&Value::Null), "{quit}");
}

#[test]
fn looking_never_changes_the_world() {
    let mut s = server(5, true);
    let fp = s.engine().fingerprint().expect("fingerprint");
    let looks = [
        json!({"op": "hello"}),
        json!({"op": "info"}),
        json!({"op": "inspect", "select": "world"}),
        json!({"op": "inspect", "select": "people"}),
        json!({"op": "inspect", "select": "gaps"}),
        json!({"op": "events", "since": 1, "limit": 3}),
        json!({"op": "candidates"}),
        json!({"op": "waiting"}),
    ];
    for r in &looks {
        let out = s.handle(&r.to_string());
        assert_eq!(out[0]["ok"], true, "{r} -> {:?}", out);
    }
    assert_eq!(s.engine().fingerprint().expect("fingerprint"), fp);
}

#[test]
fn rollback_over_the_protocol_restores_the_fingerprint() {
    let mut s = server(6, false);
    let out = script(
        &mut s,
        &[
            json!({"id": 1, "op": "save_point"}),
            json!({"id": 2, "op": "fingerprint"}),
            json!({"id": 3, "op": "advance", "span_ms": 3_600_000}),
            json!({"id": 4, "op": "rollback", "to": 999}),
        ],
    );
    let seq = out[0]["seq"].as_u64().unwrap();
    assert_eq!(out[3]["error"]["code"], "not_kept");
    let back = s.handle(&json!({"id": 5, "op": "rollback", "to": seq}).to_string());
    assert_eq!(back[0]["ok"], true, "{back:?}");
    // The save point's own mark row is the fingerprint after the commit; the clock is back.
    assert_eq!(back[0]["now"], out[1]["now"]);
    assert_eq!(back[0]["fingerprint"], out[1]["fingerprint"]);
}

/// A save point of another build is named by its own code, not the general `rollback`, and the
/// refused request leaves the world and the record as they were (ARCHITECTURE.md 10.2, s05 8.10).
#[test]
fn rollback_over_the_protocol_names_a_save_point_of_another_build() {
    let other_names = "5a".repeat(16);
    let older = SNAPSHOT_FORMAT - 1;
    let cases = [
        (
            "names_generator",
            json!(other_names),
            "names_generator",
            other_names.clone(),
        ),
        (
            "format",
            json!(older),
            "version_mismatch",
            format!("snapshot format {older}"),
        ),
    ];
    for (key, value, code, named) in cases {
        // The save point is the genesis snapshot with one stamp changed; the current snapshot
        // stays one of this build, so the world itself opens.
        let mut record = Record::open(server(6, false).into_engine().into_store()).unwrap();
        let current = record
            .load_snapshot()
            .unwrap()
            .expect("genesis writes a snapshot");
        let mut snap: Value = serde_json::from_slice(&current).unwrap();
        assert_ne!(snap[key], value, "{key}: the stamp is changed");
        snap[key] = value;
        let bytes = canon::to_canon_bytes(&snap).unwrap();
        let seq = record
            .commit(Some(SnapshotWrite { bytes, keep: true }))
            .unwrap()
            .seq;
        record
            .commit(Some(SnapshotWrite {
                bytes: current,
                keep: false,
            }))
            .unwrap();
        let e = Engine::open(record.into_store(), None).unwrap();
        let mut s = Server::new(e, false);

        let out = script(
            &mut s,
            &[
                json!({"op": "save_points"}),
                json!({"op": "fingerprint"}),
                json!({"op": "rollback", "to": seq.0}),
                json!({"op": "fingerprint"}),
            ],
        );
        assert_eq!(out[0]["save_points"], json!([seq.0]), "{key}: {out:?}");
        assert_eq!(out[2]["ok"], false, "{key}: {out:?}");
        assert_eq!(out[2]["error"]["code"], code, "{key}: {out:?}");
        let detail = out[2]["error"]["detail"].as_str().expect("a detail");
        assert!(detail.contains(&named), "{key}: {detail}");
        // Head, clock and fingerprint.
        assert_eq!(out[1]["ok"], true, "{key}: {out:?}");
        assert_eq!(out[3], out[1], "{key}: a refused rollback changes nothing");
    }
}

/// Sends one request that must succeed; its response.
fn ask<S: EventStore>(s: &mut Server<S>, req: Value) -> Value {
    let out = s.handle(&req.to_string()).swap_remove(0);
    assert_eq!(out["ok"], true, "{req} -> {out}");
    out
}

/// The first two people that can be embodied.
fn two_people<S: EventStore>(s: &mut Server<S>) -> [Value; 2] {
    let out = ask(s, json!({"op": "candidates", "filter": {"limit": 2}}));
    [0, 1].map(|i: usize| out["people"][i]["person"].clone())
}

/// Attaches `who` as controller 1 and steps up to its first decision; the step response.
fn attach_and_step<S: EventStore>(s: &mut Server<S>, who: &Value) -> Value {
    let c = ask(s, json!({"op": "attach", "person": who}));
    assert_eq!(c["controller"], 1, "{c}");
    let r = ask(s, json!({"op": "step", "budget_ms": 3_600_000}));
    assert_eq!(r["stopped"], "need_decision", "{r}");
    assert_eq!(r["waiting"], json!([1]), "{r}");
    r
}

/// `Deferred` rows on the live line.
fn deferrals<S: EventStore>(s: &Server<S>) -> usize {
    let evs = s.engine().god().events_of::<WorldEvent>().unwrap();
    evs.iter()
        .filter(|w| matches!(w, WorldEvent::Deferred { .. }))
        .count()
}

/// The controller counter goes back with the world, so controller 1 of the abandoned line and
/// controller 1 of the restored one are different sessions: the new one is asked first.
#[test]
fn a_rollback_forgets_who_was_waiting_on_the_abandoned_line() {
    let mut s = server(6, false);
    let [a, b] = two_people(&mut s);
    let seq = ask(&mut s, json!({"op": "save_point"}))["seq"].clone();
    attach_and_step(&mut s, &a);
    ask(&mut s, json!({"op": "rollback", "to": seq}));
    let step = attach_and_step(&mut s, &b);
    assert_eq!(deferrals(&s), 0);

    // The same requests without the abandoned line give the same world.
    let mut straight = server(6, false);
    ask(&mut straight, json!({"op": "save_point"}));
    assert_eq!(attach_and_step(&mut straight, &b), step);
    assert_eq!(
        s.engine().fingerprint().expect("fingerprint"),
        straight.engine().fingerprint().expect("fingerprint")
    );
}

/// The world is on the restored line even when the commit of the `RolledBack` row fails.
#[test]
fn a_rollback_whose_last_commit_fails_forgets_the_abandoned_line_too() {
    let mut s = server_on(6, false, FailsLater::default());
    let [a, b] = two_people(&mut s);
    let seq = ask(&mut s, json!({"op": "save_point"}))["seq"].clone();
    attach_and_step(&mut s, &a);
    // The rewind is appended, the `RolledBack` row after it is not.
    s.engine().record().store().fail_after.set(Some(1));
    let out = s.handle(&json!({"op": "rollback", "to": seq}).to_string());
    assert_eq!(out[0]["error"]["code"], "commit_failed", "{out:?}");
    assert!(s.engine().waiting().is_empty(), "the world went back");
    attach_and_step(&mut s, &b);
    assert_eq!(deferrals(&s), 0);
}

/// A refused rollback stays on the line: the controller that was asked and did not answer is
/// still deferred by the next step.
#[test]
fn a_refused_rollback_keeps_who_was_waiting() {
    let mut s = server(6, false);
    let [a, _] = two_people(&mut s);
    attach_and_step(&mut s, &a);
    let out = s.handle(&json!({"op": "rollback", "to": 999}).to_string());
    assert_eq!(out[0]["error"]["code"], "not_kept", "{out:?}");
    ask(&mut s, json!({"op": "step"}));
    assert_eq!(deferrals(&s), 1);
}

/// The last decision of a scene resolves its moment inside the request, so who leaves the scene
/// with it is on his way out. He is asked at the arrival: no step takes his answered decision for a missed
/// one, and each leaves him where he went.
#[test]
fn who_left_a_scene_is_asked_again_before_he_is_deferred() {
    // The decision of the one who stays, and the deferrals he chose.
    for (last, deferred) in [
        (
            json!({"op": "submit", "controller": 2, "intent": {"choice": "wait"}}),
            0,
        ),
        (json!({"op": "wait", "controller": 2, "span_ms": 60_000}), 0),
        (json!({"op": "defer", "controller": 2}), 1),
    ] {
        let mut s = server(6, true);
        let cast: Vec<ActorId> = s
            .engine()
            .candidates(&BodyFilter {
                limit: 2,
                ..BodyFilter::default()
            })
            .into_iter()
            .map(|c| ActorId::Person(c.person))
            .collect();
        let place_of = |s: &Server<MemStore>, a| s.engine().god().state().whereabouts.bound_for(a);
        let place = place_of(&s, cast[0]).expect("a placed person");
        for (i, a) in cast.iter().enumerate() {
            let who = person_text(a.person().expect("a person"));
            let c = ask(&mut s, json!({"op": "attach", "person": who}));
            assert_eq!(c["controller"], i + 1, "{c}");
        }
        let roles: Vec<Value> = cast
            .iter()
            .map(|a| json!({"actor": val(a), "tier": "lead"}))
            .collect();
        let spec = json!({
            "key": "t.pair",
            "kind": "daily",
            "place": val(&place),
            "start": val(&s.engine().now()),
            "step": 30_000,
            "cast": roles,
            "ends": [],
            "max_moments": 20,
        });
        ask(&mut s, json!({"op": "open_scene", "spec": spec}));
        let r = ask(&mut s, json!({"op": "step", "budget_ms": 0}));
        assert_eq!(r["waiting"], json!([1, 2]), "{r}");

        let obs = ask(&mut s, json!({"op": "observe", "controller": 1}));
        let menu = obs["observation"]["menu"].as_array().expect("a menu");
        let exit = menu
            .iter()
            .find(|m| m["verb"] == "leave" && !m["target"].is_null());
        let exit = exit.expect("an exit")["id"].clone();
        ask(
            &mut s,
            json!({"op": "submit", "controller": 1, "intent": {"choice": {"move": exit}}}),
        );
        ask(&mut s, last.clone());
        let outside = place_of(&s, cast[0]);
        assert!(outside.is_some_and(|p| p != place), "{last}: he left");

        // The way out takes its time: he is asked when he is there, and nobody deferred him meanwhile.
        let mut asked = false;
        for _ in 0..20 {
            let r = ask(&mut s, json!({"op": "step", "budget_ms": 600_000}));
            let waiting = r["waiting"].as_array().expect("who waits").clone();
            if waiting.contains(&json!(1)) {
                asked = true;
                break;
            }
            if waiting.contains(&json!(2)) {
                ask(
                    &mut s,
                    json!({"op": "submit", "controller": 2, "intent": {"choice": "wait"}}),
                );
            }
        }
        assert!(asked, "{last}: he is asked again");
        assert_eq!(deferrals(&s), deferred, "{last}");
        assert_eq!(place_of(&s, cast[0]), outside, "{last}");
        // Who does not answer the new report is deferred by the next step, as always.
        ask(&mut s, json!({"op": "step", "budget_ms": 0}));
        assert!(deferrals(&s) > deferred, "{last}");
    }
}

/// Runs a whole session on `input`; its response lines.
fn session<S: EventStore>(s: &mut Server<S>, mut input: &[u8]) -> Vec<Value> {
    let mut out: Vec<u8> = Vec::new();
    run(s, &mut input, &mut out).unwrap();
    String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[test]
fn a_line_that_is_not_utf8_is_answered_and_the_session_goes_on() {
    let store = Shared::new(MemStore::new());
    let mut s = server_on(6, false, store.clone());
    let [a, _] = two_people(&mut s);
    let mut input = json!({"id": 1, "op": "attach", "person": a})
        .to_string()
        .into_bytes();
    input.extend_from_slice(b"\n\xff\xfe\n{\"id\":2,\"op\":\"info\"}\n");
    let got = session(&mut s, &input);
    assert_eq!(got.len(), 3, "{got:?}");
    assert_eq!(got[0]["ok"], true, "{got:?}");
    assert_eq!(
        (&got[1]["id"], &got[1]["error"]["code"]),
        (&Value::Null, &json!("bad_json")),
        "{got:?}"
    );
    assert_eq!(
        (&got[2]["id"], &got[2]["ok"]),
        (&json!(2), &json!(true)),
        "{got:?}"
    );
    assert_eq!(
        got[2]["sessions"].as_array().map(Vec::len),
        Some(1),
        "{got:?}"
    );
    // The end of the input closed the world: the session is in the save.
    drop(s);
    let again = Engine::open(store, None).unwrap();
    assert_eq!(again.sessions().len(), 1);
}

/// An output that breaks after its first line.
#[derive(Default)]
struct OneLine {
    lines: usize,
}

impl Write for OneLine {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.lines > 0 {
            return Err(std::io::Error::other("output closed"));
        }
        self.lines += buf.iter().filter(|b| **b == b'\n').count();
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_broken_output_still_closes_the_world() {
    let store = Shared::new(MemStore::new());
    let mut s = server_on(6, false, store.clone());
    let [a, _] = two_people(&mut s);
    let input = format!(
        "{}\n{}\n",
        json!({"op": "attach", "person": a}),
        json!({"op": "info"})
    );
    let err = run(&mut s, &mut input.as_bytes(), &mut OneLine::default()).unwrap_err();
    assert_eq!(err.code, "io", "{err}");
    assert!(err.detail.contains("output closed"), "{err}");
    drop(s);
    let again = Engine::open(store, None).unwrap();
    assert_eq!(again.sessions().len(), 1);
}

#[test]
fn an_unknown_field_is_refused_before_anything_runs() {
    let mut s = server(6, true);
    let (head, now) = (s.engine().head(), s.engine().now());
    for (req, key) in [
        (json!({"op": "step", "budgetms": 5}), "budgetms"),
        (json!({"op": "save_point", "x": 1}), "\"x\""),
    ] {
        let out = s.handle(&req.to_string());
        assert_eq!(out[0]["error"]["code"], "bad_request", "{out:?}");
        assert!(
            out[0]["error"]["detail"].as_str().unwrap().contains(key),
            "{out:?}"
        );
        assert_eq!((s.engine().head(), s.engine().now()), (head, now), "{req}");
    }
    assert_eq!(
        ask(&mut s, json!({"op": "save_points"}))["save_points"],
        json!([])
    );
    let out = s.handle(&json!({"op": "inspect", "selct": "people"}).to_string());
    assert_eq!(out[0]["error"]["code"], "bad_selector", "{out:?}");
    // Two ways to name one person are one too many.
    let [a, _] = two_people(&mut s);
    ask(&mut s, json!({"op": "attach", "person": a}));
    let out = s.handle(&json!({"op": "day_plan", "controller": 1, "person": a}).to_string());
    assert_eq!(out[0]["error"]["code"], "bad_request", "{out:?}");
    // No operation was forgotten; the fields of `inspect` are those of its selector.
    for op in OPS.iter().chain(GOD_OPS).filter(|op| **op != "inspect") {
        assert!(fields_of(op).is_some(), "{op}");
    }
}

#[test]
fn an_advance_to_the_past_is_refused() {
    let mut s = server(6, false);
    ask(&mut s, json!({"op": "advance", "span_ms": 600_000}));
    let t = s.engine().now().minute().0;
    let out = s.handle(&json!({"op": "advance", "until": format!("m{}", t - 1)}).to_string());
    assert_eq!(out[0]["error"]["code"], "past_target", "{out:?}");
    assert_eq!(s.engine().now(), Instant::at_minute(t));
    for (until, now) in [(t, t), (t + 5, t + 5)] {
        ask(
            &mut s,
            json!({"op": "advance", "until": format!("m{until}")}),
        );
        assert_eq!(s.engine().now(), Instant::at_minute(now));
    }
}

#[test]
fn serve_and_inspect_name_the_same_people_and_places() {
    let mut s = server(6, true);
    let info = ask(&mut s, json!({"op": "info"}))["info"].clone();
    let world = ask(&mut s, json!({"op": "inspect", "select": "world"}));
    assert_eq!(world["result"]["info"], info);
    let head = info["head"].as_str().expect("the head of a household");
    assert!(head.starts_with("p_"), "{info}");
    assert!(
        info["home_site"].as_str().unwrap().starts_with("s_"),
        "{info}"
    );
    let got = ask(&mut s, json!({"op": "attach", "person": head}));
    assert_eq!(got["person"], head, "{got}");
}

#[test]
fn open_sessions_are_listed_by_mode() {
    let store = Shared::new(MemStore::new());
    let mut s = server_on(6, false, store.clone());
    let [a, b] = two_people(&mut s);
    ask(&mut s, json!({"op": "attach", "person": a}));
    ask(
        &mut s,
        json!({"op": "attach", "person": b, "autopilot": true}),
    );
    let r = ask(&mut s, json!({"op": "step", "budget_ms": 3_600_000}));
    assert_eq!(r["waiting"], json!([1]), "{r}");
    ask(&mut s, json!({"op": "defer", "controller": 1}));
    let of_a = json!({"controller": 1, "person": a, "mode": "deferred", "died": false});
    let of_b = json!({"controller": 2, "person": b, "mode": "autopilot", "died": false});
    assert_eq!(
        ask(&mut s, json!({"op": "info"}))["sessions"],
        json!([of_a, of_b])
    );
    ask(&mut s, json!({"op": "quit"}));
    drop(s);
    let mut s = Server::new(Engine::open(store, None).unwrap(), false);
    let listed = ask(&mut s, json!({"op": "info"}))["sessions"].clone();
    assert_eq!(listed, json!([of_a, of_b]));
    ask(
        &mut s,
        json!({"op": "detach", "controller": listed[0]["controller"]}),
    );
    assert_eq!(
        ask(&mut s, json!({"op": "info"}))["sessions"],
        json!([of_b])
    );
}

/// `wait` answers a question. Without one it changes nothing, and the answer says why.
#[test]
fn a_wait_that_nobody_asked_for_is_refused() {
    let mut s = server(6, false);
    let [a, _] = two_people(&mut s);
    attach_and_step(&mut s, &a);
    ask(
        &mut s,
        json!({"op": "wait", "controller": 1, "span_ms": 21_600_000}),
    );
    let refused = |s: &mut Server<MemStore>, code: &str| {
        let before = (s.engine().waiting(), s.engine().now(), s.engine().head());
        for op in ["wait", "defer"] {
            let out = s.handle(&json!({"op": op, "controller": 1}).to_string());
            assert_eq!(out[0]["error"]["code"], code, "{op}: {out:?}");
        }
        assert_eq!(
            (s.engine().waiting(), s.engine().now(), s.engine().head()),
            before
        );
    };
    refused(&mut s, "not_asked");
    ask(
        &mut s,
        json!({"op": "autopilot", "controller": 1, "on": true}),
    );
    refused(&mut s, "autopilot");
}

#[test]
fn the_adult_filter_bounds_the_age() {
    let f = FilterIn {
        adult: Some(true),
        min_age: Some(10.0),
        ..FilterIn::default()
    }
    .filter();
    assert_eq!(f.min_age, Some(ADULT_YEARS));
    let f = FilterIn {
        adult: Some(false),
        ..FilterIn::default()
    }
    .filter();
    assert!(f.max_age.unwrap() < ADULT_YEARS);
    let f: FilterIn = serde_json::from_value(json!({"site": "s_1_0", "limit": 5})).unwrap();
    assert_eq!(f.filter().limit, 5);
    assert!(serde_json::from_value::<FilterIn>(json!({"colour": 1})).is_err());
}

#[test]
fn god_only_ops_are_refused_without_god() {
    let mut s = server(7, false);
    for op in GOD_OPS {
        let out = s.handle(&json!({"id": op, "op": op}).to_string());
        assert_eq!(out[0]["error"]["code"], "god_only", "{op}");
        assert_eq!(out[0]["id"], *op);
    }
    let out = s.handle(&json!({"op": "day_plan", "person": 1}).to_string());
    assert_eq!(out[0]["error"]["code"], "god_only");
}

#[test]
fn a_failed_journal_commit_is_a_protocol_error_until_a_commit_succeeds() {
    let store = Shared::new(MemStore::new());
    let spec = we_contracts::genesis::GenesisSpec {
        persons: 3,
        ..Default::default()
    };
    let e = Engine::genesis(
        we_core::id::WorldSeed(3),
        &spec,
        EngineConfig::bare(),
        store.clone(),
    )
    .unwrap();
    let mut s = Server::new(e, false);
    let ok = s.handle(&json!({"id": 1, "op": "advance", "span_ms": 600_000}).to_string());
    assert_eq!(ok[0]["ok"], true, "{ok:?}");
    let head = s.engine().head();
    // The advance moves the world but its commit fails; the step after it retries the commit
    // first and is refused while the store still fails.
    store.0.borrow_mut().fail_next_appends(2);
    for req in [
        json!({"id": 2, "op": "advance", "span_ms": 600_000}),
        json!({"id": 3, "op": "step", "budget_ms": 600_000}),
    ] {
        let op = req["op"].clone();
        let out = s.handle(&req.to_string());
        assert_eq!(out[0]["ok"], false, "{op}: {out:?}");
        assert_eq!(out[0]["error"]["code"], "commit_failed", "{op}: {out:?}");
    }
    assert_eq!(s.engine().head(), head);
    // The store works again: the next step commits the kept rows, then runs.
    let out = s.handle(&json!({"id": 4, "op": "step", "budget_ms": 600_000}).to_string());
    assert_eq!(out[0]["ok"], true, "{out:?}");
    assert!(s.engine().head() > head);
    assert!(s.engine().degraded().is_none());
}
