//! Ledger cases ported from s02 section 6 (structural; ids are this engine's own).

#![allow(clippy::unwrap_used)]

use serde_json::json;
use we_core::canon::patch::PatchOp;
use we_core::canon::{Hash128, Versions};
use we_core::event::Scope;
use we_core::id::{EventSeq, PersonId, PlanetId, WorldSeed};
use we_core::error::CoreError;
use we_core::ledger::{
    ledger_formula_id, person_formula_id, EntityKind, IdentityRow, Ledger, LedgerError, LedgerId, Natural, Prepared,
};
use we_core::rng::Stream;
use we_core::record::{EventStore, MemStore, Record, RowBody, Shared, SnapshotWrite};
use we_core::time::{Instant, MINUTES_PER_YEAR};

const SEED: WorldSeed = WorldSeed(42);

fn versions() -> Versions {
    Versions { format: 1, engine: "g".into(), rng: 1, data: Hash128::ZERO }
}

fn nat(v: serde_json::Value) -> Natural {
    serde_json::from_value(v).unwrap()
}

fn setup() -> (Record<MemStore>, Ledger) {
    let mut r = Record::open(MemStore::with_manifest(versions())).unwrap();
    r.stamp(versions()).unwrap();
    let l = Ledger::load(SEED, &r).unwrap();
    (r, l)
}

fn at(m: i64) -> Instant {
    Instant::at_minute(m)
}

fn promote(r: &mut Record<MemStore>, l: &mut Ledger, n: serde_json::Value, doc: serde_json::Value, m: i64) -> LedgerId {
    let p = l.prepare_promote(EntityKind::Person, nat(n), None, doc, None, at(m)).unwrap();
    l.write(r, p).unwrap().id.unwrap()
}

fn edit(r: &mut Record<MemStore>, l: &mut Ledger, key: &str, id: LedgerId, rev: u64, ops: Vec<PatchOp>, m: i64) -> Result<we_core::ledger::Written, LedgerError> {
    let p = l.prepare_edit(key, id, rev, ops, at(m))?;
    l.write(r, p).map_err(|e| match e {
        we_core::error::CoreError::Ledger(x) => x,
        other => panic!("{other:?}"),
    })
}

fn replace(path: &str, v: serde_json::Value) -> PatchOp {
    PatchOp::Replace { path: path.into(), value: v }
}

#[test]
fn peek_is_stable_and_writes_nothing() {
    let (r, l) = setup();
    let n = nat(json!(["mass", 3, 17]));
    let a = l.peek(EntityKind::Person, &n, None).unwrap();
    let b = l.peek(EntityKind::Person, &n, None).unwrap();
    assert_eq!(a, b);
    assert_eq!(r.head().seq, EventSeq(1));
    // the promoted person's ledger id is a derived PersonId
    assert_eq!(a.text(EntityKind::Person), PersonId(a.0).to_string());
    assert!(a.0 >> 63 == 0);
    // kinds and planets give different ids
    let t = l.peek(EntityKind::Thing, &n, None).unwrap();
    let p1 = l.peek(EntityKind::Person, &n, Some(PlanetId(1))).unwrap();
    let p2 = l.peek(EntityKind::Person, &n, Some(PlanetId(2))).unwrap();
    assert!(a != t && a != p1 && p1 != p2);
    // another seed, another id
    let other = Ledger::load(WorldSeed(43), &r).unwrap();
    assert_ne!(other.peek(EntityKind::Person, &n, None).unwrap(), a);
}

#[test]
fn promote_known_alias() {
    let (mut r, mut l) = setup();
    let peeked = l.peek(EntityKind::Person, &nat(json!(["mass", 3, 17])), None).unwrap();
    let who = promote(&mut r, &mut l, json!(["mass", 3, 17]), json!({"hp": 5}), 10);
    assert_eq!(who, peeked);
    let rows = r.head().seq;
    // known key: same id, nothing written
    let again = promote(&mut r, &mut l, json!(["mass", 3, 17]), json!({"hp": 5}), 11);
    assert_eq!(again, who);
    assert_eq!(r.head().seq, rows);
    // with another document: refused
    assert!(matches!(
        l.prepare_promote(EntityKind::Person, nat(json!(["mass", 3, 17])), None, json!({"hp": 6}), None, at(11)),
        Err(LedgerError::IdCollision(_))
    ));
    // alias
    let p = l.prepare_promote(EntityKind::Person, nat(json!(["contact", "c1"])), None, json!(null), Some(who), at(12)).unwrap();
    assert_eq!(l.write(&mut r, p).unwrap().id, Some(who));
    assert_eq!(l.peek(EntityKind::Person, &nat(json!(["contact", "c1"])), None).unwrap(), who);
    // aliasing that contact to another person: refused (the current target has history)
    let other = promote(&mut r, &mut l, json!(["mass", 9]), json!(null), 13);
    assert!(matches!(
        l.prepare_promote(EntityKind::Person, nat(json!(["contact", "c1"])), None, json!(null), Some(other), at(14)),
        Err(LedgerError::HasHistory(_))
    ));
    // after reopen
    let l2 = Ledger::load(SEED, &r).unwrap();
    assert_eq!(l2.state().known(EntityKind::Person, &nat(json!(["contact", "c1"])), None), Some(who));
    assert_eq!(l2.state().digest(), l.state().digest());
    assert!(r.verify().ok);
}

#[test]
fn natural_keys_are_strict() {
    let (_, l) = setup();
    for bad in [json!(["x", 1.0]), json!(["x", true]), json!([]), json!(["x", null]), json!(""), json!(["x", []])] {
        let parsed: Result<Natural, _> = serde_json::from_value(bad.clone());
        if let Ok(n) = parsed {
            assert_eq!(l.peek(EntityKind::Person, &n, None), Err(LedgerError::BadNatural), "{bad}");
        }
    }
}

#[test]
fn conflict_repeat_and_ops() {
    let (mut r, mut l) = setup();
    let who = promote(&mut r, &mut l, json!(["mass", 3, 17]), json!({"hp": 5}), 10);
    let w = edit(&mut r, &mut l, "e1", who, 0, vec![replace("/hp", json!(4))], 20).unwrap();
    assert_eq!(w.result.rev, Some(1));
    let seq = w.result.seq;
    // conflict detected before write
    let before = r.head();
    assert!(matches!(edit(&mut r, &mut l, "e2", who, 0, vec![replace("/hp", json!(1))], 21), Err(LedgerError::Conflict { expected: 0, actual: 1, .. })));
    assert_eq!(r.head(), before);
    assert_eq!(l.state().entity(who).unwrap().doc, json!({"hp": 4}));
    // repeat: same key, same content, later minute -> not applied, same seq, nothing written
    let rep = edit(&mut r, &mut l, "e1", who, 0, vec![replace("/hp", json!(4))], 99).unwrap();
    assert_eq!((rep.result.applied, rep.result.seq), (false, seq));
    assert_eq!(r.head(), before);
    // also after reopen
    let mut l2 = Ledger::load(SEED, &r).unwrap();
    let rep = edit(&mut r, &mut l2, "e1", who, 0, vec![replace("/hp", json!(4))], 100).unwrap();
    assert!(!rep.result.applied);
    // same key, different content: refused
    assert!(matches!(edit(&mut r, &mut l, "e1", who, 1, vec![replace("/hp", json!(3))], 30), Err(LedgerError::KeyReused(_))));
    // only 4 ops: move/copy are not parseable; replace at root refused; rev stays
    assert!(serde_json::from_value::<PatchOp>(json!({"op": "move", "from": "/hp", "path": "/x"})).is_err());
    assert!(edit(&mut r, &mut l, "e3", who, 1, vec![replace("", json!({}))], 30).is_err());
    // atomic patch
    assert!(edit(&mut r, &mut l, "e4", who, 1, vec![replace("/hp", json!(1)), PatchOp::Test { path: "/hp".into(), value: json!(99) }], 30).is_err());
    assert!(edit(&mut r, &mut l, "e5", who, 1, vec![PatchOp::Add { path: "/new".into(), value: json!(1) }, PatchOp::Add { path: "/hp/x".into(), value: json!(1) }], 30).is_err());
    assert_eq!(l.state().entity(who).unwrap().doc, json!({"hp": 4}));
    assert_eq!(l.state().entity(who).unwrap().rev, 1);
    // no-op patch keeps the revision
    let w = edit(&mut r, &mut l, "e6", who, 1, vec![PatchOp::Test { path: "/hp".into(), value: json!(4) }], 31).unwrap();
    assert!(w.result.applied);
    assert_eq!(l.state().entity(who).unwrap().rev, 1);
    let w = edit(&mut r, &mut l, "e7", who, 1, vec![replace("/hp", json!(4))], 31).unwrap();
    assert_eq!(w.result.rev, Some(1));
    // edit earlier than the entity's last effective edit
    assert_eq!(edit(&mut r, &mut l, "e8", who, 1, vec![replace("/hp", json!(2))], 5).unwrap_err(), LedgerError::NotMonotonic);
    assert!(r.verify().ok);
}

#[test]
fn seal_rules() {
    let (mut r, mut l) = setup();
    let who = promote(&mut r, &mut l, json!(["mass", 1]), json!({"hp": 5}), 10);
    r.commit(Some(SnapshotWrite { bytes: b"{}".to_vec(), keep: true })).unwrap();
    let early_point = r.head().seq;
    let p = l.prepare_seal(at(100)).unwrap();
    l.write(&mut r, p).unwrap();
    assert!(matches!(l.prepare_edit("a", who, 0, vec![replace("/hp", json!(1))], at(99)), Err(LedgerError::Sealed(_))));
    assert!(l.prepare_edit("a", who, 0, vec![replace("/hp", json!(1))], at(100)).is_ok());
    assert!(matches!(l.prepare_promote(EntityKind::Person, nat(json!(["m", 2])), None, json!(null), None, at(99)), Err(LedgerError::Sealed(_))));
    assert!(matches!(l.prepare_promote(EntityKind::Person, nat(json!(["m", 3])), None, json!(null), Some(who), at(99)), Err(LedgerError::Sealed(_))));
    assert_eq!(l.prepare_seal(at(99)), Err(LedgerError::NotMonotonic));
    assert!(matches!(l.prepare_fold("f", Scope::World, 3, at(50), at(150)), Err(LedgerError::Sealed(_))));
    assert!(l.check_branch(early_point).is_err());
    assert!(matches!(r.rewind(early_point, at(200)), Err(we_core::record::StoreError::BeforeSeal)));
}

#[test]
fn branch_and_lineage() {
    let (mut r, mut l) = setup();
    let who = promote(&mut r, &mut l, json!(["mass", 3, 17]), json!({"hp": 5}), 10);
    r.commit(Some(SnapshotWrite { bytes: b"{\"p\":1}".to_vec(), keep: true })).unwrap();
    let p1 = r.head().seq;
    edit(&mut r, &mut l, "hit", who, 0, vec![replace("/hp", json!(1))], 20).unwrap();
    let born_late = promote(&mut r, &mut l, json!(["late"]), json!(null), 21);
    r.commit(Some(SnapshotWrite { bytes: b"{\"p\":2}".to_vec(), keep: true })).unwrap();
    let p2 = r.head().seq;
    let rows_before = r.head().seq.0;
    // branch back to p1
    l.check_branch(p1).unwrap();
    let state = r.rewind(p1, at(30)).unwrap();
    assert_eq!(state, b"{\"p\":1}".to_vec());
    assert_eq!(r.head().seq.0, rows_before + 2);
    assert_eq!(r.load_snapshot().unwrap().unwrap(), state);
    assert!(matches!(l.committed(r.head().seq, &RowBody::Branch { to: p1 }), Err(LedgerError::Chain(_))));
    l.sync(&r).unwrap();
    assert_eq!(l.state().entity(who).unwrap().doc, json!({"hp": 5}));
    assert_eq!(l.state().entity(who).unwrap().rev, 0);
    assert!(l.state().entity(born_late).is_none());
    // abandoned key reusable on the new branch
    let w = edit(&mut r, &mut l, "hit", who, 0, vec![replace("/hp", json!(2))], 31).unwrap();
    assert!(w.result.applied);
    assert!(r.verify().ok);
    // return to the abandoned branch restores its edits and entities, also after reopen
    r.rewind(p2, at(40)).unwrap();
    let l3 = Ledger::load(SEED, &r).unwrap();
    assert_eq!(l3.state().entity(who).unwrap().doc, json!({"hp": 1}));
    assert_eq!(l3.state().entity(who).unwrap().rev, 1);
    assert!(l3.state().entity(born_late).is_some());
    // preview of a point
    let at_p1 = Ledger::at_point(&r, p1).unwrap();
    assert_eq!(at_p1.entity(who).unwrap().rev, 0);
    // only kept snapshots are branch targets
    assert!(r.rewind(EventSeq(2), at(50)).is_err());
}

#[test]
fn two_instances_and_tampering() {
    let shared = Shared::new(MemStore::with_manifest(versions()));
    let mut ra = Record::open(shared.clone()).unwrap();
    ra.stamp(versions()).unwrap();
    let mut la = Ledger::load(SEED, &ra).unwrap();
    let p = la.prepare_promote(EntityKind::Person, nat(json!(["mass", 1])), None, json!({"hp": 5}), None, at(1)).unwrap();
    let who = la.write(&mut ra, p).unwrap().id.unwrap();
    let mut rb = Record::open(shared.clone()).unwrap();
    let mut lb = Ledger::load(SEED, &rb).unwrap();
    let p = la.prepare_edit("a", who, 0, vec![replace("/hp", json!(4))], at(2)).unwrap();
    la.write(&mut ra, p).unwrap();
    // b is stale: its prepared edit passes locally but the commit is refused
    let p = lb.prepare_edit("b", who, 0, vec![replace("/hp", json!(3))], at(3)).unwrap();
    assert!(lb.write(&mut rb, p).is_err());
    // reopen (dropping the stale pending row) + sync: b now sees the conflict
    let mut rb = Record::open(shared.clone()).unwrap();
    lb.sync(&rb).unwrap();
    assert!(matches!(lb.prepare_edit("b", who, 0, vec![replace("/hp", json!(3))], at(3)), Err(LedgerError::Conflict { .. })));
    assert!(lb.prepare_edit("b", who, 1, vec![replace("/hp", json!(3))], at(3)).is_ok());
    let p = lb.prepare_edit("b", who, 1, vec![replace("/hp", json!(3))], at(3)).unwrap();
    lb.write(&mut rb, p).unwrap();
    // tampered edit row: opening the ledger fails with a chain error
    let mut store = shared.0.borrow().clone();
    let seq = EventSeq(3);
    store.tamper_row(seq, |row| {
        if let RowBody::Edit(e) = &mut row.body {
            e.patch = vec![replace("/hp", json!(999))];
        }
    });
    let rt = Record::open(store).unwrap();
    assert!(matches!(Ledger::load(SEED, &rt), Err(LedgerError::Chain(EventSeq(3)))));
}

#[test]
fn merge_empty_id() {
    let (mut r, mut l) = setup();
    let empty = promote(&mut r, &mut l, json!(["stranger", 1]), json!(null), 1);
    let target = promote(&mut r, &mut l, json!(["mass", 7]), json!({"hp": 2}), 2);
    let p = l.prepare_promote(EntityKind::Person, nat(json!(["stranger", 1])), None, json!(null), Some(target), at(3)).unwrap();
    match &p {
        Prepared::Write(RowBody::Identity(row)) => assert_eq!(row.merged, Some(empty)),
        other => panic!("{other:?}"),
    }
    l.write(&mut r, p).unwrap();
    assert_eq!(l.peek(EntityKind::Person, &nat(json!(["stranger", 1])), None).unwrap(), target);
    assert_eq!(l.state().entity(empty).unwrap().id, target, "old id resolves to the target");
    assert_eq!(l.state().resolve(empty), target);
    assert!(l.state().entities().all(|e| e.id != empty));
    // an id with history is not merged
    promote(&mut r, &mut l, json!(["h", 1]), json!({"x": 1}), 4);
    assert!(matches!(
        l.prepare_promote(EntityKind::Person, nat(json!(["h", 1])), None, json!(null), Some(target), at(5)),
        Err(LedgerError::HasHistory(_))
    ));
    let l2 = Ledger::load(SEED, &r).unwrap();
    assert_eq!(l2.state().digest(), l.state().digest());
}

#[test]
fn addresses() {
    let (mut r, mut l) = setup();
    let planet = Some(PlanetId(77));
    for bad in [json!(["left key", 3]), json!([[1, 2], "x"]), json!([[1, 2], -1])] {
        assert_eq!(
            l.prepare_promote(EntityKind::Address, nat(bad.clone()), planet, json!(null), None, at(1)),
            Err(LedgerError::BadAddress),
            "{bad}"
        );
    }
    assert_eq!(l.prepare_promote(EntityKind::Address, nat(json!([[1, 2], 3])), None, json!(null), None, at(1)), Err(LedgerError::BadAddress));
    assert_eq!(l.prepare_promote(EntityKind::Address, nat(json!([[1, 2], 3])), planet, json!({"population": 5}), None, at(1)), Err(LedgerError::BadAddress));
    let p = l.prepare_promote(EntityKind::Address, nat(json!([[1, 2], 3])), planet, json!({"name": "Ford"}), None, at(1)).unwrap();
    let a = l.write(&mut r, p).unwrap().id.unwrap();
    let t0 = l.state().map_token(PlanetId(77));
    assert!(t0.0 > 0);
    // formula fields can never be overridden
    assert_eq!(l.prepare_edit("pop", a, 0, vec![PatchOp::Add { path: "/population".into(), value: json!(9) }], at(2)), Err(LedgerError::BadAddress));
    // note edit does not move the map token, a rename does
    edit(&mut r, &mut l, "note", a, 0, vec![PatchOp::Add { path: "/note".into(), value: json!("x") }], 3).unwrap();
    assert_eq!(l.state().map_token(PlanetId(77)), t0);
    edit(&mut r, &mut l, "rename", a, 1, vec![replace("/name", json!("Bridge"))], 4).unwrap();
    assert!(l.state().map_token(PlanetId(77)) > t0);
    // a person in the ledger is not a place (checked by the count below)
    promote(&mut r, &mut l, json!(["mass", 1]), json!(null), 5);
    // alias of an address refused; repeat promote with other doc refused
    assert_eq!(l.prepare_promote(EntityKind::Address, nat(json!([[1, 2], 4])), planet, json!(null), Some(a), at(6)), Err(LedgerError::BadAddress));
    assert!(l.prepare_promote(EntityKind::Address, nat(json!([[1, 2], 3])), planet, json!({"name": "Other"}), None, at(6)).is_err());
    assert_eq!(l.state().places(PlanetId(77)).count(), 1);
}

#[test]
fn rollups_rows_by_year_and_no_versions() {
    let (mut r, mut l) = setup();
    let scope = Scope::Planet(PlanetId(3));
    let p = l.prepare_fold("f1", scope, 5, at(10), at(20)).unwrap();
    l.write(&mut r, p).unwrap();
    let p = l.prepare_fold("f2", scope, 2, at(5), at(30)).unwrap();
    l.write(&mut r, p).unwrap();
    let ru = l.state().rollup(&scope).unwrap();
    assert_eq!((ru.events, ru.start, ru.end), (7, at(5), at(30)));
    // repeat of a fold
    let p = l.prepare_fold("f1", scope, 5, at(10), at(20)).unwrap();
    assert!(matches!(p, Prepared::Repeat(_)));
    assert!(matches!(l.prepare_fold("f1", scope, 6, at(10), at(20)), Err(LedgerError::KeyReused(_))));
    assert_eq!(l.prepare_fold("f3", scope, 0, at(10), at(20)), Err(LedgerError::NotMonotonic));
    // rows are dated: an edit at 3 years + 5 minutes lies in timeline year 3
    let who = promote(&mut r, &mut l, json!(["mass", 1]), json!({"hp": 1}), 1);
    let w = edit(&mut r, &mut l, "y", who, 0, vec![replace("/hp", json!(2))], 3 * MINUTES_PER_YEAR + 5).unwrap();
    let row = &r.rows(w.result.seq, w.result.seq).unwrap()[0];
    assert_eq!(row.at.year(), 3);
    // a ledger on an unstamped record cannot write
    let bare = Record::open(MemStore::new()).unwrap();
    let lb = Ledger::load(SEED, &bare).unwrap();
    assert_eq!(lb.prepare_seal(at(1)), Err(LedgerError::NoVersions));
}

#[test]
fn anchor_failure_after_edit_commit() {
    let (mut r, mut l) = setup();
    let who = promote(&mut r, &mut l, json!(["mass", 1]), json!({"hp": 5}), 1);
    r.store_mut().fail_next_anchor_writes(1);
    let w = edit(&mut r, &mut l, "k", who, 0, vec![replace("/hp", json!(4))], 2).unwrap();
    assert!(w.result.applied);
    assert!(r.anchor_lag().is_some());
    let rep = edit(&mut r, &mut l, "k", who, 0, vec![replace("/hp", json!(4))], 3).unwrap();
    assert!(!rep.result.applied);
    let edits = r.rows(EventSeq(1), r.head().seq).unwrap().iter().filter(|x| matches!(x.body, RowBody::Edit(_))).count();
    assert_eq!(edits, 1);
    let p = l.prepare_seal(at(5)).unwrap();
    l.write(&mut r, p).unwrap();
    assert!(r.anchor_lag().is_none(), "anchor caught up");
    assert!(r.verify().ok);
}

#[test]
fn commit_failure_leaves_ledger_untouched() {
    let (mut r, mut l) = setup();
    let who = promote(&mut r, &mut l, json!(["mass", 1]), json!({"hp": 5}), 1);
    let digest = l.state().digest();
    r.store_mut().fail_next_appends(1);
    let p = l.prepare_edit("k", who, 0, vec![replace("/hp", json!(4))], at(2)).unwrap();
    assert!(l.write(&mut r, p.clone()).is_err());
    assert_eq!(l.state().digest(), digest);
    // the failed row was taken back out of the record: the driver's next commit writes nothing stale
    assert_eq!(r.pending(), 0);
    let head = r.head();
    r.commit(None).unwrap();
    assert_eq!(r.head(), head);
    let w = l.write(&mut r, p).unwrap();
    assert!(w.result.applied);
    assert!(r.verify().ok);
}

/// Review regression: two edits prepared against the same revision, written one after the other.
/// The second must be refused before it is committed, and the log must always load again.
#[test]
fn stale_edits_never_make_the_log_unloadable() {
    let (mut r, mut l) = setup();
    let who = promote(&mut r, &mut l, json!(["mass", 9]), json!({"hp": 5}), 1);
    let p1 = l.prepare_edit("k1", who, 0, vec![replace("/hp", json!(4))], at(2)).unwrap();
    let p2 = l.prepare_edit("k2", who, 0, vec![replace("/hp", json!(3))], at(3)).unwrap();
    l.write(&mut r, p1).unwrap();
    let head = r.head();
    let e = l.write(&mut r, p2);
    assert!(matches!(e, Err(CoreError::Ledger(LedgerError::Conflict { expected: 0, actual: 1, .. }))), "{e:?}");
    assert_eq!(r.head(), head, "nothing was committed");
    assert_eq!(r.pending(), 0, "nothing stale is left pending");
    for _ in 0..2 {
        let l2 = Ledger::load(SEED, &r).unwrap();
        assert_eq!(l2.state().entity(who).unwrap().doc, json!({"hp": 4}));
        assert!(l2.state().rejected().is_empty());
        assert_eq!(l2.state(), l.state());
    }
}

/// Rows written around the ledger (straight into the record) that the reducer refuses are skipped
/// deterministically on replay and reported; loading never fails because of them.
#[test]
fn refused_committed_rows_are_skipped_on_replay() {
    let (mut r, mut l) = setup();
    let who = promote(&mut r, &mut l, json!(["mass", 9]), json!({"hp": 5}), 1);
    let p1 = l.prepare_edit("k1", who, 0, vec![replace("/hp", json!(4))], at(2)).unwrap();
    let p2 = l.prepare_edit("k2", who, 0, vec![replace("/hp", json!(3))], at(3)).unwrap();
    let (Prepared::Write(b1), Prepared::Write(b2)) = (p1, p2) else { panic!() };
    r.add(at(2), b1);
    r.add(at(3), b2);
    r.commit(None).unwrap();
    let mut l2 = Ledger::load(SEED, &r).unwrap();
    let rej = l2.state().rejected().to_vec();
    assert_eq!(rej.len(), 1);
    assert_eq!(rej[0].seq, r.head().seq);
    assert!(matches!(rej[0].error, LedgerError::Conflict { expected: 0, actual: 1, .. }));
    assert_eq!(l2.state().entity(who).unwrap().doc, json!({"hp": 4}));
    assert_eq!(l2.state().entity(who).unwrap().rev, 1);
    // incremental sync and a fresh load agree, and loading is repeatable
    l.sync(&r).unwrap();
    assert_eq!(l.state(), l2.state());
    assert_eq!(Ledger::load(SEED, &r).unwrap().state(), l2.state());
    // the refused row's key was not consumed; the ledger keeps working
    let p = l2.prepare_edit("k2", who, 1, vec![replace("/hp", json!(3))], at(4)).unwrap();
    l2.write(&mut r, p).unwrap();
    assert_eq!(Ledger::load(SEED, &r).unwrap().state().entity(who).unwrap().doc, json!({"hp": 3}));
}

/// A refused row changes nothing, even an alias row whose merge half would be valid.
#[test]
fn refused_rows_leave_the_state_untouched() {
    let (mut r, mut l) = setup();
    let empty = promote(&mut r, &mut l, json!(["stranger", 1]), json!(null), 1);
    let before = l.state().clone();
    let mut st = l.state().clone();
    let bad = RowBody::Identity(IdentityRow {
        id: LedgerId(5),
        kind: EntityKind::Person,
        natural: nat(json!(["x", 1])),
        scope: None,
        doc: None,
        alias_of: Some(LedgerId(12_345)),
        merged: Some(empty),
        at: at(5),
    });
    assert!(matches!(st.apply(EventSeq(100), &bad), Err(LedgerError::NoEntity(_))));
    assert_eq!(st, before);
    assert!(st.entity(empty).is_some(), "the merge half was not applied");
    assert_eq!(st.check(EventSeq(100), &bad), Err(LedgerError::NoEntity(LedgerId(12_345))));
    // merged without alias_of is malformed
    let odd = RowBody::Identity(IdentityRow {
        id: LedgerId(6),
        kind: EntityKind::Person,
        natural: nat(json!(["y", 1])),
        scope: None,
        doc: None,
        alias_of: None,
        merged: Some(empty),
        at: at(5),
    });
    assert!(matches!(st.apply(EventSeq(101), &odd), Err(LedgerError::Malformed(_))));
    assert_eq!(st, before);
}

/// Two writers on one store: the stale one is refused before committing, idempotent repeats that
/// the other writer already committed return their stored result.
#[test]
fn stale_writer_is_refused_before_commit_and_repeats_are_recognised() {
    let shared = Shared::new(MemStore::with_manifest(versions()));
    let mut ra = Record::open(shared.clone()).unwrap();
    ra.stamp(versions()).unwrap();
    let mut la = Ledger::load(SEED, &ra).unwrap();
    let p = la.prepare_promote(EntityKind::Person, nat(json!(["mass", 1])), None, json!({"hp": 5}), None, at(1)).unwrap();
    let who = la.write(&mut ra, p).unwrap().id.unwrap();
    let mut rb = Record::open(shared.clone()).unwrap();
    let mut lb = Ledger::load(SEED, &rb).unwrap();
    // same key, same content on both sides: b's write is recognised as a repeat
    let pa = la.prepare_edit("same", who, 0, vec![replace("/hp", json!(4))], at(2)).unwrap();
    let pb = lb.prepare_edit("same", who, 0, vec![replace("/hp", json!(4))], at(2)).unwrap();
    let wa = la.write(&mut ra, pa).unwrap();
    let wb = lb.write(&mut rb, pb).unwrap();
    assert!(wa.result.applied && !wb.result.applied);
    assert_eq!(wb.result.seq, wa.result.seq);
    // a different edit against the old revision is refused without writing anything
    let pb = lb.prepare_edit("other", who, 0, vec![replace("/hp", json!(1))], at(3));
    assert!(matches!(pb, Err(LedgerError::Conflict { .. })), "b has synced already");
    let p_old = la.prepare_edit("x", who, 1, vec![replace("/hp", json!(2))], at(3)).unwrap();
    let p_b = lb.prepare_edit("y", who, 1, vec![replace("/hp", json!(3))], at(3)).unwrap();
    la.write(&mut ra, p_old).unwrap();
    let head = shared.0.borrow().head();
    assert!(matches!(lb.write(&mut rb, p_b), Err(CoreError::Ledger(LedgerError::Conflict { .. }))));
    assert_eq!(shared.0.borrow().head(), head);
    assert_eq!(rb.pending(), 0);
    let l = Ledger::load(SEED, &rb).unwrap();
    assert!(l.state().rejected().is_empty());
    assert_eq!(l.state().entity(who).unwrap().doc, json!({"hp": 2}));
}

/// Generators derive promotable ids with the same formula the ledger uses.
#[test]
fn formula_ids_are_exported() {
    let (_, l) = setup();
    let n = nat(json!(["mass", 3, 17]));
    let root = Stream::root(SEED);
    assert_eq!(ledger_formula_id(root, EntityKind::Person, &n, None), l.peek(EntityKind::Person, &n, None).unwrap());
    assert_eq!(person_formula_id(root, &n, None).0, l.peek(EntityKind::Person, &n, None).unwrap().0);
    assert_eq!(
        ledger_formula_id(root, EntityKind::Thing, &n, Some(PlanetId(3))),
        l.peek(EntityKind::Thing, &n, Some(PlanetId(3))).unwrap()
    );
}
