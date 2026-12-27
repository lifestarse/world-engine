use super::*;

impl LandStore {
    /// [NEW] The hidden things at a place, in id order.
    pub fn hidden_at(&self, place: &EntityId) -> Vec<EntityId> {
        self.hidden
            .get(place)
            .map(|s| s.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// [NEW] Reveal (un-hide) a thing; true if it was hidden there.
    pub fn reveal(&mut self, place: &EntityId, thing: &EntityId) -> bool {
        let Some(s) = self.hidden.get_mut(place) else {
            return false;
        };
        let hit = s.remove(thing);
        if s.is_empty() {
            self.hidden.remove(place);
        }
        hit
    }

    /// [NEW] A search of a place: each hidden thing is found with probability 'p_find'
    /// (the caller's search check turned into a share, clamped 0..1), drawn per thing in id order
    /// from 'dice' under key "search:<thing>". Found things are revealed and returned.
    pub fn search(&mut self, place: &EntityId, p_find: f64, dice: &dyn Dice) -> Vec<EntityId> {
        let p = if p_find.is_finite() {
            p_find.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let found: Vec<EntityId> = self
            .hidden_at(place)
            .into_iter()
            .filter(|t| {
                dice.unit(&format!("search:{}", ent_key(t)))
                    .is_some_and(|u| u < p)
            })
            .collect();
        for t in &found {
            self.reveal(place, t);
        }
        found
    }

    /// [NEW] Record that an actor saw or worked a place on a day (keeps the latest day).
    pub fn mark_seen(&mut self, who: ActorId, place: &EntityId, day: i64) {
        let e = self.seen.entry((who, place.clone())).or_insert(day);
        *e = (*e).max(day);
    }

    /// [NEW] The last day 'who' saw 'place'.
    pub fn last_seen(&self, who: ActorId, place: &EntityId) -> Option<i64> {
        self.seen.get(&(who, place.clone())).copied()
    }
}

impl LaFrame {
    pub fn new(class: &str) -> LaFrame {
        LaFrame {
            class: class.into(),
            patient: None,
            instrument: None,
            material: None,
        }
    }

    #[must_use]
    pub fn on(mut self, p: LaRef) -> LaFrame {
        self.patient = Some(p);
        self
    }

    #[must_use]
    pub fn with(mut self, i: EntityId) -> LaFrame {
        self.instrument = Some(i);
        self
    }

    #[must_use]
    pub fn material(mut self, m: EntityId) -> LaFrame {
        self.material = Some(m);
        self
    }
}

pub(in super::super) fn refuse(code: &str) -> FamRefusal {
    let r = FamRefusal::new(LAND, code);
    if code == "not_understood" || code == "no_patient" {
        r
    } else {
        r.tried(TRY_S)
    }
}

pub(in super::super) fn hand_tag(t: &str) -> bool {
    data().tools.hands.tags.iter().any(|x| x == t)
}

/// pick_tool (s12 3.6.2). A broken thing is no working tool (DECISIONS 40): named as the instrument
/// it refuses the act, unnamed it is passed over.
pub fn pick_tool(
    c: &LaClass,
    f: &LaFacts,
    crop_kind: Option<&str>,
    named: Option<&EntityId>,
) -> Result<Option<PickedTool>, &'static str> {
    if c.tools.is_empty() {
        return Ok(None);
    }
    // Neither another tool nor bare hands take the place of a broken thing that was named.
    if named.and_then(|i| f.item(i)).is_some_and(|i| i.broken) {
        return Err("no_tool");
    }
    let mut needs_draft = false;
    let mut best: Option<((u8, f64), PickedTool)> = None;
    let mut held: Vec<&LaItem> = f.held.iter().collect();
    held.sort_by(|a, b| {
        (Some(&a.id) != named)
            .cmp(&(Some(&b.id) != named))
            .then_with(|| a.id.cmp(&b.id))
    });
    for alt in &c.tools {
        if !alt.crop.is_empty() && crop_kind.is_some_and(|k| !alt.crop.iter().any(|x| x == k)) {
            continue;
        }
        let pick: Option<(Option<EntityId>, bool)> = if hand_tag(&alt.tag) {
            (c.body.hands == 0 || f.actor.free_hands >= 1).then_some((None, false))
        } else {
            held.iter()
                .find(|i| i.tool_tags().contains(&alt.tag))
                .map(|i| (Some(i.id.clone()), Some(&i.id) == named))
        };
        let Some((item, is_named)) = pick else {
            continue;
        };
        if alt.with_.as_deref() == Some("draft")
            && !f.creatures.iter().any(|cr| {
                data().beasts.species.get(&cr.sp).is_some_and(|s| s.draft)
                    && cr.alive
                    && cr.dist_m <= 10.0
            })
        {
            needs_draft = true;
            continue;
        }
        let key = (u8::from(!is_named), -alt.rate);
        if best
            .as_ref()
            .is_none_or(|(k, _)| key.0 < k.0 || (key.0 == k.0 && key.1 < k.1))
        {
            best = Some((
                key,
                PickedTool {
                    item,
                    alt: alt.clone(),
                },
            ));
        }
    }
    match best {
        Some((_, p)) => Ok(Some(p)),
        None if needs_draft => Err("needs_draft"),
        None => Err("no_tool"),
    }
}

pub(in super::super) fn forage_growing(kind: &str, p: &LaPlace) -> bool {
    let Some(k) = data().forage.kinds.get(kind) else {
        return false;
    };
    p.biome.as_ref().is_some_and(|b| k.biomes.contains(b))
        && p.t_c >= k.t_min
        && p.t_c <= k.t_max
        && (!k.wet || p.rain_mm > 0.0 || p.wet_days > 0)
}

/// Default patient for a class when the frame names none (bind only what is visible / held).
pub fn default_patient(c: &LaClass, f: &LaFacts, store: &LandStore) -> Option<LaRef> {
    let p = &f.place.id;
    for k in &c.patient {
        let r = match k.as_str() {
            "plot" => Some(LaRef::Plot(p.clone())),
            "place" => Some(LaRef::Place(p.clone())),
            "water" => (f.place.water || f.place.water_near).then(|| LaRef::Water(p.clone())),
            "self" => Some(LaRef::Myself),
            "tree" => {
                let felled = store.trees.get(p).map_or(0, |t| t.felled);
                (f.place.trees > felled).then(|| LaRef::Tree(p.clone(), felled))
            }
            "forage" => data()
                .forage
                .kinds
                .keys()
                .find(|k| forage_growing(k, &f.place))
                .map(|k| LaRef::Forage(p.clone(), k.clone())),
            "creature" => {
                let mut v: Vec<&LaCreature> = f
                    .creatures
                    .iter()
                    .filter(|c| !store.rec(&c.id).dead && c.alive)
                    .collect();
                v.sort_by(|a, b| a.id.cmp(&b.id));
                v.first().map(|c| LaRef::Creature(c.id.clone()))
            }
            "herd" => {
                let v: Vec<EntityId> = f
                    .creatures
                    .iter()
                    .filter(|c| store.rec(&c.id).tamed && c.alive)
                    .map(|c| c.id.clone())
                    .collect();
                (!v.is_empty()).then_some(LaRef::Herd(v))
            }
            "carcass" => store
                .carcass
                .iter()
                .find(|(_, c)| &c.place == p && !c.butchered)
                .map(|(k, _)| LaRef::Carcass(*k)),
            "trap" => store
                .traps
                .iter()
                .find(|(_, t)| &t.place == p)
                .map(|(k, _)| LaRef::Trap(*k)),
            "item:sheaves" => store
                .lots
                .iter()
                .find(|(_, l)| &l.place == p && l.grain_kg > 0.0)
                .map(|(k, _)| LaRef::Lot(*k)),
            "tracks" => store.traces.get(p).and_then(|v| {
                v.iter()
                    .any(|t| t.kind.starts_with("prints") || t.kind == "hooves")
                    .then(|| LaRef::Tracks(p.clone()))
            }),
            _ => None,
        };
        if r.is_some() {
            return r;
        }
    }
    None
}

/// The merged creature view: body facts plus the herd record.
pub(in super::super) fn creature_state(
    f: &LaFacts,
    store: &LandStore,
    id: &EntityId,
) -> Option<(LaCreature, HerdRec)> {
    let c = f.creature(id)?.clone();
    let mut rec = store.rec(id);
    if rec.owner.is_none() {
        rec.owner = c.owner;
    }
    Some((c, rec))
}
