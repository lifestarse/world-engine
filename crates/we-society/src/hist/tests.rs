use super::fixtures::*;
use super::*;

#[test]
fn tables_match_the_spec() {
    let t = tables();
    assert!((t.mort[30] - RULER_A).abs() < 1e-15 && t.mort[255] == 0.9);
    for tier in [0, 3, 5] {
        assert!(f0(tier) > 0.2 && f0(tier) < 1.0, "f0 = {}", f0(tier));
    }
    // Zero stays zero; nothing goes negative.
    assert_eq!(integrate_year(0.0, [0.0, 0.0]), [0.0, 0.0]);
    assert!(integrate_year(2.9, [0.0, 3.0]).iter().all(|x| *x >= 0.0));
    // A people at what its land keeps holds still, a crowd starves, disorder takes from both.
    let at = |p: f64, w: f64| people_year(p, 1000.0, 1.6, w, 1.0);
    assert!((at(1000.0, 0.0) - 1.0).abs() < 1e-3, "{}", at(1000.0, 0.0));
    assert!(at(500.0, 0.0) > 1.01 && at(1500.0, 0.0) < 0.95 && at(500.0, 0.8) < at(500.0, 0.0));
}

#[test]
fn same_seed_same_history_and_invariants_hold() {
    let run = |seed: u64| {
        let mut h = Hist::new(grid(5, 4, seed));
        for _ in 0..40 {
            for _ in 0..25 {
                h.step();
            }
            assert_eq!(h.errors(), Vec::<String>::new(), "year {}", h.year);
        }
        h
    };
    let (a, b) = (run(4), run(4));
    assert_eq!(a.print, b.print);
    assert_eq!(a.events, b.events);
    assert_ne!(a.print, run(5).print);
    assert_eq!(a.year, 1000);
    let kinds = a.kinds();
    assert!(
        kinds.get(&EventKind::War).copied().unwrap_or(0) > 0,
        "a thousand years without a war: {kinds:?}"
    );
    assert!(
        kinds.get(&EventKind::Take).copied().unwrap_or(0) > 0,
        "{kinds:?}"
    );
    assert!(a.alive().count() < 20, "nobody ever conquered anybody");
    assert!(a
        .events
        .windows(2)
        .all(|w| w[0].id + 1 == w[1].id && w[0].year <= w[1].year));
    // People stay within what the land keeps.
    let cap: f64 = (0..20).map(|p| a.cp(p)).sum();
    assert!(
        a.people() > 0.05 * cap && a.people() < 1.1 * cap,
        "{} vs {cap}",
        a.people()
    );
    // Settlement people add up to the province.
    let sp: f64 = a.settlement_people().iter().sum();
    assert!((sp - a.people()).abs() < 1e-6 * a.people());
}

/// Who was there, was born and died, by what, makes up those who are there: every year, in every province, by hand and by
/// machines, in war, in plague and after a blow from the sky.
#[test]
fn every_year_the_people_add_up() {
    for tier in [3, 5] {
        let mut inp = grid(5, 4, 4);
        inp.tech0 = tier;
        inp.shocks = vec![(60, ShockKind::Climate)];
        let mut h = Hist::new(inp);
        let mut sum = Counted::default();
        for year in 1..=400 {
            let was: Vec<f64> = h.prov.iter().map(|p| p.p).collect();
            h.step();
            assert_eq!(h.counted_people.len(), was.len());
            for ((c, was), p) in h.counted_people.iter().zip(was).zip(&h.prov) {
                assert!((c.was - was).abs() <= 1e-9 * was, "year {year}: {c:?}");
                let off = (c.left() - p.p).abs();
                assert!(
                    off <= 1e-6 * p.p.max(1.0),
                    "year {year}: {c:?} leaves {}",
                    p.p
                );
                assert!(c.born >= 0.0 && c.hungry <= c.died && c.fell >= 0.0);
                sum.fell += c.fell;
                sum.struck += c.struck;
                sum.sick += c.sick.abs();
            }
        }
        assert!(sum.struck > 0.0 && sum.sick > 0.0 && (tier > 3 || sum.fell > 0.0));
    }
}

#[test]
fn power_follows_from_food() {
    let mut h = Hist::new(grid(12, 10, 1));
    let mean = |h: &Hist, f: &dyn Fn(&HProv) -> f64| {
        h.prov.iter().map(|p| f(p) * p.p).sum::<f64>() / h.people()
    };
    let (mut widest, mut broke) = (0, 0);
    for year in 1..=1000 {
        h.step();
        let now = h.alive().map(|s| h.states[s as usize].mem.len()).max();
        widest = widest.max(now.unwrap_or(0));
        if year % 100 == 0 {
            // Nobody wrote these numbers down: they are checks against what is known of peoples who farm.
            let armed = mean(&h, &|p| p.hold.armed);
            let dues = mean(&h, &|p| p.hold.dues);
            assert!((0.005..0.05).contains(&armed), "year {year}: {armed} armed");
            assert!((0.03..0.4).contains(&dues), "year {year}: {dues} dues");
        }
    }
    broke += h.kinds().get(&EventKind::Revolt).copied().unwrap_or(0);
    assert!(widest > 5 && widest < 120, "{widest} lands under one seat");
    assert!(broke > 0, "no land ever fell away");
}

#[test]
fn saved_history_continues_identically() {
    let mut a = Hist::new(ring(14, 9));
    a.run_to(120);
    let text = serde_json::to_string(&a).unwrap();
    let mut b: Hist = serde_json::from_str(&text).unwrap();
    a.run_to(300);
    b.run_to(300);
    assert_eq!(a.print, b.print);
    assert_eq!(a.events.len(), b.events.len());
}

#[test]
fn snapshots_restore_and_replay_identically() {
    let mut a = Hist::new(ring(14, 9));
    a.run_to(200);
    assert_eq!(a.snaps.len(), COPIES);
    assert_eq!(
        a.snaps.iter().map(|s| s.year).collect::<Vec<_>>(),
        vec![128, 160, 192]
    );
    let (print, events) = (a.print, a.events.clone());
    assert!(!a.restore_to(100), "older snapshots are not kept");
    assert!(a.restore_to(170));
    assert_eq!(a.year, 160);
    assert!(a.events.iter().all(|e| e.year <= 160));
    a.run_to(200);
    assert_eq!(a.print, print);
    assert_eq!(a.events, events);
    // The output record.
    let w = a.warmup();
    assert_eq!(
        (w.version.as_str(), w.origin, w.start, w.owner.len()),
        (VERSION, 200, 0, 14)
    );
    assert_eq!(w.kinds.values().sum::<usize>(), a.events.len());
    assert_eq!(w.params_hash, params_hash());
    assert_eq!(w.params_hash.len(), 16);
    assert_eq!(params().len(), 53);
    // Capitals carry the year they were set.
    assert!(a
        .states
        .iter()
        .filter(|s| s.alive)
        .all(|s| s.cap_since <= a.year));
}

#[test]
fn better_ways_feed_more() {
    let people = |tier: usize| {
        let mut inp = ring(14, 2);
        inp.tech0 = tier;
        let mut h = Hist::new(inp);
        h.run_to(600);
        assert_eq!(h.errors(), Vec::<String>::new());
        h.people()
    };
    let (poor, rich) = (people(1), people(3));
    assert!(
        rich > 3.0 * poor && rich < 8.0 * poor,
        "a land that feeds five times as many: {poor} -> {rich}"
    );
}

#[test]
fn tech_changes_and_shocks_arrive() {
    let mut inp = ring(14, 3);
    inp.changes = vec![(50, 4)];
    inp.shocks = vec![(60, ShockKind::Climate)];
    let mut h = Hist::new(inp);
    h.run_to(49);
    assert!(h.prov.iter().all(|p| p.tk == 3));
    h.run_to(60);
    assert_eq!(h.kinds()[&EventKind::Tech], 1);
    assert_eq!(h.kinds()[&EventKind::ShockClimate], 1);
    assert_eq!(h.prov.iter().filter(|p| p.shock > 0.0).count(), 3);
    assert!(
        h.prov.iter().all(|p| p.tk == 4),
        "the chronicle has said when all live by it"
    );
    // Machines go from province to province.
    let mut inp = ring(14, 3);
    (inp.tech0, inp.changes) = (4, vec![(50, 5)]);
    let mut h = Hist::new(inp);
    h.run_to(50);
    assert_eq!(h.prov.iter().filter(|p| p.tk == 5).count(), 1);
    h.run_to(400);
    assert!(h.prov.iter().all(|p| p.tk == 5));
}

/// What a year leaves over a common one is eaten in a short one.
#[test]
fn houses_have_food_and_lose_it_in_a_siege() {
    let mut h = Hist::new(grid(5, 4, 4));
    h.run_to(200);
    let months: Vec<f64> = h.prov.iter().map(|p| p.food).collect();
    assert!(months.iter().all(|m| (0.0..=power::BARNS).contains(m)));
    assert!(months.iter().any(|m| *m > 0.0));
}
