//! Cross-module tests: world creation, the action pipeline, the scheduler, daily life,
//! snapshots, and step-size independence (the wave-4 gate).
use crate::action::{self, NoExecutor, RefusalCode};
use crate::daily::{advance, advance_minutes, DailySystem, DAILY_PIPELINE};
use crate::events::SimEvent;
use crate::oracles::{WeatherOracle, WeatherSample, WorldOracles};
use crate::state::{ControlKind, PersonInit, Relation, SiteState, WorldState};
use std::sync::Arc;
use we_contracts::actions::ActionRequest;
use we_contracts::effect::{FoodAt, Party};
use we_contracts::keys::{ControllerId, VerbKey};
use we_contracts::scales::{Light, PlaceKind, PlaceMedium};
use we_contracts::simple::SimpleValue;
use we_contracts::space::Place;
use we_core::id::{ActorId, CellId, PersonId, PlaceId, SiteId, WorldSeed};
use we_core::sched::Lod;
use we_core::time::{Instant, Span};

pub(crate) struct Mild;
impl WeatherOracle for Mild {
    fn at(&self, lat: f64, _lon: f64, at: Instant) -> Option<WeatherSample> {
        let h = (at.minute().0.rem_euclid(1440)) as f64 / 60.0;
        Some(WeatherSample {
            air_c: 18.0 - lat / 30.0 + (h - 12.0).abs() * -0.3,
            rh: 0.6,
            wind_m_s: 2.0,
            cloud: 0.4,
            precip_mm_h: 0.0,
            snow_mm_h: 0.0,
            fog: false,
        })
    }
}

pub(crate) fn site_a() -> SiteId {
    SiteId {
        cell: CellId(1),
        nth: 0,
    }
}
pub(crate) fn site_b() -> SiteId {
    SiteId {
        cell: CellId(2),
        nth: 0,
    }
}

pub(crate) fn oracles(weather: bool) -> WorldOracles {
    let mut or = WorldOracles::bare();
    if weather {
        or.weather = Some(Arc::new(Mild));
    }
    or
}

pub(crate) fn world(seed: u64, or: &WorldOracles) -> (WorldState, Vec<PersonId>) {
    world_from(seed, or, Instant::at_minute(10_000))
}

/// `world` that begins at another instant.
pub(crate) fn world_from(
    seed: u64,
    or: &WorldOracles,
    now: Instant,
) -> (WorldState, Vec<PersonId>) {
    let mut st = WorldState::new(WorldSeed(seed), now);
    let mut a = SiteState::new(site_a(), 45.0, 10.0, now, 1440);
    a.lod = Lod::Active;
    a.population = 900;
    st.add_site(a);
    let mut b = SiteState::new(site_b(), 45.5, 130.0, now, 1440);
    b.population = 5000;
    b.urban_share = 1.0;
    st.add_site(b);
    let mut ids = Vec::new();
    let mut head = None;
    for (i, (rel, age, occ)) in [
        (Relation::Head, 41.0, Some("cook")),
        (Relation::Mother, 39.0, Some("teacher")),
        (Relation::Neighbor, 27.0, Some("postman")),
        (Relation::Neighbor, 66.0, None),
        (Relation::Neighbor, 8.0, None),
    ]
    .into_iter()
    .enumerate()
    {
        let mut init = PersonInit::new(format!("a{i}"), site_a());
        init.relation = Some(rel);
        init.age = Some(age);
        init.occupation = occ.map(str::to_string);
        init.head = head;
        let (id, _) = st.add_person(or, init).expect("person");
        if i == 0 {
            head = Some(id);
        }
        ids.push(id);
    }
    for i in 0..3 {
        let mut init = PersonInit::new(format!("b{i}"), site_b());
        init.age = Some(30.0 + f64::from(i));
        init.occupation = Some("cook".to_string());
        ids.push(st.add_person(or, init).expect("person").0);
    }
    crate::homes::assign(&mut st);
    (st, ids)
}

/// A place of a test graph: dry land, and nothing known of it but its kind and light.
pub(crate) fn spot(id: PlaceId, kind: PlaceKind, light: Light) -> Place {
    Place {
        id,
        key: format!("p{}", id.0),
        kind,
        name: None,
        capacity: None,
        light,
        medium: PlaceMedium::Land,
        cell: None,
        hide_spots: None,
        cover: None,
        area_m2: None,
        parent: None,
        address: None,
        tags: Vec::new(),
        sky_light: None,
        biome: None,
        sight_path_m: None,
    }
}

/// Homes with places and the facts of the ground, so that a hazard can reach them.
pub(crate) fn housed(st: &mut WorldState, site: SiteId) {
    if let Some(s) = st.sites.get_mut(site) {
        s.hazard_site
            .get_or_insert_with(|| we_hazards::local::Site::flat(we_planet::Biome::Grassland));
    }
    let seed = st.seed;
    for pid in st.residents(site) {
        if let Some(p) = st.people.get_mut(pid) {
            if p.ext.home.is_none() {
                p.ext.home = Some(crate::hazards::home_place_id(
                    seed,
                    site,
                    &crate::hazards::dwelling_key(p),
                ));
            }
        }
    }
}

/// He has nothing on him: neither the goods he started with, which are clothes and bandages too, nor food at home.
pub(crate) fn empty_handed(st: &mut WorldState, who: PersonId) {
    let econ = &mut st.people.get_mut(who).expect("a person").econ;
    (econ.stock, econ.larder) = (Default::default(), Default::default());
    crate::gear::materialize_items(st, who);
}

/// Gives a person the practice that makes these levels now.
pub(crate) fn skilled(
    st: &mut WorldState,
    who: PersonId,
    levels: &[(we_core::scale::SkillId, u8)],
) {
    let now = st.now.minute().0;
    let mind = &mut st.people.get_mut(who).expect("a person").mind;
    for (s, level) in levels {
        mind.set_level(*s, *level, now);
    }
}

pub(crate) fn req(actor: PersonId, verb: &str) -> ActionRequest {
    ActionRequest::new(ActorId::Person(actor), VerbKey::new(verb).expect("verb"))
}
pub(crate) fn with_args(mut r: ActionRequest, json: serde_json::Value) -> ActionRequest {
    r.args = SimpleValue::of(&json).expect("args");
    r
}

#[test]
fn catalogue_and_pipeline_are_well_formed() {
    assert_eq!(action::catalog_errors(), Vec::<String>::new());
    assert_eq!(DAILY_PIPELINE.len(), 16);
    assert_eq!(DAILY_PIPELINE[0], DailySystem::Arrivals);
    assert_eq!(DAILY_PIPELINE[13], DailySystem::Law);
    let pos = |s| {
        DAILY_PIPELINE
            .iter()
            .position(|x| *x == s)
            .expect("in pipeline")
    };
    assert!(pos(DailySystem::Bodies) < pos(DailySystem::Hazards));
    // The meals of the day are on the table before its bodies live it, and the dead neither work nor shop after it.
    assert!(pos(DailySystem::Table) < pos(DailySystem::Bodies));
    assert!(pos(DailySystem::Bodies) < pos(DailySystem::Economy));
    assert!(pos(DailySystem::PolityRefresh) < pos(DailySystem::Enlistment));
    assert!(pos(DailySystem::Attendance) < pos(DailySystem::Law));
    for c in [
        RefusalCode::KeyRepeat,
        RefusalCode::ActorDead,
        RefusalCode::LawCustody,
        RefusalCode::CostMoney,
        RefusalCode::PlaceNoRoad,
    ] {
        assert!(c.verdict().code.is_some(), "{c}");
    }
}

#[test]
fn same_seed_same_world_and_snapshot_round_trips() {
    let or = oracles(true);
    let (a, _) = world(11, &or);
    let (b, _) = world(11, &or);
    let (c, _) = world(12, &or);
    assert_eq!(a.fingerprint().expect("fp"), b.fingerprint().expect("fp"));
    assert_ne!(a.fingerprint().expect("fp"), c.fingerprint().expect("fp"));
    let bytes = a.snapshot().expect("snapshot");
    let back: WorldState = we_core::canon::from_json_bytes(&bytes).expect("decode");
    assert_eq!(back.snapshot().expect("snapshot"), bytes);
    // The number of the enclosing snapshot is the only format number of a save (DECISIONS.md 41).
    let json = serde_json::from_slice::<serde_json::Value>(&bytes).expect("json");
    assert!(
        json.get("seed").is_some() && json.get("format").is_none(),
        "{:?}",
        json.as_object().map(|o| o.keys().collect::<Vec<_>>())
    );
}

#[test]
fn add_person_is_idempotent_by_natural_key() {
    let or = oracles(false);
    let (mut st, ids) = world(3, &or);
    let n = st.people.len();
    let (again, ev) = st
        .add_person(&or, PersonInit::new("a0", site_a()))
        .expect("again");
    assert_eq!(again, ids[0]);
    assert!(ev.is_empty());
    assert_eq!(st.people.len(), n);
}

#[test]
fn refusals_change_nothing_and_take_no_number() {
    let or = oracles(false);
    let (mut st, ids) = world(5, &or);
    let fp = st.fingerprint().expect("fp");
    let mut ex = NoExecutor;
    let cases = [
        (req(PersonId(424_242), "wait"), "actor.unknown"),
        (req(ids[0], "fly_to_the_moon"), "verb.unknown"),
        (req(ids[0], "check"), "args.skill"),
        (req(ids[0], "hide"), "versus.none"),
        (req(ids[0], "meet"), "target.unknown"),
        (
            with_args(
                req(ids[0], "travel"),
                serde_json::json!({"cell": 99, "nth": 0}),
            ),
            "place.unknown",
        ),
    ];
    for (r, code) in cases {
        let v = action::judge(&st, &or, &r);
        assert_eq!(v.code.as_ref().map(|c| c.as_str()), Some(code));
        let (out, ev) = action::run(&mut st, &or, &mut ex, &r, None);
        assert!(!out.done && out.n == 0 && ev.is_empty(), "{code}");
        assert_eq!(out.code().map(|c| c.as_str()), Some(code));
    }
    assert_eq!(st.act.n, 0);
    assert_eq!(st.fingerprint().expect("fp"), fp);
}

#[test]
fn wait_key_repeat_and_external_clock() {
    let or = oracles(false);
    let (mut st, ids) = world(5, &or);
    let me = ids[2];
    st.set_control(me, ControlKind::External(ControllerId(1)))
        .expect("control");
    let mut ex = NoExecutor;
    let mut r = with_args(req(me, "wait"), serde_json::json!({"minutes": 30}));
    r.key = "k1".to_string();
    let (out, ev) = action::run(&mut st, &or, &mut ex, &r, None);
    assert!(out.done && out.n == 1, "{:?}", out.verdict);
    assert_eq!(out.cost.minutes, 30);
    assert!(matches!(
        ev.last(),
        Some(SimEvent::Action {
            n: 1,
            done: true,
            ..
        })
    ));
    assert_eq!(st.person(me).expect("me").plan.busy_until, 10_030);
    // The world clock does not move with an action (w1 8.1).
    assert_eq!(st.now, Instant::at_minute(10_000));
    let (again, ev) = action::run(&mut st, &or, &mut ex, &r, None);
    assert!(!again.done && ev.is_empty());
    assert_eq!(again.code().map(|c| c.as_str()), Some("key.repeat"));
    assert_eq!(st.act.n, 1);
    // The next action starts when the previous one ended.
    let (next, ev) = action::run(
        &mut st,
        &or,
        &mut ex,
        &with_args(req(me, "wait"), serde_json::json!({"minutes": 5})),
        None,
    );
    assert!(next.done);
    assert!(
        matches!(ev.last(), Some(SimEvent::Action { start, .. }) if *start == Instant::at_minute(10_030))
    );
    // A handler failure consumes the number and is logged as not done.
    let (bad, ev) = action::run(
        &mut st,
        &or,
        &mut ex,
        &with_args(req(me, "wait"), serde_json::json!({"minutes": -1})),
        None,
    );
    assert!(!bad.done && bad.n == 3);
    assert_eq!(bad.code().map(|c| c.as_str()), Some("handler.wait"));
    assert!(matches!(
        ev.last(),
        Some(SimEvent::Action { done: false, .. })
    ));
    // A verb of an upper layer answers "no engine" without an executor: never a silent success.
    let (port, _) = action::run(&mut st, &or, &mut ex, &req(me, "kneel"), None);
    assert!(!port.done);
}

#[test]
fn check_rolls_are_keyed_by_action_number() {
    let or = oracles(false);
    let run = || {
        let (mut st, ids) = world(8, &or);
        let mut ex = NoExecutor;
        let r = with_args(
            req(ids[0], "check"),
            serde_json::json!({"skill": "attention"}),
        );
        let v = action::judge(&st, &or, &r);
        assert!(v.ok, "{v:?}");
        (0..6)
            .map(|_| action::run(&mut st, &or, &mut ex, &r, None).0.degree)
            .collect::<Vec<_>>()
    };
    let a = run();
    assert!(a.iter().all(|d| d.is_some()));
    assert_eq!(a, run());
}

#[test]
fn meet_and_gift_route_through_the_stores() {
    let or = oracles(false);
    let (mut st, ids) = world(9, &or);
    let (a, b) = (ids[0], ids[2]);
    let mut ex = NoExecutor;
    let mut m = req(a, "meet");
    m.target = Some(we_contracts::actions::TargetRef::Actor(ActorId::Person(b)));
    let (out, ev) = action::run(&mut st, &or, &mut ex, &m, None);
    assert!(out.done, "{:?}", out.verdict);
    assert!(st.ties.get(a, b).is_some() && st.ties.get(b, a).is_some());
    // They know each other now, since the end of the act.
    let met = ev
        .iter()
        .find_map(|e| match e {
            SimEvent::Action { end, .. } => Some(end.minute().0),
            _ => None,
        })
        .expect("the act is told");
    for (x, y) in [(a, b), (b, a)] {
        assert!(crate::acquaintance::knows(&st, x, y), "{x:?} knows {y:?}");
        assert_eq!(st.acquainted.last_met(x, y), Some(met));
    }
    let cash = |st: &WorldState, p| st.person(p).expect("p").econ.wallet.cash.0;
    let (ca, cb) = (cash(&st, a), cash(&st, b));
    let mut g = with_args(
        req(a, "give"),
        serde_json::json!({"what": "money", "amount": 7}),
    );
    g.target = m.target.clone();
    let (out, _) = action::run(&mut st, &or, &mut ex, &g, None);
    if ca >= 7 {
        assert!(out.done, "{:?}", out.verdict);
        assert_eq!((cash(&st, a), cash(&st, b)), (ca - 7, cb + 7));
    } else {
        assert!(!out.done);
        assert_eq!((cash(&st, a), cash(&st, b)), (ca, cb));
    }
    // More than one has: atomic refusal, nothing moves.
    let mut g = with_args(
        req(a, "give"),
        serde_json::json!({"what": "money", "amount": 2_000_000_000}),
    );
    g.target = m.target.clone();
    let before = (cash(&st, a), cash(&st, b));
    assert!(!action::run(&mut st, &or, &mut ex, &g, None).0.done);
    assert_eq!((cash(&st, a), cash(&st, b)), before);
}

#[test]
fn travel_moves_the_person_between_sites() {
    let or = oracles(false);
    let (mut st, ids) = world(9, &or);
    let me = ids[2];
    // A degree of longitude at 45 N: 78.6 km, two days and more on foot.
    {
        let b = st.sites.get_mut(site_b()).expect("b");
        (b.lat, b.lon, b.local_day) = (45.0, 11.0, crate::time::SiteDay::unit(1440, 11.0));
    }
    st.people.get_mut(me).expect("me").econ.wallet.cash = we_core::units::Money(1_000_000);
    st.set_control(me, ControlKind::External(ControllerId(7)))
        .expect("control");
    let mut ex = NoExecutor;
    let r = with_args(req(me, "travel"), serde_json::json!({"cell": 2, "nth": 0}));
    let (out, ev) = action::run(&mut st, &or, &mut ex, &r, None);
    assert!(out.done, "{:?}", out.verdict);
    assert!(
        out.cost.minutes > 1440,
        "a walk of 78.6 km takes days: {}",
        out.cost.minutes
    );
    assert!(ev.iter().any(|e| matches!(e, SimEvent::JourneyBegan { who, from, to, .. } if *who == me && *from == site_a() && *to == site_b())), "{ev:?}");
    // On the road he still belongs to the settlement he left, and is in neither.
    let p = st.person(me).expect("me");
    assert!(p.on_road());
    assert_eq!(p.core.site, site_a());
    let arrive = p.ext.journey.as_ref().expect("a journey").arrive;
    assert!(!st.residents(site_a()).contains(&me) && !st.residents(site_b()).contains(&me));
    advance(&mut st, &or, &mut ex, arrive).expect("advance");
    let p = st.person(me).expect("me");
    assert!(p.is_at(site_b()) && !p.on_road(), "{:?}", p.ext.journey);
    assert!(st.residents(site_b()).contains(&me) && !st.residents(site_a()).contains(&me));
}

#[test]
fn step_people_limits_and_takes_turns() {
    let or = oracles(false);
    let (mut st, _) = world(21, &or);
    let mut ex = NoExecutor;
    assert!(crate::agents::step_people(&mut st, &or, &mut ex, 0).is_err());
    assert!(crate::agents::step_people(&mut st, &or, &mut ex, 65).is_err());
    let ids = crate::agents::actors(&st, None);
    assert!(
        !ids.is_empty()
            && ids
                .iter()
                .all(|p| st.person(*p).expect("p").core.site == site_a()),
        "only Active sites are scheduled"
    );
    let (turns, ev) = crate::agents::step_people(&mut st, &or, &mut ex, 8).expect("step");
    assert!(turns > 0 && turns <= 8);
    assert!(ev.iter().any(|e| matches!(e, SimEvent::Action { .. })));
    assert_eq!(st.now, Instant::at_minute(10_000));
}

fn run_split(seed: u64, weather: bool, steps: &[i64]) -> (WorldState, usize) {
    let or = oracles(weather);
    let (mut st, _) = world(seed, &or);
    let mut ex = NoExecutor;
    let mut n = 0;
    for s in steps {
        n += advance_minutes(&mut st, &or, &mut ex, *s)
            .expect("advance")
            .len();
    }
    (st, n)
}

fn diff(a: &serde_json::Value, b: &serde_json::Value, path: String, out: &mut Vec<String>) {
    if a == b || out.len() > 12 {
        return;
    }
    match (a, b) {
        (serde_json::Value::Object(x), serde_json::Value::Object(y)) => {
            for (k, v) in x {
                diff(
                    v,
                    y.get(k).unwrap_or(&serde_json::Value::Null),
                    format!("{path}.{k}"),
                    out,
                );
            }
        }
        (serde_json::Value::Array(x), serde_json::Value::Array(y)) if x.len() == y.len() => {
            for (i, (v, w)) in x.iter().zip(y).enumerate() {
                diff(v, w, format!("{path}[{i}]"), out);
            }
        }
        _ => out.push(format!(
            "{path}: {} != {}",
            a.to_string().chars().take(160).collect::<String>(),
            b.to_string().chars().take(160).collect::<String>()
        )),
    }
}

pub(crate) fn state_diff(a: &WorldState, b: &WorldState) -> Vec<String> {
    let j = |s: &WorldState| {
        serde_json::from_slice::<serde_json::Value>(&s.snapshot().expect("snapshot")).expect("json")
    };
    let mut out = Vec::new();
    diff(&j(a), &j(b), String::new(), &mut out);
    out
}

#[test]
fn advancing_is_step_size_independent() {
    for weather in [true, false] {
        let total = 4 * 1440 + 333;
        let (one, n1) = run_split(31, weather, &[total]);
        let (halves, n2) = run_split(31, weather, &[1000, 1777, total - 2777]);
        let mut small: Vec<i64> = vec![97; (total / 97) as usize];
        small.push(total % 97);
        let (many, n3) = run_split(31, weather, &small);
        assert_eq!(one.now, Instant::at_minute(10_000 + total));
        assert_eq!(
            state_diff(&one, &halves),
            Vec::<String>::new(),
            "weather={weather}"
        );
        assert_eq!(
            one.fingerprint().expect("fp"),
            halves.fingerprint().expect("fp"),
            "weather={weather}"
        );
        assert_eq!(
            state_diff(&one, &many),
            Vec::<String>::new(),
            "weather={weather}"
        );
        assert_eq!(
            one.fingerprint().expect("fp"),
            many.fingerprint().expect("fp"),
            "weather={weather}"
        );
        assert_eq!((n1, n1), (n2, n3));
        assert!(one.act.n > 0, "NPCs acted");
        let (again, _) = run_split(31, weather, &[total]);
        assert_eq!(
            one.fingerprint().expect("fp"),
            again.fingerprint().expect("fp")
        );
        let (other, _) = run_split(32, weather, &[total]);
        assert_ne!(
            one.fingerprint().expect("fp"),
            other.fingerprint().expect("fp")
        );
    }
}

/// What an act does hangs on its own instant, not on where the clock of the world stands meanwhile: at the start of a
/// slice of days, or at the act itself.
#[test]
fn an_act_leaves_the_same_wherever_the_clock_stands() {
    let or = oracles(true);
    let at = Instant::at_minute(10_000 + 3 * 1440 + 700);
    let day = at.minute().0.div_euclid(1440);
    for verb in ["eat", "drink"] {
        let acted = |clock: Instant| {
            let (mut st, ids) = world(33, &or);
            let own = FoodAt::Of(Party::Person(ids[2]));
            crate::larder::stock(&mut st, own, &[("bread", 2.0)]);
            st.now = clock;
            let r = req(ids[2], verb);
            let (out, _) = action::run(&mut st, &or, &mut NoExecutor, &r, Some(at));
            assert!(out.done, "{verb}: {:?}", out.code());
            // The step of the clock itself is no part of the act.
            st.now = at;
            st
        };
        let (before, there) = (acted(Instant::at_minute(10_000)), acted(at));
        assert_eq!(state_diff(&before, &there), Vec::<String>::new(), "{verb}");
        let fell = there.laid.values().any(|days| days.contains_key(&day));
        assert!(fell, "{verb}: what he left lies on the ground of that day");
    }
}

/// Who hid and went away hides no longer from one whose turn comes after that, though the clock of the world still stands
/// before both.
#[test]
fn who_left_his_hiding_place_is_seen_in_a_turn_ahead_of_the_clock() {
    let or = oracles(false);
    let (mut st, ids) = world(34, &or);
    let (who, eye) = (ActorId::Person(ids[2]), ActorId::Person(ids[3]));
    let t = |min: i64| Instant::at_minute(10_000 + min);
    st.whereabouts.relocate(who, PlaceId(900), None, t(0));
    st.marks.set_hidden(who, None, true);
    st.marks.hidden_since.insert(who, t(5));
    st.whereabouts.relocate(who, PlaceId(901), None, t(20));
    let hides = |st: &mut WorldState, min| st.at_moment(t(min), |st| st.hidden_from(who, eye));
    assert!(hides(&mut st, 10), "he is still where he hid");
    assert!(!hides(&mut st, 30), "he went away");
    assert_eq!(st.now, t(0));
}

/// The state after so many minutes in one piece, and in pieces of 97 and of 7 minutes.
fn whole_and_cut(start: &WorldState, or: &WorldOracles, total: i64) -> [WorldState; 3] {
    [total, 97, 7].map(|piece| {
        let mut st = start.clone();
        let mut left = total;
        while left > 0 {
            advance_minutes(&mut st, or, &mut NoExecutor, piece.min(left)).expect("advance");
            left -= piece;
        }
        st
    })
}

/// Who has turns of his own is settled at the start of a slice; so a slice ends at the minute at which a child grows out
/// of the care of others.
#[test]
fn a_child_grows_out_of_care_at_its_own_minute() {
    let or = oracles(true);
    let (mut st, ids) = world(35, &or);
    let of_care = st.now.saturating_add(Span::minutes(700));
    st.people.get_mut(ids[4]).expect("the child").core.born =
        of_care.saturating_add(-Span::saturating_years(6));
    let small = |st: &WorldState| {
        crate::life::tended(&or, &st.person(ids[4]).expect("the child").core, st.now)
    };
    assert!(small(&st));
    let [one, cut, fine] = whole_and_cut(&st, &or, 1000);
    assert!(!small(&one));
    assert_eq!(state_diff(&one, &cut), Vec::<String>::new());
    assert_eq!(state_diff(&one, &fine), Vec::<String>::new());
}

/// A body steps when he who lies senseless is looked at, and those beside him see him then; neither happens because the
/// clock was stopped meanwhile.
#[test]
fn the_senseless_are_looked_at_at_their_own_minutes() {
    use we_body::types::{LocCause, Wound};
    let or = oracles(true);
    // Who lies there: a man, a small child, one who is driven from outside and only bleeds.
    for (who, bleeds) in [(2, false), (2, true), (4, false), (4, true), (3, true)] {
        let (mut st, ids) = world(36, &or);
        let at = st.now;
        let small = at.saturating_add(-Span::saturating_years(3));
        for id in &ids[..5] {
            st.whereabouts
                .relocate(ActorId::Person(*id), PlaceId(900), None, at);
        }
        let p = st.people.get_mut(ids[who]).expect("he");
        if who == 4 {
            p.core.born = small;
        }
        if who == 3 {
            p.control = ControlKind::External(ControllerId(1));
        }
        let b = p.body.as_mut().expect("a body");
        if who != 3 {
            b.vit.loc_cause = Some(LocCause::Alcohol);
            b.alcohol(if who == 4 { 25.0 } else { 200.0 }, true);
        }
        if bleeds {
            let part = we_core::scale::BodyPart::LeftArm;
            let kind = we_contracts::scales::WoundKind::Cut;
            let id = we_core::id::WoundId(5);
            b.add_wound(Wound::new(id, part, kind, 1, 1.0, at), &mut Vec::new());
        }
        let [one, cut, fine] = whole_and_cut(&st, &or, 400);
        for (how, other) in [("97", &cut), ("7", &fine)] {
            let off = state_diff(&one, other);
            assert_eq!(off, Vec::<String>::new(), "{who} {bleeds} by {how}");
        }
    }
}

#[test]
fn days_pass_and_people_live_without_scenes() {
    let or = oracles(true);
    let (mut st, ids) = world(40, &or);
    let mut ex = NoExecutor;
    let ev = advance(
        &mut st,
        &or,
        &mut ex,
        Instant::at_minute(10_000 + 30 * 1440),
    )
    .expect("advance");
    for id in &ids {
        let p = st.person(*id).expect("p");
        assert!(
            p.core.alive,
            "{:?} died: {:?}",
            p.core.natural,
            p.body.as_ref().map(|b| b.vit.death_cause)
        );
    }
    // Each site ran its pipeline at its own local midnights (longitudes 10 and 130).
    let a = st.site(site_a()).expect("a").daily_done;
    let b = st.site(site_b()).expect("b").daily_done;
    assert_ne!(a, b);
    assert!(st.now.since(a) < Span::minutes(1440) && st.now.since(b) < Span::minutes(1440));
    assert!(
        ev.iter().any(|e| matches!(e, SimEvent::Background { .. })),
        "the background site lives by daily summaries"
    );
    assert!(advance(&mut st, &or, &mut ex, Instant::at_minute(5)).is_err());
    assert!(crate::daily::advance_years(&mut st, &or, &mut ex, f64::NAN).is_err());
}

#[test]
fn missing_weather_is_a_gap_not_a_guess() {
    let or = oracles(false);
    let (mut st, _) = world(41, &or);
    let mut ex = NoExecutor;
    let ev = advance_minutes(&mut st, &or, &mut ex, 3 * 1440).expect("advance");
    let gaps = ev
        .iter()
        .filter(|e| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.daily.no_weather")))
        .count();
    assert_eq!(gaps, 2, "one gap per site, reported once");
}

#[test]
fn long_skips_roll_up_and_natural_death_is_settled() {
    let mut or = oracles(false);
    or.cfg.max_catchup_days = 5;
    let (mut st, ids) = world(42, &or);
    let (now, end) = (st.now, st.now.saturating_add(Span::saturating_years(120)));
    // The spans of life are drawn when they come into the world. Here they end one after the other in the year of the
    // skip: the days without anybody are the same in one year as in a hundred.
    for (k, p) in ids.iter().enumerate() {
        let core = &mut st.people.get_mut(*p).expect("p").core;
        assert!(core.dies <= end, "nobody outlives 120 more years");
        core.dies = now.saturating_add(Span::minutes(1440 * (20 + 25 * k as i64) + 77));
    }
    let mut ex = NoExecutor;
    let ev = crate::daily::advance_years(&mut st, &or, &mut ex, 1.2).expect("advance");
    assert!(ev.iter().any(|e| matches!(e, SimEvent::Rollup { .. })));
    assert!(
        ids.iter().all(|p| !st.person(*p).expect("p").core.alive),
        "their spans have ended"
    );
    assert!(
        ev.iter()
            .filter(|e| matches!(e, SimEvent::PersonDied { .. }))
            .count()
            >= ids.len()
    );
    let fp = st.fingerprint().expect("fp");
    let r = req(ids[0], "wait");
    assert_eq!(
        action::judge(&st, &or, &r)
            .code
            .as_ref()
            .map(|c| c.as_str()),
        Some("actor.dead")
    );
    assert_eq!(st.fingerprint().expect("fp"), fp);
}

#[test]
fn house_fire_displaces_the_household_once() {
    let or = oracles(false);
    let (mut st, ids) = world(43, &or);
    housed(&mut st, site_a());
    let homes: std::collections::BTreeSet<PlaceId> = ids
        .iter()
        .take(5)
        .filter_map(|p| st.person(*p).expect("p").ext.home)
        .collect();
    let day = we_core::time::LocalDay(3);
    let at = st.now;
    let ev = crate::wide::house_fires(&mut st, &or, site_a(), day, at, 1.0);
    assert!(ev
        .iter()
        .any(|e| matches!(e, SimEvent::HomeDamaged { level: 4, .. })));
    assert!(ev.iter().any(|e| matches!(e, SimEvent::Displaced { .. })));
    assert!(ids
        .iter()
        .take(5)
        .filter(|p| st.person(**p).expect("p").core.alive)
        .all(|p| st.person(*p).expect("p").ext.displaced.is_some()));
    assert!(crate::wide::house_fires(&mut st, &or, site_a(), day, at, 0.0).is_empty());
    assert_eq!(
        st.site(site_a()).expect("a").wide.told.len(),
        homes.len(),
        "one piece of news for each home that burnt"
    );
    let (mut again, _) = world(43, &or);
    housed(&mut again, site_a());
    let ev2 = crate::wide::house_fires(&mut again, &or, site_a(), day, at, 1.0);
    assert_eq!(ev, ev2);
}

/// News nobody could learn is not lost in silence, and a kind without a fact key is not
/// marked as told.
#[test]
fn a_rumour_that_is_not_learned_is_a_gap() {
    let or = oracles(false);
    let (mut st, _) = world(44, &or);
    let (day, at) = (we_core::time::LocalDay(3), st.now);
    let is_gap =
        |e: &SimEvent| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.wide.rumor:"));
    let news = |kind: &'static str| crate::wide::News {
        kind,
        day,
        happened: at,
        strength: None,
        address: None,
        reach: crate::wide::Reach::Slow,
    };
    let ev = crate::wide::tell(&mut st, &or, site_a(), &news("Not a key!"), at, true);
    assert_eq!(ev.len(), 1, "{ev:?}");
    assert!(ev.iter().all(is_gap), "{ev:?}");
    assert!(st.site(site_a()).expect("a").wide.told.is_empty());
    // A good one is told without a gap, and once.
    let ev = crate::wide::tell(&mut st, &or, site_a(), &news("storm"), at, true);
    assert!(!ev.iter().any(is_gap), "{ev:?}");
    assert!(crate::wide::tell(&mut st, &or, site_a(), &news("storm"), at, true).is_empty());
    let told = &st.site(site_a()).expect("a").wide.told;
    assert_eq!(
        told.iter().map(|t| t.key.as_str()).collect::<Vec<_>>(),
        ["hazard.storm.c1n0.d3"]
    );
}

/// Weather with hourly detail for the local hazard stepper: dry hot afternoons with storms.
pub(crate) struct Stormy;
impl WeatherOracle for Stormy {
    fn at(&self, lat: f64, lon: f64, at: Instant) -> Option<WeatherSample> {
        Mild.at(lat, lon, at)
    }
    fn hazard_hours(
        &self,
        _lat: f64,
        _lon: f64,
        start: Instant,
        hours: u32,
    ) -> Option<Vec<we_hazards::local::HazardHour>> {
        let d = start.minute().0.div_euclid(1440);
        Some(
            (0..hours)
                .map(|h| {
                    let mut r = we_hazards::local::HazardHour::calm(30.0 + (d % 3) as f64, 20.0);
                    r.sun_elevation_deg = if (6..18).contains(&h) { 40.0 } else { -20.0 };
                    r.thunder = h == 15;
                    r.storm = h == 15;
                    r.wind_ms = 8.0;
                    r.gust_ms = if h == 15 { 32.0 } else { 10.0 };
                    r.cloud = 0.5;
                    r
                })
                .collect(),
        )
    }
    fn month_climate(
        &self,
        _lat: f64,
        _lon: f64,
        _at: Instant,
    ) -> Option<we_hazards::local::MonthClimate> {
        Some(we_hazards::local::MonthClimate {
            precip_mm: 10.0,
            norm_precip_mm: 60.0,
            spi3: -1.8,
            months_per_year: 12.0,
        })
    }
}

pub(crate) fn stormy_world(seed: u64) -> (WorldState, WorldOracles) {
    let mut or = WorldOracles::bare();
    or.weather = Some(Arc::new(Stormy));
    let (mut st, _) = world(seed, &or);
    for s in [site_a(), site_b()] {
        if let Some(x) = st.sites.get_mut(s) {
            x.hazard_site = Some(we_hazards::local::Site::flat(we_planet::Biome::Grassland));
        }
    }
    (st, or)
}

#[test]
fn local_hazards_step_with_hourly_weather_and_gap_without() {
    let (mut st, or) = stormy_world(5);
    let ev = advance_minutes(&mut st, &or, &mut NoExecutor, 1440 * 6).expect("advance");
    let gaps: Vec<&String> = ev
        .iter()
        .filter_map(|e| match e {
            SimEvent::Gap { code } if code.starts_with("sim.hazards") => Some(code),
            _ => None,
        })
        .collect();
    assert!(
        gaps.iter()
            .all(|g| !g.starts_with("sim.hazards.no_hourly_weather")),
        "{gaps:?}"
    );
    let a = st.sites.get(site_a()).expect("site");
    assert!(a.hazards.state.day.is_some(), "the stepper ran");
    // Same seed, same hazards.
    let (mut again, or2) = stormy_world(5);
    advance_minutes(&mut again, &or2, &mut NoExecutor, 1440 * 6).expect("advance");
    assert_eq!(
        st.fingerprint().expect("fp"),
        again.fingerprint().expect("fp")
    );
    // Split in two: identical.
    let (mut split, or3) = stormy_world(5);
    advance_minutes(&mut split, &or3, &mut NoExecutor, 1440 * 2 + 77).expect("advance");
    advance_minutes(&mut split, &or3, &mut NoExecutor, 1440 * 4 - 77).expect("advance");
    assert_eq!(
        st.fingerprint().expect("fp"),
        split.fingerprint().expect("fp")
    );
    // Mild has no hourly detail: the hazards day is a gap, nothing is stepped.
    let or = oracles(true);
    let (mut mild, _) = world(5, &or);
    let ev = advance_minutes(&mut mild, &or, &mut NoExecutor, 1440 * 2).expect("advance");
    assert!(ev
        .iter()
        .any(|e| matches!(e, SimEvent::Gap { code } if code.starts_with("sim.hazards.no_"))));
    assert!(mild
        .sites
        .get(site_a())
        .expect("site")
        .hazards
        .state
        .day
        .is_none());
}

#[test]
fn kin_bases_cover_household_kin_only() {
    let or = oracles(false);
    let (st, ids) = world(8, &or);
    let b = crate::kin::kin_bases(&st, site_a());
    assert_eq!(b.get(&(ids[1], ids[0])), Some(&(35, 35)));
    assert_eq!(b.get(&(ids[0], ids[1])), Some(&(35, 35)));
    assert!(b.keys().all(
        |(x, y)| ![ids[2], ids[3], ids[4]].contains(x) && ![ids[2], ids[3], ids[4]].contains(y)
    ));
}

#[test]
fn literacy_is_set_daily_from_the_site_tech_level() {
    let or = oracles(true);
    let (mut st, ids) = world(9, &or);
    st.sites.get_mut(site_a()).expect("site").tech_k = Some(6.0);
    st.set_site_lod(site_b(), Lod::Active).expect("lod");
    advance_minutes(&mut st, &or, &mut NoExecutor, 1440 * 2).expect("advance");
    for pid in &ids[..5] {
        let p = st.people.get(*pid).expect("p");
        if p.core.alive {
            assert!(p.literacy.is_some(), "{pid:?}");
        }
    }
    // The teacher writes (literate occupation or school era).
    assert_eq!(st.people.get(ids[1]).expect("p").literacy, Some(3));
    for pid in &ids[5..] {
        assert_eq!(
            st.people.get(*pid).expect("p").literacy,
            Some(0),
            "where nobody knows of a school one reads what one was taught"
        );
    }
}

#[test]
fn creature_bodies_are_ticked_daily() {
    let or = oracles(true);
    let (mut st, ids) = world(10, &or);
    let body = st
        .people
        .get(ids[0])
        .and_then(|p| p.body.clone())
        .expect("body");
    let cid = we_core::id::CreatureId(77);
    st.creatures.insert(
        cid,
        crate::state::Creature {
            id: cid,
            species: None,
            site: site_a(),
            alive: true,
            body: Some(body),
            cursor: None,
            name: String::new(),
        },
    );
    let mut ev = advance_minutes(&mut st, &or, &mut NoExecutor, 1440 * 3).expect("advance");
    let c = st.creatures.get(cid).expect("creature");
    assert!(c.cursor.is_some_and(|t| t > Instant::at_minute(10_000)));
    // Naked in the open, unfed and unwatered: it dies, once; of the cold in the first days already.
    ev.extend(advance_minutes(&mut st, &or, &mut NoExecutor, 1440 * 40).expect("advance"));
    let died = ev
        .iter()
        .filter(|e| matches!(e, SimEvent::CreatureDied { id, .. } if *id == cid))
        .count();
    assert_eq!(died, 1);
    assert!(!st.creatures.get(cid).expect("creature").alive);
}

/// life:WB-12: a skip and a live run of the same month bring the neighbours equally close to each other.
/// Off screen nobody acts, so the talks of a day come from `contacts`; they have to be as many as the NPC
/// queue makes. Closeness is capped, so a month alone hides a wrong count: the first days show it.
#[test]
fn a_month_off_screen_brings_people_as_close_as_a_month_on_screen() {
    const SEEDS: u64 = 6;
    let or = oracles(true);
    // the closeness of all pairs of site a after five days and after the month, over all seeds
    let closeness = |lod: Lod| -> [i64; 2] {
        let mut sum = [0i64; 2];
        for seed in 1..=SEEDS {
            let (mut st, ids) = world(seed, &or);
            for (_, p) in st.people.iter_mut() {
                // strangers with money: no kin base, and no death ends the talks of one run only
                (p.core.relation, p.core.head, p.core.dies) =
                    (Some(Relation::Neighbor), None, Instant::MAX);
                p.econ.wallet.cash = we_core::units::Money(10_000_000);
            }
            st.set_site_lod(site_a(), lod).expect("lod");
            // The world begins 40 minutes after a midnight of site a. Each step ends in the night after
            // one, so that no waking hours of the off-screen run are left unsettled.
            for (total, minutes) in sum.iter_mut().zip([5 * 1440 + 60, 25 * 1440]) {
                advance_minutes(&mut st, &or, &mut NoExecutor, minutes).expect("advance");
                for a in &ids[..5] {
                    *total += ids[..5]
                        .iter()
                        .filter_map(|b| st.ties.get(*a, *b))
                        .map(|t| i64::from(t.close))
                        .sum::<i64>();
                }
            }
        }
        sum
    };
    let (live, skip) = (closeness(Lod::Active), closeness(Lod::Background));
    for (when, l, s) in [
        ("five days", live[0], skip[0]),
        ("a month", live[1], skip[1]),
    ] {
        assert!(l > 0, "people talk on screen within {when}");
        let ratio = s as f64 / l as f64;
        assert!(
            (0.7..=1.4).contains(&ratio),
            "after {when}: closeness {s} off screen, {l} on screen"
        );
    }
}
