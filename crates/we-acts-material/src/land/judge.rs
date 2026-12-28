//! Decides whether a land or animal act is possible, with its refusals, the state of the creature and the skill check.

use super::*;

/// judge(frame, facts, store) (s12 3.6.2): the first failure wins.
pub fn judge(fr: &LaFrame, f: &LaFacts, store: &LandStore) -> Result<LaRuling, FamRefusal> {
    let d = data();
    let c = d
        .classes
        .get(&fr.class)
        .ok_or_else(|| refuse("not_understood"))?;
    let a = &f.actor;
    // body
    if !a.alive || !a.conscious || a.asleep {
        return Err(refuse("dead"));
    }
    if (c.actor == "animal") == a.human {
        return Err(refuse("species_cannot"));
    }
    let b = &c.body;
    if a.human {
        // A man has hands; what they cannot do now they cannot by weariness, cold or a wound.
        if b.hands > 0 && a.hands < 1 {
            return Err(refuse("no_hands"));
        }
        let least = if b.hands > 0 {
            b.grip.max(0.25)
        } else {
            b.grip
        };
        if a.grip < least || (b.fine && a.grip < we_contracts::world::FINE_GRIP) {
            return Err(refuse("weak_grip"));
        }
        if a.hands < b.hands {
            return Err(refuse("no_hands"));
        }
        if a.grip_kg < 4.0 * b.grip {
            return Err(refuse("weak_grip"));
        }
    }
    if b.can.as_ref().is_some_and(|x| !a.can.contains(x))
        || b.diet.as_ref().is_some_and(|x| a.diet.as_ref() != Some(x))
        || b.behave.as_ref().is_some_and(|x| !a.behave.contains(x))
    {
        return Err(refuse("species_cannot"));
    }
    if b.stand && ["lying", "sitting", "kneeling"].contains(&a.posture.as_str()) {
        return Err(refuse("not_standing"));
    }
    if f.place.lux < b.lux {
        return Err(refuse("too_dark"));
    }
    // Who hunts nothing named and meets nothing has no game: none was found in the time he searched, or none
    // lives here. The time of a vain search is spent.
    let nothing_lives = |sp: &str| {
        store.density_now(
            &f.place.id,
            sp,
            f.place.game.get(sp).copied().unwrap_or(0.0),
        ) * GAME_AREA_KM2
            < 1.0
    };
    if c.op == "hunt"
        && fr.patient.is_none()
        && !f
            .creatures
            .iter()
            .any(|x| x.alive && !store.rec(&x.id).dead)
    {
        if f.searched_s > 0.0 || f.place.game.keys().all(|sp| nothing_lives(sp)) {
            return Err(FamRefusal::new(LAND, "no_game").tried(f.searched_s.max(TRY_S)));
        }
    }
    // patient
    let patient = match &fr.patient {
        Some(p) => p.clone(),
        None => default_patient(c, f, store).ok_or_else(|| refuse("no_patient"))?,
    };
    if !c.patient.iter().any(|k| k == patient.kind()) {
        return Err(refuse("no_patient"));
    }
    let mut owner = None;
    let crop_kind: Option<String> = match &patient {
        LaRef::Plot(p) => store
            .plots
            .get(p)
            .and_then(|x| x.crop.clone())
            .and_then(|k| d.crops.crops.get(&k).map(|c| c.kind.clone())),
        _ => None,
    };
    // tool
    let tool = pick_tool(c, f, crop_kind.as_deref(), fr.instrument.as_ref()).map_err(refuse)?;
    // material
    let mut material = None;
    if let Some(m) = &c.material {
        if m.tag == "water" {
            if !(f.place.water_near || f.place.water) {
                return Err(refuse("no_water"));
            }
        } else {
            let mut items: Vec<&LaItem> = f.items().collect();
            items.sort_by(|x, y| {
                (Some(&x.id) != fr.material.as_ref())
                    .cmp(&(Some(&y.id) != fr.material.as_ref()))
                    .then_with(|| x.id.cmp(&y.id))
            });
            let found = items.into_iter().find(|i| {
                i.tags().contains(&m.tag)
                    && (m.tag != "seed"
                        || m.how.as_ref().is_none_or(|how| {
                            i.crop_id()
                                .and_then(|cr| d.crops.crops.get(&cr))
                                .is_some_and(|cr| &cr.how == how)
                        }))
            });
            match found {
                Some(i) => material = Some(i.id.clone()),
                None if m.optional => {}
                None => {
                    return Err(refuse(match m.tag.as_str() {
                        "seed" => "no_seed",
                        "feed" => "no_feed",
                        _ => "no_tool",
                    }))
                }
            }
        }
    }
    // place
    let pl = &f.place;
    let pn = &c.place;
    if !pn.medium.is_empty()
        && !pn.medium.contains(&pl.medium)
        && !(pn.needs.as_deref() == Some("water") && pl.water_near)
    {
        return Err(refuse("wrong_medium"));
    }
    match pn.needs.as_deref() {
        Some("soil") if !pl.soil => return Err(refuse("no_soil")),
        Some("trees") if pl.trees == 0 => return Err(refuse("no_trees")),
        Some("grass") => {
            let g = &d.forage.grass;
            if (!pl.biome.as_ref().is_some_and(|b| g.biomes.contains(b)) && !pl.grass)
                || pl.t_c < g.t_min
            {
                return Err(refuse("no_grass"));
            }
        }
        Some("water") if !(pl.water || pl.water_near) => return Err(refuse("no_water")),
        Some("forage") => {
            if let LaRef::Forage(_, k) = &patient {
                if !forage_growing(k, pl) {
                    return Err(refuse("no_forage"));
                }
            }
        }
        _ => {}
    }
    if pn.near.as_deref() == Some("water") && !pl.water_near && !pl.water {
        return Err(refuse("no_water"));
    }
    if let Some(s) = &pl.surface {
        if pn.surface_not.contains(s) {
            return Err(refuse(if pl.soil && (s == "snow" || s == "ice") {
                "frozen_ground"
            } else {
                "bad_surface"
            }));
        }
    }
    if pn.air_min_c.is_some_and(|m| pl.t_c < m) {
        return Err(refuse(if pn.needs.as_deref() == Some("soil") {
            "frozen_ground"
        } else {
            "too_cold"
        }));
    }
    if c.op == "fish" && store.density_now(&pl.id, "fish", pl.fish_density) * GAME_AREA_KM2 < 1.0 {
        return Err(refuse("no_fish"));
    }
    if c.op == "trap_set" {
        let kind = tool
            .as_ref()
            .and_then(|t| t.alt.trap.as_deref())
            .unwrap_or("snare");
        if !d
            .beasts
            .species
            .iter()
            .any(|(sp, s)| s.trap.iter().any(|k| k == kind) && !nothing_lives(sp))
        {
            return Err(refuse("no_game"));
        }
    }
    // patient state
    let n = &c.need;
    let need_tilled = d.crops.soil.need_tilled;
    match &patient {
        LaRef::Plot(p) => {
            let plot = store.plots.get(p).cloned().unwrap_or_default();
            owner = plot.owner.or(pl.owner).or_else(|| store.claim_of(&pl.id));
            if n.tilled_max.is_some_and(|m| plot.tilled >= m) {
                return Err(refuse("already_tilled"));
            }
            let tmin = match &n.tilled_min {
                Some(data::NumOrKey::Num(x)) => Some(*x),
                Some(data::NumOrKey::Key(_)) => Some(need_tilled),
                None => None,
            };
            if tmin.is_some_and(|m| plot.tilled < m) {
                return Err(refuse("not_tilled"));
            }
            if n.crop == Some(false) && plot.crop.is_some() {
                let seed_crop = material
                    .as_ref()
                    .and_then(|m| f.item(m))
                    .and_then(LaItem::crop_id);
                if plot.sown >= 0.999 {
                    return Err(refuse("already_sown"));
                }
                if seed_crop.is_some() && seed_crop != plot.crop {
                    return Err(refuse("already_sown"));
                }
            }
            if n.crop == Some(true) && plot.crop.is_none() {
                return Err(refuse("no_crop"));
            }
            if n.ripe == Some(true) && !plot.ripe {
                return Err(refuse("not_ripe"));
            }
            if n.weeds_min.is_some_and(|m| plot.weeds < m) {
                return Err(refuse("nothing_to_weed"));
            }
        }
        LaRef::Tree(p, i) => {
            if store.trees.get(p).is_some_and(|t| t.felled > *i) || pl.trees <= *i {
                return Err(refuse("tree_down"));
            }
            owner = pl.owner.or_else(|| store.claim_of(&pl.id));
        }
        LaRef::Creature(id) => {
            let (cr, rec) = creature_state(f, store, id).ok_or_else(|| refuse("no_patient"))?;
            let sp = d.beasts.species.get(&cr.sp);
            owner = rec.owner;
            let alive = cr.alive && !rec.dead;
            if n.alive == Some(true) && !alive {
                return Err(refuse("not_alive"));
            }
            if n.tame == Some(true) && !rec.tamed {
                return Err(refuse("not_tame"));
            }
            if n.tame == Some(false) && rec.tamed {
                return Err(refuse("already_tame"));
            }
            if n.wild == Some(true) && rec.tamed {
                return Err(refuse("not_wild"));
            }
            if n.tamable == Some(true) && sp.is_none_or(|s| s.tame_sessions == 0) {
                return Err(refuse("not_tamable"));
            }
            if n.lactating == Some(true)
                && (!cr.lactating || sp.is_none_or(|s| s.milk_kg_per_kg_day <= 0.0))
            {
                return Err(refuse("not_lactating"));
            }
            if n.wool == Some(true) {
                // How long the fleece grows is the biology of the species, in standard days; a species without
                // that value gives no second fleece.
                let regrow = sp.and_then(|s| s.wool_regrow_days);
                if sp.is_none_or(|s| s.wool_kg_per_kg <= 0.0)
                    || rec
                        .wool_day
                        .is_some_and(|w| regrow.is_none_or(|r| ((f.day - w) as f64) < r))
                {
                    return Err(refuse("no_wool"));
                }
            }
            if n.restrained == Some(true) && !(rec.restrained || rec.tamed || cr.trapped) {
                return Err(refuse("not_restrained"));
            }
            if n.draft == Some(true) && sp.is_none_or(|s| !s.draft) {
                return Err(refuse("not_draft"));
            }
            if n.harnessed == Some(false) && rec.harnessed {
                return Err(refuse("already_harnessed"));
            }
            if n.harnessed == Some(true) && !rec.harnessed {
                return Err(refuse("not_harnessed"));
            }
            if n.hurt == Some(true) && !rec.hurt {
                return Err(refuse("not_hurt"));
            }
            if n.leadable == Some(true) && sp.is_none_or(|s| !s.lead) {
                return Err(refuse("not_leadable"));
            }
            if n.breeding == Some(true) && !cr.breeding {
                return Err(refuse("not_breeding"));
            }
            if c.op == "hunt" {
                // An animal of unknown mass is no matter that could be laid down.
                if !(cr.kg.is_finite() && cr.kg > 0.0) {
                    return Err(refuse("no_patient"));
                }
                if let Some(t) = &tool {
                    if t.alt.range_m.is_some_and(|r| {
                        cr.dist_m > r.max(d.beasts.species.get(&cr.sp).map_or(0.0, |s| s.flee_m))
                    }) {
                        return Err(refuse("out_of_reach"));
                    }
                }
            }
        }
        LaRef::Herd(ids) => {
            if ids
                .iter()
                .all(|i| creature_state(f, store, i).is_none_or(|(c, r)| !c.alive || r.dead))
            {
                return Err(refuse("not_alive"));
            }
            if n.tame == Some(true) && !ids.iter().any(|i| store.rec(i).tamed) {
                return Err(refuse("not_tame"));
            }
            owner = ids
                .first()
                .and_then(|i| creature_state(f, store, i))
                .and_then(|(_, r)| r.owner);
        }
        LaRef::Carcass(id) => {
            owner = f
                .item(id)
                .filter(|i| i.spec == CARCASS || i.spec == BODY)
                .ok_or_else(|| refuse("no_patient"))?
                .owner;
        }
        LaRef::Trap(k) => {
            owner = store
                .traps
                .get(k)
                .ok_or_else(|| refuse("no_patient"))?
                .owner
        }
        LaRef::Lot(k) => {
            owner = store.lots.get(k).ok_or_else(|| refuse("no_patient"))?.owner;
            // The lot is the record of the grain; what is threshed are the sheaves themselves.
            if ops::sheaves_at_hand(f).is_none() {
                return Err(refuse("no_patient"));
            }
        }
        _ => {}
    }
    if owner.is_none() && patient.place_kind() && PLACE_OPS.contains(&c.op.as_str()) {
        owner = pl.owner.or_else(|| store.claim_of(&pl.id));
    }
    let offence = c.society.get("owner_other").and_then(|k| {
        let o = owner?;
        (o != a.id && !f.consent.contains(&o)).then(|| {
            let mut q = SocialQual::new(QualKind::Law, k, a.id).victim(Some(EntityId::Actor(o)));
            q.offence = offence_of(k);
            q
        })
    });
    let quality = tool.as_ref().map_or(0.0, |t| {
        t.alt
            .quality
            .or_else(|| t.item.as_ref().and_then(|i| f.item(i)).map(LaItem::quality))
            .unwrap_or(if t.item.is_none() && hand_tag(&t.alt.tag) {
                data().tools.hands.quality
            } else {
                0.0
            })
    });
    let check = check_spec(c, &patient, f, store, quality);
    Ok(LaRuling {
        class: fr.class.clone(),
        op: c.op.clone(),
        patient,
        owner,
        tool,
        material,
        check,
        quality,
        offence,
    })
}

pub(super) fn refuse(code: &str) -> FamRefusal {
    let r = FamRefusal::new(LAND, code);
    if code == "not_understood" || code == "no_patient" {
        r
    } else {
        r.tried(TRY_S)
    }
}

/// The merged creature view: body facts plus the herd record.
pub(super) fn creature_state(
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

/// check_spec (only with a skill): hunt difficulty from the species' stalk; modifiers.
pub fn check_spec(
    c: &LaClass,
    patient: &LaRef,
    f: &LaFacts,
    store: &LandStore,
    quality: f64,
) -> Option<CheckSpec> {
    let skill = skill_of(c.skill.as_deref()?)?;
    let mut diff = difficulty_of(c.difficulty.as_deref()?)?;
    let creature = if let LaRef::Creature(id) = patient {
        f.creature(id)
    } else {
        None
    };
    if c.op == "hunt" {
        if let Some(s) = creature.and_then(|cr| data().beasts.species.get(&cr.sp)) {
            diff = difficulty_of(&s.stalk).unwrap_or(diff);
        }
    }
    let mut m = 0i32;
    if f.place.rain_mm > 0.0 && ["reap", "thresh", "gather", "trap_set"].contains(&c.op.as_str()) {
        m -= 10;
    }
    if f.place.lux < 50.0 && ["hunt", "fish"].contains(&c.op.as_str()) {
        m += 5;
    }
    if creature.is_some_and(|cr| store.rec(&cr.id).tamed)
        && ["milk", "shear", "harness", "treat", "lead", "slaughter"].contains(&c.op.as_str())
    {
        m += 10;
    }
    let mut cs = CheckSpec::new(skill, diff);
    cs.modifier = m.clamp(-60, 60) as i16;
    cs.tool = Some(ToolBonus {
        for_skills: vec![skill],
        quality: quality.clamp(-25.0, 25.0) as i8,
    });
    Some(cs)
}
