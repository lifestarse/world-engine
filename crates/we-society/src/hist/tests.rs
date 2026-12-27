use super::fixtures::*;
use super::*;

#[test]
fn tables_match_the_spec() {
    let t = tables();
    assert_eq!(t.a_tab[400], 0.0);
    assert!(
        (t.a_tab[1000] - 0.892644).abs() < 2e-6,
        "final size at R0 = 2.5 is {}",
        t.a_tab[1000]
    );
    assert!(t.a_tab.windows(2).all(|w| w[0] <= w[1]));
    assert!((t.mort[30] - RULER_A).abs() < 1e-15 && t.mort[255] == 0.9);
    assert!(f0() > 0.2 && f0() < 1.0, "f0 = {}", f0());
    // Zero stays zero; nothing goes negative.
    let y = integrate_year([0.0, 0.0, 0.0]);
    assert_eq!(y, [0.0, 0.0, 0.0]);
    assert!(integrate_year([2.9, 0.0, 3.0]).iter().all(|x| *x >= 0.0));
}

#[test]
fn same_seed_same_history_and_invariants_hold() {
    let run = |seed: u64| {
        let mut h = Hist::new(grid(5, 4, seed, Fill::Emergent));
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
    // Emergent: people stay within the land's capacity scale.
    let cap: f64 = (0..20).map(|p| a.cp(p)).sum();
    assert!(
        a.people() > 0.05 * cap && a.people() < 1.2 * cap,
        "{} vs {cap}",
        a.people()
    );
    // Settlement people add up to the province.
    let sp: f64 = a.settlement_people().iter().sum();
    assert!((sp - a.people()).abs() < 1e-6 * a.people());
}

#[test]
fn saved_history_continues_identically() {
    let mut a = Hist::new(ring(14, 9, Fill::Emergent));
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
    let mut a = Hist::new(ring(14, 9, Fill::Emergent));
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
    // Python parity of the reference value (s04 A.1)
    assert_eq!(params_hash(), "8c7c59cef594cb8e");
    assert_eq!(params_py().len(), 66);
    for (x, s) in [
        (0.015, "0.015"),
        (2.0, "2.0"),
        (0.0002, "0.0002"),
        (1e-5, "1e-05"),
        (1.5e-7, "1.5e-07"),
        (1e16, "1e+16"),
        (1234.5, "1234.5"),
        (-0.1, "-0.1"),
    ] {
        assert_eq!(py_float_repr(x), s);
    }
    assert_eq!(params().len(), 59);
    // Capitals carry the year they were set.
    assert!(a
        .states
        .iter()
        .filter(|s| s.alive)
        .all(|s| s.cap_since <= a.year));
}

#[test]
fn scripted_fill_dictates_the_level() {
    let series: Vec<f64> = (0..=1000).map(|y| 0.2 + 0.0006 * f64::from(y)).collect();
    let mut h = Hist::new(ring(14, 2, Fill::Scripted { series }));
    let p0 = h.people();
    h.run_to(1000);
    assert!(
        h.people() > 1.5 * p0,
        "the population follows a fourfold rise of the fill: {p0} -> {}",
        h.people()
    );
    assert_eq!(h.errors(), Vec::<String>::new());
}

#[test]
fn tech_changes_and_shocks_arrive() {
    let mut inp = ring(14, 3, Fill::Emergent);
    inp.changes = vec![(50, 4)];
    inp.shocks = vec![(60, ShockKind::Climate)];
    let mut h = Hist::new(inp);
    h.run_to(49);
    assert!(h.prov.iter().all(|p| p.tk == 3));
    h.run_to(60);
    assert_eq!(h.kinds()[&EventKind::Tech], 1);
    assert_eq!(h.kinds()[&EventKind::ShockClimate], 1);
    assert_eq!(h.prov.iter().filter(|p| p.shock > 0.0).count(), 3);
    h.run_to(400);
    assert!(
        h.prov.iter().all(|p| p.tk == 4),
        "tech diffuses over the ring"
    );
}
