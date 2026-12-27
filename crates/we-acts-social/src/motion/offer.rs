use super::*;

/// Full motion pipeline: judge, cost, forced degree or roll, outcome. Refusals with attempt cost a step.
pub fn run(
    f: &MFrame,
    x: &MFacts,
    phys: &dyn Physics,
    roll: &RollCtx,
) -> Result<Outcome, Refusal<MReason>> {
    judge(f, x)?;
    if let Some(d) = delegate_of(f, x) {
        return Ok(Outcome {
            result: format!("delegate:{}", d.verb),
            seconds: 0.0,
            ..Outcome::default()
        });
    }
    let k = cost(f, x);
    if let Some(r) = k.refuse {
        return Err(Refusal::new(r, true));
    }
    if let Some(g) = &k.gap {
        return Ok(Outcome {
            result: "gap".into(),
            gaps: vec![g.clone()],
            ..Outcome::default()
        });
    }
    let degree = match forced_degree(f, x, &k) {
        Some(d) => Some(d.value()),
        None => match check_spec(f, x, k.jump.as_ref()) {
            None => None,
            // s13 invariant 7: a missing skill sheet is a Gap, never a guessed roll.
            Some(spec) => match phys.check(f.actor, &spec, &roll.key("check")) {
                Some(d) => Some(d.value()),
                None => {
                    return Ok(Outcome {
                        result: "gap".into(),
                        gaps: vec![Gap::new("sheet", &["skill"])],
                        ..Outcome::default()
                    })
                }
            },
        },
    };
    Ok(outcome(f, x, degree, &k))
}

/// Action menu (s13 4.3.10): ranked rows, each passing the judge.
pub fn offer(x: &MFacts) -> Vec<OfferRow> {
    let me = x.actor.id;
    let mut cand: Vec<(MCls, Option<Ent>, i32, MFrame)> = Vec::new();
    for e in x.ents.values().filter(|e| e.seen) {
        let id = e.id.clone();
        if e.kind == EntKind::Zone && e.depth_m.is_some_and(|d| d > 0.0) {
            cand.push((
                MCls::Ford,
                Some(id.clone()),
                6,
                MFrame::new(MCls::Ford, me).dest(id.clone()),
            ));
        }
        if e.has_any(&["climbable", "tree", "ladder", "rope", "rock", "wall"]) {
            cand.push((
                MCls::Climb,
                Some(id.clone()),
                4,
                MFrame::new(MCls::Climb, me).dest(id.clone()),
            ));
        }
        if e.kind == EntKind::Beast {
            cand.push((
                MCls::Mount,
                Some(id.clone()),
                3,
                MFrame::new(MCls::Mount, me).inst(id.clone()),
            ));
            cand.push((
                MCls::Lead,
                Some(id.clone()),
                3,
                MFrame::new(MCls::Lead, me).patient(id.clone()),
            ));
        }
        if matches!(e.kind, EntKind::Person | EntKind::Beast) {
            cand.push((
                MCls::Follow,
                Some(id.clone()),
                2,
                MFrame::new(MCls::Follow, me).patient(id.clone()),
            ));
            cand.push((
                MCls::Sneak,
                Some(id.clone()),
                2,
                MFrame::new(MCls::Sneak, me).dest(id.clone()),
            ));
        }
        if e.kind == EntKind::Thing && e.holder.is_none() {
            if e.has_any(&["round", "wheeled", "barrel", "log", "wheel"]) {
                cand.push((
                    MCls::Roll,
                    Some(id.clone()),
                    3,
                    MFrame::new(MCls::Roll, me).patient(id.clone()),
                ));
            }
            if e.mass_kg.is_some_and(|m| m > x.actor.one_hand_kg) {
                cand.push((
                    MCls::Lift,
                    Some(id.clone()),
                    2,
                    MFrame::new(MCls::Lift, me).patient(id.clone()),
                ));
                cand.push((
                    MCls::Drag,
                    Some(id.clone()),
                    2,
                    MFrame::new(MCls::Drag, me).patient(id.clone()),
                ));
            }
        }
        if e.tags.contains("boat") {
            cand.push((
                MCls::Row,
                Some(id.clone()),
                5,
                MFrame::new(MCls::Row, me).inst(id.clone()),
            ));
            cand.push((
                MCls::Sail,
                Some(id.clone()),
                4,
                MFrame::new(MCls::Sail, me).inst(id.clone()),
            ));
        }
        if e.tags.contains("cart") {
            cand.push((
                MCls::Drive,
                Some(id.clone()),
                4,
                MFrame::new(MCls::Drive, me).inst(id.clone()),
            ));
        }
        if let Some(h) = &e.holder {
            if x.ents.get(h).is_some_and(|hh| hh.seen) {
                let mut fr = MFrame::new(MCls::Unload, me).patient(id.clone());
                fr.source = Some(h.clone());
                cand.push((MCls::Unload, Some(id.clone()), 1, fr));
            }
        }
        if e.kind == EntKind::Exit
            || (e.kind == EntKind::Zone && e.depth_m.is_none_or(|d| d <= 0.0))
        {
            cand.push((
                MCls::Crawl,
                Some(id.clone()),
                1,
                MFrame::new(MCls::Crawl, me).dest(id.clone()),
            ));
        }
    }
    if x.actor.riding.is_some() {
        cand.push((MCls::Dismount, None, 2, MFrame::new(MCls::Dismount, me)));
    }
    if x.actor.elevated_m > 0.0 {
        cand.push((MCls::ClimbDown, None, 5, MFrame::new(MCls::ClimbDown, me)));
    }
    if x.actor.abilities.contains(&Ability::Fly) {
        cand.push((MCls::Fly, None, 3, MFrame::new(MCls::Fly, me)));
    }
    let mut rows: Vec<OfferRow> = cand
        .into_iter()
        .filter(|(_, _, _, fr)| judge(fr, x).is_ok())
        .map(|(c, t, s, _)| OfferRow {
            cls: format!("{FAMILY}.{}", c.key()),
            target: t,
            score: s,
        })
        .collect();
    sort_offers(&mut rows);
    rows
}

/// Stable check key: 1 + crc32-like hash of the parts mod 2^30 (here: the we-core keyed hash; never
/// the language hash()).
pub fn check_key(parts: &[&str]) -> u64 {
    let s = we_core::rng::Stream::from_key(we_core::rng::Key128 {
        k0: 0x6d6f_7469_6f6e,
        k1: 0,
    })
    .sub(parts.join("|").as_str());
    1 + (s.u64_at(0) % (1 << 30))
}
