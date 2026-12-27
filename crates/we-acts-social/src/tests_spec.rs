//! Spec test ports, pass 2 (s13 3.4, 4.4, 5.4, 7.4): the cases not covered by 'tests'.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::float_cmp,
    clippy::field_reassign_with_default
)]

use crate::common::*;
use we_core::id::{ActorId, ItemId, PersonId};
use we_core::scale::Degree;

fn p(n: u64) -> ActorId {
    ActorId::Person(PersonId(n))
}

fn rc(fam: &str, cls: &str) -> RollCtx {
    RollCtx::new(fam, cls, p(1), None, 1000, 7)
}

// =============================================================================================
// violence (s13 3.4)
// =============================================================================================
mod violence_spec;

// =============================================================================================
// motion (s13 4.4)
// =============================================================================================
mod motion_spec;

// =============================================================================================
// knowledge (s13 5.4)
// =============================================================================================
mod knowledge_spec;

// =============================================================================================
// talk (s13 7.4): phased plans
// =============================================================================================
mod talk_spec {
    use super::*;
    use crate::talk::*;
    use crate::violence::At;
    use we_acts::Prim;
    use we_contracts::scales::Role;

    fn facts() -> TFacts {
        let mut x = TFacts::new(TActor::person(p(1)));
        x.recipient = Some(TRecipient::near(p(2)));
        x
    }

    #[test]
    fn hug_plan_phases_bind_recipient() {
        let x = facts();
        for c in [TCls::Hug, TCls::Kiss] {
            let steps = phased(&TFrame::new(c, p(1), Some(p(2))), &x).expect("own plan");
            let ats: Vec<At> = steps.iter().map(|s| s.at).collect();
            let mut sorted = ats.clone();
            sorted.sort();
            assert_eq!(ats, sorted);
            assert_eq!(ats, vec![At::Before, At::During, At::After], "{}", c.key());
            let bc = steps.iter().find(|s| s.prim == Prim::BodyContact).unwrap();
            assert_eq!(bc.at, At::During);
            assert_eq!(bc.roles, vec![(Role::Patient, Ent::Actor(p(2)))]);
        }
    }

    #[test]
    fn beast_threaten_posture_aimed_at_recipient_and_delegate_has_no_phases() {
        let mut x = facts();
        x.actor.speaks = false;
        let steps = phased(&TFrame::new(TCls::Threaten, p(1), Some(p(2))), &x).unwrap();
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].prim, Prim::Posture);
        assert_eq!(steps[0].roles, vec![(Role::Patient, Ent::Actor(p(2)))]);
        assert!(phased(&TFrame::new(TCls::Whisper, p(1), Some(p(2))), &facts()).is_none());
    }
}

// =============================================================================================
// contract lowering
// =============================================================================================
mod contract_spec;

// =============================================================================================
// typed staging through the ActFamily hooks (request 2 workaround)
// =============================================================================================
mod staging_spec;

mod paf_names_spec {
    use crate::paf::{customs_of, name_customs};
    use we_core::id::WorldSeed;
    use we_names::{LanguageId, NameService};

    #[test]
    fn customs_names_are_words_deterministic_and_complete() {
        let svc = NameService::default_service();
        let lang = LanguageId::base(WorldSeed(11), 0);
        let c = customs_of("f1", "earth_cult", 3, None).unwrap();
        let a = name_customs(&c, &svc, lang);
        let b = name_customs(&c, &NameService::default_service(), lang);
        assert_eq!(a, b, "same language and customs give the same words");
        assert_eq!(a.addressee.len(), c.addressee.len());
        assert_eq!(a.festival.len(), c.festivals.len());
        assert_eq!(a.sacred.len(), c.sacred.len());
        assert_eq!(a.rite.len(), c.rites.len());
        for n in a
            .addressee
            .values()
            .chain(a.festival.values())
            .chain(a.sacred.values())
        {
            assert!(!n.trim().is_empty());
        }
        for f in &c.festivals {
            assert_eq!(
                a.rite.get(&f.key),
                a.festival.get(&f.key),
                "a festival rite shares the festival's word"
            );
        }
        let other = name_customs(&c, &svc, LanguageId::base(WorldSeed(12), 0));
        assert_ne!(
            a.addressee, other.addressee,
            "another language gives other words"
        );
    }
}

// =============================================================================================
// review fixes (pass 5)
// =============================================================================================
mod review_fixes;

// =============================================================================================
// integration fixes, round 5: motion drag/wade through the body crate, delegated violence quals,
// haggle without an automatic deal and with persuasion grounds
// =============================================================================================
mod round5_fixes;
