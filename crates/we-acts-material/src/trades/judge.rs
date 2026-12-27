use super::*;

impl TradesPack {
    /// Load the pack from a we-core DataPack (each file hash-checked against its index.json).
    pub fn from_pack(pack: &we_core::data::DataPack) -> Result<TradesPack, String> {
        let read = |n: &str| pack.read(n).map_err(|e| e.to_string());
        TradesPack::parse(&read("dwa.tsv")?, &read("iwa.tsv")?)?.with_rules(&read("dwa_rules.tsv")?)
    }

    /// Load the pack from a directory holding PACK_FILES and an index.json of their hashes
    /// (this crate ships one under data/onet).
    pub fn from_dir(dir: &std::path::Path) -> Result<TradesPack, String> {
        let pack = we_core::data::DataPack::open(dir).map_err(|e| e.to_string())?;
        TradesPack::from_pack(&pack)
    }

    /// The full O*NET tables compiled into the binary (feature "onet-embedded", off by default;
    /// s12 8 prefers the data pack). Always built for this crate's own tests, so the default test
    /// run checks it against the data files.
    #[cfg(any(test, feature = "onet-embedded"))]
    pub fn embedded() -> Result<TradesPack, String> {
        TradesPack::parse(
            include_str!("../../data/onet/dwa.tsv"),
            include_str!("../../data/onet/iwa.tsv"),
        )?
        .with_rules(include_str!("../../data/onet/dwa_rules.tsv"))
    }

    /// The directory of the O*NET pack shipped in this crate's source tree (data/onet). Only valid
    /// where the source tree is present (tests, tools); a deployed world ships its own data pack.
    pub fn bundled_dir() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data")
            .join("onet")
    }

    /// [NEW] Tag a work title with the rules (s12 3.4 provenance, also usable for DWA rows the
    /// table does not have): the first matching class rule sets the class, else 'iwa_default';
    /// every matching requirement rule adds its requirement. None when nothing gives a class.
    pub fn tag(&self, title: &str, iwa_default: Option<&Target>) -> Option<Tagged> {
        let low = title.to_lowercase();
        let mut cls: Option<(Target, String)> = None;
        let mut req = Req::default();
        for r in &self.rules {
            let Ok(rx) = r.rx() else { continue };
            match r.kind {
                RuleKind::Cls if cls.is_none() && rx.search(&low) => {
                    cls = Target::parse(&r.value).map(|t| (t, r.id.clone()))
                }
                RuleKind::Req if rx.search(&low) => {
                    if let Some((k, v)) = r.value.split_once(':') {
                        let list = match k {
                            "tool" => &mut req.tool,
                            "place" => &mut req.place,
                            _ => &mut req.material,
                        };
                        if !list.iter().any(|x| x == v) {
                            list.push(v.to_string());
                        }
                    }
                }
                _ => {}
            }
        }
        for l in [&mut req.tool, &mut req.place, &mut req.material] {
            l.sort();
        }
        let (target, how) = match cls {
            Some(c) => c,
            None => (iwa_default?.clone(), "iwa".to_string()),
        };
        Some(Tagged { target, req, how })
    }

    /// The rule-provenance check of s12 6.2 over every DWA row: the named class rule matches the
    /// title and gives the row's class, and the requirement columns equal the set of matching
    /// requirement rules. Returns one message per mismatch.
    pub fn provenance(&self) -> Vec<String> {
        let mut bad = Vec::new();
        let by_id: BTreeMap<&str, &DwaRule> =
            self.rules.iter().map(|r| (r.id.as_str(), r)).collect();
        let compiled: Vec<(&DwaRule, crate::rx::Rx)> = self
            .rules
            .iter()
            .filter_map(|r| r.rx().ok().map(|x| (r, x)))
            .collect();
        for row in self.dwa.values() {
            let low = row.title.to_lowercase();
            match row.how.as_deref() {
                Some("iwa") => {}
                Some(h) => match by_id.get(h) {
                    Some(rule) if rule.kind == RuleKind::Cls => {
                        if !rule.rx().is_ok_and(|x| x.search(&low)) {
                            bad.push(format!("{}: rule {h} does not match its title", row.key));
                        }
                        if Target::parse(&rule.value).as_ref() != Some(&row.target) {
                            bad.push(format!(
                                "{}: rule {h} gives {} not {}",
                                row.key,
                                rule.value,
                                row.target.key()
                            ));
                        }
                    }
                    _ => bad.push(format!("{}: how {h} is not a class rule", row.key)),
                },
                None => bad.push(format!("{}: no how", row.key)),
            }
            let mut want: [BTreeSet<&str>; 3] = Default::default();
            for (r, x) in &compiled {
                if r.kind == RuleKind::Req && x.search(&low) {
                    if let Some((k, v)) = r.value.split_once(':') {
                        let i = match k {
                            "tool" => 0,
                            "place" => 1,
                            _ => 2,
                        };
                        want[i].insert(v);
                    }
                }
            }
            for (i, have) in [&row.tool, &row.place, &row.material]
                .into_iter()
                .enumerate()
            {
                let have: BTreeSet<&str> = have.iter().map(String::as_str).collect();
                if have != want[i] {
                    bad.push(format!(
                        "{}: {:?} column {:?} != rules {:?}",
                        row.key,
                        ["tool", "place", "material"][i],
                        have,
                        want[i]
                    ));
                }
            }
        }
        bad
    }

    /// Every own target of the pack exists.
    pub fn validate(&self) -> Vec<String> {
        self.dwa
            .values()
            .chain(self.iwa.values())
            .filter_map(|r| match &r.target {
                Target::Own(c) if !data().classes.contains_key(c) => {
                    Some(format!("{}: unknown class {c}", r.key))
                }
                _ => None,
            })
            .collect()
    }
}

/// target_of(key): tr.* own class; DWA row; ATUS code; IWA row; GWA row; else None.
pub fn target_of(key: &str, pack: Option<&TradesPack>) -> Option<(Target, Req, bool)> {
    let d = data();
    if d.classes.contains_key(key) {
        return Some((Target::Own(key.to_string()), Req::default(), false));
    }
    if let Some(t) = Target::parse(key).filter(|t| matches!(t, Target::Ref { .. })) {
        return Some((t, Req::default(), false));
    }
    let row = pack
        .and_then(|p| p.dwa.get(key))
        .or_else(|| d.atus.get(key))
        .or_else(|| pack.and_then(|p| p.iwa.get(key)))
        .or_else(|| d.gwa.get(key))?;
    Some((
        row.target.clone(),
        Req {
            tool: row.tool.clone(),
            place: row.place.clone(),
            material: row.material.clone(),
        },
        true,
    ))
}

/// frame(key, roles).
pub fn frame(
    key: &str,
    roles: BTreeMap<String, EntityId>,
    pack: Option<&TradesPack>,
) -> Option<TradesFrame> {
    let (target, req, from_table) = target_of(key, pack)?;
    Some(TradesFrame {
        target,
        key: key.to_string(),
        req,
        roles,
        topic: from_table.then(|| key.to_string()),
    })
}

impl PlanStep {
    pub fn share(&self) -> f64 {
        match self {
            PlanStep::Prim { share, .. } | PlanStep::Ref { share, .. } => *share,
            PlanStep::Delegate => 1.0,
        }
    }
}

/// plan(frame, depth): shares sum to 1; Own subs expand recursively (depth <= 3).
pub fn plan(target: &Target, depth: usize) -> Result<Vec<PlanStep>, String> {
    if depth > MAX_DEPTH {
        return Err("plan too deep".into());
    }
    let cls = match target {
        Target::Ref { .. } => {
            return Ok(vec![PlanStep::Ref {
                target: target.clone(),
                share: 1.0,
            }])
        }
        Target::Own(c) => data().classes.get(c).ok_or("unknown class")?,
    };
    if cls.delegates() {
        return Ok(vec![PlanStep::Delegate]);
    }
    let n = cls.plan.len().max(1) as f64;
    let mut out = Vec::new();
    for st in &cls.plan {
        let Some(h) = st.first() else { continue };
        if let Some(sub) = h.strip_prefix('@') {
            match Target::parse(sub).ok_or("bad sub")? {
                t @ Target::Ref { .. } => out.push(PlanStep::Ref {
                    target: t,
                    share: 1.0 / n,
                }),
                t @ Target::Own(_) => {
                    for s in plan(&t, depth + 1)? {
                        out.push(match s {
                            PlanStep::Prim { prim, roles, share } => PlanStep::Prim {
                                prim,
                                roles,
                                share: share / n,
                            },
                            PlanStep::Ref { target, share } => PlanStep::Ref {
                                target,
                                share: share / n,
                            },
                            PlanStep::Delegate => PlanStep::Delegate,
                        });
                    }
                }
            }
        } else {
            out.push(PlanStep::Prim {
                prim: h.clone(),
                roles: st[1..].to_vec(),
                share: 1.0 / n,
            });
        }
    }
    Ok(out)
}

impl TradesFacts {
    pub fn new(actor: ActorId) -> TradesFacts {
        TradesFacts {
            actor,
            caps: None,
            flags: BTreeMap::new(),
            hands_free: None,
            visible: None,
            have: None,
            place: None,
            place_id: None,
            people: None,
            beasts: None,
            domains: None,
            on_shift: false,
            subordinates: Vec::new(),
            owed_by: Vec::new(),
            authority: None,
            permitted: None,
            consent: None,
            claim: None,
            helpers: false,
            conditions: BTreeSet::new(),
            tempo: 1.0,
            amount: 1.0,
            step_min: None,
        }
    }

    pub(in super::super) fn flag(&self, k: &str) -> Option<bool> {
        match (k, self.hands_free) {
            ("hands1", Some(h)) => Some(h >= 1),
            ("hands2", Some(h)) => Some(h >= 2),
            _ => self.flags.get(k).copied(),
        }
    }
}

pub(in super::super) fn record(t: &Target) -> Option<std::borrow::Cow<'static, TradesClass>> {
    match t {
        Target::Own(c) => data().classes.get(c).map(std::borrow::Cow::Borrowed),
        Target::Ref { .. } => Some(std::borrow::Cow::Owned(TradesClass::permissive())),
    }
}

pub(in super::super) fn recipient_of(f: &TradesFrame, c: &TradesClass) -> Option<EntityId> {
    f.roles.get("recipient").cloned().or_else(|| {
        if c.patient == "person" {
            f.roles.get("patient").cloned()
        } else {
            None
        }
    })
}

/// The client of a frame: its recipient, or the patient in a class that serves a person (never the
/// load of a porter). None when the act names none.
pub(crate) fn client_of(f: &TradesFrame) -> Option<EntityId> {
    record(&f.target).and_then(|c| recipient_of(f, &c))
}

/// judge(frame, facts) -> refusal reason (s12 3.4.2).
pub fn judge(f: &TradesFrame, facts: &TradesFacts) -> Option<String> {
    let Some(c) = record(&f.target) else {
        return Some("unknown".into());
    };
    if let Some(caps) = &facts.caps {
        if c.species != "any" && !caps.contains(&c.species) {
            return Some("species".into());
        }
    }
    if facts.flag("alive") == Some(false) {
        return Some("alive".into());
    }
    for k in BODY {
        let needed = c.needs.iter().any(|n| n == k)
            || ((*k == "awake" || *k == "conscious") && matches!(f.target, Target::Own(_)));
        if needed && facts.flag(k) == Some(false) {
            return Some((*k).into());
        }
    }
    let me = EntityId::Actor(facts.actor);
    let patient = f.roles.get("patient");
    let recipient_sem = c.people.as_deref() == Some("recipient");
    if ["thing", "person", "beast"].contains(&c.patient.as_str())
        && patient.is_none()
        && !recipient_sem
    {
        return Some("no_patient".into());
    }
    if let (Some(p), Some(vis)) = (patient, &facts.visible) {
        if *p != me && !vis.contains(p) {
            return Some("patient_unseen".into());
        }
    }
    if recipient_sem {
        let rid = recipient_of(f, &c);
        match rid {
            None => {
                if facts
                    .people
                    .as_ref()
                    .is_some_and(|p| p.iter().all(|x| *x == me))
                {
                    return Some("no_recipient".into());
                }
            }
            Some(r) => {
                if facts.visible.as_ref().is_some_and(|v| !v.contains(&r)) {
                    return Some("recipient_unseen".into());
                }
            }
        }
    }
    let any_missing = |want: &[String], have: Option<&BTreeSet<String>>| {
        have.is_some_and(|h| !want.is_empty() && !want.iter().any(|w| h.contains(w)))
    };
    let first_missing = |want: &[String], have: Option<&BTreeSet<String>>| {
        have.and_then(|h| want.iter().find(|w| !h.contains(*w)).cloned())
    };
    if any_missing(&c.tool, facts.have.as_ref()) {
        return Some(format!("no_tool:{}", c.tool[0]));
    }
    if let Some(p) = first_missing(&f.req.tool, facts.have.as_ref()) {
        return Some(format!("no_tool:{p}"));
    }
    if any_missing(&c.material, facts.have.as_ref()) {
        return Some(format!("no_material:{}", c.material[0]));
    }
    if let Some(p) = first_missing(&f.req.material, facts.have.as_ref()) {
        return Some(format!("no_material:{p}"));
    }
    if any_missing(&c.place, facts.place.as_ref()) {
        return Some(format!("no_place:{}", c.place[0]));
    }
    if let Some(p) = first_missing(&f.req.place, facts.place.as_ref()) {
        return Some(format!("no_place:{p}"));
    }
    if c.needs.iter().any(|n| n == "draft_beast")
        && facts
            .have
            .as_ref()
            .is_some_and(|h| !h.contains("draft_beast"))
        && facts.flag("draft_beast") != Some(true)
    {
        return Some("draft_beast".into());
    }
    for k in MIND {
        if c.needs.iter().any(|n| n == k) && facts.flag(k) == Some(false) {
            return Some((*k).into());
        }
    }
    None
}
