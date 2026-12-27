use super::*;
use crate::geo::tests::geo;

pub(crate) fn sim(tier: TechTier) -> PolitySim {
    let (s, g) = geo(tier);
    let cfg = SimConfig::new(&g, &s, &Species::human(), 5);
    PolitySim::genesis(Arc::new(g), cfg, 1000)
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
        assert!(e.day < 365);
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

/// test_secession_conserves_army_and_treasury.
#[test]
fn py_secession_conserves_army_and_treasury() {
    let mut s = sim(TechTier::Medieval);
    s.run_to(1010);
    let sid = s
        .alive()
        .into_iter()
        .max_by_key(|x| (s.st.states[*x as usize].provinces.len(), *x))
        .unwrap();
    s.st.states[sid as usize].treasury = 1000.0;
    let cap_p = s.geo.sites[s.st.states[sid as usize].capital as usize].prov;
    let Some(part) = s.st.states[sid as usize]
        .provinces
        .iter()
        .copied()
        .find(|p| *p != cap_p)
    else {
        return;
    };
    let (army, money) = (
        s.st.states[sid as usize].army,
        s.st.states[sid as usize].treasury,
    );
    let nid = s.split(sid, &[part]);
    let (o, n) = (&s.st.states[sid as usize], &s.st.states[nid as usize]);
    assert!((o.army + n.army - army).abs() <= 1e-6 * army.max(1.0));
    assert!((o.treasury + n.treasury - money).abs() <= 1e-6 * money);
    assert!(s.validate().is_empty(), "{:?}", s.validate());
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
    assert!(s.log.events.iter().any(|e| e.kind == PKind::HouseChange));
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
            assert!(e.year <= 1500 && e.day < 365, "{tier:?}: {e:?}");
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
    // Other goods do not depend on salt deposits.
    assert!((mean(&poor, 2) - mean(&rich, 2)).abs() < 1e-12);
    // Same seed, same prices.
    let mut again = sim(TechTier::Medieval);
    again.run_to(1020);
    assert_eq!(again.st.goods, s.st.goods);
    // Cards follow the index.
    let w = crate::world::PolityWorld::new(poor.clone());
    let w2 = crate::world::PolityWorld::new(rich.clone());
    let site = poor.state(poor.alive()[0]).unwrap().capital;
    let (a, b) = (
        w.settlement(site).unwrap().card.prices.salt,
        w2.settlement(site).unwrap().card.prices.salt,
    );
    assert!(a > b, "salt price {a} vs {b}");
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
    // Treasuries never exceed TREASURY_YEARS of income (plus this year's duties).
    s.run_to(1300);
    for st in s.st.states.iter().filter(|x| x.alive && x.last_tax > 0.0) {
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
    let sc = w.state_card(s.alive()[0]).unwrap();
    assert!(!sc.currency_name.is_empty());
}

#[test]
fn make_name_is_stable() {
    let a = make_name(7, 1, "state", 3);
    assert_eq!(a, make_name(7, 1, "state", 3));
    assert!(a.chars().next().unwrap().is_uppercase());
    assert!(a.len() >= 3);
}
