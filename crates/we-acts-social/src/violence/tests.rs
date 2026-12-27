use super::*;
use we_core::id::{PersonId, WorldSeed};

const ME: ActorId = ActorId::Person(PersonId(1));
const FOE: ActorId = ActorId::Person(PersonId(2));

/// The raw result of an act against an awake foe who resists, with the n-th roll context.
fn raw_of(cls: VCls, x: &VFacts, phys: &JudgePhysics, n: u64) -> (VRaw, RollCtx) {
    let roll = RollCtx::new(FAMILY, cls.key(), ME, Some(Ent::Actor(FOE)), 1000, n);
    let kit = VKit {
        phys,
        body: &SimpleBlows { dice: None },
        roll: roll.clone(),
    };
    (
        execute(&VFrame::new(cls, ME, Some(Ent::Actor(FOE))), x, &kit)
            .expect("both sheets are there"),
        roll,
    )
}

fn resisted() -> VFacts {
    let mut x = VFacts::new(VActor::person(ME));
    x.patient = Some(VPatient::person(FOE, 0.5));
    x.timing = Timing::of(&crate::tests::Hands(1.0), ME);
    x
}

/// The witness who notices a hidden act learns the actor by his id text, which an observation turns
/// into a handle; the witness who does not notice learns nothing.
#[test]
fn a_noticed_poisoner_or_ambusher_is_named_by_his_id_text() {
    let (noticing, blind) = (ActorId::Person(PersonId(3)), ActorId::Person(PersonId(4)));
    let mut phys = FixedPhysics::degree(Degree::Success);
    phys.detected.insert(noticing, true);
    phys.detected.insert(blind, false);
    let mut x = resisted();
    x.witnesses = [noticing, blind]
        .map(|id| Witness {
            id,
            sees: true,
            hears: false,
            guarding: false,
        })
        .to_vec();
    for cls in [VCls::Poison, VCls::Ambush] {
        let f = VFrame::new(cls, ME, Some(Ent::Actor(FOE)));
        let kit = VKit {
            phys: &phys,
            body: &SimpleBlows { dice: None },
            roll: RollCtx::new(FAMILY, cls.key(), ME, Some(Ent::Actor(FOE)), 1000, 7),
        };
        let raw = execute(&f, &x, &kit).expect("the fixed port answers");
        let o = outcome(&f, &x, &raw);
        let known: Vec<_> = o
            .effects
            .iter()
            .filter_map(|e| {
                if let SocEffect::Known { who, key, .. } = e {
                    Some((*who, key.clone()))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(known, vec![(noticing, format!("saw.{}.{ME}", cls.key()))]);
        assert!(we_contracts::control::has_id_text(&known[0].1), "{known:?}");
    }
}

/// s13 3.3.10: a lost force contest records the degree of the actor's own wrestling check.
#[test]
fn a_lost_force_contest_keeps_the_actors_own_degree() {
    let phys = JudgePhysics::new(WorldSeed(5))
        .with_sheet(ME, 30.0, &[(SkillId::WRESTLING, 50)])
        .with_sheet(FOE, 30.0, &[(SkillId::WRESTLING, 50)]);
    let x = resisted();
    let mut lost = BTreeSet::new();
    for n in 0..300 {
        let (raw, roll) = raw_of(VCls::Bind, &x, &phys, n);
        let c = phys
            .judge
            .force_vs_force(
                &phys.sheets[&ME],
                &phys.sheets[&FOE],
                &phys.dice,
                &roll.key("versus"),
            )
            .expect("contest");
        assert_eq!(raw.versus_won, Some(c.a_wins), "{n}");
        if !c.a_wins {
            let own = c.a_check.expect("equal forces are rolled").degree().value();
            assert_eq!((raw.degree, raw.ok), (Some(own), Some(false)), "{n}");
            assert_eq!(result_of(&raw), VResult::Resisted, "{n}");
            lost.insert(own);
        }
    }
    // Both a success that was beaten and a failure worse than -1 occur among the losses.
    assert!(
        lost.iter().any(|d| *d > 0) && lost.iter().any(|d| *d < -1),
        "{lost:?}"
    );
}

/// A contest that physics decides has no check of the actor: a loss is -1.
#[test]
fn a_force_contest_lost_without_dice_is_a_plain_failure() {
    let phys = JudgePhysics::new(WorldSeed(5))
        .with_sheet(ME, 0.5, &[(SkillId::WRESTLING, 100)])
        .with_sheet(FOE, 30.0, &[]);
    let x = resisted();
    for n in 0..50 {
        let (raw, roll) = raw_of(VCls::Bind, &x, &phys, n);
        let c = phys
            .judge
            .force_vs_force(
                &phys.sheets[&ME],
                &phys.sheets[&FOE],
                &phys.dice,
                &roll.key("versus"),
            )
            .expect("contest");
        assert!(c.auto && c.a_check.is_none(), "{c:?}");
        assert_eq!(
            (raw.versus_won, raw.degree, raw.ok),
            (Some(false), Some(-1), Some(false)),
            "{n}"
        );
    }
}

/// s13 3.3.10: breaking a hold is 2 when won and -1 when lost, whatever the rolled degree.
#[test]
fn breaking_a_hold_is_graded_by_the_winner_alone() {
    let phys = JudgePhysics::new(WorldSeed(5))
        .with_sheet(ME, 30.0, &[(SkillId::WRESTLING, 50)])
        .with_sheet(FOE, 30.0, &[(SkillId::WRESTLING, 50)]);
    let mut x = VFacts::new(VActor::person(ME));
    x.actor.held_by.push(FOE);
    x.timing = Timing::of(&crate::tests::Hands(1.0), ME);
    let mut seen = BTreeSet::new();
    for n in 0..100 {
        let (raw, _) = raw_of(VCls::BreakFree, &x, &phys, n);
        let won = raw.versus_won.expect("contested");
        assert_eq!(raw.degree, Some(if won { 2 } else { -1 }), "{n}");
        seen.insert(won);
    }
    assert_eq!(seen.len(), 2, "both outcomes occur");
}
