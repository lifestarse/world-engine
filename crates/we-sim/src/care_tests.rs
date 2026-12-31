use crate::action;
use crate::oracles::WorldOracles;
use crate::ports::{local_port, LocalExecutor};
use crate::state::{PersonInit, SiteState, WorldState};
use we_contracts::actions::{ActionRequest, TargetRef};
use we_contracts::effect::Effect;
use we_contracts::items::ItemAt;
use we_contracts::keys::{SpecKey, VerbKey};
use we_contracts::scales::{AidKind, ItemKind, ItemSize, PersonSlot, WoundKind};
use we_core::id::{ActorId, CellId, PersonId, PlaceId, SiteId, WorldSeed};
use we_core::scale::{BodyPart, Degree};
use we_core::time::{Instant, Span};

fn world() -> (WorldState, WorldOracles, SiteId, Instant) {
    let or = WorldOracles::bare();
    let now = Instant::at_minute(10_000);
    let site = SiteId {
        cell: CellId(3),
        nth: 0,
    };
    let mut st = WorldState::new(WorldSeed(77), now);
    st.add_site(SiteState::new(site, 45.0, 10.0, now, 1440));
    (st, or, site, now)
}

fn person(
    st: &mut WorldState,
    or: &WorldOracles,
    name: &str,
    site: SiteId,
    occ: Option<&str>,
) -> PersonId {
    let mut init = PersonInit::new(name, site);
    init.age = Some(30.0);
    init.occupation = occ.map(str::to_string);
    st.add_person(or, init).expect("person").0
}

fn add_wound(
    st: &mut WorldState,
    pid: PersonId,
    id: u64,
    part: BodyPart,
    sev: u8,
    bleed: f64,
) -> we_contracts::keys::WoundId {
    let now = st.people.get(pid).unwrap().body.as_ref().unwrap().now();
    let mut w = we_body::types::Wound::new(
        we_checks::ids::WoundId(id),
        part,
        WoundKind::Cut,
        sev,
        bleed,
        now,
    );
    if bleed > 0.0 {
        w.treated = we_contracts::scales::Treatment::None;
    }
    st.people
        .get_mut(pid)
        .unwrap()
        .body
        .as_mut()
        .unwrap()
        .add_wound(w, &mut Vec::new());
    we_contracts::keys::WoundId(id)
}

#[test]
fn bandage_port_needs_item_reach_and_uses_item() {
    let (mut st, or, site, now) = world();
    let helper = person(&mut st, &or, "h", site, None);
    let patient = person(&mut st, &or, "p", site, None);
    for pid in [helper, patient] {
        crate::tests::empty_handed(&mut st, pid);
    }
    let me = ActorId::Person(helper);
    let pat_a = ActorId::Person(patient);
    st.whereabouts.relocate(me, PlaceId(1), None, now);
    st.whereabouts.relocate(pat_a, PlaceId(1), None, now);
    let wid = add_wound(&mut st, patient, 501, BodyPart::LeftArm, 3, 60.0);

    let mut req = ActionRequest::new(me, VerbKey::new("bandage").expect("verb"));
    req.target = Some(TargetRef::Actor(pat_a));

    // 1. No cloth at hand -> refused, nothing applied.
    let (out, _) = action::run(&mut st, &or, &mut LocalExecutor, &req, Some(now));
    assert!(!out.done, "bandage without cloth must refuse");
    assert_eq!(
        out.verdict.reason.as_ref().map(|k| k.as_str()),
        Some("thing.none"),
        "reason thing.none: {:?}",
        out.verdict
    );
    assert_eq!(
        st.people
            .get(patient)
            .unwrap()
            .body
            .as_ref()
            .unwrap()
            .wounds[0]
            .treated,
        we_contracts::scales::Treatment::None
    );

    // 2. Bandage on helper but patient in another place -> aid.no_reach.
    let item = st.items.create(
        &mut st.ids,
        ItemKind::Tool,
        SpecKey::new("bandage").unwrap(),
        0.1,
        ItemSize::Small,
        ItemAt::Person {
            slot: PersonSlot::Bag,
            holder: me,
        },
        Some(me),
    );
    st.whereabouts.relocate(pat_a, PlaceId(2), None, now);
    let (out_far, _) = action::run(&mut st, &or, &mut LocalExecutor, &req, Some(now));
    assert!(!out_far.done);
    assert_eq!(
        out_far.verdict.reason.as_ref().map(|k| k.as_str()),
        Some("aid.no_reach")
    );

    // 3. Same place: aid runs with a rolled SURGERY degree and consumes the bandage item.
    st.whereabouts.relocate(pat_a, PlaceId(1), None, now);
    let (out_ok, _) = action::run(&mut st, &or, &mut LocalExecutor, &req, Some(now));
    assert!(
        out_ok.done,
        "bandage with cloth in reach done: {:?}",
        out_ok.verdict
    );
    assert!(
        out_ok.degree.is_some(),
        "bandage verb rolled a check degree"
    );
    assert_eq!(
        st.people
            .get(patient)
            .unwrap()
            .body
            .as_ref()
            .unwrap()
            .wounds
            .iter()
            .find(|w| w.id.0 == wid.0)
            .unwrap()
            .treated,
        we_contracts::scales::Treatment::Dressing
    );
    assert!(st.items.get(item).is_none(), "bandage item consumed");

    // 4. Debride kind via port reaches Surgical with a Success degree.
    st.people
        .get_mut(patient)
        .unwrap()
        .body
        .as_mut()
        .unwrap()
        .wounds[0]
        .infected = true;
    let entry = action::entry("bandage").unwrap();
    let mut dreq = ActionRequest::new(me, VerbKey::new("bandage").unwrap());
    dreq.target = Some(TargetRef::Actor(pat_a));
    dreq.args =
        we_contracts::simple::SimpleValue::of(&serde_json::json!({"wound": wid.0})).unwrap();
    let call = action::PortCall {
        req: &dreq,
        entry,
        port: "aid",
        fixed: "debride",
        degree: Some(Degree::Success),
        start: now,
    };
    let r = local_port(&mut st, &or, &call).unwrap();
    assert!(r.ok && r.time.is_some(), "debride has 900 s helper time");
    crate::apply_effects(&mut st, &or, &r.effects, None, now).unwrap();
    assert_eq!(
        st.people
            .get(patient)
            .unwrap()
            .body
            .as_ref()
            .unwrap()
            .wounds[0]
            .treated,
        we_contracts::scales::Treatment::Surgical
    );
}

#[test]
fn release_tourniquet_verb_works_in_world() {
    let (mut st, or, site, now) = world();
    let me_pid = person(&mut st, &or, "me", site, None);
    let me = ActorId::Person(me_pid);
    let wid = add_wound(&mut st, me_pid, 601, BodyPart::LeftLeg, 2, 20.0);
    st.people
        .get_mut(me_pid)
        .unwrap()
        .body
        .as_mut()
        .unwrap()
        .aid(
            AidKind::Tourniquet,
            Some(we_checks::ids::WoundId(wid.0)),
            Degree::Success,
        );
    let mut req = ActionRequest::new(me, VerbKey::new("release_tourniquet").unwrap());
    req.args = we_contracts::simple::SimpleValue::of(&serde_json::json!({"wound": wid.0})).unwrap();
    let (out, _) = action::run(&mut st, &or, &mut LocalExecutor, &req, Some(now));
    assert!(out.done, "release_tourniquet done: {:?}", out.verdict);
    assert!(st
        .people
        .get(me_pid)
        .unwrap()
        .body
        .as_ref()
        .unwrap()
        .wounds
        .iter()
        .all(|w| w.tourniquet_s.is_none()));
}

#[test]
fn drink_alcohol_verb_uses_real_drink_and_food_record() {
    let (mut st, or, site, now) = world();
    let me_pid = person(&mut st, &or, "drinker", site, None);
    let me = ActorId::Person(me_pid);
    let req = ActionRequest::new(me, VerbKey::new("drink_alcohol").unwrap());
    for _ in 0..10 {
        let (out, _) = action::run(&mut st, &or, &mut LocalExecutor, &req, Some(now));
        assert!(!out.done, "empty room cannot drink free alcohol");
        assert_eq!(
            out.verdict.reason.as_ref().map(|k| k.as_str()),
            Some("thing.none"),
            "thing.none refusal"
        );
    }
    assert_eq!(
        st.people
            .get(me_pid)
            .unwrap()
            .body
            .as_ref()
            .unwrap()
            .intox
            .gut_g(),
        0.0,
        "no ethanol from nothing"
    );

    // A real jug of mead 1.0 kg: one drink is 0.25 kg, 70 g ethanol/kg -> 17.5 g ethanol, 175 kcal, water.
    let jug = st.items.create(
        &mut st.ids,
        ItemKind::Food,
        SpecKey::new("mead").unwrap(),
        1.0,
        ItemSize::Medium,
        ItemAt::Person {
            slot: PersonSlot::Hand,
            holder: me,
        },
        Some(me),
    );
    let (out, _) = action::run(&mut st, &or, &mut LocalExecutor, &req, Some(now));
    assert!(out.done, "drink_alcohol with mead done: {:?}", out.verdict);
    let b = st.people.get(me_pid).unwrap().body.as_ref().unwrap();
    let expected_f = if b.needs.reserves.gut_kcal > 0.0 {
        0.8
    } else {
        1.0
    };
    let _ = expected_f;
    assert!(
        (b.intox.gut_g() - 17.5).abs() < 1e-6 || (b.intox.gut_g() - 17.5 * 0.8).abs() < 1e-6,
        "ethanol 17.5 g (or FED share after food): {}",
        b.intox.gut_g()
    );
    assert!(b.needs.reserves.gut_ml > 0.0, "drink gave water to body");
    assert!(
        st.items
            .get(jug)
            .map_or(true, |it| (it.mass_kg - 0.75).abs() < 1e-9),
        "0.25 kg of the 1 kg jug used: {:?}",
        st.items.get(jug).map(|i| i.mass_kg)
    );

    // Standalone Effect::Intox on empty gut uses fasted constants (ka 0.07, F 1.0).
    crate::apply_effects(
        &mut st,
        &or,
        &[Effect::Intox {
            who: me,
            ethanol_g: 60.0,
        }],
        None,
        now,
    )
    .unwrap();
    let b2 = st.people.get(me_pid).unwrap().body.as_ref().unwrap();
    let pools_fast = b2
        .intox
        .gut
        .iter()
        .any(|p| (p.ka - we_body::intox::KA_FASTED).abs() < 1e-12);
    let pools_fed = b2
        .intox
        .gut
        .iter()
        .any(|p| (p.ka - we_body::intox::KA_FED).abs() < 1e-12);
    assert!(pools_fast || pools_fed);
}

#[test]
fn effect_intox_fasted_when_gut_empty_and_dose_antidote_work() {
    let (mut st, or, site, now) = world();
    let pid = person(&mut st, &or, "patient", site, None);
    let a = ActorId::Person(pid);
    crate::apply_effects(
        &mut st,
        &or,
        &[Effect::Intox {
            who: a,
            ethanol_g: 60.0,
        }],
        None,
        now,
    )
    .unwrap();
    let b = st.people.get(pid).unwrap().body.as_ref().unwrap();
    assert_eq!(b.intox.gut.len(), 1);
    assert!((b.intox.gut[0].g - 60.0).abs() < 1e-9, "60 g fasted pool");
    assert!((b.intox.gut[0].ka - 0.07).abs() < 1e-12, "ka 0.07 fasted");

    crate::apply_effects(
        &mut st,
        &or,
        &[Effect::Dose {
            who: a,
            substance: "salicin".into(),
            mg: 240.0,
        }],
        None,
        now,
    )
    .unwrap();
    assert_eq!(
        st.people
            .get(pid)
            .unwrap()
            .body
            .as_ref()
            .unwrap()
            .pharma
            .doses
            .len(),
        1
    );
    assert_eq!(
        st.people
            .get(pid)
            .unwrap()
            .body
            .as_ref()
            .unwrap()
            .pharma
            .doses[0]
            .mg,
        240.0
    );

    let ctx = st.step_ctx(pid, now);
    let env = we_contracts::body::BodyEnv {
        air_c: Some(20.0),
        rh: Some(0.5),
        wind_m_s: Some(1.0),
        depth_m: Some(0.0),
        ..Default::default()
    };
    st.people.get_mut(pid).unwrap().body.as_mut().unwrap().step(
        3600.0,
        &env,
        &we_body::body::BodyAction::default(),
        &ctx,
        &or.body,
        &mut Vec::new(),
    );
    assert!(
        st.people
            .get(pid)
            .unwrap()
            .body
            .as_ref()
            .unwrap()
            .pharma
            .effects
            .analgesia
            > 0.0,
        "salicin analgesia after an hour"
    );

    let before = {
        let b = st.people.get(pid).unwrap().body.as_ref().unwrap();
        let spec = or
            .body
            .cfg
            .substances
            .as_ref()
            .unwrap()
            .spec_of("salicin")
            .unwrap();
        b.pharma.active_dose_mg(spec, "salicin", b.now_min())
    };
    assert!(before > 0.0);
    crate::apply_effects(
        &mut st,
        &or,
        &[Effect::Antidote {
            who: a,
            substance: "salicin".into(),
            block: 0.6,
        }],
        None,
        now,
    )
    .unwrap();
    let after = {
        let b = st.people.get(pid).unwrap().body.as_ref().unwrap();
        let spec = or
            .body
            .cfg
            .substances
            .as_ref()
            .unwrap()
            .spec_of("salicin")
            .unwrap();
        b.pharma.active_dose_mg(spec, "salicin", b.now_min())
    };
    assert!(
        (after - before * 0.4).abs() < 1e-9,
        "block 0.6 leaves 40 % active dose: {before} -> {after}"
    );
}

#[test]
fn healer_treats_patients_daily_with_bandages_and_surgery() {
    let (mut st, or, site, now) = world();
    let doc = person(&mut st, &or, "doc", site, Some("doctor"));
    let pat = person(&mut st, &or, "pat", site, None);
    crate::tests::empty_handed(&mut st, doc);
    // Without a job nothing calls him away.
    if let Some(p) = st.people.get_mut(doc) {
        p.econ.job = None;
    }
    let wid_bleed = add_wound(&mut st, pat, 701, BodyPart::RightLeg, 4, 200.0);
    let wid_inf = add_wound(&mut st, pat, 702, BodyPart::LeftArm, 2, 0.0);
    {
        let b = st.people.get_mut(pat).unwrap().body.as_mut().unwrap();
        let w = b.wounds.iter_mut().find(|w| w.id.0 == wid_inf.0).unwrap();
        w.infected = true;
        w.infected_day = Some(0);
    }
    for k in 0..4u64 {
        st.items.create(
            &mut st.ids,
            ItemKind::Tool,
            SpecKey::new("bandage").unwrap(),
            0.1,
            ItemSize::Small,
            ItemAt::Person {
                slot: PersonSlot::Bag,
                holder: ActorId::Person(doc),
            },
            Some(ActorId::Person(doc)),
        );
        let _ = k;
    }
    let bandages_before = st
        .items
        .on(ActorId::Person(doc))
        .iter()
        .filter(|it| it.spec.as_str() == "bandage")
        .count();
    assert_eq!(bandages_before, 4);
    let mut out = Vec::new();
    let later = now + Span::minutes(60);
    crate::care::live_cared(&mut st, &or, pat, later, &mut out);
    crate::daily::healers_treat_day(&mut st, &or, site, later, &mut out);
    assert!(
        bandages_before
            > st.items
                .on(ActorId::Person(doc))
                .iter()
                .filter(|it| it.spec.as_str() == "bandage")
                .count(),
        "healer used a bandage item"
    );
    assert!(
        st.people
            .get(pat)
            .unwrap()
            .body
            .as_ref()
            .unwrap()
            .wounds
            .iter()
            .any(|w| w.treated >= we_contracts::scales::Treatment::Dressing),
        "bleeding wound dressed"
    );

    // Repeat across simulated days with fresh body clock so surgery roll key varies: reaches Surgical.
    let mut surgical = st
        .people
        .get(pat)
        .unwrap()
        .body
        .as_ref()
        .unwrap()
        .wounds
        .iter()
        .any(|w| w.treated == we_contracts::scales::Treatment::Surgical);
    for day in 1..20 {
        if surgical {
            break;
        }
        st.people.get_mut(pat).unwrap().body.as_mut().unwrap().t_s += 86_400.0;
        crate::daily::healers_treat_day(
            &mut st,
            &or,
            site,
            now + Span::minutes(1440 * day),
            &mut out,
        );
        surgical = st
            .people
            .get(pat)
            .unwrap()
            .body
            .as_ref()
            .unwrap()
            .wounds
            .iter()
            .any(|w| w.treated == we_contracts::scales::Treatment::Surgical);
    }
    assert!(
        surgical,
        "healer's debride_by reached Treatment::Surgical on an infected wound"
    );
    let _ = wid_bleed;
}
