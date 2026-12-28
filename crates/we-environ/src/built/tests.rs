//! Tests of log cuts, door and shutter variants, bought leaves, the Pareto front, ties and the dwelling fabric.

use super::*;
use std::collections::BTreeMap;
use we_contracts::keys::SpeciesId;
use we_contracts::space::{BuiltBody, BuiltEcon, BuiltTool};
use we_contracts::scales::{Market, PriceGood};

fn facts(woods: &[&str], caps: &[&str], free_h: Option<f64>) -> BuiltFacts {
    let mut raw = BTreeMap::new();
    for w in woods {
        raw.insert(MaterialKey::new(*w).unwrap(), true);
    }
    let tools = caps
        .iter()
        .map(|c| BuiltTool { kind: we_contracts::keys::SpecKey::new("axe").unwrap(), hardness: 2, capability: PropKey::new(*c).unwrap() })
        .collect();
    let sp = SpeciesId(1);
    BuiltFacts {
        raw,
        tools,
        bodies: vec![BuiltBody { age_y: 35.0, species: sp, kg: 75.0, m: 1.75 }, BuiltBody { age_y: 8.0, species: sp, kg: 25.0, m: 1.28 }],
        econ: free_h.map(|f| BuiltEcon { income_h: None, cash: None, free_h: Some(f) }),
        // the Earth preset of the tests
        gravity_ms2: Some(G0),
        year_s: Some(JULIAN_YEAR_S),
        ..BuiltFacts::default()
    }
}

fn valid(r: &BuiltResult) {
    use we_contracts::validate::Record;
    assert!(r.errors().is_empty(), "{:?}", r.errors());
}

#[test]
fn log_and_cuts() {
    // rho pi D^2/4 L = M
    let d = log_diameter_m(100.0, 700.0, 2.0).unwrap();
    assert!((700.0 * math::PI * d * d / 4.0 * 2.0 - 100.0).abs() < 1e-9);
    assert!(log_diameter_m(0.0, 700.0, 2.0).is_none());
    assert_eq!(Way::Split.first(), 3);
    let c = Way::Split.cut(0.3, 3);
    assert!((c.t_m - math::PI * 0.3 / 8.0).abs() < 1e-12 && c.b_m == 0.15 && c.per_log == 8);
    assert!(c.t_m <= c.b_m, "k = 3 is the first board");
    let h = Way::Hew.cut(0.3, 1);
    assert!((h.t_m - 0.3 / math::SQRT_2).abs() < 1e-12 && h.t_m == h.b_m);
    let s = Way::Saw.cut(0.3, 3);
    assert!((s.t_m - 0.1).abs() < 1e-12 && (s.b_m - math::sqrt(0.09 - 0.01)).abs() < 1e-12);
    assert!((carry_limit_kg(35.0, 70.0, G0) - 2.0 * 42.0).abs() < 1e-9);
}

#[test]
fn another_planet_gives_another_door() {
    let f = facts(&["wood_oak_white"], &["split", "drill"], None);
    let site = |f: &BuiltFacts| {
        let mut d = Vec::new();
        let s = EnvironBuilt.site("door", f, &mut d);
        (s, d)
    };
    let earth = site(&f).0.unwrap();
    // half the gravity: twice the log and twice the leaf, the same push
    let light = site(&BuiltFacts { gravity_ms2: Some(G0 / 2.0), ..f.clone() }).0.unwrap();
    assert!((light.log_kg - 2.0 * earth.log_kg).abs() < 1e-9 && (light.hang_kg - 2.0 * earth.hang_kg).abs() < 1e-9);
    assert_eq!(light.push, earth.push);
    // a year twice as long: a part lasts half as many of them
    let slow = site(&BuiltFacts { year_s: Some(2.0 * JULIAN_YEAR_S), ..f.clone() }).0.unwrap();
    assert!((slow.year_ratio - 0.5).abs() < 1e-12);
    // what the planet does not say is a gap, not the Earth
    for (bad, what) in [(BuiltFacts { gravity_ms2: None, ..f.clone() }, "gravity"), (BuiltFacts { year_s: None, ..f.clone() }, "year_s")] {
        let r = EnvironBuilt.choose(&pk("door"), &bad);
        assert!(r.spec.is_none() && r.dropped.iter().any(|d| d.what.as_str() == what && d.why.as_str() == "missing"), "{r:?}");
    }
    for kind in ["window", "walls", "roof"] {
        let r = EnvironBuilt.choose(&pk(kind), &f);
        assert!(r.spec.is_none() && r.dropped.iter().any(|d| d.what.as_str() == "climate.t_mean_c"), "{kind}: {r:?}");
    }
}

#[test]
fn oak_door_with_pegs() {
    let f = facts(&["wood_oak_white"], &["split", "drill"], None);
    let r = EnvironBuilt.choose(&pk("door"), &f);
    valid(&r);
    let Some(PartSpec::Door(d)) = &r.spec else { panic!("a door is chosen: {r:?}") };
    assert_eq!(d.leaf_mat.as_ref().map(|m| m.as_str()), Some("wood_oak_white"));
    assert_eq!(d.fastener.as_ref().map(|x| x.kind), Some(FastenerKind::Peg));
    // spec sizes: max stature, max shoulder width, no clearance
    assert_eq!(d.height_m, Some(1.75));
    assert!((d.width_m.unwrap() - anthro::shoulder_width_m(1.75)).abs() < 1e-12);
    assert_eq!(r.choice.life_src, LifeSource::Source);
    assert!(r.hours.lo >= 0.0 && r.hours.hi.is_none_or(|h| h >= r.hours.lo));
    assert!(r.choice.estimated.iter().any(|e| e.as_str() == "split"));
}

#[test]
fn divisions_stop_at_the_first_weak_board() {
    let f = facts(&["wood_oak_white"], &["split", "drill"], None);
    let (vs, dropped) = EnvironBuilt.door_variants("door", &f);
    let push = body_force_n(35.0, 75.0);
    let hang = push / G0;
    let mut ks: Vec<u32> = vs.iter().map(|v| v.num).collect();
    ks.sort();
    ks.dedup();
    assert!(!ks.is_empty());
    assert!(ks.windows(2).all(|w| w[1] == w[0] + 1), "consecutive divisions {ks:?}");
    let last = *ks.last().unwrap();
    assert!(dropped.iter().any(|d| d.what.as_str() == format!("door.wood_oak_white.split_{}", last + 1) && d.why.as_str() == "too_weak"));
    for v in &vs {
        assert!(v.bend_n >= push && v.leaf_kg <= hang + 1e-9);
        // n = ceil(push / Z_low)
        assert_eq!(v.fastener.l_m, 2.0 * v.thickness_m);
        let z = peg_double_shear_n(v.fastener.d_m, materials::mid(materials::table(), "wood_oak_white", "g").unwrap(), v.g).unwrap().0;
        assert_eq!(v.fastener.n, (push / z).ceil() as u32);
        // split boards are wedges at levels 1 and 2
        let lk = v.quant("leaf_kg").unwrap();
        assert!((lk[1].0 - WEDGE_MASS * lk[0].0).abs() < 1e-9);
        let ln = v.quant("leaf_n").unwrap();
        assert!((ln[1].1 + WEDGE_BEND * v.bend_n).abs() < 1e-6 * v.bend_n);
    }
}

#[test]
fn nails_need_metal_and_hammer_and_saw_needs_metal() {
    let f = facts(&["wood_spruce_w"], &["saw", "hammer", "chop"], None);
    let (vs, d) = EnvironBuilt.door_variants("door", &f);
    assert!(vs.is_empty());
    assert!(d.iter().any(|x| x.what.as_str() == "way.saw" && x.why.as_str() == "no_metal"));
    let mut g = f.clone();
    g.tech = vec![pk("iron_smelting")];
    let (vs, _) = EnvironBuilt.door_variants("door", &g);
    assert!(!vs.is_empty());
    assert!(vs.iter().all(|v| v.fastener.kind == FastenerKind::Nail));
    assert!(vs.iter().any(|v| v.way == Way::Saw));
    for v in &vs {
        assert!(v.fastener.l_m > v.thickness_m);
    }
    let r = EnvironBuilt.choose(&pk("door"), &g);
    valid(&r);
    assert!(r.spec.is_some());
}

#[test]
fn window_shutter_is_smaller_than_a_door() {
    let f = facts(&["wood_oak_white"], &["split", "drill"], None);
    let (doors, _) = EnvironBuilt.door_variants("door", &f);
    let mut f = f;
    f.climate.t_mean_c = Some(10.0);
    let (wins, _) = EnvironBuilt.door_variants("window", &f);
    assert!(!wins.is_empty());
    assert!(wins[0].width_m * wins[0].height_m < doors[0].width_m * doors[0].height_m);
    let r = EnvironBuilt.choose(&pk("window"), &f);
    valid(&r);
    assert!(r.spec.is_some());
}

#[test]
fn heat_objective_only_outside_and_with_climate() {
    let mut f = facts(&["wood_oak_white", "wood_spruce_w"], &["split", "saw", "drill"], None);
    f.tech = vec![pk("iron")];
    let (vs, _) = EnvironBuilt.door_variants("door", &f);
    assert!(!vs.is_empty());
    assert!(vs.iter().all(|v| v.heat_w.is_none() && v.quant("heat_w").is_none()));
    assert!(!compared(&vs).contains(&"heat_w"));
    f.climate.t_cold_c = Some(-5.0);
    let (vs, _) = EnvironBuilt.door_variants("door", &f);
    for v in &vs {
        let lam = materials::bounds(materials::table(), &v.mat, "lam").unwrap().0;
        let want = v.width_m * v.height_m * 20.5 / (RSI + v.thickness_m / lam + RSE);
        assert!((v.heat_w.unwrap() - want).abs() < 1e-9);
    }
    assert!(compared(&vs).contains(&"heat_w"));
    let (vi, _) = EnvironBuilt.door_variants("door_in", &f);
    assert!(vi.iter().all(|v| v.heat_w.is_none()));
    f.climate.t_cold_c = None;
    f.climate.t_mean_c = Some(5.0);
    assert_eq!(cold_dt_k("door", &f.climate), Some(10.5));
}

#[test]
fn bought_leaf_needs_market_prices_cash_and_income() {
    let mut f = facts(&[], &[], Some(500.0));
    let r = EnvironBuilt.choose(&pk("door"), &f);
    assert!(r.spec.is_none() && r.dropped.iter().any(|d| d.what.as_str() == "door.bought" && d.why.as_str() == "no_market"));
    f.market = Some(Market::Weekly);
    f.price_unit = Some(2.0);
    f.prices.insert(PriceGood::Timber, 1.5);
    f.econ = Some(BuiltEcon { income_h: Some(1.0), cash: Some(1.0), free_h: Some(500.0) });
    let r = EnvironBuilt.choose(&pk("door"), &f);
    assert!(r.spec.is_none() && r.dropped.iter().any(|d| d.why.as_str() == "unaffordable"), "{r:?}");
    f.econ = Some(BuiltEcon { income_h: None, cash: Some(1000.0), free_h: Some(500.0) });
    let r = EnvironBuilt.choose(&pk("door"), &f);
    assert!(r.spec.is_none() && r.dropped.iter().any(|d| d.why.as_str() == "no_income"));
    f.econ = Some(BuiltEcon { income_h: Some(1.0), cash: Some(1000.0), free_h: Some(500.0) });
    let r = EnvironBuilt.choose(&pk("door"), &f);
    valid(&r);
    let Some(PartSpec::Door(d)) = &r.spec else { panic!("bought door: {r:?}") };
    assert_eq!(d.leaf_mat.as_ref().map(|m| m.as_str()), Some(BOUGHT_WOOD));
    assert!(r.choice.estimated.iter().any(|e| e.as_str() == "buy.leaf"));
    assert!(r.choice.key.as_ref().unwrap().as_str().starts_with("door.bought."));
}

#[test]
fn bought_and_own_trade_money_for_work() {
    let mut f = facts(&["wood_oak_white"], &["split", "drill"], None);
    f.market = Some(Market::Weekly);
    f.price_unit = Some(1.0);
    f.prices.insert(PriceGood::Timber, 1.0);
    f.econ = Some(BuiltEcon { income_h: Some(1.0), cash: Some(1e6), free_h: None });
    let (vs, _) = EnvironBuilt.door_variants("door", &f);
    let front = pareto(&vs);
    assert!(front.iter().any(|v| v.bought) && front.iter().any(|v| !v.bought), "neither dominates: buy_h vs wood");
}

#[test]
fn craft_halves_own_way_work() {
    let f = facts(&["wood_oak_white"], &["split", "drill"], None);
    let mut g = f.clone();
    g.crafts = vec![pk("carpentry")];
    let (a, _) = EnvironBuilt.door_variants("door", &f);
    let (b, _) = EnvironBuilt.door_variants("door", &g);
    assert_eq!(a.len(), b.len());
    assert!(b[0].work_h.0 < a[0].work_h.0 && b[0].work_h.1 < a[0].work_h.1);
}

#[test]
fn pareto_drops_dominated() {
    let f = facts(&["wood_oak_white", "wood_ash_white", "wood_spruce_w"], &["split", "hew", "drill"], None);
    let (vs, _) = EnvironBuilt.door_variants("door", &f);
    let front = pareto(&vs);
    assert!(!front.is_empty() && front.len() <= vs.len());
    // no front member is beaten by any variant
    let names = compared(&vs);
    let tags: Vec<Tags> = vs.iter().map(DoorVariant::tags).collect();
    for v in &front {
        let tv = v.tags();
        assert!(!vs.iter().zip(&tags).any(|(o, to)| o.key != v.key && beats(o, v, to, &tv, &names)));
    }
    // a cloned variant with more wood and the same rest is dominated
    let mut worse = vs[0].clone();
    worse.key = "zz.worse".into();
    worse.num += 100;
    for (n, q) in worse.q.iter_mut() {
        if n == "wood_kg" {
            *q = q.map(|x| x.map(|(lo, hi)| (lo + 1e6, hi + 1e6)));
        }
    }
    let both = vec![vs[0].clone(), worse];
    let p = pareto(&both);
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].key, vs[0].key);
}

#[test]
fn fabric_parts() {
    let mut f = facts(&[], &[], None);
    f.climate.t_mean_c = Some(10.0);
    f.climate.biome = Some(we_contracts::keys::BiomeKey::new("taiga").unwrap());
    f.tech = vec![pk("iron_smelting")];
    for k in ["walls", "roof", "hearth"] {
        let r = EnvironBuilt.choose(&pk(k), &f);
        valid(&r);
        let Some(PartSpec::Other { kind, params }) = &r.spec else { panic!("{k}: {r:?}") };
        assert_eq!(kind.as_str(), k);
        assert!(!params.is_empty() && r.hours.lo >= 0.0);
        assert!(r.choice.key.is_some());
    }
    let w = EnvironBuilt.choose(&pk("walls"), &f);
    assert_eq!(w.choice.key.as_ref().unwrap().as_str(), "walls.log");
    assert!(w.choice.estimated.iter().any(|e| e.as_str() == "fell"));
    f.tech = vec![pk("modern")];
    let h = EnvironBuilt.choose(&pk("hearth"), &f);
    assert!(h.spec.is_none() && h.dropped.iter().any(|d| d.why.as_str() == "modern_heating"));
    assert_eq!(tier_of_facts(&f), TechTier::Modern);
    assert!((wall_hours_m3(WallMat::Adobe) - (5.0 / 2.6 + 1.71)).abs() < 1e-12);
    let mut est = Vec::new();
    let earth = wall_work_h(WallMat::Adobe, 2.6, 0.4, 4.0, false, 0.0, &[], &mut est);
    assert!((earth.0 - 5.0).abs() < 1e-12 && (earth.1 - (5.0 + 2.6 * 1.71)).abs() < 1e-9 && est.is_empty());
    let stone = wall_work_h(WallMat::Stone, 1.0, 0.5, 4.0, true, 0.0, &[], &mut est);
    assert!((stone.0 - (52.5 + 4.0 * 2.4)).abs() < 1e-9 && est.is_empty(), "Pegoretti with iron tools");
    let _ = wall_work_h(WallMat::Stone, 1.0, 0.5, 4.0, false, 0.0, &[], &mut est);
    assert_eq!(est, vec!["work.walls.stone".to_string()]);
}

#[test]
fn ties_are_decided_deterministically() {
    let woods = ["wood_oak_white", "wood_spruce_w", "wood_ash_white"];
    let mut f = facts(&woods, &["split", "saw", "hew", "drill", "hammer"], None);
    f.tech = vec![pk("iron")];
    let a = EnvironBuilt.choose(&pk("door"), &f);
    let mut f2 = f.clone();
    f2.tools.reverse();
    let b = EnvironBuilt.choose(&pk("door"), &f2);
    assert_eq!(a, b, "order-independent");
    valid(&a);
    assert!(a.spec.is_some(), "a spec exists whenever a variant does");
    assert!(!a.choice.tie);
    if a.choice.front.len() > 1 {
        assert!(a.dropped.iter().any(|d| d.what.as_str() == "built.choice" && d.why.as_str() == "tie_broken_by_wood"));
        let (vs, _) = EnvironBuilt.door_variants("door", &f);
        let front = pareto(&vs);
        let min_wood = front.iter().map(|v| wood_hi(v)).fold(f64::INFINITY, f64::min);
        let chosen = vs.iter().find(|v| Some(v.key.as_str()) == a.choice.key.as_ref().map(|k| k.as_str())).unwrap();
        assert_eq!(wood_hi(chosen), min_wood);
    }
    let mut g = f.clone();
    g.econ = Some(BuiltEcon { income_h: None, cash: None, free_h: Some(500.0) });
    let c = EnvironBuilt.choose(&pk("door"), &g);
    valid(&c);
    assert!(c.spec.is_some());
}
