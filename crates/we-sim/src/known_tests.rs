//! What nobody told him he learns at the door, and what he knows he does not walk for.

use crate::action::{self, GO_TO_PLACE, SEEK_CARE};
use crate::agents::{set_out_and_act, where_at};
use crate::effects::apply_effects;
use crate::known::{comes_for, thinks_barred};
use crate::oracles::{GraphRoads, WorldOracles};
use crate::ports::LocalExecutor;
use crate::state::WorldState;
use crate::tests::{oracles, req, site_a, spot, with_args, world};
use std::collections::BTreeMap;
use we_contracts::actions::{ActionRequest, Outcome, TargetRef};
use we_contracts::effect::{Effect, Location};
use we_contracts::keys::{DoorId, FactId};
use we_contracts::scales::{DoorKind, DoorState, Light, LinkKind, PlaceKind, WoundKind};
use we_contracts::space::{Door, Link, PlaceGraph};
use we_core::id::{ActorId, PersonId, PlaceId, WoundId};
use we_core::scale::BodyPart;
use we_core::time::{Instant, Span};
use we_mind::person::work::Shift;

/// The house of the owner, the street before it, and a yard 600 m down the street.
const HOUSE: PlaceId = PlaceId(91);
const STREET: PlaceId = PlaceId(92);
const YARD: PlaceId = PlaceId(93);
const WORKSHOP: PlaceId = PlaceId(94);

fn town(owner: PersonId) -> GraphRoads {
    let link = |a, b, kind, m, door_id| Link {
        a,
        b,
        kind,
        length_m: Some(m),
        door_id,
    };
    let door = |p| Some(crate::marks::door_of(p));
    let lock = |p| Door {
        key_holders: vec![ActorId::Person(owner)],
        ..Door::new(crate::marks::door_of(p), DoorKind::Door, DoorState::Open)
    };
    let graph = PlaceGraph {
        seed: we_core::id::WorldSeed(1),
        settlement: site_a(),
        places: vec![
            spot(HOUSE, PlaceKind::Room, Light::Indoor),
            spot(STREET, PlaceKind::Street, Light::Outdoor),
            spot(YARD, PlaceKind::Street, Light::Outdoor),
            spot(WORKSHOP, PlaceKind::Shop, Light::Indoor),
        ],
        links: vec![
            link(STREET, HOUSE, LinkKind::Door, 200.0, door(HOUSE)),
            link(STREET, YARD, LinkKind::Street, 600.0, None),
            link(STREET, WORKSHOP, LinkKind::Door, 200.0, door(WORKSHOP)),
        ],
        doors: vec![lock(HOUSE), lock(WORKSHOP)],
        home: None,
        work: None,
    };
    GraphRoads {
        graphs: BTreeMap::from([(site_a(), graph)]),
        opts: Default::default(),
    }
}

/// At noon the owner is at home, `me` in the yard, and a third one in the street before the house.
fn three() -> (WorldState, WorldOracles, [PersonId; 3]) {
    let (_, ids) = world(91, &oracles(false));
    let [me, owner, third] = [ids[2], ids[3], ids[1]];
    let mut or = oracles(false);
    or.roads = Some(std::sync::Arc::new(town(owner)));
    let (mut st, _) = world(91, &or);
    st.now = next(&st, owner, 720);
    for (who, place) in [(me, YARD), (owner, HOUSE), (third, STREET)] {
        let to = Effect::Move {
            who: ActorId::Person(who),
            to: Location { place, pos: None },
        };
        let now = st.now;
        apply_effects(&mut st, &or, &[to], None, now).expect("move");
        let p = st.people.get_mut(who).expect("who");
        p.ext.home = Some(if who == owner { HOUSE } else { YARD });
        p.econ.job = None;
    }
    (st, or, [me, owner, third])
}

/// When the clock of `who` comes to this minute of his day.
fn next(st: &WorldState, who: PersonId, minute: i64) -> Instant {
    let now = i64::from(st.clock_of(who).local(st.now).minute);
    st.now
        .saturating_add(Span::minutes((minute - now).rem_euclid(1440)))
}

fn door() -> DoorId {
    crate::marks::door_of(HOUSE)
}

fn turn(st: &mut WorldState, or: &WorldOracles, to: DoorState, at: Instant) {
    st.now = at;
    let fx = [Effect::Door { door: door(), to }];
    apply_effects(st, or, &fx, None, at).expect("door");
}

fn visit(me: PersonId) -> ActionRequest {
    let mut r = req(me, GO_TO_PLACE);
    r.target = Some(TargetRef::Place(HOUSE));
    r
}

fn goes(st: &mut WorldState, or: &WorldOracles, r: &ActionRequest) -> (Outcome, i64) {
    let at = st.now;
    let (out, _, road) = set_out_and_act(st, or, &mut LocalExecutor, r, at);
    let minutes = i64::from(out.cost.minutes + road);
    st.now = at.saturating_add(Span::minutes(minutes));
    (out, minutes)
}

fn may(st: &WorldState, or: &WorldOracles, r: &ActionRequest) -> bool {
    let v = action::judge(st, or, r);
    action::with_port(st, or, r, v).ok
}

fn why(out: &Outcome) -> Option<&str> {
    out.verdict.reason.as_ref().map(|c| c.as_str())
}

/// Locked behind his back: he is let go, walks, stands before it, and does not go again at once; when the owner has got up
/// he tries once more.
#[test]
fn who_was_not_told_learns_it_at_the_door() {
    let (mut st, or, [me, owner, _]) = three();
    let now = st.now;
    turn(&mut st, &or, DoorState::Locked, now);
    let r = visit(me);
    assert!(may(&st, &or, &r), "nobody told him");
    let n = st.act.n;
    let (out, minutes) = goes(&mut st, &or, &r);
    assert!(!out.done && out.n == 0 && st.act.n == n, "{out:?}");
    assert_eq!(why(&out), Some("door.locked"));
    let whole = crate::agents::road_between(&st, &or, me, YARD, HOUSE, now);
    assert!(
        minutes > 0 && minutes < i64::from(whole),
        "{minutes} of {whole}"
    );
    assert_eq!(where_at(&st, me, st.now), Some(STREET), "before the door");
    assert!(!may(&st, &or, &r), "now he knows");
    let (again, none) = goes(&mut st, &or, &r);
    assert!(!again.done && none == 0);
    // The owner gets up in the morning.
    let wake = crate::lacks::waking(&st, &or, owner, st.now).wake;
    let up = next(&st, owner, wake.into());
    for (minute, goes) in [(-1, false), (1, true)] {
        st.now = up.saturating_add(Span::minutes(minute));
        assert_eq!(may(&st, &or, &r), goes, "{minute}");
    }
    // It is still locked: he has walked for nothing again, and waits for the next morning.
    let (out, _) = goes(&mut st, &or, &r);
    assert_eq!(why(&out), Some("door.locked"));
    assert!(!may(&st, &or, &r));
}

/// Who goes to buy and finds the shop locked has bought nothing: the act has no number, the coins are his, the way is
/// walked. Open, the same shop sells to him.
#[test]
fn a_locked_shop_is_found_by_going_there() {
    for locked in [true, false] {
        let (mut st, or, [me, ..]) = three();
        let now = st.now;
        let coins = we_core::units::Money(1_000_000_000);
        st.people.get_mut(me).expect("me").econ.wallet.cash = coins;
        let stall = we_contracts::effect::FoodAt::Market(site_a());
        crate::larder::stock(&mut st, stall, &[("groceries", 30.0)]);
        let buy = with_args(
            req(me, we_mind::person::verbs::verb::BUY),
            serde_json::json!({"good": "groceries", "count": 2}),
        );
        if locked {
            let fx = [Effect::Door {
                door: crate::marks::door_of(WORKSHOP),
                to: DoorState::Locked,
            }];
            apply_effects(&mut st, &or, &fx, None, now).expect("door");
        }
        assert!(may(&st, &or, &buy), "nobody told him");
        let (out, minutes) = goes(&mut st, &or, &buy);
        assert!(minutes > 0, "{out:?}");
        assert_eq!((out.done, out.n > 0), (!locked, !locked), "{out:?}");
        if locked {
            let cash = st.person(me).expect("me").econ.wallet.cash;
            assert_eq!((why(&out), cash), (Some("door.locked"), coins));
            assert_eq!(where_at(&st, me, st.now), Some(STREET));
            assert_eq!(goes(&mut st, &or, &buy).1, 0, "not again at once");
        }
    }
}

/// Who bolted the door from inside and has come out without a key does not go back to it.
#[test]
fn who_locked_it_himself_does_not_go() {
    let (mut st, or, [me, ..]) = three();
    let now = st.now;
    let a = ActorId::Person(me);
    st.whereabouts.relocate(a, HOUSE, None, now);
    turn(&mut st, &or, DoorState::Closed, now);
    let to = crate::ports::door_result(&st, &or, a, door(), "lock", now).expect("a bolt");
    turn(&mut st, &or, to, now);
    st.whereabouts.relocate(a, YARD, None, now);
    assert!(!may(&st, &or, &visit(me)));
    assert_eq!(goes(&mut st, &or, &visit(me)).1, 0);
    // Who has moved in has the key, though the map was drawn before.
    st.people.get_mut(me).expect("me").ext.home = Some(HOUSE);
    assert!(may(&st, &or, &visit(me)));
}

/// Who did it or stood by knows it, who is elsewhere does not; who has the key goes in all the same.
#[test]
fn who_saw_it_locked_does_not_go() {
    let (mut st, or, [me, owner, third]) = three();
    let now = st.now;
    turn(&mut st, &or, DoorState::Locked, now);
    let barred = |st: &WorldState, who, from| thinks_barred(st, &or, who, from, HOUSE, now);
    assert!(barred(&st, third, STREET) && !barred(&st, me, YARD));
    assert!(!barred(&st, owner, STREET), "his own key");
    let (out, minutes) = goes(&mut st, &or, &visit(third));
    assert!(!out.done && minutes == 0, "he does not even try: {out:?}");
    // He sees it opened as well.
    turn(&mut st, &or, DoorState::Closed, now);
    assert!(!barred(&st, third, STREET));
}

/// He is told of it with the time when it was seen: what he hears is as old as the sight, and the later sight wins.
#[test]
fn who_was_told_does_not_go() {
    use we_perception::knowledge::rumor::{meet, Meeting};
    let (mut st, or, [me, _, third]) = three();
    let locked = st.now;
    turn(&mut st, &or, DoorState::Locked, locked);
    let fact = FactId::new(format!("place.{HOUSE}.door")).expect("a fact");
    let cfg = we_perception::RumorConfig {
        w_close: 1.0,
        w_importance: 1.0,
        w_novelty: 1.0,
        w_talk: 1.0,
        candidates: 1000,
        per_meeting: 1000,
        ..Default::default()
    };
    let tell = |st: &mut WorldState, from: PersonId, to: PersonId, at: Instant| {
        let (a, b) = (ActorId::Person(from), ActorId::Person(to));
        let (x, y) = (
            we_perception::knowledge::refs::PersonRef::actor(a),
            we_perception::knowledge::refs::PersonRef::actor(b),
        );
        let m = Meeting {
            teller: a,
            hearer: b,
            teller_ref: x,
            hearer_ref: y,
            tie_ab: None,
            tie_ba: None,
            talk_share: Some(1.0),
            hearer_salience: None,
        };
        let rng = we_core::rng::Stream::root(st.seed).domain(we_core::rng::Domain("test"));
        meet(&mut st.knowledge, &m, at, rng, &cfg).expect("a talk")
    };
    let heard = locked.saturating_add(Span::hours(2));
    st.now = heard;
    assert!(tell(&mut st, third, me, heard).contains(&fact));
    let b = st.knowledge.belief(ActorId::Person(me), &fact, heard);
    let b = b.expect("he heard it");
    assert_eq!((b.as_of(), b.record.t), (locked, heard));
    assert!(!may(&st, &or, &visit(me)));
    assert!(tell(&mut st, third, me, heard).is_empty(), "no news");
    // The third sees it opened; the first tells him nothing of the old lock, and hears of the opening.
    turn(&mut st, &or, DoorState::Open, heard);
    let later = heard.saturating_add(Span::hours(1));
    st.now = later;
    assert!(!tell(&mut st, me, third, later).contains(&fact));
    assert!(tell(&mut st, third, me, later).contains(&fact));
    assert!(may(&st, &or, &visit(me)));
}

/// Locked while he walks: he stops before the door and does not go through it. Opened again before he is there, it has
/// never been locked for him.
#[test]
fn a_door_locked_on_his_way_stops_him_before_it() {
    for opened in [false, true] {
        let (mut st, or, [me, ..]) = three();
        let left = st.now;
        let (out, minutes) = goes(&mut st, &or, &visit(me));
        assert!(
            out.done && where_at(&st, me, st.now) == Some(HOUSE),
            "{out:?}"
        );
        let soon = left.saturating_add(Span::minutes(1));
        turn(&mut st, &or, DoorState::Locked, soon);
        if opened {
            turn(
                &mut st,
                &or,
                DoorState::Closed,
                soon.saturating_add(Span::minutes(1)),
            );
        }
        let end = left.saturating_add(Span::minutes(minutes));
        assert_eq!(where_at(&st, me, end), Some(STREET), "{opened}");
        st.now = end;
        assert_eq!(may(&st, &or, &visit(me)), opened);
    }
    // Who is through it is not called back.
    let (mut st, or, [me, ..]) = three();
    goes(&mut st, &or, &visit(me));
    let now = st.now;
    turn(&mut st, &or, DoorState::Locked, now);
    assert_eq!(where_at(&st, me, now), Some(HOUSE));
}

/// He looks for the healer where the hours of the healer have him, then where he found him; who is not there, or can do
/// nothing, he does not go to again until the healer has gone about anew.
#[test]
fn the_healer_is_looked_for_where_he_should_be() {
    let (mut st, or, [me, owner, _]) = three();
    let (now, work) = (st.now, WORKSHOP);
    let trade = world(91, &or).0.person(me).expect("me").econ.job.clone();
    {
        let p = st.people.get_mut(owner).expect("the healer");
        p.core.occupation = Some("healer".to_string());
        let mut job = trade.expect("the trade of another");
        job.person = owner;
        job.place = Some(work);
        job.shift = Some(Shift {
            start: 840,
            end: 1080,
        });
        p.econ.job = Some(job);
    }
    let b = st.people.get_mut(me).and_then(|p| p.body.as_mut());
    let cut =
        we_body::types::Wound::new(WoundId(7), BodyPart::LeftArm, WoundKind::Cut, 2, 0.0, now);
    b.expect("a body").add_wound(cut, &mut Vec::new());
    let mind = |st: &WorldState, at| {
        crate::care::healer_for(st, &or, me, me, at)
            .ok()
            .and_then(|h| h.place)
    };
    assert_eq!(mind(&st, now), Some(HOUSE), "off work he is at home");
    let at_work = next(&st, owner, 900);
    assert_eq!(mind(&st, at_work), Some(work));
    // He has gone out; who knocks learns it.
    st.whereabouts
        .relocate(ActorId::Person(owner), YARD, None, now);
    st.whereabouts
        .relocate(ActorId::Person(me), STREET, None, now);
    let mut r = req(me, SEEK_CARE);
    r.target = Some(TargetRef::Actor(ActorId::Person(owner)));
    assert!(may(&st, &or, &r));
    let (out, minutes) = goes(&mut st, &or, &r);
    assert!(!out.done && out.n == 0 && minutes > 0, "{out:?}");
    assert_eq!(where_at(&st, me, st.now), Some(HOUSE));
    st.whereabouts
        .relocate(ActorId::Person(me), STREET, None, st.now);
    assert_eq!(mind(&st, st.now), None, "nowhere else to look");
    assert!(!may(&st, &or, &r));
    assert_eq!(mind(&st, at_work), Some(work), "he has gone to work since");
    // Found in the yard, he is looked for there.
    let later = st.now.saturating_add(Span::minutes(1));
    st.whereabouts
        .relocate(ActorId::Person(me), YARD, None, later);
    assert!(comes_for(&mut st, me, owner, YARD, later));
    st.whereabouts
        .relocate(ActorId::Person(me), STREET, None, later);
    assert_eq!(mind(&st, at_work), Some(YARD));
}
