//! Tests of the family build and hooks: ownership on handing over, refusals, costs, going, staged acts, lowering and traces.

use super::*;
use crate::paf::{PafFacts, PafFrame, TraceBase, TraceSense};
use crate::staging::Staged;
use we_contracts::acts::{ActFrame, EntityFacts};
use we_contracts::effect::Effect;
use we_contracts::items::ItemAt;
use we_contracts::scales::{EntityKind, FrameSource, PersonSlot};
use we_core::id::{ActorId, ItemId, PersonId, PlaceId};

fn p(n: u64) -> ActorId {
    ActorId::Person(PersonId(n))
}

/// An act of person 1 on item 5 of 'owner' with the class's own plan; 'others' fill the other roles.
fn act_on_item(
    fam: &SocialFamily,
    cls: &str,
    owner: Option<ActorId>,
    others: &[(Role, Ent)],
) -> (Plan, Facts) {
    let thing = Ent::Item(ItemId(5));
    let mut e = we_acts::entity(EntityKind::Thing, &["grabbable"]);
    (e.held, e.mine, e.owner) = (true, owner == Some(p(1)), owner);
    let mut facts = facts_of_me().with_entity(thing.clone(), e);
    let mut roles: BTreeMap<Role, RoleFill> = [(Role::Patient, RoleFill::Entity(thing))]
        .into_iter()
        .collect();
    for (role, who) in others {
        // Person 1 is in the facts already, as Myself.
        if *who != Ent::Actor(p(1)) {
            let kind = if matches!(who, Ent::Actor(_)) {
                EntityKind::Person
            } else {
                EntityKind::Place
            };
            facts = facts.with_entity(who.clone(), we_acts::entity(kind, &["alive"]));
        }
        roles.insert(*role, RoleFill::Entity(who.clone()));
    }
    let id = ClassId::new(format!("{}.{cls}", fam.id.as_str())).unwrap();
    let def = fam.classes().iter().find(|c| c.id == id).unwrap();
    let steps = def
        .plan
        .iter()
        .map(|s| we_acts::Step {
            prim: s.prim,
            roles: roles.clone(),
            work: 1.0,
        })
        .collect();
    (
        Plan {
            frame: ActFrame {
                cls: id,
                lemma: None,
                roles,
                unbound: vec![],
                source: FrameSource::Menu,
            },
            steps,
        },
        facts,
    )
}

/// The contract of an act of person 1: its plan through the core outcome and the family hook.
fn contract_of_plan(fam: &SocialFamily, plan: &Plan, facts: &Facts) -> Vec<Effect> {
    let cat = we_acts::ActsCatalog::standard();
    let ctx = we_acts::OutcomeCtx {
        cat: &cat,
        actor: p(1),
        facts,
        ruling: None,
        place: None,
        n: 1,
    };
    let mut fx = we_acts::outcome(&ctx, plan, None, 1.0).effects;
    fam.outcome_extra(plan, Degree::Critical, facts, p(1), 1, &mut fx);
    we_acts::lower(&fx, facts)
}

/// The contract of an act of person 1 on item 5 of 'owner' with person 2 in 'role'.
fn contract_of(fam: &SocialFamily, cls: &str, owner: ActorId, role: Role) -> Vec<Effect> {
    let (plan, facts) = act_on_item(fam, cls, Some(owner), &[(role, Ent::Actor(p(2)))]);
    contract_of_plan(fam, &plan, &facts)
}

/// Person 1 handing item 5 (his own, or person 3's) to person 2 as a class of the things family.
fn hand_over(cls: &str, own: bool) -> Vec<Effect> {
    contract_of(
        &SocialFamily::things().unwrap(),
        cls,
        p(if own { 1 } else { 3 }),
        Role::Recipient,
    )
}

/// The hands item 5 goes to and the owners it gets, in order.
fn moves_and_owners(fx: &[Effect]) -> (Vec<ActorId>, Vec<Option<ActorId>>) {
    let to = fx.iter().filter_map(|e| match e {
        Effect::ItemMoved {
            item: ItemId(5),
            to:
                ItemAt::Person {
                    slot: PersonSlot::Hand,
                    holder,
                },
        } => Some(*holder),
        _ => None,
    });
    let owners = fx.iter().filter_map(|e| match e {
        Effect::ItemOwner {
            item: ItemId(5),
            to,
        } => Some(*to),
        _ => None,
    });
    (to.collect(), owners.collect())
}

/// s13 6.3.3: the buyer has the thing and owns it, whoever sells it and however the frame names him; a
/// sale goes the other way. A purchase from nobody moves nothing.
#[test]
fn a_bought_thing_comes_to_the_buyer() {
    let things = SocialFamily::things().unwrap();
    for role in [Role::Recipient, Role::Source] {
        let fx = contract_of(&things, "buy", p(2), role);
        assert_eq!(
            moves_and_owners(&fx),
            (vec![p(1)], vec![Some(p(1))]),
            "{role:?}: {fx:?}"
        );
    }
    let fx = contract_of(&things, "buy", p(2), Role::Destination);
    assert_eq!(moves_and_owners(&fx), (vec![], vec![]), "{fx:?}");
    let fx = contract_of(&things, "sell", p(1), Role::Recipient);
    assert_eq!(
        moves_and_owners(&fx),
        (vec![p(2)], vec![Some(p(2))]),
        "{fx:?}"
    );
}

/// DECISIONS 64: a door act by the class table takes the class seconds times 'manual', a key in a lock too;
/// talk does not wait for the hands.
#[test]
fn poor_hands_slow_a_key_in_a_lock_as_they_slow_a_door() {
    let things = SocialFamily::things().unwrap();
    for (cls, slowed) in [
        ("open", 2.0),
        ("close", 2.0),
        ("lock", 2.0),
        ("unlock", 2.0),
        ("tie", 2.0),
        ("borrow", 1.0),
    ] {
        let (plan, mut facts) = act_on_item(&things, cls, Some(p(1)), &[]);
        let sound = things.cost_extra(&plan, &facts, 999.0);
        assert_eq!(
            sound,
            things.meta(&plan.frame.cls).unwrap().seconds,
            "{cls}"
        );
        facts.body.manual = 2.0;
        assert_eq!(
            things.cost_extra(&plan, &facts, 999.0),
            slowed * sound,
            "{cls}"
        );
    }
}

/// s13 6.3.1 'source_here', 'seller_has': a purchase that names no person as the seller, or a thing that
/// is not the named seller's, is refused with the reason, and moves nothing.
#[test]
fn a_purchase_needs_a_seller_whose_thing_it_is() {
    let things = SocialFamily::things().unwrap();
    let cat = we_acts::ActsCatalog::standard();
    let (me, seller, third) = (Ent::Actor(p(1)), Ent::Actor(p(2)), Ent::Actor(p(3)));
    let shop = Ent::Place(PlaceId(5));
    let cases: Vec<(Option<ActorId>, Vec<(Role, Ent)>, Option<Role>)> = vec![
        (Some(p(2)), vec![(Role::Recipient, seller.clone())], None),
        (Some(p(2)), vec![(Role::Source, seller.clone())], None),
        // Bought from its owner for somebody else.
        (
            Some(p(3)),
            vec![(Role::Recipient, seller.clone()), (Role::Source, third)],
            None,
        ),
        // Nobody sells it: no role, a shop, the buyer himself.
        (Some(p(2)), vec![], Some(Role::Recipient)),
        (
            Some(p(2)),
            vec![(Role::Source, shop.clone())],
            Some(Role::Recipient),
        ),
        (
            Some(p(2)),
            vec![(Role::Recipient, shop)],
            Some(Role::Recipient),
        ),
        (
            Some(p(1)),
            vec![(Role::Recipient, me)],
            Some(Role::Recipient),
        ),
        // Not the seller's: a third person's, nobody's, the buyer's own.
        (
            Some(p(3)),
            vec![(Role::Recipient, seller.clone())],
            Some(Role::Patient),
        ),
        (
            None,
            vec![(Role::Recipient, seller.clone())],
            Some(Role::Patient),
        ),
        (
            Some(p(1)),
            vec![(Role::Recipient, seller)],
            Some(Role::Patient),
        ),
    ];
    for (owner, others, lacks) in cases {
        let (plan, facts) = act_on_item(&things, "buy", owner, &others);
        let core = we_acts::judge(&cat, &plan, &facts);
        assert!(core.ok, "the core does not know the seller: {core:?}");
        let r = things.judge_extra(&plan, &facts, &core).unwrap();
        let want = lacks.map(|role| (RefuseReason::ThingNone, Some(role)));
        assert_eq!(
            (!r.ok).then_some((r.reason.unwrap_or(RefuseReason::Unclear), r.role)),
            want,
            "{owner:?} {others:?}"
        );
        let got = moves_and_owners(&contract_of_plan(&things, &plan, &facts));
        let bought = if lacks.is_none() {
            (vec![p(1)], vec![Some(p(1))])
        } else {
            (vec![], vec![])
        };
        assert_eq!(got, bought, "{owner:?} {others:?}");
    }
    // Only a purchase asks for a seller: the actor sells his own thing.
    let (plan, facts) = act_on_item(
        &things,
        "sell",
        Some(p(1)),
        &[(Role::Recipient, Ent::Actor(p(2)))],
    );
    assert!(
        things
            .judge_extra(&plan, &facts, &we_acts::judge(&cat, &plan, &facts))
            .unwrap()
            .ok
    );
}

/// s11 3.3, PY-BUG-4 and PY-BUG-10: a name that resolved to nothing is refused as not seen, though no
/// step reads its role; a text role names nobody.
#[test]
fn an_unresolved_name_is_not_seen() {
    use we_contracts::acts::Unbound;
    let cat = we_acts::ActsCatalog::standard();
    let judged = |fam: &SocialFamily, cls: &str, unbound: Vec<Unbound>| {
        let (mut plan, facts) = act_on_item(fam, cls, Some(p(1)), &[]);
        plan.frame.unbound = unbound;
        let core = we_acts::judge(&cat, &plan, &facts);
        assert!(core.ok, "{cls}: {core:?}");
        let r = fam.judge_extra(&plan, &facts, &core).unwrap();
        (r.ok, r.reason, r.role)
    };
    let paf = SocialFamily::play_art_faith().unwrap();
    let unseen = |role| (false, Some(RefuseReason::ThingNotSeen), role);
    assert_eq!(
        judged(
            &paf,
            "contest",
            vec![Unbound::role(Role::Recipient, "ghost")]
        ),
        unseen(Some(Role::Recipient))
    );
    assert_eq!(
        judged(&paf, "contest", vec![Unbound::any("ghost")]),
        unseen(None)
    );
    assert_eq!(
        judged(&paf, "contest", vec![Unbound::role(Role::Topic, "ghost")]),
        (true, None, None)
    );
    assert_eq!(judged(&paf, "contest", vec![]), (true, None, None));
}

/// s13 6.3.5 'sell': the owner of a thing somebody else sells is robbed; society never forbids it.
#[test]
fn selling_a_thing_of_somebody_else_is_a_theft_from_the_owner() {
    let things = SocialFamily::things().unwrap();
    let cat = we_acts::ActsCatalog::standard();
    let buyer = [(Role::Recipient, Ent::Actor(p(2)))];
    let quals = |cls: &str, owner: Option<ActorId>, agreed: bool| {
        let (plan, mut facts) = act_on_item(&things, cls, owner, &buyer);
        if agreed {
            facts.consent.extend(owner);
        }
        let r = things
            .judge_extra(&plan, &facts, &we_acts::judge(&cat, &plan, &facts))
            .unwrap();
        assert!(r.ok, "{cls} {owner:?}: {r:?}");
        r.quals
    };
    assert_eq!(
        quals("sell", Some(p(3)), false),
        vec![we_acts::Offence {
            kind: OffenceKind::Stole,
            victim: p(3),
            item: Some(ItemId(5))
        }]
    );
    // His own thing, nobody's, the buyer's, and one its owner agreed to sell.
    for (owner, agreed) in [
        (Some(p(1)), false),
        (None, false),
        (Some(p(2)), false),
        (Some(p(3)), true),
    ] {
        assert_eq!(quals("sell", owner, agreed), vec![], "{owner:?} {agreed}");
    }
    // The buyer of the seller's thing steals nothing.
    assert_eq!(quals("buy", Some(p(2)), false), vec![]);
}

/// Owner, 26 Dec 2026: who can walk arrives, at any dice; legs that do not carry him are the named cause that
/// stops him. Running is still rolled, and its fall hurts a leg.
#[test]
fn plain_going_is_not_rolled() {
    use we_acts::{
        ActWound, ActsStore, AttemptCtx, Families, FixedRoller, JudgeRules, Rolled, WoundSite,
    };
    use we_contracts::scales::Feel;
    let motion = SocialFamily::motion().unwrap();
    let mut families = Families::new();
    families.register(&motion).unwrap();
    let cat = families.catalog().unwrap();
    let away = Ent::Place(PlaceId(6));
    let facts = facts_of_me().with_entity(away.clone(), we_acts::entity(EntityKind::Place, &[]));
    let roller = FixedRoller(Rolled::Degree(Degree::Fumble));
    let ctx = AttemptCtx {
        cat: &cat,
        families: &families,
        rules: JudgeRules::default(),
        now: we_core::time::Instant::at_minute(100),
        step_s: None,
        roller: &roller,
        observers: &[],
    };
    let go = |cls: &str, facts: &Facts| {
        let frame = ActFrame {
            cls: ClassId::new(format!("motion.{cls}")).unwrap(),
            lemma: None,
            roles: [(Role::Destination, RoleFill::Entity(away.clone()))]
                .into_iter()
                .collect(),
            unbound: vec![],
            source: FrameSource::Free,
        };
        ActsStore::new().attempt(
            &ctx,
            &mut we_core::id::IdAlloc::default(),
            p(1),
            facts,
            &frame,
        )
    };
    let mut lame = facts.clone();
    lame.body.speed_m_s = Some(0.0);
    for cls in ["walk", "travel", "approach", "retreat", "carry"] {
        let rep = go(cls, &facts);
        assert_eq!(
            (
                rep.observation.done,
                rep.observation.feel,
                rep.ledger.degree
            ),
            (true, Feel::Done, None),
            "{cls}: {rep:?}"
        );
        assert!(
            rep.contract
                .iter()
                .any(|e| matches!(e, Effect::Move { .. })),
            "{cls}: {:?}",
            rep.contract
        );
        let rep = go(cls, &lame);
        assert_eq!(
            rep.observation.refused.map(|r| r.reason),
            Some(RefuseReason::BodyPosture),
            "{cls}"
        );
    }
    let rep = go("run", &facts);
    assert_eq!(
        (rep.observation.done, rep.observation.feel),
        (false, Feel::Hurt)
    );
    assert!(
        rep.effects.iter().any(|e| matches!(
            e,
            ActEffect::Wound {
                kind: ActWound::Bruise,
                site: WoundSite::Leg,
                ..
            }
        )),
        "{:?}",
        rep.effects
    );
}

/// An agreement about a thing hands nothing over and passes no owner (s13 7).
#[test]
fn negotiating_over_a_thing_moves_nothing() {
    let talk = SocialFamily::talk().unwrap();
    for owner in [p(1), p(3)] {
        let fx = contract_of(&talk, "negotiate", owner, Role::Recipient);
        assert_eq!(moves_and_owners(&fx), (vec![], vec![]), "{owner:?}: {fx:?}");
    }
}

#[test]
fn only_a_gift_of_an_own_thing_passes_its_owner() {
    // s13 6.3.7 'keep_owner', 6.4 "gift moves owner", "lend keeps owner".
    for (cls, own, owner) in [
        ("gift", true, Some(p(2))),
        ("gift", false, None),
        ("lend", true, None),
        ("lend", false, None),
        ("give", true, None),
        ("give", false, None),
        ("return", true, None),
        ("return", false, None),
    ] {
        let fx = hand_over(cls, own);
        let moved = fx.iter().filter(|e| matches!(e, Effect::ItemMoved { item: ItemId(5), to: ItemAt::Person { holder, .. } } if *holder == p(2))).count();
        assert_eq!(moved, 1, "{cls} own={own}: {fx:?}");
        let owners: Vec<Option<ActorId>> = fx
            .iter()
            .filter_map(|e| {
                if let Effect::ItemOwner { to, .. } = e {
                    Some(*to)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            owners,
            owner.map(Some).into_iter().collect::<Vec<_>>(),
            "{cls} own={own}: {fx:?}"
        );
    }
}

#[test]
fn the_class_table_and_the_things_engine_agree_on_the_owner() {
    // s13 6.3.7: the engine passes the owner of an own thing in exactly the handing classes whose
    // adapter does not keep it.
    use crate::things::{run, Slot, XCls, XEnt, XFacts, XFrame, XItem};
    use we_contracts::scales::ItemKind;
    let fam = SocialFamily::things().unwrap();
    for c in [XCls::Give, XCls::Gift, XCls::Lend, XCls::Return] {
        let knife =
            XItem::new("knife", ItemKind::Tool, Slot::Hand, Ent::Actor(p(1)), 0.2).owned(p(1));
        let mut x = XFacts::new(p(1)).with(ItemId(5), knife);
        x.place = Some(PlaceId(5));
        x.present = vec![p(1), p(2)];
        let f = XFrame::new(c, p(1)).p(XEnt::Item(ItemId(5))).to(p(2));
        let r = run(
            &f,
            &x,
            &FixedPhysics::degree(Degree::Success),
            &RollCtx::new(THINGS, c.key(), p(1), None, 1000, 7),
        );
        assert!(r.ok, "{}: {r:?}", c.key());
        let passed = r
            .effects
            .iter()
            .any(|e| matches!(e, SocEffect::Owner { .. }));
        let m = fam
            .meta(&ClassId::new(format!("{THINGS}.{}", c.key())).unwrap())
            .unwrap();
        assert_eq!(passed, !m.keep_owner, "{}: {:?}", c.key(), r.effects);
    }
}

/// A staged act of person 1 through the outcome hook at a degree: the contract effects the world gets
/// from the pipeline, and the rows of the typed outcome that 'lower_act' leaves to it.
fn staged_run(fam: &SocialFamily, s: Staged, degree: Degree) -> (Vec<Effect>, Vec<SocEffect>) {
    let c = fam.stage(s).unwrap();
    let plan = Plan {
        frame: ActFrame {
            cls: c.clone(),
            lemma: None,
            roles: BTreeMap::new(),
            unbound: vec![],
            source: FrameSource::Menu,
        },
        steps: vec![],
    };
    let facts = facts_of_me();
    let mut out = Vec::new();
    fam.outcome_extra(&plan, degree, &facts, p(1), 7, &mut out);
    let o = fam.take_outcome(p(1), &c).unwrap().outcome.unwrap();
    (
        we_acts::lower(&out, &facts),
        o.effects
            .into_iter()
            .filter(|e| lower_act(e).is_none())
            .collect(),
    )
}

/// Person 1 buying (for 4 coins) or stealing item 5, a knife of person 2.
fn staged_knife(cls: crate::things::XCls) -> Staged {
    use crate::things::{Slot, XCls, XEnt, XFacts, XFrame, XItem};
    use we_contracts::scales::ItemKind;
    let here = PlaceId(5);
    let (slot, holder) = if cls == XCls::Buy {
        (Slot::Hand, Ent::Actor(p(2)))
    } else {
        (Slot::Place, Ent::Place(here))
    };
    let mut x = XFacts::new(p(1)).with(
        ItemId(5),
        XItem::new("knife", ItemKind::Tool, slot, holder, 0.2).owned(p(2)),
    );
    x.place = Some(here);
    x.present = vec![p(1), p(2)];
    x.cash.insert(p(1), 10);
    x.prices.insert("knife".into(), 4);
    let mut f = XFrame::new(cls, p(1)).p(XEnt::Item(ItemId(5)));
    if cls == XCls::Buy {
        f = f.src(XEnt::Person(p(2))).amount(4);
    }
    Staged::Things {
        f,
        x,
        roll: RollCtx::new(THINGS, cls.key(), p(1), None, 1000, 7),
    }
}

/// The typed engine alone judges a staged act of things: it asks for the hand of a thief, and a purchase is
/// no theft, whatever the core tagged. Without a staging the core judges.
#[test]
fn a_staged_act_of_things_is_judged_by_its_engine_alone() {
    use crate::things::XCls;
    let things = SocialFamily::things().unwrap();
    let tagged = ActRuling {
        quals: vec![we_acts::Offence {
            kind: OffenceKind::Stole,
            victim: p(2),
            item: Some(ItemId(5)),
        }],
        ..ActRuling::allow()
    };
    for (cls, skill) in [(XCls::Buy, None), (XCls::Steal, Some(SkillId::STEALTH))] {
        let (plan, facts) = act_on_item(
            &things,
            cls.key(),
            Some(p(2)),
            &[(Role::Recipient, Ent::Actor(p(2)))],
        );
        assert!(!things.judges_alone(&plan, &facts), "{}", cls.key());
        assert_eq!(
            things.judge_extra(&plan, &facts, &tagged).unwrap().quals,
            tagged.quals,
            "{}",
            cls.key()
        );
        things.stage(staged_knife(cls)).unwrap();
        assert!(things.judges_alone(&plan, &facts), "{}", cls.key());
        let r = things.judge_extra(&plan, &facts, &tagged).unwrap();
        assert!(r.ok, "{}: {r:?}", cls.key());
        assert_eq!((r.skill, r.quals), (skill, vec![]), "{}", cls.key());
    }
}

/// The result of a staged act of things is the typed outcome, whole: the core steps leave only the time, the
/// used skill and the signals, and no row of the typed outcome goes twice.
#[test]
fn a_staged_purchase_leaves_its_rows_to_the_typed_outcome() {
    let things = SocialFamily::things().unwrap();
    let c = things
        .stage(staged_knife(crate::things::XCls::Buy))
        .unwrap();
    let (plan, facts) = act_on_item(
        &things,
        "buy",
        Some(p(2)),
        &[(Role::Recipient, Ent::Actor(p(2)))],
    );
    let used = ActEffect::SkillUsed {
        who: p(1),
        skill: SkillId::PERSUASION,
    };
    let thing = Ent::Item(ItemId(5));
    let mut out = vec![
        used.clone(),
        ActEffect::MoveEntity {
            entity: thing.clone(),
            to: MoveTo::WithActor(p(2)),
        },
        ActEffect::Hold {
            who: p(1),
            entity: thing.clone(),
        },
    ];
    things.outcome_extra(&plan, Degree::Success, &facts, p(1), 7, &mut out);
    assert_eq!(out, vec![used]);
    let o = things.take_outcome(p(1), &c).unwrap().outcome.unwrap();
    assert!(
        o.effects.contains(&SocEffect::Owner {
            item: thing,
            to: Some(p(1))
        }),
        "{o:?}"
    );
    assert!(
        o.effects.contains(&SocEffect::Money {
            from: Ent::Actor(p(1)),
            to: Ent::Actor(p(2)),
            amount: 4
        }),
        "{o:?}"
    );
}

/// Of the core steps of a staged talk the debts and the passing of things go; the rest stays.
#[test]
fn a_staged_talk_moves_nothing_by_the_core_steps() {
    use crate::talk::{TActor, TCls, TFacts, TFrame, TRecipient};
    let talk = SocialFamily::talk().unwrap();
    let mut x = TFacts::new(TActor::person(p(1)));
    x.recipient = Some(TRecipient::near(p(2)));
    let s = Staged::Talk {
        f: TFrame::new(TCls::Insult, p(1), Some(p(2))),
        x,
        roll: RollCtx::new(TALK, "insult", p(1), None, 1000, 7),
    };
    assert!(!s.alone());
    talk.stage(s).unwrap();
    let (plan, facts) = act_on_item(&talk, "insult", Some(p(1)), &[]);
    let thing = Ent::Item(ItemId(5));
    let hold = ActEffect::Hold {
        who: p(1),
        entity: thing.clone(),
    };
    let mut out = vec![
        hold.clone(),
        ActEffect::Obligation {
            from: p(1),
            to: None,
            topic: None,
        },
        ActEffect::MoveEntity {
            entity: thing.clone(),
            to: MoveTo::WithActor(p(2)),
        },
        ActEffect::OwnerChange {
            entity: thing,
            to: Ent::Actor(p(2)),
        },
    ];
    talk.outcome_extra(&plan, Degree::Success, &facts, p(1), 7, &mut out);
    assert!(out.contains(&hold), "{out:?}");
    assert!(
        !out.iter().any(|e| matches!(
            e,
            ActEffect::Obligation { .. }
                | ActEffect::MoveEntity { .. }
                | ActEffect::OwnerChange { .. }
        )),
        "{out:?}"
    );
}

/// A lesson is an act of speech, not of looking.
#[test]
fn a_lesson_is_spoken() {
    let fam = SocialFamily::knowledge().unwrap();
    let teach = fam
        .classes()
        .iter()
        .find(|c| c.id.as_str() == "knowledge.teach")
        .unwrap();
    assert_eq!(
        teach.plan.iter().map(|s| s.prim).collect::<Vec<_>>(),
        vec![Prim::Say]
    );
}

fn plain(who: Ent, key: &str) -> SocEffect {
    SocEffect::State {
        who,
        key: key.into(),
        on: true,
        vals: Vals::new(),
    }
}

/// The stake of a staged game goes with the act's own effects: into the winner's hand, and his unless it
/// was a third person's.
#[test]
fn a_staged_game_hands_the_stake_over_in_the_pipeline() {
    let fam = SocialFamily::play_art_faith().unwrap();
    for (owner, degree, winner, owners) in [
        (p(1), Degree::Failure, p(2), vec![Some(p(2))]),
        (p(3), Degree::Failure, p(2), vec![]),
        (p(1), Degree::Success, p(1), vec![Some(p(1))]),
    ] {
        let stake = Ent::Item(ItemId(5));
        let mut f = PafFrame::new("dice", p(1));
        f.recipient = Some(p(2));
        f.material = Some(stake.clone());
        let mut x = PafFacts {
            partners: Some(vec![p(2)]),
            ..PafFacts::default()
        };
        x.owners.insert(stake, owner);
        let (fx, left) = staged_run(
            &fam,
            Staged::Paf {
                f,
                x,
                roll: RollCtx::new(PAF, "dice", p(1), None, 1000, 7),
            },
            degree,
        );
        assert_eq!(
            moves_and_owners(&fx),
            (vec![winner], owners),
            "{owner:?} {degree:?}: {fx:?}"
        );
        assert!(
            !left
                .iter()
                .any(|e| matches!(e, SocEffect::Item { .. } | SocEffect::Owner { .. })),
            "{left:?}"
        );
    }
}

#[test]
fn lower_act_hands_over_only_into_the_hand() {
    let row = |to: Ent, slot: Option<&str>| {
        lower_act(&SocEffect::Item {
            item: Ent::Item(ItemId(5)),
            from: None,
            to,
            slot: slot.map(str::to_string),
        })
    };
    let handed = Some(ActEffect::MoveEntity {
        entity: Ent::Item(ItemId(5)),
        to: MoveTo::At(Ent::Actor(p(2))),
    });
    assert_eq!(row(Ent::Actor(p(2)), Some("hand")), handed);
    assert_eq!(row(Ent::Actor(p(2)), None), handed);
    assert_eq!(row(Ent::Actor(p(2)), Some("bag")), None);
    assert_eq!(row(Ent::Place(PlaceId(5)), None), None);
}

#[test]
fn a_staged_ford_fumble_keeps_every_flag_of_the_actor() {
    use crate::motion::{EntKind, MActor, MCls, MFacts, MFrame, PEnt};
    let mut zone = PEnt::new(EntKind::Zone, Ent::Item(ItemId(1))).at(10.0);
    (zone.depth_m, zone.flow_ms, zone.crossing_m) = (Some(0.5), Some(0.2), Some(20.0));
    let s = Staged::Motion {
        f: MFrame::new(MCls::Ford, p(1)).dest(Ent::Item(ItemId(1))),
        x: MFacts::new(MActor::human(p(1))).with(zone),
        roll: RollCtx::new(MOTION, "ford", p(1), None, 1000, 7),
    };
    let (fx, left) = staged_run(&SocialFamily::motion().unwrap(), s, Degree::Fumble);
    // One open state per entity: "swept" would have replaced "in_water".
    assert!(
        !fx.iter().any(|e| matches!(e, Effect::EntityState { .. })),
        "{fx:?}"
    );
    for key in ["in_water", "swept"] {
        assert!(
            left.contains(&plain(Ent::Actor(p(1)), key)),
            "{key}: {left:?}"
        );
    }
}

#[test]
fn a_staged_put_in_leaves_the_hidden_flag_to_the_item_record() {
    use crate::things::{Slot, XCls, XEnt, XFacts, XFrame, XItem};
    use we_contracts::scales::{ItemKind, ItemSize};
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
    let s = Staged::Things {
        f,
        x,
        roll: RollCtx::new(THINGS, "put_in", p(1), None, 1000, 7),
    };
    let (fx, left) = staged_run(&SocialFamily::things().unwrap(), s, Degree::Success);
    assert!(
        !fx.iter().any(|e| matches!(e, Effect::EntityState { .. })),
        "{fx:?}"
    );
    assert!(
        left.contains(&plain(Ent::Item(knife), "hidden")),
        "{left:?}"
    );
}

#[test]
fn lower_act_learns_only_a_bare_fact_that_was_seen() {
    use we_acts::outcome::KnowRef;
    let row = |key: &str, vals: Vals| SocEffect::Known {
        who: p(1),
        key: key.into(),
        vals,
    };
    assert_eq!(
        lower_act(&row("item:i5", Vals::new())),
        Some(ActEffect::Learn {
            who: p(1),
            about: KnowRef::Topic("item:i5".into())
        })
    );
    // The fields of the mark, the hearing and the reckoning have no place in a 'Learn'.
    assert_eq!(
        lower_act(&row(
            "mark:i5",
            vals(vec![("kind", Val::Text("notch".into()))])
        )),
        None
    );
    assert_eq!(
        lower_act(&row(&format!("said.{}.oath", p(2)), Vals::new())),
        None
    );
    assert_eq!(lower_act(&row("reckon:area", Vals::new())), None);
}

#[test]
fn lower_act_keeps_a_state_with_values() {
    let row = |key: &str, vals: Vals| SocEffect::State {
        who: Ent::Item(ItemId(2)),
        key: key.into(),
        on: true,
        vals,
    };
    assert!(matches!(
        lower_act(&row("stolen", Vals::new())),
        Some(ActEffect::StateChange { .. })
    ));
    // The thief, the rope or the height has no place in a StateChange: the row stays in the typed
    // outcome, where the world reports it.
    assert_eq!(
        lower_act(&row(
            "stolen",
            vals(vec![
                ("by", Val::Ent(Ent::Actor(p(1)))),
                ("minute", Val::Int(5))
            ])
        )),
        None
    );
    assert_eq!(
        lower_act(&row(
            "tied",
            vals(vec![
                ("rope", Val::Ent(Ent::Item(ItemId(3)))),
                ("knot", Val::Int(1))
            ])
        )),
        None
    );
    assert_eq!(
        lower_act(&row("elevated_m", vals(vec![("m", Val::Num(0.0))]))),
        None
    );
}

#[test]
fn a_bad_trace_key_of_a_class_or_a_variant_fails_the_build() {
    let good = crate::paf::class("offering").unwrap();
    assert!(SocialFamily::paf_of(std::slice::from_ref(good)).is_ok());
    let mut c = good.clone();
    c.variants.get_mut("burn").unwrap().traces = Some(vec!["ash".into(), "smoke smell".into()]);
    let e = SocialFamily::paf_of(&[c]).unwrap_err();
    assert!(
        e.contains("offering/burn") && e.contains("smoke smell"),
        "{e}"
    );
    let mut c = good.clone();
    c.traces = vec!["Not A Key".into()];
    let e = SocialFamily::paf_of(&[c]).unwrap_err();
    assert!(e.contains("Not A Key"), "{e}");
}

/// A key that is a valid 'TraceKey' and has no row in the trace table (a misspelling) is refused at the
/// build; it would be laid with a guessed sense and life.
#[test]
fn a_trace_without_a_table_row_fails_the_build() {
    let good = crate::paf::class("offering").unwrap();
    assert!(TraceKey::new("smoke_smel").is_ok());
    let mut c = good.clone();
    c.variants.get_mut("burn").unwrap().traces = Some(vec!["ash".into(), "smoke_smel".into()]);
    let e = SocialFamily::paf_of(&[c]).unwrap_err();
    assert!(
        e.contains("offering/burn") && e.contains("smoke_smel"),
        "{e}"
    );
    let mut c = good.clone();
    c.traces = vec!["smoke_smel".into()];
    let e = SocialFamily::paf_of(&[c]).unwrap_err();
    assert!(e.contains("offering") && e.contains("smoke_smel"), "{e}");
}

/// Generic facts of an act of person 1 at place 5.
fn facts_of_me() -> Facts {
    let me = EntityFacts {
        kind: EntityKind::Myself,
        words: vec![],
        props: vec![],
        reach: true,
        held: false,
        mass_kg: None,
        owner: None,
        state: None,
        mine: true,
        item_kind: None,
    };
    let mut facts = we_acts::human_facts().with_entity(Ent::Actor(p(1)), me);
    facts.place.id = Some(PlaceId(5));
    facts
}

/// The traces the outcome hook lays for a staged play/art/faith act of person 1 at place 5; the typed
/// facts do not name the place, so it comes from the generic facts.
fn staged_traces(cls: &str, manner: Option<&str>) -> Vec<ActEffect> {
    let fam = SocialFamily::play_art_faith().unwrap();
    let mut f = PafFrame::new(cls, p(1));
    f.manner = manner.map(str::to_string);
    let c = fam
        .stage(Staged::Paf {
            f,
            x: PafFacts::default(),
            roll: RollCtx::new(PAF, cls, p(1), None, 1000, 7),
        })
        .unwrap();
    let plan = Plan {
        frame: ActFrame {
            cls: c,
            lemma: None,
            roles: BTreeMap::new(),
            unbound: vec![],
            source: FrameSource::Menu,
        },
        steps: vec![],
    };
    let mut out = Vec::new();
    fam.outcome_extra(&plan, Degree::Success, &facts_of_me(), p(1), 7, &mut out);
    out.retain(|e| matches!(e, ActEffect::Trace { .. }));
    out
}

#[test]
fn a_staged_act_lays_its_exact_trace_keys() {
    // REQ-TRACEKEY on the path the world runs: the exact key, not the key of the coarse kind.
    let trace = |key: &str, kind: TraceKind, base: TraceBase| ActEffect::Trace {
        place: Some(PlaceId(5)),
        kind,
        key: TraceKey::new(key).unwrap(),
        channel: we_acts::trace::channel_of(kind),
        by: p(1),
        life: Some(Span((base.life_min() * 60_000.0) as i64)),
    };
    assert_eq!(
        staged_traces("dance", None),
        vec![trace(
            "trampled",
            TraceKind::Footprint,
            TraceBase::Footprint
        )]
    );
    // The variant's own list, not the class's (which is empty).
    assert_eq!(
        staged_traces("offering", Some("burn")),
        vec![
            trace("ash", TraceKind::Ash, TraceBase::Ash),
            trace("smoke_smell", TraceKind::Smell, TraceBase::Smell)
        ]
    );
}

/// ACTS-2: the outcome hook runs the staging of the actor it is told, also when the facts have no
/// Myself entity and the core outcome is empty, and leaves the staging of anybody else alone.
#[test]
fn a_staged_act_runs_for_the_actor_of_the_hook() {
    let fam = SocialFamily::play_art_faith().unwrap();
    let c = fam
        .stage(Staged::Paf {
            f: PafFrame::new("dance", p(1)),
            x: PafFacts::default(),
            roll: RollCtx::new(PAF, "dance", p(1), None, 1000, 7),
        })
        .unwrap();
    let plan = Plan {
        frame: ActFrame {
            cls: c.clone(),
            lemma: None,
            roles: BTreeMap::new(),
            unbound: vec![],
            source: FrameSource::Menu,
        },
        steps: vec![],
    };
    let bare = we_acts::human_facts();
    assert_eq!(bare.myself(), None);
    let traces_by = |actor: ActorId| -> Vec<ActorId> {
        let mut out = Vec::new();
        fam.outcome_extra(&plan, Degree::Success, &bare, actor, 7, &mut out);
        out.into_iter()
            .filter_map(|e| {
                if let ActEffect::Trace { by, .. } = e {
                    Some(by)
                } else {
                    None
                }
            })
            .collect()
    };
    // Person 2 dances by the class table: the staged dance is not his.
    assert_eq!(traces_by(p(2)), vec![p(2)]);
    assert!(fam.take_outcome(p(2), &c).is_none());
    assert!(fam.staged(p(1), &c).is_some());
    assert_eq!(traces_by(p(1)), vec![p(1)]);
    assert!(fam.staged(p(1), &c).is_none());
    assert!(fam.take_outcome(p(1), &c).unwrap().outcome.is_some());
}

/// ACTS-2: the bought thing comes to the actor of the hook, also when the facts have no Myself entity.
#[test]
fn a_bought_thing_comes_to_the_actor_of_the_hook() {
    let things = SocialFamily::things().unwrap();
    let (plan, mut facts) = act_on_item(
        &things,
        "buy",
        Some(p(2)),
        &[(Role::Recipient, Ent::Actor(p(2)))],
    );
    facts.entities.remove(&Ent::Actor(p(1)));
    assert_eq!(facts.myself(), None);
    let mut out = Vec::new();
    things.outcome_extra(&plan, Degree::Success, &facts, p(1), 1, &mut out);
    let thing = Ent::Item(ItemId(5));
    assert_eq!(
        out,
        vec![
            ActEffect::MoveEntity {
                entity: thing.clone(),
                to: MoveTo::WithActor(p(1))
            },
            ActEffect::OwnerChange {
                entity: thing,
                to: Ent::Actor(p(1))
            }
        ]
    );
}

#[test]
fn generic_traces_keep_the_life_and_sense_of_their_family() {
    // The class-table path lays what the typed engine would, not a flat day.
    let laid = |fam: &SocialFamily, cls: &str| -> Vec<(String, Channel, Option<Span>)> {
        let plan = Plan {
            frame: ActFrame {
                cls: ClassId::new(cls).unwrap(),
                lemma: None,
                roles: BTreeMap::new(),
                unbound: vec![],
                source: FrameSource::Menu,
            },
            steps: vec![],
        };
        let mut out = Vec::new();
        fam.outcome_extra(
            &plan,
            Degree::Success,
            &we_acts::human_facts(),
            p(1),
            1,
            &mut out,
        );
        out.into_iter()
            .filter_map(|e| {
                if let ActEffect::Trace {
                    key, channel, life, ..
                } = e
                {
                    Some((key.as_str().to_string(), channel, life))
                } else {
                    None
                }
            })
            .collect()
    };
    let half_day = Some(Span::minutes(720));
    assert_eq!(
        laid(&SocialFamily::talk().unwrap(), "talk_society.hug"),
        [("scent_transfer".to_string(), Channel::Smell, half_day)]
    );
    assert_eq!(
        laid(
            &SocialFamily::play_art_faith().unwrap(),
            "play_art_faith.dance"
        ),
        [("trampled".to_string(), Channel::Sight, half_day)]
    );
    assert_eq!(
        laid(&SocialFamily::knowledge().unwrap(), "knowledge.draw_sign"),
        [("mark".to_string(), Channel::Sight, half_day)]
    );
    // Every row of the family trace table names a sense, and the trace keeps it.
    for (k, d) in crate::paf::traces_table() {
        let want = match d.sense {
            TraceSense::See => Channel::Sight,
            TraceSense::Smell => Channel::Smell,
        };
        assert_eq!(trace_channel(k), want, "{k}");
    }
}

#[test]
fn the_declared_sense_of_a_trace_wins_over_its_coarse_kind() {
    // No row of today's table differs from its coarse kind, so the rule is tested on senses that do.
    assert_eq!(
        channel_for(Some(TraceSense::Smell), "blood_stain"),
        Channel::Smell
    );
    assert_eq!(
        channel_for(Some(TraceSense::See), "smoke_smell"),
        Channel::Sight
    );
    assert_eq!(channel_for(None, "smoke_smell"), Channel::Smell);
    assert_eq!(channel_for(None, "blood_stain"), Channel::Sight);
}

#[test]
fn lower_trace_refuses_a_key_that_is_no_trace_key() {
    let t = |kind: &str| Trace {
        place: Some(PlaceId(5)),
        kind: kind.into(),
        on: None,
        by: p(1),
        fade_min: 10.0,
        strength: 0.5,
        meaning: None,
    };
    assert!(
        matches!(lower_trace(&t("trampled")), Some(ActEffect::Trace { key, .. }) if key.as_str() == "trampled")
    );
    assert_eq!(lower_trace(&t("Not A Key")), None);
}
