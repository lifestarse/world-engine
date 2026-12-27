use super::*;
use crate::motion::*;
use std::cell::RefCell;
use we_body::locomotion as loco;
use we_body::params::BodyParams;
use we_checks::dice::RollKey;
use we_core::id::ItemId;

fn drag_facts(kg: f64, g: Option<f64>) -> MFacts {
    let mut x = MFacts::new(MActor::human(p(1))).with(
        PEnt::new(EntKind::Thing, Ent::Item(ItemId(3)))
            .at(10.0)
            .mass(kg),
    );
    x.g = g;
    x
}
fn drag_frame() -> MFrame {
    MFrame::new(MCls::Drag, p(1)).patient(Ent::Item(ItemId(3)))
}
fn plan_of(x: &MFacts, kg: f64) -> we_contracts::body::DragPlan {
    let a = &x.actor;
    let env = loco::DragEnv::land(body_ground(x.place.surface), 0.0).with_g(x.g.unwrap());
    loco::drag_plan(
        &[loco::Carrier {
            view: mover_view(a),
            max_force_n: a.max_force_n.unwrap(),
        }],
        kg,
        0.0,
        &env,
        10.0,
        &BodyParams::default(),
    )
}

#[test]
fn drag_speed_and_met_come_from_body_drag_plan() {
    let x = drag_facts(50.0, Some(9.81));
    let k = cost(&drag_frame(), &x);
    let plan = plan_of(&x, 50.0);
    assert!(plan.possible, "{plan:?}");
    assert!(k.refuse.is_none() && k.gap.is_none(), "{k:?}");
    assert!(
        (k.speed_ms - plan.speed_ms).abs() < 1e-12,
        "{k:?} vs {plan:?}"
    );
    assert_eq!(k.met_value, Some(plan.met));
    assert_eq!(k.metres, Some(10.0));
    assert!((k.seconds.unwrap() - 10.0 / plan.speed_ms).abs() < 1e-9);
}

#[test]
fn drag_feels_planet_gravity_through_drag_plan() {
    // 50 kg on soil (body drag_mu 0.55): 270 N at 9.81 m/s2 is within a 400 N pull, 550 N at 20 m/s2 is not.
    let earth = cost(&drag_frame(), &drag_facts(50.0, Some(9.81)));
    assert!(earth.refuse.is_none(), "{earth:?}");
    let heavy = cost(&drag_frame(), &drag_facts(50.0, Some(20.0)));
    assert_eq!(heavy.refuse, Some(MReason::CantMove), "{heavy:?}");
    assert_eq!(heavy.speed_ms, 0.0);
    let light = cost(&drag_frame(), &drag_facts(50.0, Some(1.62)));
    assert!(
        light.refuse.is_none() && light.speed_ms >= earth.speed_ms,
        "{light:?} {earth:?}"
    );
}

#[test]
fn drag_without_max_force_is_gap() {
    let mut x = drag_facts(50.0, Some(9.81));
    x.actor.max_force_n = None;
    let k = cost(&drag_frame(), &x);
    assert_eq!(k.gap, Some(Gap::new("body", &["max_force_n"])));
}

#[test]
fn staged_drag_met_is_the_plan_met() {
    use crate::family::SocialFamily;
    use crate::staging::Staged;
    use std::collections::BTreeMap;
    use we_acts::{ActFamily, Plan};
    use we_contracts::acts::{ActFrame, EntityFacts};
    use we_contracts::keys::ClassId;
    use we_contracts::scales::{EntityKind, FrameSource};
    let x = drag_facts(50.0, Some(9.81));
    let want = plan_of(&x, 50.0).met;
    let s = Staged::Motion {
        f: drag_frame(),
        x,
        roll: rc("motion", "drag"),
    };
    assert_eq!(s.met_value(), Some(want));
    let fam = SocialFamily::motion().unwrap();
    let c = fam.stage(s).unwrap();
    let plan = Plan {
        frame: ActFrame {
            cls: ClassId::new(c.as_str()).unwrap(),
            lemma: None,
            roles: BTreeMap::new(),
            unbound: vec![],
            source: FrameSource::Menu,
        },
        steps: vec![],
    };
    let facts = we_acts::human_facts().with_entity(
        Ent::Actor(p(1)),
        EntityFacts {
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
        },
    );
    assert_eq!(fam.met_extra(&plan, &facts, None), Some(want));
}

fn ford(depth: f64) -> MFacts {
    let mut z = PEnt::new(EntKind::Zone, Ent::Item(ItemId(1))).at(10.0);
    z.depth_m = Some(depth);
    z.flow_ms = Some(0.1);
    z.crossing_m = Some(20.0);
    let mut x = MFacts::new(MActor::human(p(1))).with(z);
    x.place.surface = MSurface::Bottom;
    x
}

#[test]
fn wade_speed_is_body_walk_with_depth() {
    let f = MFrame::new(MCls::Ford, p(1)).dest(Ent::Item(ItemId(1)));
    let mut last = f64::INFINITY;
    for depth in [0.3, 0.6, 0.9, 1.1] {
        let x = ford(depth);
        let k = cost(&f, &x);
        let env = loco::MoveEnv {
            slope: 0.0,
            ground: loco::Ground::Riverbed,
            depth_m: depth,
            lux: x.place.lux,
            load_kg: 0.0,
        };
        let body = loco::speed_ms(
            &mover_view(&x.actor),
            loco::Gait::Walk,
            &env,
            &BodyParams::default(),
        );
        let want = body.min(x.actor.speeds.walk.unwrap());
        assert!(
            (k.speed_ms - want).abs() < 1e-12,
            "depth {depth}: {k:?} want {want}"
        );
        assert!(
            k.speed_ms < last,
            "speed must fall with depth: {depth} {k:?}"
        );
        last = k.speed_ms;
    }
}

#[test]
fn delegated_violence_carries_no_quals() {
    use crate::violence::*;
    let mut x = VFacts::new(VActor::person(p(1)));
    x.patient = Some(VPatient::person(p(2), 0.5));
    let r = judge(
        &VFrame::new(VCls::Execute, p(1), Some(Ent::Actor(p(2)))),
        &x,
    );
    assert!(r.ok, "{r:?}");
    assert_eq!(r.delegate.as_ref().map(|d| d.verb.as_str()), Some("strike"));
    assert!(
        r.quals.is_empty(),
        "delegate judges and qualifies: {:?}",
        r.quals
    );
}

fn haggle_facts(fair: u32) -> crate::things::XFacts {
    let mut x = crate::things::XFacts::new(p(1));
    x.place = Some(we_core::id::PlaceId(5));
    x.present = vec![p(1), p(2)];
    x.prices.insert("soap".into(), fair);
    x.things.insert(
        p(2),
        std::collections::BTreeMap::from([("soap".to_string(), 4)]),
    );
    x
}
fn haggle_frame() -> crate::things::XFrame {
    use crate::things::*;
    XFrame::new(XCls::Haggle, p(1))
        .p(XEnt::Counted(
            we_contracts::keys::GoodId::new("soap").expect("valid key"),
        ))
        .src(XEnt::Person(p(2)))
        .to(p(2))
}

#[test]
fn haggle_refused_three_times_is_no_deal() {
    for fair in [10, 1] {
        let mut phys = FixedPhysics::degree(Degree::Success);
        phys.agreed = Some(false);
        let r = crate::things::run(
            &haggle_frame(),
            &haggle_facts(fair),
            &phys,
            &rc("things", "haggle"),
        );
        assert_eq!(r.price, None, "fair {fair}: {r:?}");
        assert_eq!(
            r.reason.as_deref(),
            Some("trade.no_deal"),
            "fair {fair}: {r:?}"
        );
        assert!(!r.ok, "fair {fair}: {r:?}");
    }
}

/// A port that refuses and records the grounds weights it was given.
struct Recorder {
    inner: FixedPhysics,
    seen: RefCell<Vec<Vec<f64>>>,
}
impl Physics for Recorder {
    fn check(&self, a: ActorId, s: &CheckSpec, k: &RollKey) -> Option<Degree> {
        self.inner.check(a, s, k)
    }
    fn opposed(
        &self,
        a: ActorId,
        o: ActorId,
        s: &CheckSpec,
        k: &RollKey,
    ) -> Option<(Degree, Degree, bool)> {
        self.inner.opposed(a, o, s, k)
    }
    fn force_vs_force(
        &self,
        a: ActorId,
        b: ActorId,
        k: &RollKey,
    ) -> Option<(bool, Option<Degree>)> {
        self.inner.force_vs_force(a, b, k)
    }
    fn effective_force_n(&self, a: ActorId) -> Option<f64> {
        self.inner.effective_force_n(a)
    }
    fn stealth_vs_attention(
        &self,
        h: ActorId,
        o: ActorId,
        act: bool,
        s: &CheckSpec,
        k: &RollKey,
    ) -> Option<(Degree, bool)> {
        self.inner.stealth_vs_attention(h, o, act, s, k)
    }
    fn persuade(
        &self,
        _a: ActorId,
        _t: ActorId,
        _tr: i32,
        _topic: &str,
        _c: f64,
        _k: &RollKey,
    ) -> Option<bool> {
        self.seen.borrow_mut().push(Vec::new());
        Some(false)
    }
    fn persuade_with(
        &self,
        _a: ActorId,
        _t: ActorId,
        _tr: i32,
        _topic: &str,
        _c: f64,
        g: &[we_checks::social::Ground],
        _k: &RollKey,
    ) -> Option<bool> {
        assert!(
            g.iter()
                .all(|g| g.kind == we_checks::social::GroundKind::Benefit),
            "{g:?}"
        );
        self.seen
            .borrow_mut()
            .push(g.iter().map(|g| g.weight).collect());
        Some(false)
    }
    fn die(&self, k: &RollKey, s: u32) -> u32 {
        self.inner.die(k, s)
    }
}

#[test]
fn haggle_passes_benefit_grounds_per_round() {
    let phys = Recorder {
        inner: FixedPhysics::degree(Degree::Success),
        seen: RefCell::new(Vec::new()),
    };
    let r = crate::things::run(
        &haggle_frame(),
        &haggle_facts(10),
        &phys,
        &rc("things", "haggle"),
    );
    assert_eq!(r.reason.as_deref(), Some("trade.no_deal"), "{r:?}");
    assert_eq!(*phys.seen.borrow(), vec![vec![0.3], vec![0.5], vec![0.7]]);
}

#[test]
fn judge_physics_weighs_persuasion_grounds() {
    use we_core::id::WorldSeed;
    use we_core::scale::SkillId;
    let phys = JudgePhysics::new(WorldSeed(11))
        .with_sheet(p(1), 30.0, &[(SkillId::PERSUASION, 60)])
        .with_sheet(p(2), 30.0, &[]);
    let g = [crate::things::haggle_ground(2)];
    let (mut bare, mut grounded) = (0, 0);
    for n in 0..40u64 {
        let k = RollKey::new(("haggle-test", n));
        bare += usize::from(phys.persuade(p(1), p(2), 0, "haggle:soap", 50.0, &k) == Some(true));
        grounded += usize::from(
            phys.persuade_with(p(1), p(2), 0, "haggle:soap", 50.0, &g, &k) == Some(true),
        );
    }
    // No grounds and no goodwill: a refusal without a roll; a benefit ground earns a roll.
    assert_eq!(bare, 0);
    assert!(grounded > 0, "{grounded}");
}
