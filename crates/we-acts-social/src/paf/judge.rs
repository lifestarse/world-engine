use super::*;

impl Default for PafFacts {
    fn default() -> Self {
        PafFacts {
            caps: None,
            flags: BTreeMap::new(),
            hands_free: None,
            visible: None,
            kinds: BTreeMap::new(),
            props_of: BTreeMap::new(),
            have: None,
            place: None,
            place_id: None,
            conditions: BTreeSet::new(),
            partners: None,
            audience: None,
            owners: BTreeMap::new(),
            bans: BTreeSet::new(),
            customs: None,
            year_frac: None,
            year_days: 360.0,
            days_since_death: None,
            tempo: 1.0,
            step_min: 1.0,
            day_min: 1440.0,
            dest_km: None,
            omen: None,
            sacred_ids: BTreeSet::new(),
        }
    }
}

impl PafFacts {
    pub(in super::super) fn flag_false(&self, f: &str) -> bool {
        self.flags.get(f) == Some(&false)
    }

    pub(in super::super) fn flag_true(&self, f: &str) -> bool {
        self.flags.get(f) == Some(&true)
    }

    pub(in super::super) fn has_any(&self, props: &[String]) -> Option<bool> {
        self.have
            .as_ref()
            .map(|h| props.iter().any(|p| h.contains(p)))
    }

    pub(in super::super) fn place_any(&self, props: &[String]) -> Option<bool> {
        self.place
            .as_ref()
            .map(|h| props.iter().any(|p| h.contains(p)))
    }

    pub(in super::super) fn festival_today(&self) -> Option<&Festival> {
        let c = self.customs.as_ref()?;
        festival_on(c, self.year_frac?, self.year_days)
    }
}

impl PafFrame {
    pub fn new(cls: &str, actor: ActorId) -> PafFrame {
        PafFrame {
            cls: cls.to_string(),
            actor,
            patient: None,
            instrument: None,
            material: None,
            source: None,
            destination: None,
            recipient: None,
            manner: None,
            topic: None,
        }
    }

    pub(in super::super) fn role(&self, r: PRole, x: &PafFacts) -> Option<Ent> {
        match r {
            PRole::Actor => Some(Ent::Actor(self.actor)),
            PRole::Patient => self.patient.clone(),
            PRole::Instrument => self.instrument.clone(),
            PRole::Material => self.material.clone(),
            PRole::Source => self.source.clone(),
            PRole::Destination => self.destination.clone(),
            PRole::Recipient => self.recipient.map(Ent::Actor),
            PRole::Place => x.place_id.map(Ent::Place),
            PRole::Topic | PRole::Manner => None,
        }
    }

    pub(in super::super) fn patient_is_self(&self) -> bool {
        self.patient.as_ref() == Some(&Ent::Actor(self.actor))
    }
}

pub(in super::super) fn fits(v: &PVariant, f: &PafFrame, x: &PafFacts) -> bool {
    let place_ok = v.place.is_empty() || x.place_any(&v.place).unwrap_or(true);
    let mat_ok =
        v.material.is_empty() || f.material.is_some() || x.has_any(&v.material).unwrap_or(true);
    place_ok && mat_ok
}

/// The variant of an act: the frame's manner if it names one; else the first custom option that fits;
/// else the first fitting variant by name; else the first.
pub fn variant_of(c: &PafClass, f: &PafFrame, x: &PafFacts) -> Option<String> {
    if c.variants.is_empty() {
        return None;
    }
    if let Some(m) = f.manner.as_ref().filter(|m| c.variants.contains_key(*m)) {
        return Some(m.clone());
    }
    let opts: Vec<String> = match (c.variant_from.as_deref(), x.customs.as_ref()) {
        (Some("offering.manner"), Some(cu)) => cu.offering.manner.clone(),
        (Some("burial.mode"), Some(cu)) => cu.burial.clone(),
        _ => Vec::new(),
    };
    for o in &opts {
        if let Some(v) = c.variants.get(o) {
            if fits(v, f, x) {
                return Some(o.clone());
            }
        }
    }
    c.variants
        .iter()
        .find(|(_, v)| fits(v, f, x))
        .or_else(|| c.variants.iter().next())
        .map(|(k, _)| k.clone())
}

pub(in super::super) fn all_postures() -> BTreeSet<String> {
    forms()
        .and_then(|f| f.forms.get("prayer_posture"))
        .map(|m| m.values().flat_map(|v| strs(v)).collect())
        .unwrap_or_default()
}

/// Custom state of an act (None = the custom does not speak to it).
pub fn state_of(
    c: &PafClass,
    f: &PafFrame,
    x: &PafFacts,
    variant: Option<&str>,
) -> Option<CustomState> {
    let key = c.custom?;
    let cu = x.customs.as_ref()?;
    let ks = |b: bool| {
        Some(if b {
            CustomState::Known
        } else {
            CustomState::Strange
        })
    };
    let topic = f.topic.clone().unwrap_or_default();
    match key {
        CustomKey::Prayer => match &f.manner {
            Some(m) if all_postures().contains(m) && !cu.prayer.posture.contains(m) => {
                Some(CustomState::Strange)
            }
            _ => Some(CustomState::Known),
        },
        CustomKey::Offering => {
            if cu.offering.manner.is_empty() {
                return Some(CustomState::Strange);
            }
            if let Some(v) = variant {
                if !cu.offering.manner.iter().any(|m| m == v) {
                    return Some(CustomState::Strange);
                }
            }
            let beast = c.patient == PatientKind::Beast
                || f.patient
                    .as_ref()
                    .is_some_and(|p| x.kinds.get(p) == Some(&EKind::Beast));
            ks(!(beast && !cu.offering.blood))
        }
        CustomKey::Burial => ks(variant.is_some_and(|v| cu.burial.iter().any(|m| m == v))),
        CustomKey::Fast => ks(cu.fast_days > 0),
        CustomKey::Mourning => ks(cu.mourning_days > 0),
        CustomKey::Memorial => {
            let due = x.flag_true("memorial_due")
                || x.days_since_death.is_some_and(|d| memorial_due(cu, d));
            due.then_some(CustomState::Known)
        }
        CustomKey::Festival => x.festival_today().map(|_| CustomState::Known),
        CustomKey::Divination => ks(!cu.divination.is_empty()),
        CustomKey::Ablution => ks(cu.ablution),
        CustomKey::PassageBirth => ks(!cu.passages.birth.is_empty()),
        CustomKey::PassageAge => ks(!cu.passages.age.is_empty()),
        CustomKey::PassageWedding => ks(!cu.passages.wedding.is_empty()),
        CustomKey::Sacred => {
            if sacred_named(cu, &topic)
                || f.destination
                    .as_ref()
                    .is_some_and(|d| x.sacred_ids.contains(d))
            {
                Some(CustomState::Known)
            } else if f.destination.is_some() {
                Some(CustomState::Strange)
            } else {
                None
            }
        }
        CustomKey::Rites => {
            ks(!topic.is_empty() && cu.rites.iter().any(|r| topic.contains(r.key.as_str())))
        }
    }
}

pub(in super::super) fn sacred_named(cu: &Customs, topic: &str) -> bool {
    !topic.is_empty()
        && cu
            .sacred
            .iter()
            .any(|s| topic.contains(s.key.as_str()) || topic.contains(s.kind.as_str()))
}

/// Plan of an act: the variant's plan, plus the act steps of today's festival (celebrate).
pub fn plan_of(c: &PafClass, f: &PafFrame, x: &PafFacts) -> Vec<PStep> {
    let v = variant_of(c, f, x);
    let mut plan = v
        .as_ref()
        .and_then(|n| c.variants.get(n))
        .filter(|v| !v.plan.is_empty())
        .map_or_else(|| c.plan.clone(), |v| v.plan.clone());
    if c.custom == Some(CustomKey::Festival) {
        if let (Some(fest), Some(fs)) = (x.festival_today(), forms()) {
            let mut errs = Vec::new();
            for a in &fest.acts {
                if let Some(def) = fs.act_steps.get(a) {
                    let ok = def
                        .need
                        .as_ref()
                        .is_none_or(|n| x.has_any(std::slice::from_ref(n)).unwrap_or(true));
                    if ok {
                        plan.extend(steps(&def.steps, &c.name, &mut errs));
                    }
                }
            }
        }
    }
    plan
}

impl PReason {
    /// NO_ATTEMPT reasons cost 0 minutes; the rest cost work_min.lo.
    pub fn no_attempt(self) -> bool {
        use PReason as R;
        matches!(
            self,
            R::Unknown
                | R::Species
                | R::PatientUnseen
                | R::PatientSelfOnly
                | R::PatientOtherOnly
                | R::NoPatient
                | R::PatientKind
                | R::Awake
                | R::Conscious
                | R::Alive
                | R::DestinationKnown
                | R::Partner
                | R::Listener
                | R::Audience
                | R::Fasting
                | R::RiteHere
                | R::Tempo
        )
    }
}

impl ReasonKey for PReason {
    fn key(&self) -> &'static str {
        PReason::key(*self)
    }
    fn coarse(&self) -> we_contracts::scales::RefuseReason {
        use we_contracts::scales::RefuseReason as C;
        use PReason as R;
        match self {
            R::Unknown | R::Tempo => C::Unclear,
            R::Species => C::SpeciesCannot,
            R::Alive | R::Awake | R::Conscious => C::BodyDown,
            R::Hands1 | R::Hands2 => C::BodyNoHands,
            R::Legs | R::CanLift => C::BodyWeak,
            R::Voice | R::Air => C::BodyHurt,
            R::Light => C::PlaceDark,
            R::PatientUnseen => C::ThingNotSeen,
            R::NoInstrument | R::NoMaterial => C::ThingNoTool,
            R::NoPatient | R::Partner | R::Listener | R::Audience => C::ThingNone,
            R::PatientNear => C::ThingNoReach,
            _ => C::ThingUnfit,
        }
    }
}

pub(in super::super) fn caps_ok(c: &PafClass, x: &PafFacts) -> bool {
    c.species == Caps::Any || x.caps.as_ref().is_none_or(|s| s.contains(&c.species))
}

pub(in super::super) fn kind_ok(k: PatientKind, e: EKind, is_self: bool) -> bool {
    match k {
        PatientKind::None => true,
        PatientKind::SelfOnly => is_self,
        PatientKind::Other | PatientKind::Child | PatientKind::SelfOrOther => e == EKind::Person,
        PatientKind::Beast => e == EKind::Beast,
        PatientKind::Corpse => e == EKind::Corpse,
        PatientKind::Thing => e == EKind::Thing,
        PatientKind::Place => e == EKind::Place,
        PatientKind::ThingOrPlace => matches!(e, EKind::Thing | EKind::Place),
    }
}

/// Judge a frame: None = allowed.
pub fn judge(f: &PafFrame, x: &PafFacts) -> Option<PReason> {
    use PReason as R;
    let Some(c) = class(&f.cls) else {
        return Some(R::Unknown);
    };
    if !caps_ok(c, x) {
        return Some(R::Species);
    }
    let needs: BTreeSet<&str> = c.needs.iter().map(String::as_str).collect();
    let body = [
        ("alive", R::Alive),
        ("awake", R::Awake),
        ("conscious", R::Conscious),
        ("hands1", R::Hands1),
        ("hands2", R::Hands2),
        ("legs", R::Legs),
        ("voice", R::Voice),
        ("air", R::Air),
        ("light", R::Light),
        ("literate", R::Literate),
        ("can_lift", R::CanLift),
    ];
    for (flag, r) in body {
        let checked = needs.contains(flag) || flag == "alive";
        if !checked {
            continue;
        }
        let bad = match flag {
            "hands1" => x.hands_free.map_or(x.flag_false(flag), |h| h < 1),
            "hands2" => x.hands_free.map_or(x.flag_false(flag), |h| h < 2),
            _ => x.flag_false(flag),
        };
        if bad {
            return Some(r);
        }
    }
    // Patient kind.
    let is_self = f.patient_is_self();
    match c.patient {
        PatientKind::SelfOnly if f.patient.is_some() && !is_self => {
            return Some(R::PatientSelfOnly)
        }
        PatientKind::Other | PatientKind::Child | PatientKind::Beast | PatientKind::Corpse
            if is_self =>
        {
            return Some(R::PatientOtherOnly)
        }
        PatientKind::Other
        | PatientKind::Child
        | PatientKind::Beast
        | PatientKind::Corpse
        | PatientKind::Thing
        | PatientKind::Place
        | PatientKind::ThingOrPlace
            if f.patient.is_none() =>
        {
            return Some(R::NoPatient)
        }
        _ => {}
    }
    if let Some(vis) = &x.visible {
        let roles = [
            f.patient.clone().filter(|_| !is_self),
            f.instrument.clone(),
            f.material.clone(),
            f.recipient.map(Ent::Actor),
        ];
        if roles.iter().flatten().any(|e| !vis.contains(e)) {
            return Some(R::PatientUnseen);
        }
    }
    if let Some(p) = &f.patient {
        if let Some(k) = x.kinds.get(p) {
            if !kind_ok(c.patient, *k, is_self) {
                return Some(R::PatientKind);
            }
        }
        if !c.patient_props.is_empty() {
            if let Some(props) = x.props_of.get(p) {
                if !c.patient_props.iter().all(|pp| props.contains(pp)) {
                    return Some(R::PatientUnfit);
                }
            }
        }
    }
    for (flag, r) in [
        ("patient_near", R::PatientNear),
        ("patient_consent", R::PatientConsent),
        ("patient_alive", R::PatientAlive),
        ("patient_held", R::PatientHeld),
        ("patient_dead", R::PatientDead),
    ] {
        if needs.contains(flag) && x.flag_false(flag) {
            return Some(r);
        }
    }
    // People.
    let other_patient = f
        .patient
        .as_ref()
        .is_some_and(|p| matches!(p, Ent::Actor(a) if *a != f.actor));
    if needs.contains("partner") {
        let has = f.recipient.is_some()
            || other_patient
            || x.partners
                .as_ref()
                .is_none_or(|p| p.iter().any(|a| *a != f.actor));
        if !has {
            return Some(R::Partner);
        }
    }
    if needs.contains("listener") {
        let known = x.partners.is_some() || x.audience.is_some();
        let has = f.recipient.is_some()
            || x.partners.as_ref().is_some_and(|p| !p.is_empty())
            || x.audience.as_ref().is_some_and(|p| !p.is_empty());
        if known && !has {
            return Some(R::Listener);
        }
    }
    if needs.contains("audience")
        && x.audience
            .as_ref()
            .is_some_and(|a| a.iter().all(|w| *w == f.actor))
    {
        return Some(R::Audience);
    }
    // Instruments, material, place (variant overrides).
    let variant = variant_of(c, f, x);
    let v = variant.as_ref().and_then(|n| c.variants.get(n));
    if !c.instrument.is_empty() && f.instrument.is_none() && x.has_any(&c.instrument) == Some(false)
    {
        return Some(R::NoInstrument);
    }
    let material = v
        .map(|v| &v.material)
        .filter(|m| !m.is_empty())
        .unwrap_or(&c.material);
    if !material.is_empty() && f.material.is_none() && x.has_any(material) == Some(false) {
        return Some(R::NoMaterial);
    }
    let place = v
        .map(|v| &v.place)
        .filter(|m| !m.is_empty())
        .unwrap_or(&c.place);
    if !place.is_empty() && x.place_any(place) == Some(false) {
        return Some(R::NoPlace);
    }
    // Other flags.
    for (flag, r) in [("fasting", R::Fasting), ("rite_here", R::RiteHere)] {
        if needs.contains(flag) && x.flag_false(flag) {
            return Some(r);
        }
    }
    if needs.contains("destination_known") {
        let named = x
            .customs
            .as_ref()
            .is_some_and(|cu| sacred_named(cu, f.topic.as_deref().unwrap_or("")));
        if f.destination.is_none() && !named && x.flag_false("destination_known") {
            return Some(R::DestinationKnown);
        }
    }
    None
}

// ---------------------------------------------------------------------------------------------
// Conditions, check, cost (s13 8.3.5, 8.3.6)
// ---------------------------------------------------------------------------------------------

/// Conditions of an act: world conditions plus instrument / no_tool / partner / sacred / self_target /
/// custom_known | custom_strange.
pub fn conditions(
    c: &PafClass,
    f: &PafFrame,
    x: &PafFacts,
    state: Option<CustomState>,
) -> BTreeSet<String> {
    let mut s = x.conditions.clone();
    if f.instrument.is_some()
        || (!c.instrument_opt.is_empty() && x.has_any(&c.instrument_opt) == Some(true))
    {
        s.insert("instrument".into());
    }
    if !c.instrument.is_empty() && f.instrument.is_none() && x.has_any(&c.instrument) == Some(false)
    {
        s.insert("no_tool".into());
    }
    if f.recipient.is_some()
        || x.partners
            .as_ref()
            .is_some_and(|p| p.iter().any(|a| *a != f.actor))
    {
        s.insert("partner".into());
    }
    if x.place.as_ref().is_some_and(|p| p.contains("sacred"))
        || f.destination
            .as_ref()
            .is_some_and(|d| x.sacred_ids.contains(d))
    {
        s.insert("sacred".into());
    }
    if f.patient_is_self() {
        s.insert("self_target".into());
    }
    match state {
        Some(CustomState::Known) => {
            s.insert("custom_known".into());
        }
        Some(CustomState::Strange) => {
            s.insert("custom_strange".into());
        }
        None => {}
    }
    s
}
