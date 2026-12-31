//! [NEW] Lowering of the rows of the family journal ('SocEffect') to the closed contract
//! 'we_contracts::effect::Effect' enum, so the world can route each row to the crate that owns its store. A row
//! the contract has no variant for gives None, and the world has its own way for it or records a gap. State flags of an
//! actor (in_water, swept, riding...) have none: an actor carries several at once, each on or off, and
//! 'Effect::EntityState' holds one state per entity.

use crate::common::*;
use we_contracts::effect::{Effect, FactRef, KnowSource, Party, Taken, TextOp, ThingSpec, WoundSpec};
use we_contracts::items::ItemAt;
use we_contracts::keys::{FactId, GoodId, SpecKey, VerbKey};
use we_contracts::makeup::is_food;
use we_contracts::scales::{ItemKind, ItemState, MemorySource, PersonSlot, PlaceSlot, TieScale};
use we_contracts::simple::SimpleValue;
use we_core::id::{ActorId, CreatureId, ItemId, PersonId, PlaceId};
use we_core::time::Span;
use we_core::units::Money;

fn person(a: ActorId) -> Option<PersonId> {
    match a {
        ActorId::Person(p) => Some(p),
        _ => None,
    }
}

fn ent_person(e: &Ent) -> Option<PersonId> {
    e.actor().and_then(person)
}

/// A party of a money / goods transfer (unknown kinds fall to the world outside the economy).
pub fn party_of(e: &Ent) -> Party {
    match e {
        Ent::Place(p) => Party::Place(*p),
        other => ent_person(other).map_or(Party::World, Party::Person),
    }
}

/// Contract tie scale of a family axis (every axis has one).
pub fn tie_scale(a: TieAxis) -> Option<TieScale> {
    Some(match a {
        TieAxis::Respect => TieScale::Respect,
        TieAxis::Grudge => TieScale::Grudge,
        TieAxis::Fear => TieScale::Fear,
        TieAxis::Close => TieScale::Close,
        TieAxis::Trust => TieScale::Trust,
    })
}

/// Milliseconds of a span in minutes or seconds.
fn span_s(s: f64) -> Span {
    Span(if s.is_finite() {
        (s.max(0.0) * 1000.0).round() as i64
    } else {
        0
    })
}

fn slot_person(s: Option<&str>) -> PersonSlot {
    match s {
        Some("belt") => PersonSlot::Belt,
        Some("sheath") => PersonSlot::Sheath,
        Some("bag") | Some("pack") => PersonSlot::Bag,
        Some("worn") => PersonSlot::Worn,
        Some("back") => PersonSlot::Back,
        _ => PersonSlot::Hand,
    }
}

/// Lower one journal row; None = no contract variant, or one that needs the place of the act ('lower_made').
pub fn lower_one(e: &SocEffect) -> Option<Vec<Effect>> {
    Some(match e {
        SocEffect::Time { who, seconds } => vec![Effect::Time {
            who: *who,
            spent: span_s(*seconds),
        }],
        SocEffect::Wound { who, wound } => {
            let who = who.actor()?;
            vec![Effect::Wound {
                who,
                wound: WoundSpec {
                    id: None,
                    part: wound.part,
                    kind: wound.kind,
                    severity: wound.severity.clamp(1, 5),
                    bleed_ml_min: wound.bleed_ml_min.max(0.0),
                    dirty_water: false,
                },
            }]
        }
        SocEffect::Posture { who, to } => vec![Effect::Posture { who: *who, to: *to }],
        SocEffect::Door {
            door: Ent::Door(d),
            to,
            ..
        } => vec![Effect::Door { door: *d, to: *to }],
        SocEffect::Grab { who, target } => vec![Effect::Grab {
            who: *who,
            target: target.actor()?,
            on: true,
        }],
        SocEffect::Tie {
            who,
            toward,
            axis,
            delta,
        } => {
            let (a, b, scale) = (ent_person(who)?, person(*toward)?, tie_scale(*axis)?);
            vec![Effect::Tie {
                a,
                b,
                scale,
                delta: (*delta).clamp(-128, 127) as i8,
            }]
        }
        SocEffect::Mood { who, axis, delta } => vec![Effect::Mood {
            who: ent_person(who)?,
            axis: *axis,
            delta: (*delta).clamp(-1000, 1000) as i16,
        }],
        SocEffect::SkillUsed { who, skill } => vec![Effect::Skill {
            who: person(*who)?,
            skill: *skill,
            mark: false,
        }],
        SocEffect::SkillMark { who, skill, marks } => {
            let p = person(*who)?;
            (0..(*marks).clamp(0, 16))
                .map(|_| Effect::Skill {
                    who: p,
                    skill: *skill,
                    mark: true,
                })
                .collect()
        }
        SocEffect::Money { from, to, amount } => vec![Effect::Money {
            from: party_of(from),
            to: party_of(to),
            amount: Money(i64::from(*amount)),
        }],
        // Food is matter: it changes hands as an item, never as a count. Such a row has no contract form.
        SocEffect::Goods { from, to, good, n } if !is_food(good) => vec![Effect::Thing {
            from: party_of(from),
            to: party_of(to),
            good: GoodId::new(good.clone()).ok()?,
            count: i32::try_from(*n).ok()?,
        }],
        SocEffect::Item {
            item: Ent::Item(id),
            to,
            slot,
            ..
        } => {
            let at = match to {
                Ent::Item(c) => ItemAt::In { container: *c },
                Ent::Place(pl) => ItemAt::Place {
                    slot: if slot.as_deref() == Some("transport") {
                        PlaceSlot::Transport
                    } else {
                        PlaceSlot::Place
                    },
                    holder: *pl,
                    pos: None,
                },
                other => ItemAt::Person {
                    slot: slot_person(slot.as_deref()),
                    holder: other.actor()?,
                },
            };
            vec![Effect::ItemMoved { item: *id, to: at }]
        }
        // A gift, a claim, an abandonment: the item record's owner (REQ-ACTS-2).
        SocEffect::Owner {
            item: Ent::Item(item),
            to,
        } => vec![Effect::ItemOwner {
            item: *item,
            to: *to,
        }],
        // Hiding is a flag of the item record, set and cleared; it is not the thing's open state.
        SocEffect::State {
            who: Ent::Item(i),
            key,
            on,
            vals,
        } if key == "hidden" && vals.is_empty() => vec![Effect::ItemHidden {
            item: *i,
            hidden: *on,
        }],
        SocEffect::Known { who, key, vals } => {
            let fact = FactId::new(key.clone()).ok()?;
            let kind = known_source(key, vals);
            let from = (kind == MemorySource::Heard)
                .then(|| known_teller(key, vals))
                .flatten();
            vec![Effect::Learn {
                who: person(*who)?,
                fact: FactRef {
                    fact,
                    value: known_value(vals)?,
                    topic: None,
                },
                source: KnowSource { kind, from },
            }]
        }
        _ => return None,
    })
}

/// \[NEW\] What a theft or a robbery of this outcome took: the things that change hands (we-sim keeps those that are the
/// victim's), and the money and goods that leave the victim for the offender.
pub fn taken_of(l: &LawEvent, effects: &[SocEffect]) -> Vec<Taken> {
    let mut out: Vec<Taken> = Vec::new();
    if !matches!(l.kind, Offence::Stole | Offence::Robbed) {
        return out;
    }
    let offender = Ent::Actor(l.actor);
    let from_victim = |from: &Ent, to: &Ent| Some(from) == l.victim.as_ref() && *to == offender;
    for e in effects {
        match e {
            SocEffect::Item {
                item: Ent::Item(i),
                to,
                ..
            } if Some(to) != l.victim.as_ref() => {
                let t = Taken::Item(*i);
                if !out.contains(&t) {
                    out.push(t);
                }
            }
            SocEffect::Money { from, to, amount } if *amount > 0 && from_victim(from, to) => {
                out.push(Taken::Money(Money(i64::from(*amount))))
            }
            SocEffect::Goods { from, to, good, n }
                if *n > 0 && !is_food(good) && from_victim(from, to) =>
            {
                // A key that is no good is told by its own row, which has no contract form.
                if let (Ok(good), Ok(count)) = (GoodId::new(good.clone()), i32::try_from(*n)) {
                    out.push(Taken::Good { good, count });
                }
            }
            _ => {}
        }
    }
    out
}

/// The mind's memory source of an act: verb "<family>.<class>", the actor and its person target.
pub fn effect_source(
    verb: &str,
    actor: ActorId,
    target: Option<&Ent>,
) -> Option<we_mind::EffectSource> {
    Some(we_mind::EffectSource {
        verb: VerbKey::new(verb.to_string()).ok()?,
        actor: person(actor)?,
        target: target.and_then(ent_person),
    })
}

/// Planned mass of a thing whose journal row gives no 'mass_kg': all that its material holds. The world makes
/// no more of a thing than there is in 'ThingSpec::from', so this is the sum of 'from', and it is never sent
/// without a material.
const ALL_OF_THE_MATERIAL_KG: f64 = f64::MAX;

/// None = the value has no JSON form (a non-finite number).
fn val_json(v: &Val) -> Option<serde_json::Value> {
    use serde_json::Value as J;
    Some(match v {
        Val::Bool(b) => J::Bool(*b),
        Val::Int(i) => J::from(*i),
        Val::Num(x) => J::Number(serde_json::Number::from_f64(*x)?),
        Val::Text(s) => J::String(s.clone()),
        Val::Ent(e) => J::String(e.fact_word()),
        Val::Ents(es) => J::Array(es.iter().map(|e| J::String(e.fact_word())).collect()),
    })
}

/// Field of a 'Known' row whose key does not say that the fact was heard ("text:<id>", known alike to the
/// one who read it and to those he read it to): the actor who told it, a 'Val::Ent'. It is the source of
/// the fact, not a part of its value.
pub const TOLD_BY: &str = "told_by";

/// Knowledge value of a 'Known' row: true when it carries no fields ('TOLD_BY' aside), else the field map.
/// None when a field is not simple data (a non-finite number): the row is then kept, never told as a bare
/// "true".
pub fn known_value(vs: &Vals) -> Option<SimpleValue> {
    let m: serde_json::Map<String, serde_json::Value> = vs
        .iter()
        .filter(|(k, _)| k.as_str() != TOLD_BY)
        .map(|(k, v)| Some((k.clone(), val_json(v)?)))
        .collect::<Option<_>>()?;
    if m.is_empty() {
        return Some(SimpleValue::flag(true));
    }
    SimpleValue::new(serde_json::Value::Object(m)).ok()
}

/// What follows the prefix of a heard key: "said.<actor>.<what>", "said:<actor>" (a translation, s13 5.3.6)
/// or "gift.<actor>". None: the key is not one of a heard fact.
fn heard_key(key: &str) -> Option<&str> {
    ["said.", "said:", "gift."]
        .into_iter()
        .find_map(|p| key.strip_prefix(p))
}

/// Memory source of a 'Known' row: with 'TOLD_BY' or a heard key ("said.*", "said:*", "gift.*") heard,
/// "reckon:*" or source=inferred inferred, source=guess a guess, any other seen.
pub fn known_source(key: &str, vs: &Vals) -> MemorySource {
    if vs.contains_key(TOLD_BY) {
        return MemorySource::Heard;
    }
    match vs.get("source") {
        Some(Val::Text(s)) if s == "inferred" => return MemorySource::Inferred,
        Some(Val::Text(s)) if s == "guess" => return MemorySource::Guess,
        _ => {}
    }
    if heard_key(key).is_some() {
        MemorySource::Heard
    } else if key.starts_with("reckon:") {
        MemorySource::Inferred
    } else {
        MemorySource::Seen
    }
}

/// Who told a heard fact: the actor in 'TOLD_BY', else the one its key names by the id text ('fact_word') in
/// "said.<actor>.oath", "said:<actor>" or "gift.<actor>". None: the row names nobody.
pub fn known_teller(key: &str, vs: &Vals) -> Option<ActorId> {
    if let Some(v) = vs.get(TOLD_BY) {
        return if let Val::Ent(e) = v { e.actor() } else { None };
    }
    let who = heard_key(key)?.split('.').next()?;
    who.parse::<PersonId>()
        .map(ActorId::Person)
        .or_else(|_| who.parse::<CreatureId>().map(ActorId::Creature))
        .ok()
}

/// Item kind of a made spec ("text", "map", "letter" are texts; "figurine", "mark", "curio" misc).
pub fn made_kind(spec: &str) -> ItemKind {
    match spec {
        "text" | "map" | "letter" | "copy" | "chart" | "tally_stick" => ItemKind::Text,
        "rope" => ItemKind::Rope,
        "tool" => ItemKind::Tool,
        _ => ItemKind::Misc,
    }
}

fn items_of(v: Option<&Val>) -> Vec<ItemId> {
    match v {
        Some(Val::Ent(Ent::Item(i))) => vec![*i],
        Some(Val::Ents(es)) => es
            .iter()
            .filter_map(|e| if let Ent::Item(i) = e { Some(*i) } else { None })
            .collect(),
        _ => Vec::new(),
    }
}

/// \[NEW\] A 'Made' row: words set down on a thing, or a thing made at 'at'. One that names no material of its own is
/// made of 'used', what the act used up as material; the first thing of an act takes it all, a second has nothing left
/// to be made of. None = no such row, no place, or nothing to make it of.
pub fn lower_made(e: &SocEffect, used: &mut Vec<ItemId>, at: Option<PlaceId>) -> Option<Effect> {
    let SocEffect::Made { by, spec, on, vals } = e else {
        return None;
    };
    match on {
        Some(Ent::Item(i)) if made_kind(spec) == ItemKind::Text => Some(Effect::Text {
            who: *by,
            item: *i,
            op: TextOp::Write,
        }),
        Some(_) => None,
        None => {
            let at = at?;
            let own = items_of(vals.get("from"));
            let from = if own.is_empty() { std::mem::take(used) } else { own };
            let mass_kg = match vals.get("mass_kg") {
                Some(Val::Num(m)) if m.is_finite() && *m > 0.0 => *m,
                // Neither a mass nor a material: nothing is made of nothing.
                _ if from.is_empty() => return None,
                _ => ALL_OF_THE_MATERIAL_KG,
            };
            Some(Effect::ItemMade {
                spec: ThingSpec {
                    spec: SpecKey::new(spec.clone()).ok()?,
                    kind: made_kind(spec),
                    mass_kg,
                    from,
                    state: ItemState::default(),
                },
                by: *by,
                at,
            })
        }
    }
}

/// The thing a row says is used up as material.
pub fn used_material(e: &SocEffect) -> Option<ItemId> {
    match e {
        SocEffect::Fx {
            who: Ent::Item(i),
            what,
            key,
            ..
        } if what == "used" && key == "material" => Some(*i),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::scale::Degree;

    fn p(n: u64) -> ActorId {
        ActorId::Person(PersonId(n))
    }
    fn lower_rows(effects: &[SocEffect]) -> Vec<Effect> {
        effects.iter().filter_map(lower_one).flatten().collect()
    }
    fn state(who: Ent, key: &str, on: bool) -> SocEffect {
        SocEffect::State {
            who,
            key: key.into(),
            on,
            vals: Vals::new(),
        }
    }

    #[test]
    fn a_thing_put_in_a_box_lowers_to_item_hidden() {
        use crate::things::{run, Slot, XCls, XEnt, XFacts, XFrame, XItem, FAMILY};
        use we_contracts::scales::ItemSize;
        let (knife, chest) = (ItemId(1), ItemId(2));
        let mut x = XFacts::new(p(1))
            .with(
                knife,
                XItem::new("knife", ItemKind::Tool, Slot::Hand, Ent::Actor(p(1)), 0.2),
            )
            .with(
                chest,
                XItem::new(
                    "chest",
                    ItemKind::Container,
                    Slot::Place,
                    Ent::Place(PlaceId(5)),
                    20.0,
                )
                .sized(ItemSize::Large)
                .as_container(),
            );
        x.place = Some(PlaceId(5));
        x.present = vec![p(1)];
        x.store.open.insert(chest, true);
        let f = XFrame::new(XCls::PutIn, p(1))
            .p(XEnt::Item(knife))
            .dest(XEnt::Item(chest));
        let r = run(
            &f,
            &x,
            &FixedPhysics::degree(Degree::Success),
            &RollCtx::new(FAMILY, "put_in", p(1), None, 1000, 7),
        );
        assert!(r.ok, "{r:?}");
        let low = lower_rows(&r.effects);
        assert!(
            low.contains(&Effect::ItemHidden {
                item: knife,
                hidden: true
            }),
            "{low:?}"
        );
        assert!(
            low.contains(&Effect::ItemMoved {
                item: knife,
                to: ItemAt::In { container: chest }
            }),
            "{low:?}"
        );
        assert!(
            !low.iter()
                .any(|e| matches!(e, Effect::EntityState { .. })),
            "{low:?}"
        );
        // Shown again: the same flag, cleared.
        let low = lower_rows(&[state(Ent::Item(knife), "hidden", false)]);
        assert_eq!(
            low,
            vec![Effect::ItemHidden {
                item: knife,
                hidden: false
            }]
        );
        // How well it is hidden has no contract field.
        let hide = SocEffect::State {
            who: Ent::Item(knife),
            key: "hidden".into(),
            on: true,
            vals: vals(vec![("quality", Val::Int(2))]),
        };
        assert_eq!(lower_one(&hide), None);
    }

    /// A heard fact names who told it, as the store of beliefs asks; a seen one names nobody.
    #[test]
    fn a_heard_fact_names_its_teller() {
        let told = |key: &str| match &lower_one(&SocEffect::Known {
            who: p(1),
            key: key.into(),
            vals: Vals::new(),
        })
        .unwrap()[..]
        {
            [Effect::Learn { source, .. }] => (source.kind, source.from),
            other => panic!("{other:?}"),
        };
        assert_eq!(
            told(&format!("said.{}.oath", p(2))),
            (MemorySource::Heard, Some(p(2)))
        );
        assert_eq!(
            told(&format!("gift.{}", p(3))),
            (MemorySource::Heard, Some(p(3)))
        );
        let beast = ActorId::Creature(CreatureId(4));
        assert_eq!(
            known_teller(&format!("said.{beast}.howl"), &Vals::new()),
            Some(beast)
        );
        assert_eq!(told("said.nobody"), (MemorySource::Heard, None));
        assert_eq!(
            told(&format!("saw.steal.{}", p(2))),
            (MemorySource::Seen, None)
        );
    }

    /// What the knowledge engine writes for the hearer of a spoken translation ("said:<actor>").
    #[test]
    fn a_translation_is_heard_from_the_translator() {
        use crate::knowledge::{run, KCls, KFacts, KFrame, KHearer, FAMILY};
        use we_contracts::scales::LangLevel;
        let mut x = KFacts::human(p(1));
        x.mind.langs = Some(vec![("l1".into(), LangLevel::Fluent)]);
        x.recipient = Some(KHearer {
            id: p(2),
            present: true,
            seen: true,
            hears: None,
            native: "l1".into(),
            langs: Vec::new(),
            skills: Default::default(),
        });
        let f = KFrame::new(KCls::Translate, p(1)).topic("greeting");
        let (_, o) = run(
            &f,
            &x,
            &FixedPhysics::degree(Degree::Success),
            &RollCtx::new(FAMILY, "translate", p(1), None, 1000, 7),
            1.0,
        )
        .unwrap();
        let learned: Vec<Effect> = lower_rows(&o.effects)
            .into_iter()
            .filter(|e| matches!(e, Effect::Learn { .. }))
            .collect();
        let fact = FactRef {
            fact: FactId::new(format!("said:{}", p(1))).unwrap(),
            value: known_value(&vals(vec![("distorted", Val::Bool(false))])).unwrap(),
            topic: None,
        };
        assert_eq!(
            learned,
            vec![Effect::Learn {
                who: PersonId(2),
                fact,
                source: KnowSource {
                    kind: MemorySource::Heard,
                    from: Some(p(1))
                }
            }]
        );
    }

    /// The key of a text is the same for its reader and his hearers: the row says who told it, and the
    /// teller is no part of the value.
    #[test]
    fn a_row_told_by_somebody_is_heard_from_him() {
        let learn = |vs: Vals| match &lower_one(&SocEffect::Known {
            who: p(2),
            key: "text:t5".into(),
            vals: vs,
        })
        .unwrap()[..]
        {
            [Effect::Learn { fact, source, .. }] => (fact.value.clone(), source.kind, source.from),
            other => panic!("{other:?}"),
        };
        let grade = || vals(vec![("grade", Val::Text("ok".into()))]);
        let with_teller = |mut vs: Vals, v: Val| {
            vs.insert(TOLD_BY.into(), v);
            vs
        };
        let me = || Val::Ent(Ent::Actor(p(1)));
        assert_eq!(
            learn(grade()),
            (known_value(&grade()).unwrap(), MemorySource::Seen, None)
        );
        assert_eq!(
            learn(with_teller(grade(), me())),
            (
                known_value(&grade()).unwrap(),
                MemorySource::Heard,
                Some(p(1))
            )
        );
        assert_eq!(
            learn(with_teller(Vals::new(), me())),
            (SimpleValue::flag(true), MemorySource::Heard, Some(p(1)))
        );
        // A teller that is no actor stays unknown, for the knowledge store to refuse; the fact is not "seen".
        assert_eq!(
            learn(with_teller(grade(), Val::Ent(Ent::Item(ItemId(3))))),
            (known_value(&grade()).unwrap(), MemorySource::Heard, None)
        );
    }

    /// What the knowledge engine writes for a text read aloud or translated: the hearer has it from the
    /// actor, while the reader has seen it himself.
    #[test]
    fn a_text_read_or_translated_to_a_hearer_is_heard_from_the_actor() {
        use crate::knowledge::{run, KCls, KEnt, KFacts, KFrame, KHearer, KProp, FAMILY};
        use we_contracts::scales::LangLevel;
        let text = Ent::Item(ItemId(5));
        let mut page = KEnt::thing().prop(KProp::Text);
        page.lang = Some("l1".into());
        let mut x = KFacts::human(p(1)).with(text.clone(), page);
        x.mind.langs = Some(vec![("l1".into(), LangLevel::Fluent)]);
        x.recipient = Some(KHearer {
            id: p(2),
            present: true,
            seen: true,
            hears: None,
            native: "l0".into(),
            langs: Vec::new(),
            skills: Default::default(),
        });
        let learned = |cls: KCls| -> Vec<Effect> {
            let f = KFrame::new(cls, p(1)).patient(text.clone());
            let (_, o) = run(
                &f,
                &x,
                &FixedPhysics::degree(Degree::Success),
                &RollCtx::new(FAMILY, cls.key(), p(1), None, 1000, 7),
                1.0,
            )
            .unwrap();
            lower_rows(&o.effects)
                .into_iter()
                .filter(|e| matches!(e, Effect::Learn { .. }))
                .collect()
        };
        let learn = |who: u64, vs: Vals, kind: MemorySource, from: Option<ActorId>| {
            let fact = FactRef {
                fact: FactId::new(format!("text:{}", Ent::Item(ItemId(5)).fact_word())).unwrap(),
                value: known_value(&vs).unwrap(),
                topic: None,
            };
            Effect::Learn {
                who: PersonId(who),
                fact,
                source: KnowSource { kind, from },
            }
        };
        let grade = || vals(vec![("grade", Val::Text("ok".into()))]);
        assert_eq!(
            learned(KCls::ReadAloud),
            vec![
                learn(2, grade(), MemorySource::Heard, Some(p(1))),
                learn(1, grade(), MemorySource::Seen, None)
            ]
        );
        let plain = vals(vec![("distorted", Val::Bool(false))]);
        assert_eq!(
            learned(KCls::Translate),
            vec![learn(2, plain, MemorySource::Heard, Some(p(1)))]
        );
    }

    #[test]
    fn a_theft_names_what_it_took() {
        let (thief, victim, chest) = (Ent::Actor(p(1)), Ent::Actor(p(2)), Ent::Item(ItemId(9)));
        let item = |i: u64, to: &Ent| SocEffect::Item {
            item: Ent::Item(ItemId(i)),
            from: Some(victim.clone()),
            to: to.clone(),
            slot: None,
        };
        let money = |from: &Ent, to: &Ent, amount: u32| SocEffect::Money {
            from: from.clone(),
            to: to.clone(),
            amount,
        };
        let goods = |from: &Ent, to: &Ent, good: &str, n: u32| SocEffect::Goods {
            from: from.clone(),
            to: to.clone(),
            good: good.into(),
            n,
        };
        let rows = vec![
            item(3, &thief),
            // The same thing goes on into a chest: it is taken once.
            item(3, &chest),
            // Given back to the victim, paid by the thief, nothing, and a key that is no good: not taken.
            item(4, &victim),
            money(&thief, &victim, 5),
            money(&victim, &thief, 0),
            goods(&thief, &victim, "soap", 1),
            goods(&victim, &thief, "Not A Good", 1),
            money(&victim, &thief, 7),
            goods(&victim, &thief, "soap", 2),
            // Food is no counted good: it is taken as a thing.
            goods(&victim, &thief, "bread", 2),
        ];
        let took = vec![
            Taken::Item(ItemId(3)),
            Taken::Money(Money(7)),
            Taken::Good {
                good: GoodId::new("soap").unwrap(),
                count: 2,
            },
        ];
        let law = |kind: Offence| LawEvent::new(kind, p(1), Some(victim.clone()));
        assert_eq!(taken_of(&law(Offence::Stole), &rows), took);
        assert_eq!(taken_of(&law(Offence::Robbed), &rows), took);
        assert_eq!(taken_of(&law(Offence::Struck), &rows), vec![]);
    }

    /// A thing is made of what the act used up, once, and words are set down on the thing that carries them.
    #[test]
    fn a_made_thing_is_made_of_the_used_material() {
        let row = |spec: &str, on: Option<Ent>| SocEffect::Made {
            by: p(1),
            spec: spec.into(),
            on,
            vals: Vals::new(),
        };
        let (wood, at) = (ItemId(3), Some(PlaceId(5)));
        let mut used = vec![wood];
        let made = lower_made(&row("figurine", None), &mut used, at);
        assert!(
            matches!(&made, Some(Effect::ItemMade { spec, .. }) if spec.from == [wood]),
            "{made:?}"
        );
        assert_eq!(lower_made(&row("figurine", None), &mut used, at), None);
        assert_eq!(
            lower_made(&row("letter", Some(Ent::Item(wood))), &mut used, at),
            Some(Effect::Text {
                who: p(1),
                item: wood,
                op: TextOp::Write
            })
        );
    }
}
