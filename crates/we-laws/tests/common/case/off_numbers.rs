use super::*;

pub(in super::super) fn is_energy(unit: &str) -> bool {
    matches!(unit, "J" | "kg m^2 s^-2")
}

/// The rounding of f64 in the largest energy of a case, J. A store that got 3e15 J and gave them away in two parts keeps some
/// tenths of a joule or owes them, whoever adds them up.
pub(in super::super) fn rounding(rows: &[Value], own: &Value) -> f64 {
    let rows = rows.iter().filter(|v| is_energy(text(&v["unit"])));
    let values = rows.flat_map(|v| [&v["normal"], &v["tight"]]);
    let accounts = [&own["normal"], &own["tight"]].into_iter();
    let accounts = accounts.filter_map(|a| a["amounts"].as_object()).flatten();
    let joules = accounts.filter(|(name, _)| !name.contains(".kg.") && !name.contains(".M."));
    let all = values.chain(joules.map(|(_, x)| x));
    let most = all.filter_map(Value::as_f64).map(f64::abs);
    4.0 * f64::EPSILON * most.fold(0.0, f64::max)
}

/// The largest distance from `aim` that `bands` of accounts.json gives at this instant; 0 if it says nothing. Without `r_m` it is that of
/// `<node>.<word>`, with it that of `<carrier>.<word>` so far from the sender.
pub(in super::super) fn band(own: &Value, at: Ms, name: &str, r_m: Option<f64>, aim: f64) -> f64 {
    let bands = list(own, "bands").iter().filter(|b| {
        let whose = if r_m.is_some() { "carrier" } else { "node" };
        let whose = b.get(whose).map(text);
        (ms(&b["from_ms"])..=ms(&b["to_ms"])).contains(&at)
            && whose.is_some_and(|w| name == format!("{w}.{}", text(&b["word"])))
            && b.get("r_m").is_none_or(|r| r_m == Some(number(r)))
    });
    let far = bands.map(|b| match b.get("rel") {
        Some(share) => number(share) * aim.abs(),
        None => number(&b["abs"]),
    });
    far.fold(0.0, f64::max)
}

/// Are two lines of `by_hand` about the same thing?
pub(in super::super) fn same_thing(a: &Value, b: &Value) -> bool {
    let keys = [
        "event", "nth", "events", "at_ms", "node", "carrier", "r_m", "word",
    ];
    keys.iter().all(|k| a[*k] == b[*k])
}

/// A word `gets.<carrier>.<felt>` of a node where no law reads that carrier. The prototype keeps such a word, and it stays 0; here there
/// is none.
pub(in super::super) fn hears_not(world: &World, node: &str, word: &str) -> bool {
    let carrier = word.strip_prefix("gets.").and_then(|w| w.split_once('.'));
    let heard = world.places().nodes.get(node).map(|n| &n.gets);
    match (carrier, heard) {
        (Some((carrier, _)), Some(gets)) => !gets.contains_key(carrier),
        _ => false,
    }
}

/// Was nothing sent in either run?
pub(in super::super) fn is_silent(row: &Value) -> bool {
    let sent = [&row["sent"], &row["tight"]["sent"]].into_iter();
    let mut sent = sent.filter_map(Value::as_object).flatten();
    sent.all(|(_, x)| number(x) == 0.0)
}

/// What is sent and felt, by the rule of [`Told::near`] with a [`band`]. None: nothing is, all of it is 0.
pub(in super::super) fn off_numbers(
    own: &Value,
    tight: bool,
    row: &Value,
    seen: Option<&Seen>,
) -> Vec<String> {
    let mut out = Vec::new();
    let (at, r_m, carrier) = (
        ms(&row["at_ms"]),
        number(&row["r_m"]),
        text(&row["carrier"]),
    );
    for part in ["sent", "felt"] {
        let want = row[part].as_object();
        let want: Vec<&str> = want
            .into_iter()
            .flatten()
            .map(|(k, _)| k.as_str())
            .collect();
        let mut ours: BTreeMap<&str, f64> = want.iter().map(|k| (*k, 0.0)).collect();
        if let Some(s) = seen {
            let of_it = if part == "sent" { &s.sent } else { &s.felt };
            ours = of_it.iter().map(|(k, q)| (k.as_str(), q.value)).collect();
        }
        if !ours.keys().all(|k| want.contains(k)) || ours.len() != want.len() {
            out.push(format!("{part} is {ours:?}; in the prototype {want:?}"));
            continue;
        }
        for (name, x) in ours {
            let told = Told::of(&row[part][name], &row["tight"][part][name]);
            let both = [told.normal, told.tight].into_iter().flatten();
            let most = both.map(f64::abs).fold(0.0, f64::max);
            let (aim, allowed) = told.near(tight, told.share(), most);
            let name = format!("{carrier}.{name}");
            let allowed = allowed.max(band(own, at, &name, Some(r_m), aim));
            if beyond(x, aim, allowed) {
                out.push(format!(
                    "{part} {name} is {x:e}; the prototype has {aim:e}, allowed is {allowed:e}"
                ));
            }
        }
    }
    out
}

/// How long a signal is on its way to a distance in m, worked out apart from the kernel: the integral of dr / speed by the rule of Simpson over
/// 4000 equal parts of ln r. On the first mm the speed is that at its end. None: somewhere it does not go on.
pub(in super::super) fn finer_delay_ms(book: &Book, seen: &Seen, r_m: f64) -> Option<f64> {
    const PARTS: u32 = 4000;
    let wave = Wave::of(book, book.carriers.get(&seen.carrier)?).unwrap()?;
    // What is sent, r, and no direction: whoever hangs on one is told by a gap.
    let mut inputs: Vec<f64> = seen.sent.iter().map(|(_, q)| q.value).collect();
    let place = inputs.len();
    inputs.extend([0.0; 4]);
    let mut stack = Vec::new();
    let mut slowness = |r: f64| -> Option<f64> {
        inputs[place] = r;
        let v = worked_out(&book.library, &wave.speed, &NoEnv, &inputs, &mut stack).unwrap();
        (v > 0.0).then_some(1.0 / v)
    };
    let from = math::ln(NEAREST_M);
    let part = (math::ln(r_m) - from) / f64::from(PARTS);
    let mut sum = 0.0;
    for i in 0..=PARTS {
        let weight = match i {
            0 | PARTS => 1.0,
            _ if i % 2 == 1 => 4.0,
            _ => 2.0,
        };
        let r = math::exp(from + part * f64::from(i));
        sum += weight * r * slowness(r)?;
    }
    Some(1000.0 * (NEAREST_M * slowness(NEAREST_M)? + sum * part / 3.0))
}

impl Told {
    /// A row of `values`, or what accounts.json says `instead` of it.
    pub(in super::super) fn of_row(v: &Value, own: &Value) -> Told {
        let mut instead = list(&own["instead"], "values").iter();
        let same = |i: &&Value| ["at_ms", "node", "word"].iter().all(|k| i[*k] == v[*k]);
        let row = instead.find(same).unwrap_or(v);
        Told::of(&row["normal"], &row["tight"])
    }

    pub(in super::super) fn of(normal: &Value, tight: &Value) -> Told {
        Told {
            normal: normal.as_f64(),
            tight: tight.as_f64(),
        }
    }

    pub(in super::super) fn of_side(&self, tight: bool) -> Option<f64> {
        if tight {
            self.tight
        } else {
            self.normal
        }
    }

    /// What to compare with (the tight run if there is one) and the distance that is allowed. One rule for all cases:
    ///
    /// * [`times`] the distance between the two runs of the prototype. It is taken as the larger of its own one and `share`, the worst
    ///   share among the nodes with the same word at the same instant that are not [`NEARLY_EMPTY`]: the two runs may meet at one node by
    ///   chance;
    /// * and a floor: the tolerance of the run (0.1 or 0.001) times three thousandths of the number and one thousandth of `most`, the
    ///   largest that this word was; the steps are chosen by such a sum. And [`least`];
    /// * where there is no second run, nothing tells how far off the first one is: 20 floors.
    ///
    /// The callers add two things: a [`band`], and for energies the [`rounding`].
    ///
    /// Measured with the prototype itself at the tolerances 0.07, 0.13, 0.0007 and 0.0013: all cases of commit 2 are within half of what is
    /// allowed. One run could not be measured: regress.closed_pot at 0.07 hangs in steps of 1 ms, in the prototype as it is.
    ///
    /// The cases of commit 3 were measured at eight tolerances around each of the two and at 0.00001 (the rivers and the dam at two and at
    /// 0.00001). With the bands all are within what is allowed but these, which got no band, because neither the case nor a sum by hand gives one:
    /// * life.runner_food_ends: the speed at 30 s, normal, is off in two runs of nine (0.247 and 0.324 m/s; by hand 0.183);
    /// * time.ball_comes_to_rest, normal: 19, 19 and 18 bounces in three runs of nine, else 21, and with them the height at rest.
    ///
    /// The cases of commit 4 were measured at eight tolerances around each of the two too, with a copy of the prototype that sends from 0 ms on
    /// and has the exact time on the way. What lasts is told anew only when it is off by a tenth, so most of what is felt of it has a band.
    ///
    /// [`NEARLY_EMPTY`] came later. The runs of 78 cases that were kept, and six new ones of people.relay_mirror, were compared again with it: no
    /// reading is outside that was inside before, and the readings with a smaller distance than before use at most 0.57 of it.
    pub(in super::super) fn allowed(
        &self,
        tight: bool,
        share: f64,
        most: f64,
        unit: &str,
    ) -> (f64, f64) {
        let (aim, off) = self.near(tight, share, most);
        (aim, off + least(unit))
    }

    /// The same without [`least`]: what is sent and felt can be very small.
    pub(in super::super) fn near(&self, tight: bool, share: f64, most: f64) -> (f64, f64) {
        let aim = self.tight.or(self.normal).unwrap();
        let tol = if tight { TIGHT } else { World::TOLERANCE };
        let floor = tol * (3e-3 * aim.abs() + 1e-3 * most);
        let off = match (self.normal, self.tight) {
            (Some(n), Some(t)) => times(tight) * (n - t).abs().max(share * t.abs()),
            _ => 19.0 * floor,
        };
        (aim, off + floor)
    }

    /// How far the normal run was from the tight one, as a share.
    pub(in super::super) fn share(&self) -> f64 {
        match (self.normal, self.tight) {
            (Some(n), Some(t)) if t != 0.0 => ((n - t) / t).abs(),
            _ => 0.0,
        }
    }
}

pub(in super::super) fn beyond(x: f64, aim: f64, allowed: f64) -> bool {
    let off = (x - aim).abs();
    off > allowed || off.is_nan()
}

/// The name of a run in the files.
pub(in super::super) fn side(tight: bool) -> &'static str {
    if tight {
        "tight"
    } else {
        "normal"
    }
}

/// The events that happened; one that was due and could not be done is told by a gap.
pub(in super::super) fn done(run: &Run) -> impl Iterator<Item = &Event> + '_ {
    run.events.iter().filter(|e| e.done)
}

/// The instants of events by law and node. Events of one instant may stand in another order in the prototype.
pub(in super::super) fn by_place<'a>(
    events: impl Iterator<Item = (&'a str, &'a str, Ms)>,
) -> BTreeMap<(&'a str, &'a str), Vec<Ms>> {
    let mut out: BTreeMap<(&str, &str), Vec<Ms>> = BTreeMap::new();
    for (law, node, at) in events {
        out.entry((law, node)).or_default().push(at);
    }
    out
}

/// The nodes in a key, that of the letter `a` first: `law@a>b>c/link:reaction`.
pub(in super::super) fn nodes_of<'a>(law: &str, key: &'a str) -> Vec<&'a str> {
    let places = key.strip_prefix(law).and_then(|k| k.strip_prefix('@'));
    let places = places.unwrap_or(key);
    let end = places.find(['/', ':']).unwrap_or(places.len());
    places[..end].split('>').collect()
}

/// Does `lack` name the word that the prototype missed? For `most` and `least` over nobody the prototype missed each `b.` in it;
/// here it is said in words: `most: no neighbour has b.x`.
pub(in super::super) fn says(lack: &str, word: &str) -> bool {
    lack == word || (word.starts_with("b.") && lack.contains(": no neighbour"))
}

/// The shipped library with the book of a case, and what the checker says of its pushes.
pub(in super::super) fn book_of(
    book: &Value,
    places: &[Value],
    shuffle: Option<u64>,
) -> Result<(Arc<Book>, BTreeSet<String>), LawsError> {
    let mut book = book.clone();
    words_of_the_case(&mut book, places);
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../laws/library.json");
    let library =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let rows = match shuffle {
        Some(seed) => super::super::shuffled(&book, seed),
        None => book.to_string(),
    };
    let mut sources = Sources::default();
    sources.add("library.json", &library)?;
    sources.add("book", &rows)?;
    let checked = check(&sources, false);
    if let Some(e) = checked.first_fault() {
        return Err(e.clone());
    }
    let laws = checked.rows.iter().filter(|r| r.sort == "law");
    let notes = laws.flat_map(|r| r.notes.iter().map(move |n| format!("{}: {n}", r.id)));
    let pushes = notes.filter(|n| n.contains(": one push holds ")).collect();
    let book = checked.book.expect("a book without a fault");
    Ok((Arc::new(book), pushes))
}

/// The prototype read a word that the book does not describe as a plain number; this build refuses it. The case gives each
/// of them a value in the thing, and that has the unit. Then the motions are left out whose place, speed or inertia
/// still has no word: no thing of the case has it, so nothing can move that way.
pub(in super::super) fn words_of_the_case(book: &mut Value, places: &[Value]) {
    let fields: BTreeSet<String> = list(book, "fields")
        .iter()
        .map(|f| text(f).to_string())
        .collect();
    let mut words = book["words"].as_object().cloned().unwrap_or_default();
    let mut add = |word: &str, unit: &str| {
        let row = || json!([unit, "a word of the case"]);
        words.entry(word).or_insert_with(row);
    };
    for part in places.iter().flat_map(|p| parts(&p["thing"])) {
        for group in ["par", "state", "energy"] {
            for (word, v) in part[group].as_object().into_iter().flatten() {
                if group != "energy" || !fields.contains(word) {
                    add(word, unit_of(v));
                }
            }
        }
    }
    for (word, unit) in WORDS_WITHOUT_A_VALUE {
        add(word, unit);
    }
    let known = |w: &str| w == "m" || words.contains_key(w);
    if let Some(motions) = book["motions"].as_object_mut() {
        motions.retain(|place, m| {
            known(place) && known(text(&m["speed"])) && known(text(&m["inertia"]))
        });
    }
    book["words"] = Value::Object(words);
}

/// A limit of a state written as a bare number has the unit of the state; this build wants it said.
pub(in super::super) fn limits_with_units(thing: &mut Value) {
    let nodes = thing.get_mut("nodes").and_then(Value::as_object_mut);
    let nodes = nodes.into_iter().flat_map(|n| n.values_mut());
    let states = nodes.filter_map(|n| n.get_mut("state").and_then(Value::as_object_mut));
    for state in states.flat_map(|s| s.values_mut()) {
        let unit = unit_of(state).to_string();
        for key in ["min", "max"] {
            if let Some(x) = state.get_mut(key).filter(|x| x.is_number()) {
                *x = json!(format!("{x} {unit}"));
            }
        }
    }
}

/// The nodes and links of a thing.
pub(in super::super) fn parts(thing: &Value) -> Vec<&Value> {
    let nodes = thing["nodes"].as_object();
    let nodes = nodes.into_iter().flat_map(|n| n.values());
    nodes.chain(list(thing, "links")).collect()
}

/// The unit behind the number: `"3 m"`, `{"value": "3 m", ...}`; "1" without one.
pub(in super::super) fn unit_of(v: &Value) -> &str {
    let v = v.get("value").unwrap_or(v);
    let unit = v.as_str().and_then(|t| t.trim().split_once(' '));
    unit.map_or("1", |(_, unit)| unit.trim())
}

/// The list under a key, or the value itself under an empty one; empty if there is none.
pub(in super::super) fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    let v = if key.is_empty() { v } else { &v[key] };
    v.as_array().map_or(&[], Vec::as_slice)
}

pub(in super::super) fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_else(|| panic!("no text: {v}"))
}

pub(in super::super) fn number(v: &Value) -> f64 {
    v.as_f64().unwrap_or_else(|| panic!("no number: {v}"))
}

/// A whole number; Python wrote some of them as 1800000.0.
pub(in super::super) fn ms(v: &Value) -> Ms {
    v.as_i64().unwrap_or_else(|| {
        let x = number(v);
        assert_eq!(x.fract(), 0.0, "no whole number: {v}");
        x as Ms
    })
}
