use super::*;

pub(in super::super) fn key_for(x: &XFacts, target: &Ent) -> Option<Option<ItemId>> {
    if let Ent::Door(d) = target {
        if x.keys.contains(d) {
            return Some(None);
        }
    }
    x.items
        .iter()
        .find(|(i, it)| x.carried(**i) && it.key_for.as_ref() == Some(target))
        .map(|(i, _)| Some(*i))
}

pub(in super::super) fn open_cash_debt(x: &XFacts, me: ActorId, to: Option<ActorId>) -> u32 {
    x.debts
        .iter()
        .filter(|d| d.debtor == me && d.good.is_none() && to.is_none_or(|t| d.creditor == t))
        .map(|d| d.amount)
        .sum()
}

pub(in super::super) fn sharers(f: &XFrame, x: &XFacts) -> Vec<ActorId> {
    let mut v = vec![x.actor];
    if f.recipient.is_empty() {
        v.extend(
            x.present
                .iter()
                .filter(|p| **p != x.actor && !x.asleep.contains(p)),
        );
    } else {
        v.extend(f.recipient.iter().copied());
    }
    v.sort();
    v.dedup();
    v
}

// ---------------------------------------------------------------------------------------------
// Check, offences, cost (s13 6.3.4 - 6.3.6)
// ---------------------------------------------------------------------------------------------

pub(in super::super) fn dark(x: &XFacts) -> bool {
    x.lux.is_some_and(|l| l < 1.0)
}

pub(in super::super) fn watched(x: &XFacts) -> bool {
    x.watchers.iter().any(|w| w.sees && w.id != x.actor)
}

/// The check of an act; the chosen manner (pick, cut) is returned, never written into the frame.
pub fn check_of(f: &XFrame, x: &XFacts, manner: &mut Option<XManner>) -> Option<XCheck> {
    let items: Vec<&XItem> = f.items().iter().filter_map(|i| x.items.get(i)).collect();
    let plain = |s: SkillId, d: Difficulty| {
        Some(XCheck {
            spec: CheckSpec::plain(s, d),
            contest: false,
        })
    };
    match f.cls {
        XCls::Unlock => {
            if *manner == Some(XManner::Pick) {
                plain(
                    SkillId::LOCKPICKING,
                    Difficulty::Hard.harder(i32::from(dark(x))),
                )
            } else {
                None
            }
        }
        XCls::Untie => {
            let blade = matches!(&f.instrument, Some(XEnt::Item(i)) if x.items.get(i).is_some_and(|it| it.tags.contains("blade")));
            if blade {
                *manner = Some(XManner::Cut);
                return None;
            }
            let knot = f
                .items()
                .iter()
                .filter_map(|i| x.store.tied.get(i))
                .map(|t| t.knot)
                .max()
                .unwrap_or(1);
            (knot >= 2).then(|| XCheck {
                spec: CheckSpec::plain(
                    SkillId::CRAFT,
                    Difficulty::Easy.harder(i32::from(knot) - 1),
                ),
                contest: false,
            })
        }
        XCls::Tie => plain(SkillId::CRAFT, Difficulty::Easy),
        XCls::Break => {
            let it = items.first()?;
            let base = break_spec(&it.spec).unwrap_or_else(|| break_difficulty(it.kind));
            let tool = x.items.iter().any(|(i, t)| {
                x.carried(*i)
                    && matches!(t.kind, ItemKind::Tool | ItemKind::Weapon)
                    && !f.items().contains(i)
            });
            plain(
                SkillId::ATHLETICS,
                base.harder(size_steps(it.size) - i32::from(tool)),
            )
        }
        XCls::Hide | XCls::Appropriate => {
            let d = Difficulty::Average.harder(i32::from(dark(x)));
            Some(XCheck {
                spec: CheckSpec::plain(SkillId::STEALTH, d),
                contest: watched(x),
            })
        }
        XCls::Steal => Some(XCheck {
            spec: CheckSpec::plain(SkillId::STEALTH, Difficulty::Average),
            contest: true,
        }),
        XCls::Search | XCls::Find => {
            let on_person = f.patient.iter().any(|e| matches!(e, XEnt::Person(_)));
            let hidden = f.cls == XCls::Search
                || f.items()
                    .iter()
                    .any(|i| x.items.get(i).is_some_and(|it| it.hidden));
            hidden.then(|| XCheck {
                spec: CheckSpec::plain(
                    SkillId::ATTENTION,
                    Difficulty::Average.harder(i32::from(dark(x)) - i32::from(on_person)),
                ),
                contest: false,
            })
        }
        XCls::Haggle => {
            let mut s = CheckSpec::plain(SkillId::PERSUASION, Difficulty::Average);
            s.versus = Some(SkillId::PERSUASION);
            s.opponent = the_other(f);
            Some(XCheck {
                spec: s,
                contest: true,
            })
        }
        _ => None,
    }
}

/// Offences of an act (society qualifies, never forbids).
pub fn offences_of(f: &XFrame, x: &XFacts, v: &XVerdict) -> Vec<LawEvent> {
    let me = x.actor;
    let items: Vec<&XItem> = f.items().iter().filter_map(|i| x.items.get(i)).collect();
    let owner_other = items.iter().find_map(|it| it.owner.filter(|o| *o != me));
    let victim_of = |it: Option<&&XItem>| -> Option<Ent> {
        it.and_then(|it| {
            it.owner
                .or_else(|| x.holder_person(it))
                .filter(|o| *o != me)
        })
        .map(Ent::Actor)
        .or(match &f.source {
            Some(XEnt::Person(a)) => Some(Ent::Actor(*a)),
            _ => None,
        })
    };
    let ev = |k: Offence, victim: Option<Ent>| LawEvent::new(k, me, victim);
    let mut out = Vec::new();
    match f.cls {
        XCls::Steal => out.push(ev(Offence::Stole, victim_of(items.first()))),
        XCls::Appropriate => {
            if let Some(o) = owner_other {
                out.push(ev(Offence::Stole, Some(Ent::Actor(o))));
            }
        }
        XCls::Break => {
            if let Some(o) = owner_other {
                out.push(ev(Offence::Damaged, Some(Ent::Actor(o))));
            }
        }
        XCls::Sell => {
            if let Some(o) = owner_other {
                out.push(ev(Offence::Stole, Some(Ent::Actor(o))));
            }
        }
        XCls::Give | XCls::Gift | XCls::Lend => {
            if let Some(o) = owner_other {
                if !f.recipient.contains(&o) {
                    out.push(ev(Offence::Stole, Some(Ent::Actor(o))));
                }
            }
        }
        XCls::Unlock => {
            if v.manner == Some(XManner::Pick) {
                let lock_owner = f.patient.iter().find_map(|e| match e {
                    XEnt::Door(d) => x.doors.get(d).and_then(|dd| dd.owner),
                    XEnt::Item(i) => x.items.get(i).and_then(|it| it.owner),
                    _ => None,
                });
                if let Some(o) = lock_owner.filter(|o| *o != me) {
                    out.push(ev(Offence::Trespass, Some(Ent::Actor(o))));
                }
            }
        }
        XCls::Search => {
            for e in &f.patient {
                if let XEnt::Person(p) = e {
                    if !x.asleep.contains(p) && f.manner != Some(XManner::Consent) {
                        out.push(ev(Offence::Insulted, Some(Ent::Actor(*p))));
                    }
                }
            }
        }
        _ => {}
    }
    out
}

/// Seconds and MET of an act (n items / rounds / recipients; failed -> half; refusal without attempt -> 0).
/// The seconds of a door act are those of the actor's body; a missing one is a Gap (s13 1 invariant 7).
pub fn cost(f: &XFrame, x: &XFacts, v: &XVerdict, failed: bool) -> Result<(f64, Met), Gap> {
    let c = class(f.cls);
    if v.refusal.as_ref().is_some_and(|r| !r.attempt) {
        return Ok((0.0, c.met));
    }
    let door_inside = f
        .patient
        .iter()
        .any(|e| matches!(e, XEnt::Door(d) if x.doors.get(d).is_some_and(|dd| dd.inside)));
    let act = match (c.timing, f.cls) {
        (_, XCls::Unlock) if v.manner == Some(XManner::Pick) => None,
        (Some(_), XCls::Lock | XCls::Unlock) if door_inside => Some(TimedAct::Bolt),
        (t, _) => t,
    };
    let mut base = c.base_s;
    if f.cls == XCls::Unlock && v.manner == Some(XManner::Pick) {
        base = PICK_S;
    }
    if f.cls == XCls::Hide && matches!(f.destination, Some(XEnt::OwnBag)) {
        base = 2.0;
    }
    if f.cls == XCls::Search && f.patient.iter().any(|e| matches!(e, XEnt::Person(_))) {
        base = 20.0;
    }
    if f.cls == XCls::Untie && v.manner == Some(XManner::Cut) {
        base = 3.0;
    }
    if f.cls == XCls::Weigh
        && matches!(&f.instrument, Some(XEnt::Item(i)) if x.items.get(i).is_some_and(|it| it.tags.contains("scales")))
    {
        base = 20.0;
    }
    let n = match f.cls {
        XCls::Pack | XCls::Unpack => f.patient.len().max(1) as f64,
        XCls::Haggle => f64::from(ROUNDS),
        XCls::Share => (sharers(f, x).len().saturating_sub(1)).max(1) as f64,
        _ => 1.0,
    };
    let each = match act {
        Some(a) => x
            .timing
            .get(timing_key(a))
            .copied()
            .ok_or_else(|| Gap::new("timing", &[timing_key(a)]))?,
        None => {
            base * if x.manual.is_finite() {
                x.manual.max(1.0)
            } else {
                1.0
            }
        }
    };
    let mut s = each * n;
    if failed {
        s *= 0.5;
    }
    let heavy = f
        .items()
        .iter()
        .any(|i| x.items.get(i).is_some_and(|it| it.mass_kg >= HEAVY_KG));
    Ok((
        r2(s),
        if heavy && c.met == Met::Hands {
            Met::Lifting
        } else {
            c.met
        },
    ))
}

pub(in super::super) fn search_share(d: i8) -> f64 {
    match d {
        3 | 2 => 1.0,
        1 => 0.75,
        -1 => 0.4,
        _ => 0.0,
    }
}
