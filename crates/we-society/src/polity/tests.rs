//! Tests of the polity simulator: invariants, determinism, decisions, wars, secession, capitals, dynasties and prices.

use super::*;
use crate::geo::tests::geo;
use crate::power::{feed_year, Realm, BARNS, YEAR_MONTHS};

pub(crate) fn sim(tier: TechTier) -> PolitySim {
    let (s, g) = geo(tier);
    let cfg = SimConfig::new(&g, &s, &Species::human(), 5);
    PolitySim::genesis(Arc::new(g), cfg, 1000)
}

/// A state brings to a place its own armed and nobody else's, each as far as his people get there; and nothing comes from a land
/// that has no way there.
#[test]
fn a_host_is_gathered_from_the_lands_of_its_state_by_their_way() {
    let mut s = sim(TechTier::Medieval);
    for h in &mut s.st.holds {
        h.armed = 0.02;
    }
    let mut from_afar = 0;
    for to in 0..s.geo.provs.len() as u32 {
        let row = &s.geo.near[s.geo.provs[to as usize].main as usize];
        let mut all = 0.0;
        for state in s.alive() {
            let host = s.host(state, to);
            let armed: f64 = s
                .lands(state)
                .map(|p| 0.02 * s.heads(p) * s.follows(p))
                .sum();
            assert!(host.heads <= armed * (1.0 + 1e-9), "{state} {to}");
            assert!(host.days < 0.5 * crate::power::rules().season_d);
            from_afar += usize::from(s.st.own[to as usize] != Some(state) && host.force > 0.0);
            all += host.heads;
        }
        let owned = row.iter().filter(|x| s.st.own[x.prov as usize].is_some());
        let come: f64 = owned
            .map(|x| 0.02 * s.heads(x.prov) * s.follows(x.prov) * x.part)
            .sum();
        assert!(
            (all - come).abs() <= 1e-9 * come.max(1.0),
            "{to}: {all} {come}"
        );
        for p in 0..s.geo.provs.len() as u32 {
            assert_eq!(s.days(p, to).is_finite(), row.iter().any(|x| x.prov == p));
        }
    }
    assert!(from_afar > 0);
}

/// Fire needs the oxygen of the planet the polity stands on.
#[test]
fn fire_follows_the_oxygen_of_the_planet() {
    let (s, g) = geo(TechTier::Medieval);
    let fire = |o2_bar: f64| {
        SimConfig::new(
            &g,
            &Surface {
                o2_bar,
                ..s.clone()
            },
            &Species::cave(),
            5,
        )
        .fire
    };
    // Sixteen parts of a hundred, by the pressure of the air there.
    let whole = s.pressure_bar;
    let need = we_core::air::flame_share(we_core::air::OPEN_FIRE_SHARE, whole) * whole;
    assert!(fire(1.05 * need) && !fire(0.95 * need) && !fire(0.0));
}

#[test]
fn genesis_is_valid_and_deterministic() {
    let a = sim(TechTier::Medieval);
    assert!(a.validate().is_empty(), "{:?}", a.validate());
    assert!(!a.alive().is_empty());
    let b = sim(TechTier::Medieval);
    assert_eq!(a.fingerprint(), b.fingerprint());
    // Neolithic keeps fewer capitals and leaves land unowned.
    let n = sim(TechTier::Neolithic);
    assert!(n.validate().is_empty());
    assert!(n.st.own.iter().any(|o| o.is_none()));
}

#[test]
fn three_centuries_keep_the_invariants_and_things_happen() {
    let mut s = sim(TechTier::Medieval);
    let f0 = s.fingerprint();
    let mut kinds: BTreeMap<PKind, usize> = BTreeMap::new();
    for _ in 0..300 {
        s.step();
        let v = s.validate();
        assert!(
            v.is_empty(),
            "year {}: {:?}",
            s.st.year,
            &v[..v.len().min(5)]
        );
    }
    assert_ne!(f0, s.fingerprint());
    for e in &s.log.events {
        *kinds.entry(e.kind).or_default() += 1;
        assert!((0.0..1.0).contains(&e.frac) && e.t().floor() as Year == e.year);
    }
    for k in [
        PKind::WarDeclared,
        PKind::Peace,
        PKind::Succession,
        PKind::ProvinceLost,
        PKind::Alliance,
        PKind::TradeTreaty,
        PKind::Epidemic,
    ] {
        assert!(
            kinds.get(&k).copied().unwrap_or(0) > 0,
            "no {k:?}: {kinds:?}"
        );
    }
    // ledgers have one row per lived year.
    for (id, (first, rows)) in &s.log.ledger {
        let st = s.state(*id).unwrap();
        let end = st.died.map_or(s.st.year, |d| d + 1);
        assert_eq!(rows.len() as i64, end - first, "state {id}");
    }
    // sum over settlements == world population; the population stays sane.
    let world: u64 = s.world_population();
    assert!(world > 0);
    // determinism over a long run
    let mut t = sim(TechTier::Medieval);
    t.run_to(s.st.year);
    assert_eq!(s.fingerprint(), t.fingerprint());
    assert_eq!(s.log, t.log);
}

#[test]
fn exact_settlement_sums_and_urban_caps() {
    let mut s = sim(TechTier::Iron);
    s.run_to(1077);
    for st in s.st.states.iter().filter(|x| x.alive) {
        let sites = s.settlements_of(&st.provinces);
        let sum: u64 = sites.iter().map(|i| s.pop(*i as usize)).sum();
        assert!((sum as f64 - st.p).abs() <= 10f64.max(0.002 * st.p) + 2.0 * sites.len() as f64);
    }
    let unowned: u64 = (0..s.geo.sites.len())
        .filter(|i| s.settlement_owner(*i).is_none())
        .map(|i| s.pop(i))
        .sum();
    let owned: u64 = (0..s.geo.sites.len())
        .filter(|i| s.settlement_owner(*i).is_some())
        .map(|i| s.pop(i))
        .sum();
    assert_eq!(owned + unowned, s.world_population());
}

#[test]
fn decisions_act() {
    let mut s = sim(TechTier::Medieval);
    let a = s.alive()[0];
    let nb = s.neighbours(a);
    assert!(!nb.is_empty());
    let b = nb[0];
    s.inject(a, Decision::SetTax { rate: 0.01 });
    s.inject(a, Decision::DeclareWar { target: b });
    s.step();
    assert!(
        s.at_war(a, b)
            || !s.state(b).unwrap().alive
            || s.log
                .events
                .iter()
                .any(|e| e.kind == PKind::Peace && e.state == Some(a))
    );
    assert!(s
        .log
        .events
        .iter()
        .any(|e| e.kind == PKind::TaxChange && e.causes.contains(&PCause::Decision)));
    if s.at_war(a, b) {
        s.inject(a, Decision::MakePeace { target: b });
        s.step();
        assert!(!s.at_war(a, b));
        assert!(s.has_treaty(a, b, TreatyKind::Truce));
    }
}

// ---- Ports of the Python regression cases (sim/society/tests/test_polity_fixes.py, "Dynamics").

/// test_wars_end_with_a_record: a war between two living states never vanishes without a peace event.
/// Also the war-tick regression: every war present at the start of a tick is ticked (its score moves),
/// even when a conquest inside the tick drops wars listed before it; and wars kill people
/// (test_war_kills_people).
#[test]
fn py_wars_end_with_a_record_every_war_is_ticked_and_wars_kill() {
    let mut s = sim(TechTier::Medieval);
    let (mut vanished, mut ticked, mut dead) = (0, 0usize, 0.0f64);
    for _ in 0..200 {
        let before = s.st.wars.clone();
        if !before.is_empty() {
            let (ky, t) = (s.year_key(), *s.tech());
            let mut c = s.clone();
            let pop = c.world_population() as f64;
            c.war_ticks(ky, &t);
            dead += pop - c.world_population() as f64;
            for w in &before {
                if let Some(n) =
                    c.st.wars
                        .iter()
                        .find(|n| (n.a, n.b, n.start) == (w.a, w.b, w.start))
                {
                    assert_ne!(
                        n.score, w.score,
                        "war {}-{} was not ticked in {}",
                        w.a, w.b, s.st.year
                    );
                    ticked += 1;
                }
            }
        }
        let from = s.log.events.len();
        s.step();
        for w in &before {
            let (a, b) = (w.a, w.b);
            if s.st.wars.iter().any(|n| (n.a, n.b) == (a, b))
                || !(s.st.states[a as usize].alive && s.st.states[b as usize].alive)
            {
                continue;
            }
            let peace = s.log.events[from..].iter().any(|e| {
                e.kind == PKind::Peace
                    && ((e.state, e.other) == (Some(a), Some(b))
                        || (e.state, e.other) == (Some(b), Some(a)))
            });
            vanished += usize::from(!peace);
        }
    }
    assert_eq!(vanished, 0);
    assert!(ticked > 0 && dead > 0.0, "ticked {ticked}, dead {dead}");
}

/// test_secession_conserves_army_and_treasury: with machines the treasury is divided, before them each land keeps its own
/// armed and barns.
#[test]
fn py_secession_conserves_army_and_treasury() {
    for tier in [TechTier::Medieval, TechTier::Industrial] {
        let mut s = sim(tier);
        s.run_to(1010);
        let sid = largest(&s);
        s.sync(sid);
        if tier == TechTier::Industrial {
            s.st.states[sid as usize].treasury = 1000.0;
        }
        let seat = s.seat(sid);
        let provinces = &s.st.states[sid as usize].provinces;
        let Some(part) = provinces.iter().copied().find(|p| *p != seat) else {
            continue;
        };
        let (army, money) = (
            s.st.states[sid as usize].army,
            s.st.states[sid as usize].treasury,
        );
        let store = s.st.holds[part as usize].store;
        let nid = s.split(sid, &[part]);
        let (o, n) = (&s.st.states[sid as usize], &s.st.states[nid as usize]);
        assert!((o.army + n.army - army).abs() <= 1e-6 * army.max(1.0));
        if tier == TechTier::Industrial {
            assert!((o.treasury + n.treasury - money).abs() <= 1e-6 * money);
        } else {
            assert_eq!(s.st.holds[part as usize].store, store);
            assert!((o.treasury - money).abs() <= 1e-6 * money.max(1.0));
        }
        assert!(s.validate().is_empty(), "{:?}", s.validate());
    }
}

/// Who feeds the armed holds the land: dues and an army without a table, and nobody takes what is not there.
#[test]
fn states_are_what_they_feed() {
    let mut s = sim(TechTier::Medieval);
    s.run_to(1200);
    for id in s.alive() {
        let st = s.state(id).unwrap();
        assert!((0.0..0.3).contains(&st.tax), "state {id} takes {}", st.tax);
        assert!(st.army < 0.1 * st.p, "state {id}: {} of {}", st.army, st.p);
        let power: f64 = st.factions.iter().map(|f| f.power).sum();
        assert!((power - 1.0).abs() < 1e-9);
    }
    // Whose armed eat nothing loses them.
    let id = largest(&s);
    let lands = s.state(id).unwrap().provinces.clone();
    let had = s.state(id).unwrap().army;
    for p in &lands {
        let h = &mut s.st.holds[*p as usize];
        (h.store, h.asks) = (0.0, 0.0);
    }
    s.held_year(id, 1.2, 1.0);
    s.sum_up(id);
    assert!(s.state(id).unwrap().army < 0.8 * had);
}

/// A state begins as what its land feeds: no draw has a say in it, and a founder brings nothing.
#[test]
fn a_new_state_is_read_off_its_land() {
    let born = |seed: u64| {
        let mut s = sim(TechTier::Medieval);
        s.run_to(1010);
        s.cfg.seed ^= seed;
        let id = largest(&s);
        let seat = s.seat(id);
        let lands = &s.st.states[id as usize].provinces;
        let part = lands.iter().copied().find(|p| *p != seat)?;
        let (hold, food) = (s.st.holds[part as usize], s.st.states[id as usize].food);
        let new = s.split(id, &[part]);
        assert_eq!(s.st.holds[part as usize], hold);
        let n = s.st.states[new as usize].clone();
        assert_eq!(n.food, food);
        assert!((n.army - hold.armed * n.p).abs() < 1e-6 * n.army.max(1.0));
        Some((n.gov, n.laws, n.factions, n.tax, n.stability, n.legitimacy))
    };
    assert_eq!(born(0), born(12345));
}

/// test_new_capital_grows_gradually.
#[test]
fn py_new_capital_grows_gradually() {
    let mut s = sim(TechTier::Medieval);
    s.run_to(1010);
    let sid = s
        .alive()
        .into_iter()
        .max_by_key(|x| (s.st.states[*x as usize].provinces.len(), *x))
        .unwrap();
    let cap_p = s.geo.sites[s.st.states[sid as usize].capital as usize].prov;
    let Some(other) = s.st.states[sid as usize]
        .provinces
        .iter()
        .copied()
        .find(|p| *p != cap_p)
    else {
        return;
    };
    let city = s.geo.provs[other as usize].main;
    let before = s.urban_rural(city as usize).0;
    let y = s.st.year;
    s.st.states[sid as usize].capital = city;
    s.st.states[sid as usize].cap_since = y;
    assert_eq!(s.urban_rural(city as usize).0, before);
    s.st.year += CAPITAL_RAMP_YEARS;
    assert!(s.urban_rural(city as usize).0 > before);
}

#[test]
fn from_owners_splits_exclaves_and_keeps_people() {
    let (sf, g) = geo(TechTier::Medieval);
    let cfg = SimConfig::new(&g, &sf, &Species::human(), 5);
    let n = g.provs.len();
    // two labels in a checker pattern: almost every label is disconnected.
    let owners: Vec<Option<u32>> = (0..n).map(|p| Some((p % 2) as u32)).collect();
    let people: Vec<f64> = g.sites.iter().map(|s| s.ks * 0.5).collect();
    let s = PolitySim::from_owners(
        Arc::new(g),
        cfg,
        500,
        &owners,
        &BTreeMap::new(),
        Some(&people),
    );
    assert!(s.validate().is_empty(), "{:?}", s.validate());
    for st in s.st.states.iter().filter(|x| x.alive) {
        assert_eq!(s.components(&st.provinces).len(), 1);
    }
    let tot: f64 = people.iter().sum();
    assert!((s.world_population() as f64 - tot).abs() <= people.len() as f64);
}

#[test]
fn dynasties_form_a_kin_graph() {
    let mut s = sim(TechTier::Medieval);
    s.run_to(1150);
    let id =
        s.st.states
            .iter()
            .filter(|x| x.alive)
            .max_by_key(|x| x.ruler.seq)
            .unwrap()
            .id;
    let g = s.dynasty(id);
    assert!(!g.is_empty());
    // every heir is a child of its ruler.
    let st = s.state(id).unwrap();
    for h in &st.ruler.heirs {
        assert_eq!(s.st.figures[*h as usize].parent, Some(st.ruler.fig));
        assert_eq!(
            g.parents_of(PersonId(u64::from(*h))),
            vec![PersonId(u64::from(st.ruler.fig))]
        );
    }
    assert!(s.log.events.iter().any(|e| e.kind == PKind::Succession));
}

/// Five centuries (genesis 1000 -> 1500) at three tiers keep the s04 polity invariants (was a
/// print-only `probe`).
#[test]
fn five_centuries_at_three_tiers_keep_the_polity_invariants() {
    for tier in [TechTier::Neolithic, TechTier::Medieval, TechTier::Modern] {
        let mut s = sim(tier);
        assert!(!s.alive().is_empty(), "{tier:?}: no state at genesis");
        s.run_to(1500);
        assert_eq!(s.st.year, 1500, "{tier:?}");
        let v = s.validate();
        assert!(v.is_empty(), "{tier:?}: {:?}", &v[..v.len().min(5)]);
        let world = s.world_population();
        assert!(world > 0, "{tier:?}: the world died out");
        assert!(!s.alive().is_empty(), "{tier:?}: no state left");
        for st in s.st.states.iter().filter(|x| x.alive) {
            // A treasury may go negative (s04 B.4: "If treasury < 0: army *= 0.97 ..."), but stays finite.
            assert!(
                st.treasury.is_finite(),
                "{tier:?}: state {} treasury {}",
                st.id,
                st.treasury
            );
            for (what, x) in [
                ("army", st.army),
                ("people", st.p),
                ("stability", st.stability),
            ] {
                assert!(
                    x.is_finite() && x >= 0.0,
                    "{tier:?}: state {} {what} {x}",
                    st.id
                );
            }
        }
        for (p, o) in s.st.own.iter().enumerate() {
            if let Some(o) = o {
                assert!(
                    s.state(*o).is_some_and(|x| x.alive),
                    "{tier:?}: province {p} owned by dead state {o}"
                );
            }
        }
        for w in &s.st.wars {
            assert!(
                w.start <= s.st.year && w.score.is_finite(),
                "{tier:?}: war {w:?}"
            );
            assert!(
                s.state(w.a).is_some_and(|x| x.alive) && s.state(w.b).is_some_and(|x| x.alive),
                "{tier:?}: war of a dead state {w:?}"
            );
            assert!(
                s.log.events.iter().any(|e| e.kind == PKind::WarDeclared
                    && e.year == w.start
                    && e.state == Some(w.a)
                    && e.other == Some(w.b)),
                "{tier:?}: war {w:?} has no declaration in the log"
            );
        }
        let mut kinds: BTreeMap<PKind, usize> = BTreeMap::new();
        for e in &s.log.events {
            *kinds.entry(e.kind).or_default() += 1;
            assert!(
                e.year <= 1500 && (0.0..1.0).contains(&e.frac),
                "{tier:?}: {e:?}"
            );
        }
        assert!(
            kinds.values().sum::<usize>() > 0,
            "{tier:?}: nothing happened in 500 years"
        );
        assert!(
            kinds.get(&PKind::WarDeclared).copied().unwrap_or(0) > 0,
            "{tier:?}: no war in 500 years: {kinds:?}"
        );
    }
}

#[test]
fn goods_prices_follow_resources() {
    let mut s = sim(TechTier::Medieval);
    s.run_to(1020);
    let np = s.geo.provs.len();
    assert_eq!(s.st.goods.len(), np);
    assert!(s
        .st
        .goods
        .iter()
        .all(|g| g.iter().all(|m| (PRICE_MIN..=PRICE_MAX).contains(m))));
    let t = *s.tech();
    let (mut poor, mut rich) = (s.clone(), s.clone());
    for r in poor.cfg.res.iter_mut() {
        r[0] = 0.02;
    }
    for r in rich.cfg.res.iter_mut() {
        r[0] = 0.98;
    }
    poor.trade(&t);
    rich.trade(&t);
    let mean = |x: &PolitySim, g: usize| {
        (0..np as u32).map(|p| x.goods_index(p)[g]).sum::<f64>() / np as f64
    };
    assert!(
        mean(&poor, 0) > mean(&rich, 0),
        "salt {} vs {}",
        mean(&poor, 0),
        mean(&rich, 0)
    );
    // Other goods do not depend on salt deposits, and the card follows the index.
    assert!((mean(&poor, 2) - mean(&rich, 2)).abs() < 1e-12);
    // Same seed, same prices.
    let mut again = sim(TechTier::Medieval);
    again.run_to(1020);
    assert_eq!(again.st.goods, s.st.goods);
    let site = poor.state(poor.alive()[0]).unwrap().capital;
    let iron = |x: &PolitySim| {
        let v = crate::world::PolityWorld::new(x.clone())
            .settlement(site)
            .unwrap();
        v.card.prices.iron / x.goods_index(v.province)[1]
    };
    assert!((iron(&poor) - iron(&rich)).abs() < 1e-9 && iron(&poor) > 1.0);
}

#[test]
fn trade_prices_react_to_famine_and_war_and_treasuries_are_capped() {
    let mut s = sim(TechTier::Medieval);
    s.run_to(1040);
    let np = s.geo.provs.len();
    assert_eq!(s.st.market.len(), np);
    assert!(s
        .st
        .market
        .iter()
        .all(|m| (PRICE_MIN..=PRICE_MAX).contains(m)));
    // Trade only moves food: net imports sum to zero.
    let net: f64 = s.st.imports.iter().sum();
    let gross: f64 = s.st.imports.iter().map(|x| x.abs()).sum();
    assert!(net.abs() <= 1e-6 * gross.max(1.0), "net {net} of {gross}");
    assert!(gross > 0.0, "some grain moves");
    // A failed harvest in one state raises its prices against a normal year.
    let a = s.alive()[0];
    let mut bad = s.clone();
    bad.st.states[a as usize].harvest = 0.5;
    let t = *bad.tech();
    let mut good = s.clone();
    good.st.states[a as usize].harvest = 1.0;
    bad.trade(&t);
    good.trade(&t);
    let provs = s.state(a).unwrap().provinces.clone();
    let mean =
        |x: &PolitySim| provs.iter().map(|p| x.grain_index(*p)).sum::<f64>() / provs.len() as f64;
    assert!(
        mean(&bad) > mean(&good),
        "famine prices {} vs {}",
        mean(&bad),
        mean(&good)
    );
    // No grain crosses a front: at war with every neighbour, a state trades only with itself. Unowned
    // land still trades, so the check needs a state without unowned neighbours.
    let sealed = s.alive().into_iter().find(|x| {
        let pv = &s.state(*x).unwrap().provinces;
        !s.neighbours(*x).is_empty()
            && pv.iter().all(|p| {
                s.geo.padj[*p as usize]
                    .iter()
                    .all(|(q, _)| s.st.own[*q as usize].is_some())
            })
    });
    if let Some(x) = sealed {
        let mut w = s.clone();
        w.st.treaties.clear();
        for b in w.neighbours(x) {
            w.st.wars.push(War {
                a: x,
                b,
                start: w.st.year,
                score: 0.0,
            });
        }
        w.trade(&t);
        let pv = w.state(x).unwrap().provinces.clone();
        let inflow: f64 = pv.iter().map(|p| w.st.imports[*p as usize]).sum();
        let vol: f64 = w.st.imports.iter().map(|v| v.abs()).sum();
        assert!(
            inflow.abs() <= 1e-9 * vol.max(1.0),
            "grain crossed a front: {inflow}"
        );
    }
    s.run_to(1300);
    // With machines treasuries never exceed TREASURY_YEARS of income (plus this year's duties).
    let mut m = sim(TechTier::Industrial);
    m.run_to(1300);
    for st in m.st.states.iter().filter(|x| x.alive && x.last_tax > 0.0) {
        assert!(
            st.treasury <= TREASURY_YEARS * st.last_tax * 1.5 + 1.0,
            "state {} treasury {} income {}",
            st.id,
            st.treasury,
            st.last_tax
        );
    }
    // Settlement cards see the market.
    let w = crate::world::PolityWorld::new(s.clone());
    let site = s.state(s.alive()[0]).unwrap().capital;
    assert!(w.settlement(site).unwrap().card.prices.grain > 0.0);
}

// ---- What persons and catastrophes bring to a country (`PolityYearInput`).

/// The test map as bare land without states, and three provinces of it: the first has the two others as its only
/// neighbours. Capacities 1000, 600 and 1000, people 1000, 500 and 700.
fn three_provinces() -> (PolitySim, [usize; 3]) {
    let mut s = sim(TechTier::Medieval);
    s.st.states.clear();
    s.st.wars.clear();
    s.st.treaties.clear();
    s.st.own.iter_mut().for_each(|o| *o = None);
    s.st.t.iter_mut().for_each(|t| *t = 0.0);
    let settled: Vec<usize> = (0..s.geo.provs.len())
        .filter(|p| !s.geo.provs[*p].sites.is_empty())
        .take(3)
        .collect();
    let [a, b, c] = settled[..] else {
        panic!("the test map has three settled provinces")
    };
    let g = Arc::make_mut(&mut s.geo);
    g.padj[a] = vec![(b as u32, 1.0), (c as u32, 1.0)];
    for (p, k, people) in [(a, 1000.0, 1000.0), (b, 600.0, 500.0), (c, 1000.0, 700.0)] {
        g.provs[p].k = k;
        s.st.t[g.provs[p].sites[0] as usize] = people;
    }
    (s, [a, b, c])
}

fn hit(p: usize, x: ProvinceInput) -> BTreeMap<u32, ProvinceInput> {
    BTreeMap::from([(p as u32, x)])
}

/// The state with the most provinces.
fn largest(s: &PolitySim) -> u32 {
    s.alive()
        .into_iter()
        .max_by_key(|x| (s.st.states[*x as usize].provinces.len(), *x))
        .unwrap()
}

/// Hand values: half a year's need is six months of the store; what is over goes into it while there is room.
#[test]
fn a_lost_harvest_empties_the_store() {
    let near = |x: (f64, f64), y: (f64, f64)| {
        assert!(
            (x.0 - y.0).abs() < 1e-12 && (x.1 - y.1).abs() < 1e-12,
            "{x:?}, not {y:?}"
        )
    };
    near(feed_year(3.0, 0.5, 1.0), (0.0, 0.75));
    near(feed_year(3.0, 1.0, 1.0), (3.0, 1.0));
    near(feed_year(7.0, 0.5, 1.0), (1.0, 1.0));
    near(feed_year(3.0, 1.25, 1.0), (6.0, 1.0));
    near(feed_year(8.0, 1.25, 1.0), (BARNS, 1.0));
    near(feed_year(0.0, 0.0, 1.0), (0.0, 0.0));
}

#[test]
fn a_failed_harvest_reaches_the_country_and_the_price() {
    let mut good = sim(TechTier::Medieval);
    let id = largest(&good);
    good.st.states[id as usize].food = 3.0;
    let provs = good.st.states[id as usize].provinces.clone();
    let fail = |harvest_weather: f64| {
        let mut s = good.clone();
        let x = ProvinceInput {
            harvest: 0.0,
            harvest_weather,
            ..ProvinceInput::default()
        };
        s.st.input.provinces = provs.iter().map(|p| (*p, x)).collect();
        s.step();
        s
    };
    let (node, weather) = (fail(1.0), fail(0.0));
    good.step();
    for bad in [&node, &weather] {
        let (b, g) = (bad.state(id).unwrap(), good.state(id).unwrap());
        assert_eq!(b.harvest, 0.0);
        assert!(b.food < g.food, "store {} against {}", b.food, g.food);
        assert!(b.p < g.p, "people {} against {}", b.p, g.p);
        assert!(provs
            .iter()
            .all(|p| bad.grain_index(*p) >= good.grain_index(*p)));
        assert!(
            provs
                .iter()
                .any(|p| bad.grain_index(*p) > good.grain_index(*p)),
            "the price does not notice the failed harvest"
        );
        assert_eq!(
            bad.st.input,
            PolityYearInput::default(),
            "an input serves one year"
        );
    }
    // A cataclysm's famine counts with its dead, one of the weather does not.
    for p in provs.iter().map(|p| *p as usize) {
        let lost = |s: &PolitySim| s.st.lost[p];
        assert!(lost(&node) < 1.0, "province {p}: {}", lost(&node));
        assert_eq!((lost(&weather), lost(&good)), (1.0, 1.0));
    }
}

#[test]
fn an_empty_input_changes_nothing() {
    let (mut fed, mut plain) = (sim(TechTier::Medieval), sim(TechTier::Medieval));
    for _ in 0..20 {
        fed.st.input.provinces = (0..fed.geo.provs.len() as u32)
            .map(|p| (p, ProvinceInput::default()))
            .collect();
        fed.step();
        plain.step();
    }
    assert_eq!(fed.fingerprint(), plain.fingerprint());
    assert_eq!(fed.log, plain.log);
    assert!(plain
        .st
        .moved
        .iter()
        .chain(&plain.st.lost)
        .all(|x| *x == 1.0));
}

/// Hand values: 300 of 1000 leave; free places 100 and 300 share them as 75 and 225.
#[test]
fn refugees_arrive_next_door() {
    let (mut s, [a, b, c]) = three_provinces();
    let flight = ProvinceInput {
        displaced: 0.3,
        ..ProvinceInput::default()
    };
    let before: f64 = s.st.t.iter().sum();
    s.strike(&hit(a, flight));
    for (p, people, moved) in [(a, 700.0, 0.7), (b, 575.0, 1.15), (c, 925.0, 925.0 / 700.0)] {
        assert!(
            (s.province_people(p) - people).abs() < 1e-9,
            "province {p}: {}",
            s.province_people(p)
        );
        assert!(
            (s.st.moved[p] - moved).abs() < 1e-12,
            "province {p}: {}",
            s.st.moved[p]
        );
        assert_eq!(s.st.lost[p], 1.0);
    }
    assert!(
        (s.st.t.iter().sum::<f64>() - before).abs() < 1e-9,
        "somebody was lost on the way"
    );
    assert!(
        s.log
            .events
            .iter()
            .any(|e| e.kind == PKind::Migration && e.prov == Some(b as u32)),
        "the arrival is history there"
    );
    // Nowhere to go.
    let (mut s, [a, ..]) = three_provinces();
    Arc::make_mut(&mut s.geo).padj[a].clear();
    s.strike(&hit(a, flight));
    assert!((s.province_people(a) - 1000.0).abs() < 1e-9);
    assert_eq!(s.st.moved[a], 1.0);
}

/// The gap closes as fast as a people grows on land that has lost a fifth of its mouths.
#[test]
fn the_dead_are_counted_once() {
    let (mut s, [a, ..]) = three_provinces();
    let t = *s.tech();
    s.strike(&hit(
        a,
        ProvinceInput {
            deaths: 0.2,
            ..ProvinceInput::default()
        },
    ));
    assert!((s.province_people(a) - 800.0).abs() < 1e-9);
    assert!((s.st.lost[a] - 0.8).abs() < 1e-12);
    assert_eq!(s.st.moved[a], 1.0);
    s.apply_outside(&t);
    let kept = s.st.lost[a];
    assert!(kept > 0.8 && kept < 0.8 * 1.04, "{kept}");
    for _ in 0..400 {
        s.apply_outside(&t);
    }
    assert!((0.98..=1.0).contains(&s.st.lost[a]), "{}", s.st.lost[a]);
    assert!(
        (s.province_people(a) - 800.0).abs() < 1e-9,
        "the dead die once"
    );
}

#[test]
fn a_collapse_breaks_the_state() {
    // Every seed of the draws breaks it: a hit seat is no matter of chance.
    for seed in 0..8u64 {
        let mut s = sim(TechTier::Medieval);
        s.cfg.seed ^= seed;
        s.run_to(1100);
        s.st.wars.clear();
        let id = largest(&s);
        let had = s.st.states[id as usize].provinces.len();
        assert!(
            had >= 4,
            "the largest state of the test map has {had} provinces"
        );
        let seat = s.geo.sites[s.st.states[id as usize].capital as usize].prov;
        s.st.input.provinces = hit(
            seat as usize,
            ProvinceInput {
                collapse: true,
                ..ProvinceInput::default()
            },
        );
        let from = s.log.events.len();
        s.step();
        let e = s.log.events[from..]
            .iter()
            .find(|e| e.kind == PKind::Collapse && e.state == Some(id))
            .expect("the state broke down");
        assert_eq!(e.causes, vec![PCause::Value(0.0)]);
        assert!(s.state(id).unwrap().provinces.len() < had);
        assert!(s.validate().is_empty(), "{:?}", s.validate());
    }
}

/// Hand values: 10 people-years are 1.2 months of the store of 100 people; a store of 0.3 months holds 2.5 people-years,
/// and one of 8.7 has room for 2.5.
#[test]
fn sold_grain_leaves_the_store() {
    let (mut s, [a, b, _]) = three_provinces();
    Arc::make_mut(&mut s.geo).padj[a] = vec![(b as u32, 1.0)];
    let np = s.geo.provs.len();
    let (mut supply, mut demand, mut own) = (vec![0.0; np], vec![0.0; np], vec![None; np]);
    (supply[a], supply[b]) = (110.0, 90.0);
    (demand[a], demand[b]) = (100.0, 100.0);
    (own[a], own[b]) = (Some(0u32), Some(1u32));
    // One edge that moves all of the surplus in the first round.
    let edges = [(a, b, 1.0 / TRADE_STEP, 0.0)];
    let stores = |seller: f64, buyer: f64| {
        let months = |x: f64| x * 100.0 / YEAR_MONTHS;
        let room = migration_and_trade::GrainRoom {
            own: &own,
            sell: BTreeMap::from([(0, months(seller)), (1, months(buyer))]),
            buy: BTreeMap::from([(0, months(BARNS - seller)), (1, months(BARNS - buyer))]),
        };
        let (net, _, _) = s.flow(&edges, &supply, &demand, Some(room));
        assert!((net[a] + net[b]).abs() < 1e-12);
        (
            seller + YEAR_MONTHS * net[a] / 100.0,
            buyer + YEAR_MONTHS * net[b] / 100.0,
        )
    };
    for ((seller, buyer), (after_s, after_b)) in [
        ((2.0, 0.5), (0.8, 1.7)),
        ((0.3, 0.5), (0.0, 0.8)),
        ((2.0, 8.7), (1.7, 9.0)),
    ] {
        let (x, y) = stores(seller, buyer);
        assert!(
            (x - after_s).abs() < 1e-9 && (y - after_b).abs() < 1e-9,
            "{seller} and {buyer}: {x} and {y}"
        );
    }
    // Without a border there is no store to keep to.
    let (net, _, _) = s.flow(&edges, &supply, &demand, None);
    assert!((net[b] - 10.0).abs() < 1e-9);

    // On the map: what the stores of all states gain is what unowned land sold them.
    let mut s = sim(TechTier::Medieval);
    let t = *s.tech();
    let stock = |s: &PolitySim| {
        s.st.states
            .iter()
            .filter(|x| x.alive)
            .map(|x| x.food * x.p / YEAR_MONTHS)
            .sum::<f64>()
    };
    let mut sold = false;
    for _ in 0..50 {
        s.step();
        let mut c = s.clone();
        c.trade(&t);
        let bought: f64 = (0..c.geo.provs.len())
            .filter(|p| c.st.own[*p].is_some())
            .map(|p| c.st.imports[p])
            .sum();
        let gained = stock(&c) - stock(&s);
        assert!(
            (gained - bought).abs() <= 1e-9 * stock(&s).max(1.0),
            "year {}: stores {gained}, trade {bought}",
            s.st.year
        );
        sold |=
            c.st.states
                .iter()
                .zip(&s.st.states)
                .any(|(x, y)| x.alive && x.food < y.food - 1e-9);
        assert!(c.st.states.iter().all(|x| (0.0..=9.0).contains(&x.food)));
    }
    assert!(sold, "no state ever sold grain from its store");
}

#[test]
fn a_battle_moves_the_war_and_the_army() {
    let mut s = sim(TechTier::Medieval);
    let t = *s.tech();
    let [a, b] = s.alive()[..2] else {
        panic!("two states")
    };
    s.st.wars = vec![War {
        a,
        b,
        start: s.st.year,
        score: 0.0,
    }];
    s.st.states[a as usize].army = 1000.0;
    s.st.states[a as usize].treasury = 0.0;
    s.st.input = PolityYearInput {
        states: BTreeMap::from([(
            a,
            StateInput {
                army_lost: 40.0,
                fines: 2.0,
            },
        )]),
        wars: vec![WarInput {
            a: b,
            b: a,
            score: 0.005,
        }],
        ..PolityYearInput::default()
    };
    s.apply_outside(&t);
    assert_eq!(s.st.wars[0].score, -0.005);
    assert_eq!(s.st.states[a as usize].army, 960.0);
    assert_eq!(s.st.states[a as usize].treasury, 2.0 * t.output);
    // A battle after the peace moves no war.
    s.st.wars.clear();
    s.st.input.wars = vec![WarInput {
        a: b,
        b: a,
        score: 0.005,
    }];
    s.apply_outside(&t);
    assert!(s.st.wars.is_empty());
}
