//! we-society: a century of history neither empties a country nor bursts it, and its books of land stay whole.
use we_core::canon::to_canon_string;
use we_invariants::{none, within};
use we_society::hist::fixtures::{grid, ring};
use we_society::hist::{Fill, Hist};

#[test]
fn a_century_neither_empties_nor_bursts_a_country() {
    for seed in 1..=6 {
        for input in [
            ring(8, seed, Fill::Emergent),
            grid(4, 3, seed, Fill::Emergent),
        ] {
            within("a century of history", 180, move || {
                let mut h = Hist::new(input);
                // The first years only settle the land.
                h.run_to(50);
                let start = h.people();
                assert!(start > 1000.0, "seed {seed}: {start} people");
                for year in 51..=150 {
                    h.step();
                    none(&format!("seed {seed}, year {year}"), &h.errors());
                    let now = h.people();
                    assert!(
                        now > 0.2 * start && now < 5.0 * start,
                        "seed {seed}, year {year}: {start} -> {now}"
                    );
                    let towns: f64 = h.settlement_people().iter().sum();
                    assert!(
                        (towns - now).abs() < 1e-6 * now,
                        "seed {seed}, year {year}: {now} people, {towns} in the towns"
                    );
                    assert!(
                        h.settlement_people().iter().all(|p| *p >= 1.0),
                        "seed {seed}, year {year}: an empty town"
                    );
                }
            });
        }
    }
}

#[test]
fn one_seed_has_one_history() {
    let run = |seed: u64| {
        let mut h = Hist::new(grid(4, 3, seed, Fill::Emergent));
        h.run_to(120);
        (h.print, to_canon_string(&h.snapshot().prov).unwrap())
    };
    assert_eq!(run(5), run(5));
    assert_ne!(run(5).0, run(6).0);
}
