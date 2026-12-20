//! Property tests (proptest) for the invariants of s08 6: the pre-filter never changes a pass, order
//! independence, monotone physics, and the sealed port (forgotten reads like never known).

use crate::config::PerceptionConfig;
use crate::knowledge::ledger::{at_years, Learn, Ledger};
use crate::knowledge::port::PortVerdict;
use crate::knowledge::value::Value;
use crate::senses::core::{candidates, perceive_all, perceive_one, NoWake, SenseCtx};
use crate::senses::light::{self, combine_visibility, sight_level, visibility_contrast, Haze};
use crate::senses::sound::{energy_sum, level_at};
use proptest::prelude::*;
use we_contracts::keys::FactId;
use we_contracts::perception::*;
use we_contracts::scales::*;
use we_core::id::{ActorId, PersonId, WorldSeed};
use we_core::units::Compass;

fn a(n: u64) -> ActorId {
    ActorId::Person(PersonId(n))
}

#[derive(Clone, Debug)]
struct Src {
    x: f64,
    y: f64,
    db: Option<f64>,
    speech: bool,
    size: f64,
    moving: bool,
    vib: f64,
    light: Option<f64>,
    smell_r: Option<f64>,
    water: bool,
}

fn src_strategy() -> impl Strategy<Value = Src> {
    (
        (-3000.0f64..3000.0, -3000.0f64..3000.0),
        proptest::option::of(0.0f64..120.0),
        any::<bool>(),
        0.05f64..5.0,
        any::<bool>(),
        prop_oneof![Just(0.0), 0.0f64..200.0],
        proptest::option::of(0.0f64..2000.0),
        proptest::option::of(0.0f64..30.0),
        prop::bool::weighted(0.1),
    )
        .prop_map(|((x, y), db, speech, size, moving, vib, light, smell_r, water)| Src { x, y, db, speech, size, moving, vib, light, smell_r, water })
}

/// Sources spread over a 6 km square, many of them far, some close.
fn scene(raw: &[Src], near: &[Src]) -> Vec<Source> {
    raw.iter()
        .chain(near.iter())
        .enumerate()
        .map(|(i, r)| {
            let k = if i >= raw.len() { 0.01 } else { 1.0 };
            let mut s = Source::person(a(100 + i as u64), Pos3::new(r.x * k, r.y * k, 0.0));
            s.size_m = r.size;
            s.moving = r.moving;
            s.vibration_m = r.vib;
            s.light_cd = r.light;
            s.sound = r.db.map(|db| SoundEmission { kind: SoundKind::Other, db_1m: db, speech: r.speech });
            s.smell = r.smell_r.map(|range_m| SmellEmission::MixedIndoor { kind: FeltKind::from_index(0).unwrap(), range_m });
            if r.water {
                s.medium = Medium::Water;
            }
            s
        })
        .collect()
}

fn observer(n: u64, x: f64, y: f64, facing: f64) -> Observer {
    Observer { id: a(n), pos: Pos3::new(x, y, 0.0), facing: Compass::new(facing), senses: Senses::default(), medium: Medium::Air }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 96, ..ProptestConfig::default() })]

    /// s08 8.8: the spatial pre-filter never changes what is perceived, in any light, weather or fog.
    #[test]
    fn prefilter_never_changes_results(
        raw in prop::collection::vec(src_strategy(), 0..10),
        near in prop::collection::vec(src_strategy(), 0..4),
        lux_exp in -4.0f64..4.5,
        rain in proptest::option::of(0.0f64..80.0),
        fog in proptest::option::of(20.0f64..5000.0),
        facing in 0.0f64..360.0,
    ) {
        let srcs = scene(&raw, &near);
        let e = PerceptionEnv { lux: we_core::math::powf(10.0, lux_exp), rain_mm_h: rain, ..Default::default() };
        let on = PerceptionConfig::default();
        let off = PerceptionConfig { prefilter: false, ..PerceptionConfig::default() };
        let c_on = SenseCtx::new(&e, &OpenField, &OpenField, &on).with_visibility(fog);
        let c_off = SenseCtx::new(&e, &OpenField, &OpenField, &off).with_visibility(fog);
        let o = observer(1, 0.0, 0.0, facing);
        let p_on = perceive_one(&o, &srcs, &c_on, Some(1.22), None).unwrap();
        let p_off = perceive_one(&o, &srcs, &c_off, Some(1.22), None).unwrap();
        prop_assert_eq!(&p_on, &p_off);
        let cands = candidates(&o, &srcs, &c_off);
        for p in &p_off {
            prop_assert!(cands.iter().any(|s| s.id == p.src));
        }
    }

    /// Output does not depend on the order observers are given in.
    #[test]
    fn perceive_all_is_order_free(raw in prop::collection::vec(src_strategy(), 1..6), rot in 0usize..5) {
        let srcs = scene(&[], &raw);
        let e = PerceptionEnv { lux: 50.0, ..Default::default() };
        let cfg = PerceptionConfig::default();
        let ctx = SenseCtx::new(&e, &OpenField, &OpenField, &cfg);
        let mut obs: Vec<Observer> = (1..=5).map(|i| observer(i, i as f64 * 2.0, -(i as f64), (i * 70) as f64)).collect();
        let near = |_: ActorId| Some(1.22);
        let r1 = perceive_all(&obs, &srcs, &ctx, &near, &NoWake).unwrap();
        obs.rotate_left(rot);
        obs.reverse();
        let r2 = perceive_all(&obs, &srcs, &ctx, &near, &NoWake).unwrap();
        prop_assert_eq!(r1, r2);
    }

    /// Farther never looks better (Johnson criteria are monotone in visual angle).
    #[test]
    fn sight_is_monotone_in_distance(d in 0.1f64..5000.0, k in 1.0f64..10.0, size in 0.05f64..5.0, lux_exp in -3.0f64..4.5, moving: bool, face: bool) {
        let lux = we_core::math::powf(10.0, lux_exp);
        prop_assert!(sight_level(d * k, size, lux, 1.0, 1.0, moving, face) <= sight_level(d, size, lux, 1.0, 1.0, moving, face));
    }

    /// Sound falls with distance; energy sum lies between the loudest and loudest + 10 log10 n.
    #[test]
    fn sound_monotone_and_energy_bounded(db in 0.0f64..130.0, d in 1.0f64..5000.0, k in 1.0f64..10.0, xs in prop::collection::vec(0.0f64..120.0, 1..8)) {
        prop_assert!(level_at(db, d * k, 0.0) <= level_at(db, d, 0.0) + 1e-9);
        let m = xs.iter().cloned().fold(f64::MIN, f64::max);
        let s = energy_sum(&xs);
        prop_assert!(s >= m - 1e-9);
        prop_assert!(s <= m + 10.0 * we_core::math::log10(xs.len() as f64) + 1e-9);
    }

    /// Fog and precipitation combine to less than either; contrast stays in [0, 1] and falls with distance.
    #[test]
    fn visibility_combines(v1 in proptest::option::of(1.0f64..1e5), v2 in proptest::option::of(1.0f64..1e5), d in 0.0f64..1e4) {
        let v = combine_visibility(v1, v2);
        prop_assert_eq!(v.is_none(), v1.is_none() && v2.is_none());
        if let Some(v) = v {
            for x in [v1, v2].into_iter().flatten() {
                prop_assert!(v <= x * (1.0 + 1e-12));
            }
        }
        let c = visibility_contrast(d, v);
        prop_assert!((0.0..=1.0).contains(&c));
        prop_assert!(visibility_contrast(d + 10.0, v) <= c);
    }

    /// The sealed port: a learned fact is either held (Ok / ValueDiffers) or reads exactly like a fact
    /// never known; snapshot round-trips and identical histories give identical ports.
    #[test]
    fn port_forgotten_reads_as_never_known(
        facts in prop::collection::vec((0u8..12, 0.0f64..1.0, 0.05f64..1.0, 0.0f64..3.0), 1..10),
        seed in 0u64..1000,
        later in 0.0f64..60.0,
    ) {
        let build = || {
            let mut l = Ledger::new(WorldSeed(seed));
            for (k, imp, conf, t) in &facts {
                let f = FactId::new(format!("p.f{k}")).unwrap();
                l.learn(a(1), Learn::new(f, Value::Int(*k as i64), at_years(*t)).with_imp(*imp).with_conf(*conf)).unwrap();
            }
            l
        };
        let l = build();
        let t = at_years(3.0 + later);
        let port = l.port(a(1), t);
        prop_assert_eq!(&port, &build().port(a(1), t));
        let back = Ledger::from_snapshot(serde_json::from_str(&serde_json::to_string(&l.to_snapshot()).unwrap()).unwrap()).unwrap();
        prop_assert_eq!(&port, &back.port(a(1), t));
        let never = port.can_assert("p.never", None);
        prop_assert_eq!(&never, &PortVerdict::Unknown);
        let held = port.view(200);
        for (k, ..) in &facts {
            let key = format!("p.f{k}");
            let v = port.can_assert(&key, None);
            let in_view = held.items.iter().any(|i| i.fact.as_str() == key);
            if in_view {
                prop_assert_eq!(v, PortVerdict::Ok);
            } else {
                prop_assert_eq!(v, never.clone());
            }
        }
        // another agent never learned anything: every key reads Unknown
        let other = l.port(a(2), t);
        prop_assert!(other.is_empty());
    }
}

#[test]
fn haze_grades() {
    assert_eq!(Haze::of(30.0), Some(Haze::DenseFog));
    assert_eq!(Haze::of(800.0), Some(Haze::LightFog));
    assert_eq!(Haze::of(10_000.0), None);
    let v = combine_visibility(Some(1000.0), Some(1000.0)).unwrap();
    assert!((v - 500.0).abs() < 1e-9);
    // fog cuts the sight of a person at 300 m, and cuts it more when denser
    let e = PerceptionEnv { lux: 10_000.0, ..Default::default() };
    let cfg = PerceptionConfig::default();
    let o = observer(1, 0.0, 0.0, 0.0);
    let s = vec![Source::person(a(9), Pos3::new(0.0, 300.0, 0.0))];
    let strength = |fog: Option<f64>| {
        let ctx = SenseCtx::new(&e, &OpenField, &OpenField, &cfg).with_visibility(fog);
        perceive_one(&o, &s, &ctx, None, None).unwrap().iter().find(|p| p.channel() == Channel::Sight).map_or(0.0, |p| p.strength)
    };
    let clear = strength(None);
    let thin = strength(Some(Haze::ThinFog.visibility_m()));
    let dense = strength(Some(Haze::DenseFog.visibility_m()));
    assert!(clear > thin && thin > dense, "{clear} {thin} {dense}");
    assert_eq!(dense, 0.0);
    let _ = light::LUX_DAY;
}
