//! Resolving an act: the judge's verdict, the roll, and the effects, traces and offences that follow.

use super::*;

/// Resolve an act: judge, roll through the physics port, effects.
pub fn run(f: &XFrame, x: &XFacts, phys: &dyn Physics, roll: &RollCtx) -> XResult {
    let v = judge(f, x);
    let me = x.actor;
    let c = class(f.cls);
    let blank = |ok: bool, reason: Option<String>, secs: f64, met: Met| XResult {
        ok,
        reason,
        degree: None,
        effects: Vec::new(),
        traces: Vec::new(),
        offences: Vec::new(),
        seconds: secs,
        met,
        covert: c.sense == "covert",
        detected: Vec::new(),
        delegate: None,
        price: None,
        gaps: Vec::new(),
    };
    // A price nobody knows: the act does nothing and the hole is told.
    let unpriced = |reason: &str, g: Gap| {
        let mut out = blank(false, Some(reason.to_string()), 0.0, c.met);
        out.gaps.push(g);
        out
    };
    if let Some(r) = &v.refusal {
        let (s, m) = match cost(f, x, &v, true) {
            Ok(k) => k,
            Err(g) => return unpriced(r.reason.key(), g),
        };
        let mut out = blank(false, Some(r.reason.key().to_string()), s, m);
        out.effects.push(SocEffect::Time {
            who: me,
            seconds: s,
        });
        return out;
    }
    if let Some(d) = v.delegate.clone() {
        let mut out = blank(true, None, 0.0, c.met);
        out.delegate = Some(d);
        return out;
    }
    if v.proposal {
        // [NEW] The counter-party is an agent: the exchange is proposed, its controller answers.
        let (s, m) = match cost(f, x, &v, false) {
            Ok(k) => k,
            Err(g) => return unpriced("gap", g),
        };
        let mut out = blank(true, Some(XReason::Pending.key().to_string()), s, m);
        let to = the_other(f).map_or(Ent::Actor(me), Ent::Actor);
        out.effects.push(SocEffect::Request {
            from: me,
            to,
            what: format!("{}:{}", f.cls.key(), good_key(f, x).unwrap_or_default()),
        });
        out.effects.push(SocEffect::Time {
            who: me,
            seconds: s,
        });
        return out;
    }
    // Roll.
    // s13 invariant 7: a missing skill sheet is a Gap, never a guessed roll; the act does nothing.
    let no_sheet = |missing: &str| {
        let mut out = blank(false, Some("gap".to_string()), 0.0, c.met);
        out.gaps.push(Gap::new("sheet", &[missing]));
        out
    };
    let mut degree: Option<i8> = None;
    let mut detected = Vec::new();
    if let Some(ch) = &v.check {
        if ch.contest && f.cls != XCls::Haggle {
            let mut first = None;
            let mut ws: Vec<&Watcher> =
                x.watchers.iter().filter(|w| w.sees && w.id != me).collect();
            ws.sort_by_key(|w| w.id);
            for w in ws {
                // A watcher without an answer is not a watcher who saw nothing. The hider rolls against
                // the verdict's own check (s13 6.3.4: +1 dark), watched or not.
                let Some((d, det)) = phys.stealth_vs_attention(
                    me,
                    w.id,
                    false,
                    &ch.spec,
                    &roll.key(&format!("watch.{}", actor_key(w.id))),
                ) else {
                    return no_sheet("stealth");
                };
                first.get_or_insert(d.value());
                if det {
                    detected.push(w.id);
                }
            }
            // Nobody watches: a plain check.
            degree = first.or_else(|| {
                phys.check(me, &ch.spec, &roll.key("check"))
                    .map(Degree::value)
            });
        } else if f.cls != XCls::Haggle {
            degree = phys
                .check(me, &ch.spec, &roll.key("check"))
                .map(Degree::value);
        }
        if degree.is_none() && f.cls != XCls::Haggle {
            return no_sheet("skill");
        }
    }
    let failed = degree.is_some_and(|d| d < 1)
        && !matches!(
            f.cls,
            XCls::Search | XCls::Hide | XCls::Appropriate | XCls::Steal
        );
    let (seconds, met) = match cost(f, x, &v, failed) {
        Ok(k) => k,
        Err(g) => return unpriced("gap", g),
    };
    let mut out = blank(true, None, seconds, met);
    out.degree = degree;
    out.detected = detected.clone();
    let mut eff = Vec::new();
    let item_to = |i: ItemId, to: Ent, slot: &str| SocEffect::Item {
        item: Ent::Item(i),
        from: x.items.get(&i).map(|it| it.holder.clone()),
        to,
        slot: Some(slot.to_string()),
    };
    let st = |who: Ent, key: &str, on: bool| SocEffect::State {
        who,
        key: key.to_string(),
        on,
        vals: Vals::new(),
    };
    let fail = |out: &mut XResult, r: &str| {
        out.ok = false;
        out.reason = Some(r.to_string());
    };
    let n = amount(f);
    match f.cls {
        XCls::Take | XCls::TakeOut => {
            for e in &f.patient {
                match e {
                    XEnt::Cash => {
                        let from = match &f.source {
                            Some(XEnt::Person(a)) => Ent::Actor(*a),
                            _ => x.place.map_or(Ent::Actor(me), Ent::Place),
                        };
                        eff.push(SocEffect::Money {
                            from,
                            to: Ent::Actor(me),
                            amount: n,
                        });
                    }
                    XEnt::Counted(g) => {
                        let from = match &f.source {
                            Some(XEnt::Person(a)) => Ent::Actor(*a),
                            _ => x.place.map_or(Ent::Actor(me), Ent::Place),
                        };
                        eff.push(SocEffect::Goods {
                            from,
                            to: Ent::Actor(me),
                            good: g.to_string(),
                            n,
                        });
                    }
                    XEnt::Item(i) => {
                        if let Some(it) = x.items.get(i) {
                            if let Ent::Item(c) = it.holder {
                                if !x.is_open(c) {
                                    eff.push(st(Ent::Item(c), "open", true));
                                }
                            }
                            eff.push(item_to(*i, Ent::Actor(me), "hand"));
                            if it.hidden {
                                eff.push(st(Ent::Item(*i), "hidden", false));
                            }
                            if it.owner.is_none() {
                                eff.push(SocEffect::Owner {
                                    item: Ent::Item(*i),
                                    to: Some(me),
                                });
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        XCls::Put | XCls::Discard => {
            for i in f.items() {
                let to = x.place.map_or(Ent::Actor(me), Ent::Place);
                eff.push(item_to(i, to, "place"));
                if f.cls == XCls::Discard && x.items.get(&i).is_some_and(|it| it.owner == Some(me))
                {
                    eff.push(SocEffect::Owner {
                        item: Ent::Item(i),
                        to: None,
                    });
                }
            }
            if f.cls == XCls::Discard {
                if let Some(g) = counted_name(f) {
                    eff.push(SocEffect::Goods {
                        from: Ent::Actor(me),
                        to: x.place.map_or(Ent::Actor(me), Ent::Place),
                        good: g,
                        n: 1,
                    });
                }
            }
        }
        XCls::PutIn | XCls::Pack => {
            let dest = match &f.destination {
                Some(XEnt::Item(d)) => Some(Ent::Item(*d)),
                Some(XEnt::OwnBag) => None,
                // Refused by destination_refusal.
                _ => {
                    fail(&mut out, XReason::WrongDestination.key());
                    return finish(out, eff, &v, me);
                }
            };
            if let Some(Ent::Item(d)) = &dest {
                if !x.is_open(*d) {
                    eff.push(st(Ent::Item(*d), "open", true));
                }
            }
            for i in f.items() {
                match &dest {
                    Some(d) => {
                        eff.push(item_to(i, d.clone(), "in"));
                        eff.push(st(Ent::Item(i), "hidden", true));
                    }
                    None => eff.push(item_to(i, Ent::Actor(me), "bag")),
                }
            }
            if f.cls == XCls::Pack {
                if let (Some(XEnt::Item(r)), Some(d)) = (&f.instrument, &dest) {
                    eff.push(SocEffect::State {
                        who: d.clone(),
                        key: "tied".into(),
                        on: true,
                        vals: vals(vec![
                            ("rope", Val::Ent(Ent::Item(*r))),
                            ("knot", Val::Int(1)),
                        ]),
                    });
                    eff.push(st(d.clone(), "open", false));
                }
            }
        }
        XCls::Open | XCls::Close => {
            let open = f.cls == XCls::Open;
            for e in &f.patient {
                match e {
                    XEnt::Door(d) => {
                        let from = x.doors.get(d).map(|dd| dd.state);
                        eff.push(SocEffect::Door {
                            door: Ent::Door(*d),
                            from,
                            to: if open {
                                DoorState::Open
                            } else {
                                DoorState::Closed
                            },
                        });
                    }
                    XEnt::Item(i) => {
                        if open && x.is_open(*i) {
                            fail(&mut out, "thing.already_open");
                        } else {
                            eff.push(st(Ent::Item(*i), "open", open));
                            if open {
                                for c in x.contents_of(*i) {
                                    eff.push(SocEffect::Known {
                                        who: me,
                                        key: format!("item:{}", Ent::Item(c).fact_word()),
                                        vals: Vals::new(),
                                    });
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            if !open && f.manner == Some(XManner::Loud) {
                out.reason = Some("slam".into());
            }
        }
        XCls::Lock | XCls::Unlock => {
            let lock = f.cls == XCls::Lock;
            if !lock && degree.is_some_and(|d| d < 1) {
                fail(&mut out, "skill.lock_holds");
                if degree.is_some_and(|d| d <= -3) {
                    out.traces.push(Trace {
                        place: x.place,
                        kind: "lock_scratches".into(),
                        on: f.patient.first().map(|e| e.ent(x)),
                        by: me,
                        fade_min: trace_fade("lock_scratches", x.inside, x.wet),
                        strength: 0.5,
                        meaning: None,
                    });
                }
            } else {
                if !lock && degree == Some(1) {
                    out.traces.push(Trace {
                        place: x.place,
                        kind: "lock_scratches".into(),
                        on: f.patient.first().map(|e| e.ent(x)),
                        by: me,
                        fade_min: trace_fade("lock_scratches", x.inside, x.wet),
                        strength: 0.3,
                        meaning: None,
                    });
                }
                for e in &f.patient {
                    match e {
                        XEnt::Door(d) => {
                            let from = x.doors.get(d).map(|dd| dd.state);
                            eff.push(SocEffect::Door {
                                door: Ent::Door(*d),
                                from,
                                to: if lock {
                                    DoorState::Locked
                                } else {
                                    DoorState::Closed
                                },
                            });
                        }
                        XEnt::Item(i) => {
                            eff.push(st(Ent::Item(*i), "locked", lock));
                            if lock {
                                eff.push(st(Ent::Item(*i), "open", false));
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        XCls::Hide => {
            for i in f.items() {
                match &f.destination {
                    Some(XEnt::OwnBag) => eff.push(item_to(i, Ent::Actor(me), "bag")),
                    Some(XEnt::Item(c)) => eff.push(item_to(i, Ent::Item(*c), "in")),
                    // It lies hidden here; what he had on him he lays down.
                    _ => {
                        let on_me = x.items.get(&i).is_some_and(|it| x.on_person(it, me));
                        if let Some(p) = x.place.filter(|_| on_me) {
                            eff.push(item_to(i, Ent::Place(p), "place"));
                        }
                    }
                }
                eff.push(st(Ent::Item(i), "hidden", true));
            }
            for w in &detected {
                for i in f.items() {
                    eff.push(SocEffect::Known {
                        who: *w,
                        key: format!("item:{}", Ent::Item(i).fact_word()),
                        vals: vals(vec![("hidden_by", Val::Ent(Ent::Actor(me)))]),
                    });
                }
            }
        }
        XCls::Search | XCls::Find => {
            let share = search_share(degree.unwrap_or(2));
            let mut cand: Vec<ItemId> = Vec::new();
            let on_person = f.patient.iter().find_map(|e| {
                if let XEnt::Person(p) = e {
                    Some(*p)
                } else {
                    None
                }
            });
            let box_ = f.patient.iter().find_map(|e| {
                if let XEnt::Item(i) = e {
                    x.items.get(i).filter(|it| it.is_container()).map(|_| *i)
                } else {
                    None
                }
            });
            if let Some(b) = box_ {
                if !x.is_open(b) {
                    eff.push(st(Ent::Item(b), "open", true));
                }
                cand = x.contents_of(b);
            } else {
                for (i, it) in &x.items {
                    let here = match on_person {
                        Some(p) => {
                            x.holder_person(it) == Some(p)
                                && (it.holder == Ent::Actor(p)
                                    || matches!(it.holder, Ent::Item(c) if x.is_open(c)))
                        }
                        None => match &it.holder {
                            Ent::Place(pl) => Some(*pl) == x.place,
                            Ent::Item(c) => x.is_open(*c)
                                && x.items.get(c).is_some_and(
                                    |ci| matches!(ci.holder, Ent::Place(pl) if Some(pl) == x.place),
                                ),
                            _ => false,
                        },
                    };
                    if here && (it.hidden || on_person.is_some()) && !x.knows(*i)
                        || (here && it.hidden)
                    {
                        cand.push(*i);
                    }
                }
            }
            cand.sort();
            cand.dedup();
            let k = we_core::math::round_half_even(cand.len() as f64 * share) as usize;
            let mut found: Vec<ItemId> = cand.into_iter().take(k).collect();
            let wanted: Vec<ItemId> = f.items().into_iter().filter(|i| Some(*i) != box_).collect();
            if !wanted.is_empty() {
                let specs: BTreeSet<&str> = wanted
                    .iter()
                    .filter_map(|i| x.items.get(i))
                    .map(|it| it.spec.as_str())
                    .collect();
                found.retain(|i| {
                    wanted.contains(i)
                        || x.items
                            .get(i)
                            .is_some_and(|it| specs.contains(it.spec.as_str()))
                });
            }
            for i in &found {
                eff.push(SocEffect::Known {
                    who: me,
                    key: format!("item:{}", Ent::Item(*i).fact_word()),
                    vals: vals(vec![("found", Val::Bool(true))]),
                });
            }
            if f.cls == XCls::Search && on_person.is_none() {
                out.traces.push(Trace {
                    place: x.place,
                    kind: "disorder".into(),
                    on: None,
                    by: me,
                    fade_min: trace_fade("disorder", x.inside, x.wet),
                    strength: 0.5,
                    meaning: None,
                });
            }
            if f.cls == XCls::Find {
                match found.iter().find(|i| !x.carried(**i)) {
                    Some(i) => eff.push(item_to(*i, Ent::Actor(me), "hand")),
                    None => fail(&mut out, "find.nothing"),
                }
            } else if found.is_empty() {
                fail(&mut out, "search.nothing");
            }
        }
        XCls::Tie => {
            if degree.is_some_and(|d| d <= -2) {
                fail(&mut out, "skill.knot_slips");
            } else if let Some(r) = v.tool {
                let knot = degree.unwrap_or(1).max(1);
                for i in f.items() {
                    let mut vs = vals(vec![
                        ("rope", Val::Ent(Ent::Item(r))),
                        ("knot", Val::Int(i64::from(knot))),
                        ("by", Val::Ent(Ent::Actor(me))),
                    ]);
                    if let Some(d) = &f.destination {
                        vs.insert("to".into(), Val::Ent(d.ent(x)));
                    }
                    eff.push(SocEffect::State {
                        who: Ent::Item(i),
                        key: "tied".into(),
                        on: true,
                        vals: vs,
                    });
                    eff.push(item_to(r, Ent::Item(i), "in"));
                }
            }
        }
        XCls::Untie => {
            if degree.is_some_and(|d| d < 1) {
                fail(&mut out, "skill.knot_tight");
            } else {
                for i in f.items() {
                    eff.push(st(Ent::Item(i), "tied", false));
                    if let Some(t) = x.store.tied.get(&i) {
                        if v.manner == Some(XManner::Cut) {
                            eff.push(st(Ent::Item(t.rope), "broken", true));
                            out.traces.push(Trace {
                                place: x.place,
                                kind: "rope_bits".into(),
                                on: None,
                                by: me,
                                fade_min: trace_fade("rope_bits", x.inside, x.wet),
                                strength: 0.4,
                                meaning: None,
                            });
                        }
                        eff.push(item_to(
                            t.rope,
                            x.place.map_or(Ent::Actor(me), Ent::Place),
                            "place",
                        ));
                    }
                }
            }
        }
        XCls::Break => {
            if degree.is_some_and(|d| d < 1) {
                fail(&mut out, "skill.too_strong");
                if degree.is_some_and(|d| d <= -3) {
                    eff.push(SocEffect::Wound {
                        who: Ent::Actor(me),
                        wound: WoundFx {
                            part: None,
                            kind: we_contracts::scales::WoundKind::Crush,
                            severity: 1,
                            bleed_ml_min: 0.0,
                            cause: "hand_strain".into(),
                        },
                    });
                }
            } else {
                for i in f.items() {
                    eff.push(st(Ent::Item(i), "broken", true));
                    if x.items.get(&i).is_some_and(XItem::is_container) {
                        eff.push(st(Ent::Item(i), "locked", false));
                        eff.push(st(Ent::Item(i), "open", true));
                    }
                }
                out.traces.push(Trace {
                    place: x.place,
                    kind: "debris".into(),
                    on: None,
                    by: me,
                    fade_min: trace_fade("debris", x.inside, x.wet),
                    strength: 0.7,
                    meaning: None,
                });
            }
        }
        XCls::Unpack => {
            for e in &f.patient {
                let inside: Vec<ItemId> = match e {
                    XEnt::Item(i) => {
                        if x.store.tied.contains_key(i) {
                            eff.push(st(Ent::Item(*i), "tied", false));
                        }
                        x.contents_of(*i)
                    }
                    XEnt::OwnBag => x
                        .items
                        .iter()
                        .filter(|(_, it)| it.slot == Slot::Bag && it.holder == Ent::Actor(me))
                        .map(|(i, _)| *i)
                        .collect(),
                    // Refused by patient_kind_ok.
                    XEnt::Door(_)
                    | XEnt::Person(_)
                    | XEnt::Counted(_)
                    | XEnt::Cash
                    | XEnt::Place(_) => Vec::new(),
                };
                for c in inside {
                    eff.push(item_to(
                        c,
                        x.place.map_or(Ent::Actor(me), Ent::Place),
                        "place",
                    ));
                    // Taken out and put down in the open (s13 6.3.7: a taken item becomes visible).
                    if x.items.get(&c).is_some_and(|it| it.hidden) {
                        eff.push(st(Ent::Item(c), "hidden", false));
                    }
                }
            }
        }
        XCls::Weigh => {
            let scales = matches!(&f.instrument, Some(XEnt::Item(i)) if x.items.get(i).is_some_and(|it| it.tags.contains("scales")));
            let scale = if scales {
                Scale::WeightScales
            } else {
                Scale::WeightHand
            };
            // An estimate is keyed by the thing it is about, so every patient gets the band of its own mass.
            for e in &f.patient {
                let kg = match e {
                    XEnt::Item(i) => x.items.get(i).map(|it| it.mass_kg),
                    XEnt::Counted(_) => Some(GOOD_KG * f64::from(n)),
                    XEnt::Cash => Some(COIN_KG * f64::from(n)),
                    // Refused by patient_kind_ok.
                    XEnt::Door(_) | XEnt::Person(_) | XEnt::OwnBag | XEnt::Place(_) => None,
                };
                if let Some(kg) = kg {
                    eff.push(SocEffect::Estimate {
                        who: me,
                        about: format!("mass:{}", e.ent(x).fact_word()),
                        est: Estimate {
                            scale,
                            bucket: bucket(scale, kg, 0),
                            sure: KGrade::Ok,
                            source: MemorySource::Seen,
                            exact: None,
                        },
                    });
                }
            }
        }
        XCls::Give | XCls::Gift | XCls::Lend | XCls::Return => {
            let to = f
                .recipient
                .first()
                .copied()
                .or_else(|| {
                    f.items()
                        .first()
                        .and_then(|i| x.items.get(i))
                        .and_then(|it| it.owner)
                })
                .or_else(|| x.debts.iter().find(|d| d.debtor == me).map(|d| d.creditor));
            let Some(to) = to else {
                fail(&mut out, "frame.no_person");
                return finish(out, eff, &v, me);
            };
            for e in &f.patient {
                match e {
                    XEnt::Cash => eff.push(SocEffect::Money {
                        from: Ent::Actor(me),
                        to: Ent::Actor(to),
                        amount: n,
                    }),
                    XEnt::Counted(g) => eff.push(SocEffect::Goods {
                        from: Ent::Actor(me),
                        to: Ent::Actor(to),
                        good: g.to_string(),
                        n,
                    }),
                    XEnt::Item(i) => {
                        eff.push(item_to(*i, Ent::Actor(to), "hand"));
                        let own = x.items.get(i).is_some_and(|it| x.mine(it));
                        let keep_owner = crate::family::keeps_owner(f.cls) || !own;
                        if !keep_owner {
                            eff.push(SocEffect::Owner {
                                item: Ent::Item(*i),
                                to: Some(to),
                            });
                        }
                    }
                    _ => {}
                }
            }
            if f.cls == XCls::Gift {
                eff.push(SocEffect::Tie {
                    who: Ent::Actor(to),
                    toward: me,
                    axis: TieAxis::Close,
                    delta: 2,
                });
                eff.push(SocEffect::Known {
                    who: to,
                    key: format!("gift.{me}"),
                    vals: Vals::new(),
                });
            }
            if f.cls == XCls::Lend {
                let good = good_key(f, x);
                eff.push(SocEffect::Obligation {
                    kind: "debt".into(),
                    debtor: Ent::Actor(to),
                    creditor: Ent::Actor(me),
                    good,
                    amount: n,
                    due_min: Some(x.minute + LOAN_DUE_MIN),
                });
            }
            if f.cls == XCls::Return {
                let good = good_key(f, x);
                let open: u32 = x
                    .debts
                    .iter()
                    .filter(|d| d.debtor == me && d.creditor == to && d.good == good)
                    .map(|d| d.amount)
                    .sum();
                if open > 0 {
                    eff.push(SocEffect::Settle {
                        debtor: Ent::Actor(me),
                        creditor: Ent::Actor(to),
                        good,
                        amount: n.min(open),
                    });
                }
            }
        }
        XCls::Borrow => {
            let to = match &f.source {
                Some(XEnt::Person(a)) => Ent::Actor(*a),
                _ => f
                    .recipient
                    .first()
                    .map_or(Ent::Actor(me), |a| Ent::Actor(*a)),
            };
            eff.push(SocEffect::Request {
                from: me,
                to,
                what: format!("borrow:{}", good_key(f, x).unwrap_or_default()),
            });
        }
        XCls::Buy | XCls::Sell => {
            let other = the_other(f).unwrap_or(me);
            let (buyer, seller) = if f.cls == XCls::Buy {
                (me, other)
            } else {
                (other, me)
            };
            let price = v.price.unwrap_or(0);
            match counted_name(f) {
                Some(g) => {
                    if x.good_of(seller, &g) < n {
                        fail(&mut out, "trade.stock");
                    } else {
                        eff.push(SocEffect::Money {
                            from: Ent::Actor(buyer),
                            to: Ent::Actor(seller),
                            amount: price.saturating_mul(n),
                        });
                        eff.push(SocEffect::Goods {
                            from: Ent::Actor(seller),
                            to: Ent::Actor(buyer),
                            good: g,
                            n,
                        });
                    }
                }
                None => {
                    eff.push(SocEffect::Money {
                        from: Ent::Actor(buyer),
                        to: Ent::Actor(seller),
                        amount: price,
                    });
                    for i in f.items() {
                        eff.push(item_to(i, Ent::Actor(buyer), "hand"));
                        eff.push(SocEffect::Owner {
                            item: Ent::Item(i),
                            to: Some(buyer),
                        });
                    }
                }
            }
        }
        XCls::Haggle => {
            let other = the_other(f).unwrap_or(me);
            let fair = good_key(f, x)
                .and_then(|g| x.prices.get(&g).copied())
                .or(v.price)
                .unwrap_or(1);
            let (_, floor, ask) = band(fair);
            let mut want = floor;
            let mut agreed = None;
            let mut rounds = 0;
            let trust = x.parties.get(&other).map_or(0, |p| p.trust);
            for r in 0..ROUNDS {
                rounds = r + 1;
                let ask_cost = we_core::math::round_half_even(
                    100.0 * f64::from(ask.saturating_sub(want))
                        / f64::from(ask.saturating_sub(floor).max(1)),
                );
                // s13 6.3.2: grounds = one benefit of weight 0.3 + 0.2 n (as person.exchange.haggle).
                let ground = haggle_ground(r);
                match phys.persuade_with(
                    me,
                    other,
                    trust,
                    &format!("haggle:{}", good_key(f, x).unwrap_or_default()),
                    ask_cost,
                    &[ground],
                    &roll.key(&format!("haggle.{r}")),
                ) {
                    Some(true) => {
                        agreed = Some(want);
                        break;
                    }
                    // No automatic deal at the ask: only an agreement closes; three refusals are no deal.
                    Some(false) => want += ask.saturating_sub(want).div_ceil(2),
                    // No answer is a data hole, not a refusal by the other side.
                    None => return no_sheet("persuasion"),
                }
            }
            out.seconds = r2(c.base_s * f64::from(rounds.max(1)) * x.manual.max(1.0));
            match agreed {
                Some(p) => {
                    out.price = Some(p);
                    let good = good_key(f, x).unwrap_or_default();
                    eff.push(SocEffect::State {
                        who: Ent::Actor(me),
                        key: "deal".into(),
                        on: true,
                        vals: vals(vec![
                            ("with", Val::Ent(Ent::Actor(other))),
                            ("good", Val::Text(good)),
                            ("price", Val::Int(i64::from(p))),
                            ("better", Val::Bool(p < ask)),
                        ]),
                    });
                }
                None => fail(&mut out, "trade.no_deal"),
            }
        }
        XCls::Pay => {
            let to = f.recipient.first().copied().or_else(|| {
                x.debts
                    .iter()
                    .find(|d| d.debtor == me && d.good.is_none())
                    .map(|d| d.creditor)
            });
            let Some(to) = to else {
                fail(&mut out, "frame.no_person");
                return finish(out, eff, &v, me);
            };
            let amt = f.amount.unwrap_or_else(|| open_cash_debt(x, me, Some(to)));
            eff.push(SocEffect::Money {
                from: Ent::Actor(me),
                to: Ent::Actor(to),
                amount: amt,
            });
            let open = open_cash_debt(x, me, Some(to));
            if open > 0 {
                eff.push(SocEffect::Settle {
                    debtor: Ent::Actor(me),
                    creditor: Ent::Actor(to),
                    good: None,
                    amount: amt.min(open),
                });
            }
        }
        XCls::Steal => {
            if !detected.is_empty() || degree.is_some_and(|d| d < 1) {
                fail(&mut out, "steal.noticed");
            }
            if out.ok {
                for e in &f.patient {
                    match e {
                        XEnt::Item(i) => {
                            eff.push(item_to(*i, Ent::Actor(me), "bag"));
                            eff.push(st(Ent::Item(*i), "hidden", false));
                            eff.push(SocEffect::State {
                                who: Ent::Item(*i),
                                key: "stolen".into(),
                                on: true,
                                vals: vals(vec![
                                    ("by", Val::Ent(Ent::Actor(me))),
                                    ("minute", Val::Int(x.minute)),
                                ]),
                            });
                        }
                        XEnt::Cash => {
                            if let Some(XEnt::Person(a)) = &f.source {
                                eff.push(SocEffect::Money {
                                    from: Ent::Actor(*a),
                                    to: Ent::Actor(me),
                                    amount: n.min(x.cash_of(*a)),
                                });
                            }
                        }
                        XEnt::Counted(g) => {
                            if let Some(XEnt::Person(a)) = &f.source {
                                eff.push(SocEffect::Goods {
                                    from: Ent::Actor(*a),
                                    to: Ent::Actor(me),
                                    good: g.to_string(),
                                    n: n.min(x.good_of(*a, g.as_str())),
                                });
                            }
                        }
                        _ => {}
                    }
                }
            }
            for w in &detected {
                eff.push(SocEffect::Known {
                    who: *w,
                    key: format!("saw.steal.{me}"),
                    vals: Vals::new(),
                });
            }
        }
        XCls::Appropriate => {
            for i in f.items() {
                eff.push(item_to(i, Ent::Actor(me), "bag"));
                if x.items.get(&i).is_some_and(|it| it.owner.is_none()) {
                    eff.push(SocEffect::Owner {
                        item: Ent::Item(i),
                        to: Some(me),
                    });
                } else {
                    eff.push(SocEffect::State {
                        who: Ent::Item(i),
                        key: "stolen".into(),
                        on: true,
                        vals: vals(vec![
                            ("by", Val::Ent(Ent::Actor(me))),
                            ("minute", Val::Int(x.minute)),
                        ]),
                    });
                }
            }
            for w in &detected {
                eff.push(SocEffect::Known {
                    who: *w,
                    key: format!("saw.appropriate.{me}"),
                    vals: Vals::new(),
                });
            }
        }
        XCls::Share => {
            let ppl = sharers(f, x);
            let k = ppl.len() as u32;
            let cash = f.patient.contains(&XEnt::Cash);
            let have = if cash {
                x.cash_of(me)
            } else {
                counted_name(f).map_or(0, |g| x.good_of(me, &g))
            };
            let total = f.amount.map_or(have, |a| a.min(have));
            let each = total / k.max(1);
            for p in ppl.iter().filter(|p| **p != me) {
                if cash {
                    eff.push(SocEffect::Money {
                        from: Ent::Actor(me),
                        to: Ent::Actor(*p),
                        amount: each,
                    });
                } else if let Some(g) = counted_name(f) {
                    eff.push(SocEffect::Goods {
                        from: Ent::Actor(me),
                        to: Ent::Actor(*p),
                        good: g,
                        n: each,
                    });
                }
            }
            out.reason = Some(if total.is_multiple_of(k.max(1)) {
                "even".into()
            } else {
                "uneven".into()
            });
        }
        XCls::Barter => {
            let other = the_other(f).unwrap_or(me);
            for e in &f.patient {
                match e {
                    XEnt::Item(i) => {
                        eff.push(item_to(*i, Ent::Actor(other), "hand"));
                        eff.push(SocEffect::Owner {
                            item: Ent::Item(*i),
                            to: Some(other),
                        });
                    }
                    XEnt::Counted(g) => eff.push(SocEffect::Goods {
                        from: Ent::Actor(me),
                        to: Ent::Actor(other),
                        good: g.to_string(),
                        n: 1,
                    }),
                    _ => {}
                }
            }
            match &f.material {
                Some(XEnt::Item(i)) => {
                    eff.push(item_to(*i, Ent::Actor(me), "hand"));
                    eff.push(SocEffect::Owner {
                        item: Ent::Item(*i),
                        to: Some(me),
                    });
                }
                // s13 6.3.7: "counter 1 or item"; cash is a counter too, and the consent rule values it as one coin.
                Some(XEnt::Counted(g)) => eff.push(SocEffect::Goods {
                    from: Ent::Actor(other),
                    to: Ent::Actor(me),
                    good: g.to_string(),
                    n: 1,
                }),
                Some(XEnt::Cash) => eff.push(SocEffect::Money {
                    from: Ent::Actor(other),
                    to: Ent::Actor(me),
                    amount: 1,
                }),
                // Refused by other_has.
                Some(XEnt::Door(_) | XEnt::Person(_) | XEnt::OwnBag | XEnt::Place(_)) | None => {}
            }
        }
    }
    finish(out, eff, &v, me)
}

pub(super) fn finish(
    mut out: XResult,
    mut eff: Vec<SocEffect>,
    v: &XVerdict,
    me: ActorId,
) -> XResult {
    // Offences are kept on success, or on an attempted failure.
    out.offences = v.offences.clone();
    eff.push(SocEffect::Time {
        who: me,
        seconds: out.seconds,
    });
    out.effects = eff;
    out
}

pub(super) fn search_share(d: i8) -> f64 {
    match d {
        3 | 2 => 1.0,
        1 => 0.75,
        -1 => 0.4,
        _ => 0.0,
    }
}
