use super::*;

impl Case {
    /// `wrong`: the laws whose instants the prototype gets wrong.
    pub(in super::super) fn compare_events(
        &self,
        run: &Run,
        tight: bool,
        wrong: &BTreeSet<&str>,
        out: &mut Vec<String>,
    ) {
        let told = |tight: bool| &self.row["expected"]["events"][side(tight)];
        let count = ms(&told(tight)["count"]);
        let got = done(run).count();
        if i64::try_from(got).unwrap() != count {
            out.push(format!("{got} events; the prototype has {count}"));
        }
        let rows = |tight: bool| {
            let rows = list(told(tight), "first").iter();
            by_place(rows.map(|e| (text(&e["law"]), text(&e["node"]), ms(&e["at_ms"]))))
        };
        let (want, other) = (rows(tight), rows(!tight));
        // The prototype tells only the first ones of a long list.
        let first = list(told(tight), "first").len();
        let got = done(run).take(first);
        let got = by_place(got.map(|e| (e.law.as_str(), e.node.as_str(), e.at_ms)));
        for place in want.keys().chain(got.keys()).collect::<BTreeSet<_>>() {
            let (law, node) = place;
            let none = Vec::new();
            let (w, g) = (
                want.get(place).unwrap_or(&none),
                got.get(place).unwrap_or(&none),
            );
            if w.len() != g.len() {
                out.push(format!(
                    "{law} at {node} is {} of the first {first} events; in the prototype {}",
                    g.len(),
                    w.len()
                ));
            }
            if wrong.contains(law) {
                continue;
            }
            for (n, (w, g)) in w.iter().zip(g).enumerate() {
                let other = other.get(place).and_then(|l| l.get(n));
                let aim = if tight { w } else { other.unwrap_or(w) };
                let off = match other {
                    Some(o) => (times(tight) * (o - w).abs() as f64).ceil() as Ms,
                    None => aim / 1000,
                };
                let unsteady = self.row.get("unsteady").is_some();
                let allowed = EVENT_MS + off + if unsteady { drift(*aim) } else { 0 };
                if (g - aim).abs() > allowed {
                    out.push(format!(
                        "event {n} of {law} at {node} is at {g} ms; in the prototype at {aim} ms, allowed is {allowed} ms"
                    ));
                }
            }
        }
    }

    /// What is felt at a distance of everybody who sends, by carrier and sender. A row of the prototype in which nothing was sent (all values
    /// are 0, in both runs) is no signal here and is left out.
    pub(in super::super) fn compare_signals(
        &self,
        run: &Run,
        tight: bool,
        own: &Value,
        out: &mut Vec<String>,
    ) {
        let rows = list(&self.row["expected"], "signals").iter();
        let rows: Vec<&Value> = rows.filter(|row| !is_silent(row)).collect();
        for (at, r_m, seen) in &run.seen {
            let mut want: BTreeMap<(&str, &str), Vec<&Value>> = BTreeMap::new();
            for row in &rows {
                if ms(&row["at_ms"]) == *at && number(&row["r_m"]) == *r_m {
                    let key = (text(&row["carrier"]), text(&row["from"]));
                    want.entry(key).or_default().push(row);
                }
            }
            let mut got: BTreeMap<(&str, &str), Vec<&Seen>> = BTreeMap::new();
            for s in seen {
                let key = (s.carrier.as_str(), s.from.as_str());
                got.entry(key).or_default().push(s);
            }
            for key in want.keys().chain(got.keys()).collect::<BTreeSet<_>>() {
                let of_it = want.get(key).map_or(&[][..], Vec::as_slice);
                let ours = got.get(key).map_or(&[][..], Vec::as_slice);
                let place = format!("at {at} ms {} of {} at {r_m} m", key.0, key.1);
                for n in 0..of_it.len().max(ours.len()) {
                    let pair = (of_it.get(n).copied(), ours.get(n).copied());
                    let off = match pair {
                        (Some(row), Some(s)) => {
                            let mut off = self.off_signal(row, s, run, tight);
                            off.extend(off_numbers(own, tight, row, Some(s)));
                            off
                        }
                        // What lasts and is silent is not told here: all of it is 0.
                        (Some(row), None) if row["sent_at_ms"].is_null() => {
                            off_numbers(own, tight, row, None)
                        }
                        (Some(_), None) => vec!["is not there".to_string()],
                        (None, _) => vec!["is not there in the prototype".to_string()],
                    };
                    out.extend(off.iter().map(|e| format!("{place}: {e}")));
                }
            }
        }
    }

    /// When it was sent, the gaps, and the time on the way.
    ///
    /// * A pulse is that of the same event of its law, counted from the start; how far the event may be off is compared with the events.
    /// * The time on the way must be `delay_exact_ms`, rounded up, within 1 ms (the short `delay_ms` is a fault of the prototype). Where that is
    ///   not given, the speed hangs on the distance: then it must be [`finer_delay_ms`].
    pub(in super::super) fn off_signal(
        &self,
        row: &Value,
        s: &Seen,
        run: &Run,
        tight: bool,
    ) -> Vec<String> {
        let mut out = Vec::new();
        match (row["sent_at_ms"].as_i64(), s.sent_at_ms) {
            (None, None) => {}
            (Some(theirs), Some(ours)) => {
                let events = done(run).filter(|e| e.law == s.law && e.node == s.from);
                let nth = events.map(|e| e.at_ms).position(|t| t == ours);
                let told = list(&self.row["expected"]["events"]["normal"], "first").iter();
                let mut told =
                    told.filter(|e| text(&e["law"]) == s.law && text(&e["node"]) == s.from);
                let want = told.position(|e| ms(&e["at_ms"]) == theirs);
                if nth.is_none() || nth != want {
                    out.push(format!(
                        "sent at {ours} ms by event {nth:?} of {}; in the prototype at {theirs} ms by event {want:?}",
                        s.law
                    ));
                }
            }
            (theirs, ours) => out.push(format!(
                "sent at {ours:?} ms; in the prototype at {theirs:?} ms (None: it lasts)"
            )),
        }

        let side = match &row["tight"] {
            own if tight && !own.is_null() => own,
            _ => row,
        };
        let gap: Vec<&str> = side.get("gap").map(text).into_iter().collect();
        if s.gaps != gap {
            out.push(format!(
                "the gaps are {:?}; in the prototype {gap:?}",
                s.gaps
            ));
        }
        let want = match side["delay_exact_ms"].as_f64() {
            _ if !gap.is_empty() => None,
            Some(exact) => Some(exact),
            None => finer_delay_ms(run.last.book(), s, number(&row["r_m"])),
        };
        let near = match (s.delay_ms, want) {
            (Some(ours), Some(want)) => (ours - want.ceil() as Ms).abs() <= 1,
            (ours, want) => ours.is_none() && want.is_none(),
        };
        if !near {
            out.push(format!(
                "on its way for {:?} ms; it must be {want:?} ms",
                s.delay_ms
            ));
        }
        out
    }

    /// Which laws act, and what the others lack. Both do not hang on the tolerance.
    pub(in super::super) fn compare_laws(&self, run: &Run, out: &mut Vec<String>) {
        let expected = &self.row["expected"];
        let warnings = list(expected, "warnings").iter();
        let warnings: BTreeSet<String> = warnings.map(|w| text(w).to_string()).collect();
        if self.warnings != warnings {
            out.push(format!(
                "the checker says {:?}; the prototype {warnings:?}",
                self.warnings
            ));
        }
        let mut acts: BTreeSet<String> = BTreeSet::new();
        for (id, _) in &self.things {
            acts.extend(run.last.wakes(id).laws);
        }
        let want: BTreeSet<String> = list(expected, "laws_that_act")
            .iter()
            .map(|l| text(l).to_string())
            .collect();
        if acts != want {
            out.push(format!(
                "the laws that act are {acts:?}; in the prototype {want:?}"
            ));
        }
        let nodes = &run.last.places().nodes;
        let outside = |n: &&str| nodes.get(*n).is_some_and(|n| n.outside);
        let sleeping = expected["laws_that_sleep_and_the_words_they_lack"].as_object();
        for (law, places) in sleeping.into_iter().flatten() {
            let mut lacks: Vec<(String, Vec<String>)> = Vec::new();
            for (id, _) in &self.things {
                match run.last.why(id, law) {
                    Ok(all) => {
                        for w in all {
                            let Why::Sleeps { key, lacks: l, .. } = w else {
                                continue;
                            };
                            // The prototype tells nothing of a place where nothing can change.
                            let at = nodes_of(law, &key);
                            if !l.is_empty() && !at.iter().all(outside) {
                                lacks.push((at[0].to_string(), l));
                            }
                        }
                    }
                    Err(e) => out.push(format!("why {law}: {e}")),
                }
            }
            let places = list(places, "");
            // The prototype tells at most six places, and at each mostly only the first word that it missed.
            if places.len() < 6 && places.len() != lacks.len() {
                out.push(format!(
                    "{law} sleeps at {} places ({lacks:?}); in the prototype at {}",
                    lacks.len(),
                    places.len()
                ));
            }
            for p in places {
                let (node, words) = (text(&p[0]), list(&p[1], ""));
                let same = |(n, l): &(String, Vec<String>)| {
                    n == node && words.iter().all(|w| l.iter().any(|l| says(l, text(w))))
                };
                if !lacks.iter().any(same) {
                    out.push(format!(
                        "{law} at {node} lacks {words:?} in the prototype; here {lacks:?}"
                    ));
                }
            }
        }
    }

    /// The gaps by their place and text. The prototype writes that of a budget with its sort: `~budget@<island>`.
    /// The prototype knows no gap `unpaid`. Those are compared with the laws that accounts.json names, one gap for each. Nor does it know those that
    /// begin with [`ONLY_LOOKED_AT`]; whether one comes hangs on how the steps lie, so they are left out. All others are compared with the
    /// prototype.
    pub(in super::super) fn compare_gaps(
        &self,
        run: &Run,
        tight: bool,
        own: &Value,
        out: &mut Vec<String>,
    ) {
        let unpaid = run.last.gaps().filter(|g| g.note.sort == "unpaid");
        let unpaid: Vec<&str> = unpaid
            .filter_map(|g| Some(g.note.at.split_once('@')?.0))
            .collect();
        let laws: Vec<&str> = list(&own["unpaid"], "laws").iter().map(text).collect();
        if unpaid != laws {
            out.push(format!(
                "unpaid is told of {unpaid:?}; accounts.json says {laws:?}"
            ));
        }
        let gaps: BTreeMap<&str, &str> = run
            .last
            .gaps()
            .filter(|g| g.note.sort != "unpaid" && !g.note.text.starts_with(ONLY_LOOKED_AT))
            .map(|g| (g.note.at.as_str(), g.note.text.as_str()))
            .collect();
        let want = self.row["expected"]["gaps"][side(tight)].as_object();
        let place = |at: &str| match (at.starts_with('~'), at.find('@')) {
            (true, Some(sort)) => sort + 1,
            _ => 0,
        };
        let want: BTreeMap<&str, &str> = want
            .into_iter()
            .flatten()
            .map(|(at, t)| (&at[place(at)..], text(t)))
            .collect();
        if gaps != want {
            out.push(format!("the gaps are {gaps:?}; in the prototype {want:?}"));
        }
    }

    /// States of links and the account of the outside.
    pub(in super::super) fn compare_rest(
        &self,
        run: &Run,
        tight: bool,
        own: &Value,
        out: &mut Vec<String>,
    ) {
        let links = self.row["expected"]["link_states_at_end"][side(tight)].as_object();
        for (name, want) in links.into_iter().flatten() {
            let (link, state) = name.rsplit_once('.').unwrap();
            let got = run.last.get(link, state).map(|q| q.map(|q| q.value));
            if got != Ok(Some(number(want))) {
                out.push(format!(
                    "at the end {link} {state} is {got:?}; in the prototype {want}"
                ));
            }
        }

        let (accounts, nothing) = (own, Value::Null);
        let (own, other) = (&accounts[side(tight)], &accounts[side(!tight)]);
        assert_eq!(ms(&own["at_ms"]), run.end_ms, "accounts of {}", self.id);
        // A tight run that was cut ends at another instant; then the two say nothing of each other.
        let same_end = own["at_ms"] == other["at_ms"];
        let rows = run.last.account();
        let got: BTreeMap<&str, f64> = rows.iter().map(|r| (r.name.as_str(), r.amount)).collect();
        let want = own["amounts"].as_object().unwrap();
        if !got.keys().copied().eq(want.keys().map(String::as_str)) {
            let names: Vec<&String> = want.keys().collect();
            out.push(format!(
                "the outside accounts are {got:?}; in the prototype {names:?}"
            ));
            return;
        }
        let told = |name: &str| {
            let own = &want[name];
            let beside = if same_end {
                &other["amounts"][name]
            } else {
                &nothing
            };
            if tight {
                Told::of(beside, own)
            } else {
                Told::of(own, beside)
            }
        };
        let share = rows.iter().map(|r| told(&r.name).share());
        let share = share.fold(0.0, f64::max);
        for r in &rows {
            // An account is the sum of all that went by, over every step; so ten floors: 3e-3 + 36 * 1e-3 is about ten times 4e-3.
            let most = 36.0 * number(&want[&r.name]).abs();
            let (aim, allowed) = told(&r.name).allowed(tight, share, most, &r.unit);
            let allowed = allowed.max(band(accounts, run.end_ms, &r.name, None, aim));
            if beyond(r.amount, aim, allowed) {
                out.push(format!(
                    "at the end the outside account {} is {:e} {}; the prototype has {aim:e}, allowed is {allowed:e}",
                    r.name, r.amount, r.unit
                ));
            }
        }
    }
}

/// How many times the distance between the two runs of the prototype a run may be off the tight one: a normal run may
/// be somewhat worse than that of the prototype, a tight one must be nearer to it than that by far.
pub(in super::super) fn times(tight: bool) -> f64 {
    if tight {
        0.5
    } else {
        3.0
    }
}

/// How far the switching of an `unsteady` case may drift until this instant: a thousandth of the time.
pub(in super::super) fn drift(at: Ms) -> Ms {
    at / 1000
}

/// The smallest distance that is told apart, by the unit: what is less is rounding, whatever the tolerance. Some cases weigh 1e-15 kg.
pub(in super::super) fn least(unit: &str) -> f64 {
    match unit {
        "K" => 1e-6,
        "kg" => 1e-16,
        "J" | "kg m^2 s^-2" => 1e-3,
        _ => 1e-9,
    }
}
