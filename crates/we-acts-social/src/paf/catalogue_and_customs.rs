//! The class catalogue, trace and society tables, faith customs with names, festivals and omens, and default values of facts.

use super::*;

impl PafClass {
    /// The class id ("play_art_faith.<name>").
    pub fn id(&self) -> String {
        format!("{FAMILY}.{}", self.name)
    }
}

pub(super) fn steps(raw: &[Vec<String>], cls: &str, errs: &mut Vec<DataError>) -> Vec<PStep> {
    let mut out = Vec::new();
    for s in raw {
        let Some(head) = s.first() else { continue };
        let Some(prim) = Prim::from_key(head) else {
            errs.push(DataError {
                class: cls.into(),
                what: format!("prim {head}"),
            });
            continue;
        };
        let mut roles = Vec::new();
        for r in &s[1..] {
            match PRole::from_key(r) {
                Some(x) => roles.push(x),
                None => errs.push(DataError {
                    class: cls.into(),
                    what: format!("role {r}"),
                }),
            }
        }
        out.push(PStep { prim, roles });
    }
    out
}

pub(super) fn build_catalogue() -> (Vec<PafClass>, Vec<DataError>) {
    let mut errs = Vec::new();
    let raw: BTreeMap<String, RawClass> = match serde_json::from_str(CLASSES_JSON) {
        Ok(r) => r,
        Err(e) => {
            return (
                Vec::new(),
                vec![DataError {
                    class: "*".into(),
                    what: e.to_string(),
                }],
            )
        }
    };
    if let Err(what) = traces() {
        errs.push(DataError {
            class: "*".into(),
            what,
        });
    }
    let mut out = Vec::new();
    for (name, r) in raw {
        let wm = r.work_min.unwrap_or([1.0, 1.0, 1.0]);
        let sk = |s: &Option<String>, errs: &mut Vec<DataError>| -> Option<SkillId> {
            let s = s.as_ref()?;
            let k = skill(s);
            if k.is_none() {
                errs.push(DataError {
                    class: name.clone(),
                    what: format!("skill {s}"),
                });
            }
            k
        };
        let skill_id = sk(&r.skill, &mut errs);
        let versus = sk(&r.versus, &mut errs);
        let mut fx = BTreeMap::new();
        for (g, rows) in &r.fx {
            let Some(grade) = Grade::from_key(g) else {
                errs.push(DataError {
                    class: name.clone(),
                    what: format!("grade {g}"),
                });
                continue;
            };
            let mut v = Vec::new();
            for [who, what, key, delta] in rows {
                match (FxWho::from_key(who), FxWhat::from_key(what)) {
                    (Some(w), Some(t)) => v.push(FxRow {
                        who: w,
                        what: t,
                        key: key.clone(),
                        delta: delta.clone(),
                    }),
                    _ => errs.push(DataError {
                        class: name.clone(),
                        what: format!("fx {who}/{what}"),
                    }),
                }
            }
            fx.insert(grade, v);
        }
        let mut uses = BTreeMap::new();
        for (k, n) in &r.uses {
            if let Some(role) = PRole::from_key(k) {
                uses.insert(role, *n);
            }
        }
        let mut variants = BTreeMap::new();
        for (vn, v) in &r.variants {
            variants.insert(
                vn.clone(),
                PVariant {
                    plan: steps(&v.plan, &name, &mut errs),
                    place: v.place.clone(),
                    place_opt: v.place_opt.clone(),
                    material: v.material.clone(),
                    instrument_opt: v.instrument_opt.clone(),
                    work_min: v.work_min.map(|w| (w[0], w[1], w[2])),
                    met: v.met,
                    traces: v.traces.clone(),
                },
            );
        }
        out.push(PafClass {
            plan: steps(&r.plan, &name, &mut errs),
            name,
            atus: r.atus,
            group: r.group,
            patient: r.patient.unwrap_or(PatientKind::None),
            species: r.species.unwrap_or(Caps::Any),
            needs: r.needs,
            patient_props: r.patient_props,
            instrument: r.instrument,
            instrument_opt: r.instrument_opt,
            material: r.material,
            material_opt: r.material_opt,
            place: r.place,
            place_opt: r.place_opt,
            custom: r.custom,
            variant_from: r.variant_from,
            variants,
            work_min: (wm[0], wm[1], wm[2]),
            duration: r.duration,
            met: r.met.unwrap_or(Met::Stand),
            skill: skill_id,
            diff: r.diff.as_deref().map_or(Difficulty::Average, diff),
            versus,
            topic_skill: r.topic_skill,
            harder: r.harder,
            easier: r.easier,
            fx,
            uses,
            made: r.made,
            sign: r.sign,
            traces: r.traces,
            society: r.society,
            cues: r.cues,
            delegate: r.delegate,
            process_always: r.process_always,
            passive: r.passive,
            own_result: r.own_result,
        });
    }
    (out, errs)
}

/// The class catalogue in name order.
pub fn catalogue() -> &'static [PafClass] {
    &CATALOGUE.get_or_init(build_catalogue).0
}

/// Errors met while loading the embedded data (empty when the data is sound).
pub fn data_errors() -> &'static [DataError] {
    &CATALOGUE.get_or_init(build_catalogue).1
}

/// A class by name ("dice") or id ("play_art_faith.dice").
pub fn class(name: &str) -> Option<&'static PafClass> {
    let n = name.strip_prefix("play_art_faith.").unwrap_or(name);
    catalogue().iter().find(|c| c.name == n)
}

impl TraceBase {
    /// Base life, minutes (outdoors, no weather) [unverified].
    pub const fn life_min(self) -> f64 {
        match self {
            TraceBase::Footprint => 720.0,
            TraceBase::Debris => 10080.0,
            TraceBase::Shavings | TraceBase::Ash => 4320.0,
            TraceBase::Stain => 2880.0,
            TraceBase::Smell => 360.0,
            TraceBase::Dug => 20160.0,
            TraceBase::Hole => 43200.0,
        }
    }
}

/// The embedded trace table, or why it does not parse.
pub(super) fn traces() -> Result<&'static BTreeMap<String, TraceDef>, String> {
    TRACES
        .get_or_init(|| serde_json::from_str(TRACES_JSON).map_err(|e| format!("trace table: {e}")))
        .as_ref()
        .map_err(Clone::clone)
}

/// The rows of the trace table. A table that does not parse has none: it is then a data error, and
/// 'trace_life_min' fails for every key.
pub fn traces_table() -> &'static BTreeMap<String, TraceDef> {
    static NO_ROWS: BTreeMap<String, TraceDef> = BTreeMap::new();
    traces().unwrap_or(&NO_ROWS)
}

pub fn society_table() -> &'static BTreeMap<String, SocietyRow> {
    SOCIETY.get_or_init(|| serde_json::from_str(SOCIETY_JSON).unwrap_or_default())
}

/// Life of a trace by its row of the trace table, minutes. A key without a row has no life: that is an
/// error of the data.
pub(crate) fn trace_life_min(key: &str) -> Result<f64, String> {
    traces()?
        .get(key)
        .map(|d| d.base.life_min())
        .ok_or_else(|| format!("trace {key}: no row in the trace table"))
}

pub(super) fn forms() -> Option<&'static FormSpace> {
    FORMS
        .get_or_init(|| serde_json::from_str(CUSTOMS_JSON).ok())
        .as_ref()
}

/// Stable hash of key parts through the we-core streams (replaces the reference's SHA-256 prefix).
pub fn stable(lang_seed: u64, parts: &[&str]) -> u64 {
    let mut s = Stream::root(WorldSeed(lang_seed))
        .domain(DOMAIN)
        .sub("paf.customs".to_string());
    for p in parts {
        s = s.sub((*p).to_string());
    }
    s.u64_at(0)
}

impl Keyer<'_> {
    pub(super) fn h(&self, parts: &[&str]) -> u64 {
        let mut v = vec![self.faith, self.kind];
        v.extend_from_slice(parts);
        stable(self.seed, &v)
    }

    pub(super) fn order(&self, opts: &[String], field: &str) -> Vec<String> {
        let mut v: Vec<(u64, String)> = opts
            .iter()
            .map(|o| (self.h(&[field, o]), o.clone()))
            .collect();
        v.sort();
        v.into_iter().map(|(_, o)| o).collect()
    }

    pub(super) fn pick<T: Clone>(&self, opts: &[T], field: &str) -> Option<T> {
        if opts.is_empty() {
            return None;
        }
        opts.get((self.h(&[field]) % opts.len() as u64) as usize)
            .cloned()
    }

    pub(super) fn span(&self, r: [u32; 2], field: &str) -> u32 {
        let (lo, hi) = (r[0].min(r[1]), r[0].max(r[1]));
        lo + (self.h(&["span", field]) % u64::from(hi - lo + 1)) as u32
    }
}

pub(super) fn strs(v: &[serde_json::Value]) -> Vec<String> {
    v.iter()
        .map(|x| x.as_str().map_or_else(|| x.to_string(), str::to_string))
        .collect()
}

/// The name key of one named custom entry: a structured raw key "paf:<faith>:<group>:<key>:<seed>",
/// so the same customs always ask the language for the same word. [NEW]
pub fn custom_name_key(faith: &str, group: &str, key: &str, seed: u64) -> we_names::NameKey {
    we_names::NameKey::Raw(format!("paf:{faith}:{group}:{key}:{seed:016x}"))
}

/// Turn the name seeds of a faith's customs into words of language `lang` through we-names (s05 NameKind::Faith).
/// Deterministic: each entry is a `NameRequest{kind: Faith, key: custom_name_key(..)}`, so the same
/// (language, customs) always gives the same words. Entries the service refuses are left out. [NEW]
pub fn name_customs(
    c: &Customs,
    svc: &we_names::NameService,
    lang: we_names::LanguageId,
) -> CustomsNames {
    let mk = |group: &str, key: &str, seed: u64| -> Option<String> {
        let req = we_names::NameRequest::new(
            lang,
            we_names::NameKind::Faith,
            custom_name_key(&c.faith, group, key, seed),
        );
        svc.make(&req).ok().map(|r| r.display().to_string())
    };
    let mut out = CustomsNames {
        faith: c.faith.clone(),
        ..CustomsNames::default()
    };
    for a in &c.addressee {
        if let Some(n) = mk("addressee", &a.key, a.name_seed) {
            out.addressee.insert(a.key.clone(), n);
        }
    }
    for f in &c.festivals {
        if let Some(n) = mk("festival", &f.key, f.name_seed) {
            out.festival.insert(f.key.clone(), n);
        }
    }
    for s in &c.sacred {
        if let Some(n) = mk("sacred", &s.key, s.name_seed) {
            out.sacred.insert(s.key.clone(), n);
        }
    }
    for r in &c.rites {
        // A festival rite shares its festival's seed and so its word.
        let n = c
            .festivals
            .iter()
            .find(|f| f.key == r.key && f.name_seed == r.name_seed)
            .and_then(|f| out.festival.get(&f.key).cloned());
        if let Some(n) = n.or_else(|| mk("rite", &r.key, r.name_seed)) {
            out.rite.insert(r.key.clone(), n);
        }
    }
    out
}

/// How far a festival lies from the usual place of its kind in the year, local days at most. \[NEW\]
const FESTIVAL_SHIFT_DAYS: u64 = 10;

/// The rites of everybody's life.
const RITES: [&str; 4] = ["birth", "age", "wedding", "death"];

fn festival(k: &Keyer<'_>, key: &str, f: &FestDef, year_days: f64) -> Festival {
    let shift = ((k.h(&["festival_at", key]) % (2 * FESTIVAL_SHIFT_DAYS + 1)) as f64
        - FESTIVAL_SHIFT_DAYS as f64)
        / year_days;
    let at = (f.at + shift).rem_euclid(1.0);
    Festival {
        key: key.to_string(),
        name_seed: k.h(&["name", key]),
        at,
        days: k.span(f.days, &format!("festival_days.{key}")).max(1),
        acts: f.acts.clone(),
    }
}

/// Customs of a world faith: None for an unknown kind or a year without a length; an override (the world
/// stores customs) wins. `year_days` is the year of the planet in local days: a festival keeps its place as a
/// share of that year, moved by up to `FESTIVAL_SHIFT_DAYS` days of it.
pub fn customs_of(
    faith: &str,
    kind: &str,
    lang_seed: u64,
    over: Option<&Customs>,
    year_days: f64,
) -> Option<Customs> {
    if let Some(o) = over {
        return Some(o.clone());
    }
    if !(year_days.is_finite() && year_days > 0.0) {
        return None;
    }
    let fk = FaithKind::from_key(kind)?;
    let fs = forms()?;
    let k = Keyer {
        seed: lang_seed,
        faith,
        kind,
    };
    let form = |f: &str| -> Vec<serde_json::Value> {
        fs.forms
            .get(f)
            .and_then(|m| m.get(kind))
            .cloned()
            .unwrap_or_default()
    };
    let range = |f: &str| -> [u32; 2] {
        fs.ranges
            .get(f)
            .and_then(|m| m.get(kind))
            .copied()
            .unwrap_or([0, 0])
    };
    let passage = |p: &str| -> Vec<String> {
        fs.passages
            .get(p)
            .and_then(|m| m.get(kind))
            .cloned()
            .unwrap_or_default()
    };
    let addressee = k
        .order(&strs(&form("addressee")), "addressee")
        .into_iter()
        .map(|a| Named {
            name_seed: k.h(&["name", &a]),
            key: a,
        })
        .collect();
    let prayer = Prayer {
        posture: k.order(&strs(&form("prayer_posture")), "prayer_posture"),
        voice: k
            .pick(&strs(&form("prayer_voice")), "prayer_voice")
            .unwrap_or_default(),
        place: k.order(&strs(&form("prayer_place")), "prayer_place"),
        times: strs(&form("prayer_times")),
    };
    let blood = form("blood_offering")
        .iter()
        .filter_map(serde_json::Value::as_bool)
        .collect::<Vec<_>>();
    let offering = OfferingCustom {
        manner: k.order(&strs(&form("offering_manner")), "offering_manner"),
        what: k.order(&strs(&form("offering_what")), "offering_what"),
        blood: k.pick(&blood, "blood").unwrap_or(false),
    };
    let abl = form("ablution")
        .iter()
        .filter_map(serde_json::Value::as_bool)
        .collect::<Vec<_>>();
    let mut cands: Vec<(&String, &FestDef)> = fs
        .festivals
        .iter()
        .filter(|(_, f)| f.kinds.iter().any(|x| x == kind))
        .collect();
    cands.sort_by_key(|(n, _)| (k.h(&["festival", n]), (*n).clone()));
    let n = (k.span(range("festival_count"), "festival_count") as usize).min(cands.len());
    let festivals: Vec<Festival> = cands
        .into_iter()
        .take(n)
        .map(|(key, f)| festival(&k, key, f, year_days))
        .collect();
    let sacred = k
        .order(
            &fs.sacred_kinds.get(kind).cloned().unwrap_or_default(),
            "sacred",
        )
        .into_iter()
        .map(|s| Sacred {
            key: format!("{faith}:{s}"),
            name_seed: k.h(&["name", &s]),
            kind: s,
        })
        .collect();
    let mut rites: Vec<Named> = RITES
        .iter()
        .map(|p| Named {
            key: (*p).to_string(),
            name_seed: k.h(&["rite", p]),
        })
        .collect();
    rites.extend(festivals.iter().map(|f| Named {
        key: f.key.clone(),
        name_seed: f.name_seed,
    }));
    let mut signs = k.order(&strs(&form("mourning_signs")), "mourning_signs");
    signs.truncate(2);
    Some(Customs {
        faith: faith.to_string(),
        kind: fk,
        addressee,
        prayer,
        offering,
        burial: k.order(&strs(&form("burial_mode")), "burial_mode"),
        mourning_days: k.span(range("mourning_days"), "mourning_days"),
        mourning_signs: signs,
        memorial_after_days: k.span(range("memorial_after_days"), "memorial_after_days"),
        fast_days: k.span(range("fast_days"), "fast_days"),
        fast_rule: k
            .pick(&strs(&form("fast_rule")), "fast_rule")
            .unwrap_or_default(),
        divination: k.order(&strs(&form("divination")), "divination"),
        ablution: k.pick(&abl, "ablution").unwrap_or(false),
        officiant: k
            .pick(&strs(&form("rite_officiant")), "rite_officiant")
            .unwrap_or_default(),
        passages: Passages {
            birth: passage("birth"),
            naming_after_days: k.span(range("naming_after_days"), "naming_after_days"),
            age: passage("age"),
            age_years: k.span(range("age_years"), "age_years"),
            wedding: passage("wedding"),
            death: passage("death"),
        },
        festivals,
        sacred,
        rites,
        binding: false,
    })
}

/// \[NEW\] A power is called upon when so much of the unexplained lies at its door, and a feast is kept for what is so much on
/// the minds of a people. \[A\]
const CALLED: f64 = 0.1;
const FEASTED: f64 = 0.06;
/// \[NEW\] Feasts of a year that a people without machines finds the food for. \[A\]
const FEASTS: usize = 5;
/// \[NEW\] \[A\] Days that a people with all its hours free would mourn, where death is on its minds as much as anything else; the
/// more it is, the longer, but not over so many times.
const MOURNS_D: f64 = 90.0;
const MOURNS_MOST: f64 = 2.0;
/// \[NEW\] \[A\] The part of the days that lack food which a people fasts of its own will before they come, and the most of them.
const FASTS: f64 = 0.25;
const FASTS_MOST: f64 = 40.0;
/// \[NEW\] \[A\] Days that are counted on the hands, where no moon counts them.
const ON_HANDS: f64 = 10.0;
/// \[NEW\] How many ways of each kind a people keeps.
const WAYS: usize = 3;

/// What the powers a people turns to ask for, the first of them first, each once.
fn asked(lead: &[&Power], of: impl Fn(&Power) -> &Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for x in lead.iter().flat_map(|p| of(p)) {
        if out.len() < WAYS && !out.contains(x) {
            out.push(x.clone());
        }
    }
    out
}

/// \[NEW\] Customs of a people whose tales are known. Whom they call upon, where, when and how, where their dead go and what they
/// feast for is of the tales and of the land; how long they mourn, of the hours that food leaves them; how long they fast, of
/// the days for which it lacks; how they stand before a power, of how they stand before their lord. A priest and a temple
/// they have if they feed them, else an elder. Of the kind of the faith (`customs_of`) is only what is done in the passages
/// of a life.
pub fn customs_told(
    faith: &str,
    lang_seed: u64,
    year_days: f64,
    b: &Believes<'_>,
) -> Option<Customs> {
    let fs = forms()?;
    let kind = b.creed.kind.as_str();
    let mut c = customs_of(faith, kind, lang_seed, None, year_days)?;
    let k = Keyer {
        seed: lang_seed,
        faith,
        kind,
    };
    let mut powers: Vec<(&String, f64)> = b
        .creed
        .powers
        .iter()
        .map(|(p, w)| (p, *w))
        .filter(|(_, w)| *w >= CALLED)
        .collect();
    powers.sort_by(|x, y| y.1.total_cmp(&x.1).then(x.0.cmp(y.0)));
    if !powers.is_empty() {
        c.addressee = powers
            .iter()
            .map(|(a, _)| Named {
                name_seed: k.h(&["name", a.as_str()]),
                key: (*a).clone(),
            })
            .collect();
    }
    if let Some(p) = fs.powers.get(&b.creed.dead) {
        c.burial = p.dead.clone();
        c.mourning_signs = p.signs.clone();
    }
    let lead: Vec<&Power> = (powers.iter())
        .filter_map(|(p, _)| fs.powers.get(p.as_str()))
        .collect();
    let one = |s: &str| vec![s.to_string()];
    let own = lead.first().map_or("sit", |p| p.posture.as_str());
    c.prayer = Prayer {
        posture: match (b.lord, b.far_lord) {
            (_, true) => vec!["prostrate".to_string(), "kneel".to_string()],
            (true, false) => vec!["kneel".to_string(), own.to_string()],
            (false, false) => one(own),
        },
        voice: match lead.first() {
            _ if b.priest => "chant".to_string(),
            Some(p) => p.voice.clone(),
            None => "silent".to_string(),
        },
        place: asked(&lead, |p| &p.place),
        times: asked(&lead, |p| &p.times),
    };
    if b.priest {
        c.prayer.place.insert(0, "temple".to_string());
    }
    let mut what = one("food");
    what.extend(b.beasts.then(|| "beast".to_string()));
    c.offering = OfferingCustom {
        manner: asked(&lead, |p| &p.manner),
        what,
        blood: b.beasts,
    };
    c.divination = asked(&lead, |p| &p.divination);
    c.ablution = b.water && !lead.is_empty();
    let minds_of = |u: &str| b.met.get(u).copied().unwrap_or(0.0) * b.met.len() as f64;
    let mourns = b.leisure * minds_of("death").min(MOURNS_MOST);
    c.mourning_days = (MOURNS_D * mourns).round() as u32;
    // They meet again at the grave when the time is round that they can count.
    let round = b.month_d.filter(|_| minds_of("months") > 0.0);
    c.memorial_after_days = round.unwrap_or(ON_HANDS).round() as u32;
    c.fast_days = (b.lean_d * FASTS).min(FASTS_MOST).round() as u32;
    let sun_leads = powers.first().is_some_and(|(p, _)| *p == "sun");
    c.fast_rule = if lead.is_empty() {
        "little_food"
    } else if b.beasts {
        // The beasts carry when the barns are empty: who eats them now has none next year.
        "no_meat"
    } else if sun_leads {
        "no_food_daylight"
    } else {
        "no_food_day"
    }
    .to_string();
    let mut sacred = asked(&lead, |p| &p.sacred);
    sacred.extend(b.priest.then(|| "temple".to_string()));
    c.sacred = (sacred.into_iter())
        .map(|s| Sacred {
            key: format!("{faith}:{s}"),
            name_seed: k.h(&["name", &s]),
            kind: s,
        })
        .collect();
    let minds = |f: &FestDef| {
        f.of.iter()
            .filter_map(|u| b.met.get(u))
            .fold(0.0, |a: f64, x| a.max(*x))
    };
    let mut kept: Vec<(f64, &String, &FestDef)> = fs
        .festivals
        .iter()
        .map(|(n, f)| (minds(f), n, f))
        .filter(|(w, _, _)| *w >= FEASTED)
        .collect();
    kept.sort_by(|x, y| {
        y.0.total_cmp(&x.0).then_with(|| {
            k.h(&["festival", x.1.as_str()])
                .cmp(&k.h(&["festival", y.1.as_str()]))
        })
    });
    c.festivals = kept
        .into_iter()
        .take(FEASTS)
        .map(|(_, n, f)| festival(&k, n, f, year_days))
        .collect();
    c.rites.truncate(RITES.len());
    c.rites.extend(c.festivals.iter().map(|f| Named {
        key: f.key.clone(),
        name_seed: f.name_seed,
    }));
    c.officiant = if b.priest { "priest" } else { "elder" }.to_string();
    c.binding = true;
    Some(c)
}

/// The festival running today: ((year_frac − at) mod 1)·year_days < days.
pub fn festival_on(c: &Customs, year_frac: f64, year_days: f64) -> Option<&Festival> {
    c.festivals
        .iter()
        .find(|f| (year_frac - f.at).rem_euclid(1.0) * year_days < f64::from(f.days))
}

/// A festival within the next 3 days: 0 < ((at − year_frac) mod 1)·year_days ≤ 3.
pub fn festival_soon(c: &Customs, year_frac: f64, year_days: f64) -> Option<&Festival> {
    c.festivals.iter().find(|f| {
        let d = (f.at - year_frac).rem_euclid(1.0) * year_days;
        d > 0.0 && d <= SOON_DAYS
    })
}

/// A memorial is due: |days_since − after| < 1.
pub fn memorial_due(c: &Customs, days_since: f64) -> bool {
    (days_since - f64::from(c.memorial_after_days)).abs() < 1.0
}

/// Omen read from a hash: unclear on failure, good/bad by parity on success (never truth).
pub fn omen_of(h: u64, degree: i8) -> &'static str {
    if degree < 1 {
        "unclear"
    } else if h.is_multiple_of(2) {
        "good"
    } else {
        "bad"
    }
}

pub(super) fn onef() -> f64 {
    1.0
}

pub(super) fn step_min() -> f64 {
    1.0
}

pub(super) fn day_min() -> f64 {
    1440.0
}
