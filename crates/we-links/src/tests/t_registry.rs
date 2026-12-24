use crate::error::{BuildError, LinkResult, Point};
use crate::fixtures::*;
use crate::ids::{ActionId, LinkId, PortId, Target};
use crate::registry::{ActionDecl, Link, LinkRegistry, LinkWorld, PortCall, PortFn, PortReply};
use crate::scene::{ActionResult, Intent, Scene};
use std::sync::{Arc, Mutex};
use we_contracts::scene::SceneLog;
use we_core::id::ActorId;

type Log = Arc<Mutex<Vec<String>>>;

struct Probe {
    id: LinkId,
    fail_start: bool,
    fail_end: bool,
    log: Log,
}

impl Link for Probe {
    fn id(&self) -> LinkId {
        self.id
    }
    fn scene_start(&self, _s: &mut Scene, _w: &mut LinkWorld<'_>) -> LinkResult<()> {
        self.log.lock().unwrap().push(format!("start:{:?}", self.id));
        if self.fail_start {
            Err("boom".to_string())
        } else {
            Ok(())
        }
    }
    fn scene_end(&self, _s: &mut Scene, _w: &mut LinkWorld<'_>, log: Option<&SceneLog>) -> LinkResult<()> {
        self.log.lock().unwrap().push(format!("end:{:?}:{}", self.id, log.is_some()));
        if self.fail_end {
            Err("end failed".to_string())
        } else {
            Ok(())
        }
    }
}

fn probe(id: LinkId, fail_start: bool, fail_end: bool, log: &Log) -> Box<dyn Link> {
    Box::new(Probe { id, fail_start, fail_end, log: log.clone() })
}

#[test]
fn scene_end_runs_all_and_returns_first_error() {
    let log: Log = Default::default();
    let reg = LinkRegistry::build(vec![probe(LinkId::Body, false, true, &log), probe(LinkId::Fire, false, true, &log), probe(LinkId::Touch, false, false, &log)]).unwrap();
    let (mut st, mut data) = world();
    let mut s = scene("end");
    let mut w = LinkWorld::new(&mut st, &mut data);
    let err = reg.scene_end(&mut s, &mut w, None).unwrap_err();
    assert_eq!((err.link, err.point), (LinkId::Body, Point::SceneEnd));
    let l = log.lock().unwrap().clone();
    assert_eq!(l, vec!["end:Body:false", "end:Fire:false", "end:Touch:false"]);
    // Both failures are in the diagnostics. A gap of the world keeps only code and subject, so the
    // subject names the link: two links failing alike are two gaps.
    let ends: Vec<&str> = s.diag.iter().filter(|d| d.code == "scene_end").map(|d| d.subject.as_str()).collect();
    assert_eq!(ends, ["Body: end failed", "Fire: end failed"]);
}

#[test]
fn scene_start_failure_rolls_back_only_started_links() {
    let log: Log = Default::default();
    let reg = LinkRegistry::build(vec![probe(LinkId::Body, false, true, &log), probe(LinkId::Fire, true, false, &log), probe(LinkId::Touch, false, false, &log)]).unwrap();
    let (mut st, mut data) = world();
    let mut s = scene("start");
    let mut w = LinkWorld::new(&mut st, &mut data);
    let err = reg.scene_start(&mut s, &mut w).unwrap_err();
    assert_eq!((err.link, err.point), (LinkId::Fire, Point::SceneStart));
    let l = log.lock().unwrap().clone();
    // Body started and was ended (with None); Fire failed and is not ended; Touch never started
    assert_eq!(l, vec!["start:Body", "start:Fire", "end:Body:false"]);
    // the rollback error went to the diagnostics, the original error was returned
    let ends: Vec<(LinkId, &str)> = s.diag.iter().filter(|d| d.code == "scene_end").map(|d| (d.link, d.subject.as_str())).collect();
    assert_eq!(ends, [(LinkId::Body, "Body: end failed")]);
}

fn noop(_: &mut Scene, _: ActorId, _: &Intent) -> ActionResult {
    ActionResult::default()
}
fn port(_: &mut Scene, _: ActorId, _: &PortCall) -> PortReply {
    PortReply::done()
}

struct Decl(LinkId);
impl Link for Decl {
    fn id(&self) -> LinkId {
        self.0
    }
    fn actions(&self) -> Vec<ActionDecl> {
        vec![ActionDecl { id: ActionId::Touch, offer: None, apply: noop, hidden: false }]
    }
    fn ports(&self) -> Vec<(PortId, PortFn)> {
        vec![(PortId::FireFan, port as PortFn)]
    }
}

#[test]
fn duplicates_are_build_errors() {
    let e = LinkRegistry::build(vec![Box::new(Decl(LinkId::Body)), Box::new(Decl(LinkId::Fire))]).err().unwrap();
    assert!(matches!(e, BuildError::DuplicateAction { action: ActionId::Touch, .. }));
    let e = LinkRegistry::build(vec![Box::new(Decl(LinkId::Body)), Box::new(Decl(LinkId::Body))]).err().unwrap();
    assert_eq!(e, BuildError::DuplicateLink(LinkId::Body));
    struct P2;
    impl Link for P2 {
        fn id(&self) -> LinkId {
            LinkId::Touch
        }
        fn ports(&self) -> Vec<(PortId, PortFn)> {
            vec![(PortId::FireFan, port as PortFn)]
        }
    }
    let e = LinkRegistry::build(vec![Box::new(Decl(LinkId::Body)), Box::new(P2)]).err().unwrap();
    assert!(matches!(e, BuildError::DuplicatePort { port: PortId::FireFan, .. }));
}

#[test]
fn standard_registry_is_complete_and_unique() {
    let reg = crate::registry::standard();
    assert_eq!(reg.link_ids(), crate::ids::LINK_ORDER.to_vec());
    let acts = reg.action_ids();
    let mut uniq = acts.clone();
    uniq.dedup();
    assert_eq!(acts, uniq);
    for a in [ActionId::FireKindle, ActionId::Approach, ActionId::Order, ActionId::Intimidate, ActionId::Chase, ActionId::Drink, ActionId::ShowPalm, ActionId::Draw, ActionId::CaptiveBind] {
        assert!(acts.contains(&a), "{a:?} missing");
    }
    // every declared port except the fight resolver's has an executor, or is reported missing
    let missing = reg.missing_ports();
    assert!(!missing.contains(&PortId::FightMove));
    for p in PortId::ALL {
        assert!(p == PortId::FightMove || reg.port(p).is_some() || missing.contains(&p));
    }
    for p in [PortId::FireHeat, PortId::FireWarm, PortId::WaterDraw, PortId::WaterDig, PortId::HazardAt, PortId::CreatureReact, PortId::ItemsAct, PortId::LawQualify] {
        assert!(reg.port(p).is_some(), "{p:?} has no executor");
    }
}

#[test]
fn daily_is_monotone_and_install_once() {
    let reg = crate::registry::standard();
    let (mut st, mut data) = world();
    let mut w = LinkWorld::new(&mut st, &mut data);
    assert_eq!(reg.install(&mut w).unwrap().len(), crate::ids::LINK_ORDER.len());
    assert!(reg.install(&mut w).unwrap().is_empty());
    assert!(reg.daily(&mut w, 5).unwrap());
    assert!(!reg.daily(&mut w, 5).unwrap());
    // going back in time never re-runs a day (w2 7.14)
    assert!(!reg.daily(&mut w, 3).unwrap());
    assert!(reg.daily(&mut w, 7).unwrap());
    assert_eq!(w.data.days_done, 3);
    assert_eq!(w.data.last_daily, Some(7));
    // a long gap is capped at the catch-up window
    assert!(reg.daily(&mut w, 7 + 1000).unwrap());
    assert_eq!(w.data.days_done, 3 + crate::registry::CATCHUP_DAYS as u64);
}

#[test]
fn unknown_action_is_an_error_and_offers_are_sorted() {
    let empty = LinkRegistry::build(vec![]).unwrap();
    let mut s = scene("apply");
    let a = add(&mut s, 1, 5.0, 5.0);
    assert!(empty.apply(&mut s, a, &Intent::new(ActionId::Touch, Target::None)).is_err());
    assert_eq!(empty.missing_ports().len(), PortId::ALL.len() - 1);
    let reg = crate::registry::standard();
    add(&mut s, 2, 15.0, 5.0);
    let rows = reg.offers(&s, a);
    let mut sorted = rows.clone();
    sorted.sort();
    assert_eq!(rows, sorted);
    assert!(rows.iter().any(|r| r.action == ActionId::Approach && r.target == Target::Actor(pid(2))));
}
