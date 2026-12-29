//! The immutable catalogue (s11 2.3, 3.2, 3.8, 4): primitives, classes, transformation rules,
//! affordance props, offers and the MET table. Loaded once; families add rows through 'FamilyData'.

use crate::error::CatalogError;
use crate::prim::{parse_primitives, tsv_rows, MetKey, Need, Prim, PrimDef};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use we_contracts::acts::SpeciesCaps;
use we_contracts::effect::OffenceKind;
use we_contracts::keys::{ClassId, PropKey, SpecKey, StateKey};
use we_contracts::scales::{ItemKind, ItemState, PlaceKind, PlaceMedium, Role};

/// Key of an action family ("core" for the built-in classes).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FamilyId(String);

impl FamilyId {
    pub const CORE: &'static str = "core";
    /// Lower-case slug ('[a-z][a-z0-9_]*').
    pub fn new(s: impl Into<String>) -> Result<FamilyId, CatalogError> {
        let s = s.into();
        if we_contracts::keys::is_slug(&s) {
            Ok(FamilyId(s))
        } else {
            Err(CatalogError::bad("family", format!("bad family id '{s}'")))
        }
    }
    pub fn core() -> FamilyId {
        FamilyId(Self::CORE.to_string())
    }
    pub fn is_core(&self) -> bool {
        self.0 == Self::CORE
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl core::fmt::Display for FamilyId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.0)
    }
}

/// How a step takes its roles from the frame.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepBind {
    /// "prim()" or bare "prim": every frame role the primitive understands.
    AllKnown,
    /// "prim(a, b=c)": step role a from frame role a, step role b from frame role c. Missing frame roles
    /// are skipped.
    Explicit(Vec<(Role, Role)>),
}

/// One sub-event of a class plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StepTemplate {
    pub prim: Prim,
    pub bind: StepBind,
}

/// A composite action. Every primitive is implicitly a class with plan "prim()" and work 1.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ClassDef {
    pub id: ClassId,
    pub family: FamilyId,
    /// VerbNet 3.4 class id (documentation only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vn_ref: Option<String>,
    pub plan: Vec<StepTemplate>,
    /// Work multiplier applied to every step (>= 0).
    pub work: f64,
    /// \[NEW\] s11 8.6: always runs as a process in a scene, however short.
    #[serde(default)]
    pub durative: bool,
    /// \[NEW\] s11 8.9: ATUS activity codes (time-use statistics from simulated logs).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub atus: Vec<u32>,
    /// \[NEW\] Class-level preconditions judged after the steps against the frame roles (fixes PY-BUG-3:
    /// sharpen needs a sharpener as instrument).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<Need>,
    /// \[NEW\] PY-BUG-6: a family flags a contact class as an offence whatever the manner (assault,
    /// intimate contact).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contact_offence: Option<OffenceKind>,
    /// \[NEW\] Its going ('move_self') is no feat: who can walk arrives, without a roll (owner, 26 Dec 2026). What
    /// stops him is refused with its reason (down, tired, cannot walk). Climbing and crawling are still rolled.
    #[serde(default)]
    pub plain: bool,
}

/// Parse a plan template: steps split on '>', each "prim", "prim()" or "prim(a, b=c)".
pub fn parse_plan(plan: &str) -> Result<Vec<StepTemplate>, CatalogError> {
    let ctx = "plan";
    let mut out = Vec::new();
    for raw in plan.split('>') {
        let s: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
        let (name, args) = match s.split_once('(') {
            Some((n, rest)) => {
                let inner = rest
                    .strip_suffix(')')
                    .ok_or_else(|| CatalogError::bad(ctx, format!("unclosed step '{s}'")))?;
                (n, Some(inner))
            }
            None => (s.as_str(), None),
        };
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') {
            return Err(CatalogError::bad(ctx, format!("bad step '{s}'")));
        }
        let prim = Prim::from_key(name)
            .ok_or_else(|| CatalogError::bad(ctx, format!("unknown primitive '{name}'")))?;
        let bind = match args {
            None | Some("") => StepBind::AllKnown,
            Some(list) => {
                let mut v = Vec::new();
                for spec in list.split(',') {
                    let (mine, theirs) = spec.split_once('=').unwrap_or((spec, spec));
                    let m = Role::from_key(mine).ok_or_else(|| {
                        CatalogError::bad(ctx, format!("unknown role '{mine}' in '{s}'"))
                    })?;
                    let t = Role::from_key(theirs).ok_or_else(|| {
                        CatalogError::bad(ctx, format!("unknown role '{theirs}' in '{s}'"))
                    })?;
                    v.push((m, t));
                }
                StepBind::Explicit(v)
            }
        };
        out.push(StepTemplate { prim, bind });
    }
    if out.is_empty() {
        return Err(CatalogError::bad(ctx, "empty plan"));
    }
    Ok(out)
}

impl ClassDef {
    /// A class from its plan template.
    pub fn new(
        id: &str,
        family: &FamilyId,
        plan: &str,
        work: f64,
    ) -> Result<ClassDef, CatalogError> {
        let cid = ClassId::new(id)
            .map_err(|_| CatalogError::bad("classes", format!("bad class id '{id}'")))?;
        if !(work.is_finite() && work >= 0.0) {
            return Err(CatalogError::bad(
                "classes",
                format!("{id}: work must be >= 0"),
            ));
        }
        Ok(ClassDef {
            id: cid,
            family: family.clone(),
            vn_ref: None,
            plan: parse_plan(plan)?,
            work,
            durative: false,
            atus: Vec::new(),
            needs: Vec::new(),
            contact_offence: None,
            plain: false,
        })
    }
    #[must_use]
    pub fn durative(mut self) -> ClassDef {
        self.durative = true;
        self
    }
    #[must_use]
    pub fn with_need(mut self, need: Need) -> ClassDef {
        self.needs.push(need);
        self
    }
    #[must_use]
    pub fn with_contact_offence(mut self, kind: OffenceKind) -> ClassDef {
        self.contact_offence = Some(kind);
        self
    }
}

/// Parse a classes table: class, plan, work, vn, flags.
pub fn parse_classes(tsv: &str, family: &FamilyId) -> Result<Vec<ClassDef>, CatalogError> {
    let ctx = "classes";
    let mut out = Vec::new();
    for (line, c) in tsv_rows(tsv, "class") {
        if c.len() < 2 {
            return Err(CatalogError::bad(
                ctx,
                format!("line {line}: class and plan expected"),
            ));
        }
        let work = match c.get(2).copied().unwrap_or("") {
            "" => 1.0,
            w => w
                .parse::<f64>()
                .map_err(|_| CatalogError::bad(ctx, format!("line {line}: bad work")))?,
        };
        let mut def = ClassDef::new(c[0], family, c[1], work)?;
        def.vn_ref = c.get(3).filter(|s| !s.is_empty()).map(|s| (*s).to_string());
        for flag in c.get(4).copied().unwrap_or("").split_whitespace() {
            if flag == "durative" {
                def.durative = true;
            } else if flag == "plain" {
                def.plain = true;
            } else if let Some(n) = flag.strip_prefix("need:") {
                def.needs.push(Need::parse(n)?);
            } else if let Some(a) = flag.strip_prefix("atus:") {
                let code: u32 = a
                    .parse()
                    .map_err(|_| CatalogError::bad(ctx, format!("line {line}: bad atus code")))?;
                if a.len() != 6 || !crate::timeuse::valid_code(code) {
                    return Err(CatalogError::bad(
                        ctx,
                        format!("line {line}: '{a}' is not a six-digit ATUS code"),
                    ));
                }
                def.atus.push(code);
            } else {
                return Err(CatalogError::bad(
                    ctx,
                    format!("line {line}: unknown flag '{flag}'"),
                ));
            }
        }
        out.push(def);
    }
    Ok(out)
}

/// One transformation rule row (BEHAVIOR-1K style): the first matching row wins.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuleRow {
    pub prim: Prim,
    /// Prop the entity must have; None = any.
    pub need: Option<PropKey>,
    /// State the entity must be in; None = any.
    pub from: Option<StateKey>,
    pub to: Option<StateKey>,
    pub made: Option<SpecKey>,
    /// \[NEW\] Prop the instrument of the step must have (a knife is sharpened only with a sharpener,
    /// not by washing it).
    pub tool: Option<PropKey>,
}

/// Result of a transformation rule.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transform {
    pub to: Option<StateKey>,
    pub made: Option<SpecKey>,
}

/// Parse a rules table: prim, need, from, to, made, tool.
pub fn parse_rules(tsv: &str) -> Result<Vec<RuleRow>, CatalogError> {
    let ctx = "rules";
    let mut out = Vec::new();
    for (line, c) in tsv_rows(tsv, "prim") {
        let cell = |i: usize| c.get(i).copied().unwrap_or("");
        let bad = |what: &str| CatalogError::bad(ctx, format!("line {line}: bad {what}"));
        let prim = Prim::from_key(cell(0)).ok_or_else(|| bad("primitive"))?;
        let opt_star = |s: &str| {
            if s == "*" || s.is_empty() {
                None
            } else {
                Some(s.to_string())
            }
        };
        let need = opt_star(cell(1))
            .map(PropKey::new)
            .transpose()
            .map_err(|_| bad("need"))?;
        let from = opt_star(cell(2))
            .map(StateKey::new)
            .transpose()
            .map_err(|_| bad("from"))?;
        let to = opt_star(cell(3))
            .map(StateKey::new)
            .transpose()
            .map_err(|_| bad("to"))?;
        let made = opt_star(cell(4))
            .map(SpecKey::new)
            .transpose()
            .map_err(|_| bad("made"))?;
        let tool = opt_star(cell(5))
            .map(PropKey::new)
            .transpose()
            .map_err(|_| bad("tool"))?;
        if to.is_none() && made.is_none() {
            return Err(bad("row (neither to nor made)"));
        }
        out.push(RuleRow {
            prim,
            need,
            from,
            to,
            made,
            tool,
        });
    }
    Ok(out)
}

/// One affordance row: a key ("kind:food", "state:lit", "place:yard", "word:knife"...), its props and
/// the classes it offers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PropRow {
    pub key: String,
    pub props: Vec<PropKey>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub offers: Vec<ClassId>,
}

/// Parse a props table: key, props, offers.
pub fn parse_props(tsv: &str) -> Result<Vec<PropRow>, CatalogError> {
    let ctx = "props";
    let mut out = Vec::new();
    for (line, c) in tsv_rows(tsv, "key") {
        let bad = |what: &str| CatalogError::bad(ctx, format!("line {line}: bad {what}"));
        let key = c[0].to_string();
        if !key.contains(':') {
            return Err(bad("key"));
        }
        let props = c
            .get(1)
            .copied()
            .unwrap_or("")
            .split(',')
            .filter(|s| !s.is_empty())
            .map(|s| PropKey::new(s.trim()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| bad("props"))?;
        let offers = c
            .get(2)
            .copied()
            .unwrap_or("")
            .split(',')
            .filter(|s| !s.is_empty())
            .map(|s| ClassId::new(s.trim()))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| bad("offers"))?;
        out.push(PropRow { key, props, offers });
    }
    Ok(out)
}

/// The core tables as text plus the MET values.
#[derive(Clone, Debug, PartialEq)]
pub struct CoreData {
    pub primitives_tsv: String,
    pub classes_tsv: String,
    pub rules_tsv: String,
    pub props_tsv: String,
    pub met: BTreeMap<MetKey, f64>,
}

/// MET values per key (s11 3.6; Compendium of Physical Activities: Ainsworth et al. 2011, MSSE
/// 43:1575; checked against Herrmann et al. 2024, J Sport Health Sci 13(1):6-12).
pub const MET_VALUES: &[(MetKey, f64)] = &[
    // walking, level: Compendium 17150-17231.
    (MetKey::Walk, 3.5),
    // standing, light: 07040.
    (MetKey::Stand, 1.3),
    // manual work standing. [unverified]
    (MetKey::Hands, 2.3),
    // sedentary work. [unverified]
    (MetKey::Sit, 1.5),
    // carrying 7 kg, level: 17020.
    (MetKey::Carry, 5.0),
    // loading and lifting: 11610. [unverified]
    (MetKey::Lift, 6.5),
    // martial arts, moderate: 15430.
    (MetKey::Fight, 10.3),
    // cooking. [unverified]
    (MetKey::Cook, 2.0),
    // sleeping: 07030. [unverified]
    (MetKey::Sleep, 1.0),
    // quiet rest: 07010. [unverified]
    (MetKey::Rest, 1.0),
    // light lifting, nearest row. [unverified]
    (MetKey::Dig, 5.0),
    // manual work, nearest row. [unverified]
    (MetKey::Garden, 2.3),
];

impl CoreData {
    /// The tables embedded in the crate.
    pub fn embedded() -> CoreData {
        CoreData {
            primitives_tsv: include_str!("../data/primitives.tsv").to_string(),
            classes_tsv: include_str!("../data/classes.tsv").to_string(),
            rules_tsv: include_str!("../data/rules.tsv").to_string(),
            props_tsv: include_str!("../data/props.tsv").to_string(),
            met: MET_VALUES.iter().copied().collect(),
        }
    }
}

/// Rows a family adds to the catalogue.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct FamilyData {
    pub id: Option<FamilyId>,
    pub classes: Vec<ClassDef>,
    pub props: Vec<PropRow>,
    pub rules: Vec<RuleRow>,
}

/// Primitives a handless animal may do with its mouth (s11 3.4).
pub const MOUTH_OK: &[Prim] = &[
    Prim::Grasp,
    Prim::Release,
    Prim::Carry,
    Prim::Ingest,
    Prim::Groom,
    Prim::BodyContact,
    Prim::Strike,
    Prim::ExertForce,
];
/// Primitives open to any animal body (s11 3.4).
pub const ANIMAL_OK: &[Prim] = &[
    Prim::MoveSelf,
    Prim::Posture,
    Prim::Rest,
    Prim::Sleep,
    Prim::Expel,
    Prim::BreatheHold,
    Prim::Perceive,
    Prim::Search,
    Prim::EmitSound,
    Prim::Express,
    Prim::Gesture,
    Prim::Wait,
    Prim::KeepDoing,
    Prim::Stop,
    Prim::Recall,
];
/// Human abilities.
pub fn human_caps() -> SpeciesCaps {
    SpeciesCaps {
        hands: 2,
        grip: 1.0,
        fine: true,
        speech: true,
        swim: true,
        dig: true,
        mouth: true,
        fire: true,
        voice: true,
    }
}

/// Abilities of a beast without a species card (Python fallback).
pub fn beast_caps() -> SpeciesCaps {
    SpeciesCaps {
        hands: 0,
        grip: 0.0,
        fine: false,
        speech: false,
        swim: false,
        dig: false,
        mouth: true,
        fire: false,
        voice: false,
    }
}

/// The immutable catalogue.
#[derive(Clone, Debug, PartialEq)]
pub struct ActsCatalog {
    prims: Vec<PrimDef>,
    classes: BTreeMap<ClassId, ClassDef>,
    class_ids: BTreeSet<ClassId>,
    rules: Vec<RuleRow>,
    props: BTreeMap<String, Vec<PropKey>>,
    offers: BTreeMap<String, Vec<ClassId>>,
    met: BTreeMap<MetKey, f64>,
    families: BTreeSet<FamilyId>,
    /// \[NEW\] Every prop some 'Need::Tool' of a primitive or class asks for: what a broken thing loses
    /// (DECISIONS 40).
    tool_props: BTreeSet<PropKey>,
}

fn push_unique<T: PartialEq + Clone>(into: &mut Vec<T>, xs: &[T]) {
    for x in xs {
        if !into.contains(x) {
            into.push(x.clone());
        }
    }
}

impl ActsCatalog {
    /// Load and validate (s11 3.1, 3.2): 65 primitives, unique classes across families, plans made of
    /// known primitives, class needs over roles, rules and offers that refer to known rows.
    pub fn load(core: &CoreData, families: &[FamilyData]) -> Result<ActsCatalog, CatalogError> {
        let prims = parse_primitives(&core.primitives_tsv)?;
        let core_id = FamilyId::core();
        let mut classes: BTreeMap<ClassId, ClassDef> = BTreeMap::new();
        let mut add = |def: ClassDef| -> Result<(), CatalogError> {
            if !(def.work.is_finite() && def.work >= 0.0) {
                return Err(CatalogError::bad(
                    "classes",
                    format!("{}: work must be >= 0", def.id),
                ));
            }
            if def.plan.is_empty() {
                return Err(CatalogError::bad(
                    "classes",
                    format!("{}: empty plan", def.id),
                ));
            }
            if classes.contains_key(&def.id) {
                return Err(CatalogError::DuplicateClass(def.id.to_string()));
            }
            classes.insert(def.id.clone(), def);
            Ok(())
        };
        for p in Prim::ALL {
            let mut def = ClassDef::new(p.key(), &core_id, p.key(), 1.0)?;
            def.plain = p.key() == Prim::MoveSelf.key();
            def.atus = crate::timeuse::prim_atus(*p).to_vec();
            add(def)?;
        }
        for def in parse_classes(&core.classes_tsv, &core_id)? {
            add(def)?;
        }
        let mut fam_ids = BTreeSet::new();
        fam_ids.insert(core_id.clone());
        // Family rules come first so that a family can refine a core rule (first match wins). [NEW]
        let mut rules = Vec::new();
        let mut prop_rows = parse_props(&core.props_tsv)?;
        for f in families {
            let fid =
                f.id.clone()
                    .ok_or_else(|| CatalogError::bad("family", "a family without an id"))?;
            if !fam_ids.insert(fid.clone()) {
                return Err(CatalogError::DuplicateFamily(fid.to_string()));
            }
            for def in &f.classes {
                let mut d = def.clone();
                d.family = fid.clone();
                add(d)?;
            }
            rules.extend(f.rules.iter().cloned());
            prop_rows.extend(f.props.iter().cloned());
        }
        rules.extend(parse_rules(&core.rules_tsv)?);
        let mut props: BTreeMap<String, Vec<PropKey>> = BTreeMap::new();
        let mut offers: BTreeMap<String, Vec<ClassId>> = BTreeMap::new();
        for row in &prop_rows {
            push_unique(props.entry(row.key.clone()).or_default(), &row.props);
            if !row.offers.is_empty() {
                push_unique(offers.entry(row.key.clone()).or_default(), &row.offers);
            }
        }
        for (key, cls) in &offers {
            for c in cls {
                if !classes.contains_key(c) {
                    return Err(CatalogError::bad(
                        "props",
                        format!("{key}: offer of unknown class '{c}'"),
                    ));
                }
            }
        }
        for m in MetKey::ALL {
            match core.met.get(m) {
                Some(v) if v.is_finite() && *v > 0.0 => {}
                _ => {
                    return Err(CatalogError::bad(
                        "met",
                        format!("no MET value for '{}'", m.key()),
                    ))
                }
            }
        }
        let class_ids = classes.keys().cloned().collect();
        let needs = prims
            .iter()
            .flat_map(|p| p.needs.iter())
            .chain(classes.values().flat_map(|c| c.needs.iter()));
        let tool_props = needs
            .filter_map(|n| {
                if let Need::Tool(_, alts) = n {
                    Some(alts)
                } else {
                    None
                }
            })
            .flatten()
            .cloned()
            .collect();
        Ok(ActsCatalog {
            prims,
            classes,
            class_ids,
            rules,
            props,
            offers,
            met: core.met.clone(),
            families: fam_ids,
            tool_props,
        })
    }

    /// The embedded core catalogue without families.
    pub fn standard() -> ActsCatalog {
        match ActsCatalog::load(&CoreData::embedded(), &[]) {
            Ok(c) => c,
            // The embedded tables are checked by the tests of this crate.
            Err(e) => panic!("embedded acts tables are invalid: {e}"),
        }
    }

    pub fn prim(&self, p: Prim) -> &PrimDef {
        &self.prims[p.index()]
    }
    pub fn prims(&self) -> &[PrimDef] {
        &self.prims
    }
    pub fn class(&self, c: &ClassId) -> Option<&ClassDef> {
        self.classes.get(c)
    }
    /// The closed menu for controllers, sorted by id.
    pub fn classes(&self) -> impl Iterator<Item = &ClassDef> {
        self.classes.values()
    }
    pub fn class_ids(&self) -> &BTreeSet<ClassId> {
        &self.class_ids
    }
    pub fn families(&self) -> &BTreeSet<FamilyId> {
        &self.families
    }
    pub fn rules(&self) -> &[RuleRow] {
        &self.rules
    }
    /// MET of a key.
    pub fn met_of(&self, k: MetKey) -> Option<f64> {
        self.met.get(&k).copied()
    }

    /// Primitives a species can do at all (species gate over the whole table).
    pub fn available_prims(&self, abil: &SpeciesCaps) -> Vec<Prim> {
        Prim::ALL
            .iter()
            .copied()
            .filter(|p| self.species_allowed(*p, abil))
            .collect()
    }

    /// Species gate (s11 3.4).
    pub fn species_allowed(&self, prim: Prim, abil: &SpeciesCaps) -> bool {
        if prim == Prim::Ignite && !abil.fire {
            return false;
        }
        let def = self.prim(prim);
        let hands = abil.has_hands();
        if def.has_need(|n| matches!(n, Need::Speech)) && !abil.speech {
            return false;
        }
        if def.has_need(|n| matches!(n, Need::Hands(_) | Need::Grip)) && !hands {
            return MOUTH_OK.contains(&prim) && abil.mouth;
        }
        if def.has_need(|n| matches!(n, Need::Fine)) && !(hands && abil.fine) {
            return false;
        }
        if prim == Prim::Dig && !hands {
            return abil.dig;
        }
        if !hands && !abil.speech {
            return ANIMAL_OK.contains(&prim)
                || (MOUTH_OK.contains(&prim) && abil.mouth)
                || (prim == Prim::Dig && abil.dig);
        }
        true
    }

    /// Props of a table key (empty when the key has no row).
    pub fn props_of(&self, key: &str) -> &[PropKey] {
        self.props.get(key).map_or(&[], Vec::as_slice)
    }
    /// Classes offered by a table key.
    pub fn offers_of(&self, key: &str) -> &[ClassId] {
        self.offers.get(key).map_or(&[], Vec::as_slice)
    }

    /// Props of a thing: union over kind, labels (and the last word of a multiword label), state (unless
    /// whole) and extras, first-seen order.
    /// \[NEW\] DECISIONS 40: a broken thing is no working tool, so its kind and labels no longer give the
    /// props a tool need of this catalogue asks for (a broken knife is not sharp). Its other props, those
    /// of the state row and the extras stay.
    pub fn thing_props(
        &self,
        kind: Option<ItemKind>,
        words: &[String],
        state: Option<&StateKey>,
        extra: &[PropKey],
    ) -> Vec<PropKey> {
        let mut out = Vec::new();
        let k = kind.unwrap_or(ItemKind::Misc);
        push_unique(&mut out, self.props_of(&format!("kind:{}", k.key())));
        for w in words {
            push_unique(&mut out, self.props_of(&format!("word:{w}")));
            if let Some(last) = w.rsplit([' ', '_']).next() {
                if last != w {
                    push_unique(&mut out, self.props_of(&format!("word:{last}")));
                }
            }
        }
        if let Some(s) = state {
            if s.as_str() == ItemState::Broken.key() {
                out.retain(|p| !self.tool_props.contains(p));
            }
            if s.as_str() != "whole" {
                push_unique(&mut out, self.props_of(&format!("state:{s}")));
            }
        }
        push_unique(&mut out, extra);
        out
    }

    /// Props of a living entity ("person:*" or "beast:*", plus "species:tame" for tame beasts).
    pub fn living_props(&self, person: bool, tame: bool) -> Vec<PropKey> {
        let mut out = Vec::new();
        push_unique(
            &mut out,
            self.props_of(if person { "person:*" } else { "beast:*" }),
        );
        if tame {
            push_unique(&mut out, self.props_of("species:tame"));
        }
        out
    }

    /// Props of a place: union over kind, medium, tags and environment flags.
    pub fn place_props(
        &self,
        kind: Option<PlaceKind>,
        medium: Option<PlaceMedium>,
        tags: &[&str],
        env: &[&str],
    ) -> Vec<PropKey> {
        let mut out = Vec::new();
        if let Some(k) = kind {
            push_unique(&mut out, self.props_of(&format!("place:{}", k.key())));
        }
        if let Some(m) = medium {
            push_unique(&mut out, self.props_of(&format!("medium:{}", m.key())));
        }
        for t in tags {
            push_unique(&mut out, self.props_of(&format!("tag:{t}")));
        }
        for e in env {
            push_unique(&mut out, self.props_of(&format!("env:{e}")));
        }
        out
    }

    /// The first rule row of a primitive that matches the entity props, its state and the instrument
    /// props.
    pub fn rule_for(
        &self,
        prim: Prim,
        props: &[PropKey],
        state: Option<&StateKey>,
        tool_props: &[PropKey],
    ) -> Option<Transform> {
        self.rules
            .iter()
            .find(|r| {
                r.prim == prim
                    && r.need.as_ref().is_none_or(|n| props.contains(n))
                    && r.from.as_ref().is_none_or(|f| Some(f) == state)
                    && r.tool.as_ref().is_none_or(|t| tool_props.contains(t))
            })
            .map(|r| Transform {
                to: r.to.clone(),
                made: r.made.clone(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::judge::judge;
    use crate::plan::{decompose, entity, human_facts};
    use we_contracts::actions::EntityId;
    use we_contracts::acts::{ActFrame, RoleFill};
    use we_contracts::keys::ItemId;
    use we_contracts::scales::{EntityKind, FrameSource, RefuseReason};

    fn pk(s: &str) -> PropKey {
        PropKey::new(s).unwrap()
    }

    /// Props of a thing of this kind and word in this state of its record.
    fn props(cat: &ActsCatalog, kind: ItemKind, word: &str, state: ItemState) -> Vec<PropKey> {
        cat.thing_props(
            Some(kind),
            &[word.to_string()],
            Some(&StateKey::new(state.key()).unwrap()),
            &[],
        )
    }

    #[test]
    fn a_broken_thing_loses_its_tool_props() {
        let cat = ActsCatalog::standard();
        let whole = props(&cat, ItemKind::Tool, "knife", ItemState::Whole);
        assert!(
            whole.contains(&pk("sharp")) && whole.contains(&pk("grabbable")),
            "{whole:?}"
        );
        let broken = props(&cat, ItemKind::Tool, "knife", ItemState::Broken);
        assert!(!broken.contains(&pk("sharp")), "{broken:?}");
        for p in ["grabbable", "hard", "broken", "breakable"] {
            assert!(broken.contains(&pk(p)), "{p}: {broken:?}");
        }
        // Another state takes nothing away.
        assert!(props(&cat, ItemKind::Tool, "knife", ItemState::Wet).contains(&pk("sharp")));

        assert!(
            props(&cat, ItemKind::Container, "jug", ItemState::Whole).contains(&pk("container"))
        );
        let jug = props(&cat, ItemKind::Container, "jug", ItemState::Broken);
        assert!(
            !jug.contains(&pk("container")) && jug.contains(&pk("grabbable")),
            "{jug:?}"
        );
        assert!(!props(&cat, ItemKind::Tool, "pen", ItemState::Broken).contains(&pk("writing")));
        assert!(
            !props(&cat, ItemKind::Tool, "whetstone", ItemState::Broken).contains(&pk("sharpener"))
        );
    }

    /// Broken food can still be eaten, cut and cooked.
    #[test]
    fn broken_food_stays_edible() {
        let bread = props(
            &ActsCatalog::standard(),
            ItemKind::Food,
            "bread",
            ItemState::Broken,
        );
        for p in ["grabbable", "edible", "cuttable", "cookable", "broken"] {
            assert!(bread.contains(&pk(p)), "{p}: {bread:?}");
        }
    }

    /// What the caller knows about this very thing is not taken away.
    #[test]
    fn a_broken_thing_keeps_its_extra_props() {
        let cat = ActsCatalog::standard();
        let shard = cat.thing_props(
            Some(ItemKind::Tool),
            &["knife".to_string()],
            Some(&StateKey::new("broken").unwrap()),
            &[pk("sharp")],
        );
        assert!(shard.contains(&pk("sharp")), "{shard:?}");
    }

    /// The tool props are those the loaded needs ask for, a family's class included: no fixed list.
    #[test]
    fn the_tool_props_come_from_the_loaded_needs() {
        let core = ActsCatalog::standard();
        assert_eq!(
            core.tool_props,
            ["sharp", "container", "writing", "sharpener"]
                .into_iter()
                .map(pk)
                .collect::<BTreeSet<_>>()
        );
        assert!(props(&core, ItemKind::Tool, "hammer", ItemState::Broken).contains(&pk("hammer")));

        let fam = FamilyId::new("craft").unwrap();
        let nail = ClassDef::new("drive_nail", &fam, "attach(patient,destination)", 1.0)
            .unwrap()
            .with_need(Need::parse("tool:instrument:hammer").unwrap());
        let cat = ActsCatalog::load(
            &CoreData::embedded(),
            &[FamilyData {
                id: Some(fam),
                classes: vec![nail],
                ..FamilyData::default()
            }],
        )
        .unwrap();
        assert!(props(&cat, ItemKind::Tool, "hammer", ItemState::Whole).contains(&pk("hammer")));
        let broken = props(&cat, ItemKind::Tool, "hammer", ItemState::Broken);
        assert!(
            !broken.contains(&pk("hammer")) && broken.contains(&pk("grabbable")),
            "{broken:?}"
        );
    }

    #[test]
    fn a_broken_knife_does_not_cut() {
        let cat = ActsCatalog::standard();
        let (bread, knife) = (EntityId::Item(ItemId(1)), EntityId::Item(ItemId(2)));
        let ruling = |state: ItemState| {
            let mut b = entity(EntityKind::Thing, &[]);
            b.props = props(&cat, ItemKind::Food, "bread", ItemState::Whole);
            let mut k = entity(EntityKind::Thing, &[]);
            k.held = true;
            k.props = props(&cat, ItemKind::Tool, "knife", state);
            let facts = human_facts()
                .with_entity(bread.clone(), b)
                .with_entity(knife.clone(), k);
            let roles = [(Role::Patient, &bread), (Role::Instrument, &knife)]
                .into_iter()
                .map(|(r, e)| (r, RoleFill::Entity(e.clone())))
                .collect();
            let frame = ActFrame {
                cls: ClassId::new("cut").unwrap(),
                lemma: None,
                roles,
                unbound: Vec::new(),
                source: FrameSource::Free,
            };
            judge(&cat, &decompose(&cat, &frame).unwrap(), &facts)
        };
        // A mended knife is whole again (we-sim effects), so this is its case too.
        let whole = ruling(ItemState::Whole);
        assert!(whole.ok, "{whole:?}");
        let broken = ruling(ItemState::Broken);
        assert_eq!(
            (broken.ok, broken.reason, broken.role),
            (
                false,
                Some(RefuseReason::ThingNoTool),
                Some(Role::Instrument)
            )
        );
    }
}
