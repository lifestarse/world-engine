//! Spec test cases of s11 section 6, invariants and determinism.

use crate::catalog::*;
use crate::cost::*;
use crate::events::ActEvent;
use crate::judge::*;
use crate::notice::*;
use crate::offer::*;
use crate::outcome::*;
use crate::plan::*;
use crate::prim::*;
use crate::process::*;
use crate::system::*;
use crate::trace::*;
use std::collections::BTreeMap;
use we_checks::{DiceScope, DiceSource, Judge};
use we_contracts::actions::EntityId;
use we_contracts::acts::{ActFrame, EntityFacts, GraspSlot, RoleFill, SlotKind, SlotUse, Unbound};
use we_contracts::effect::{Effect, OffenceKind, TraceKind};
use we_contracts::keys::{
    ActorId, ClassId, DoorId, ItemId, PersonId, PlaceId, PropKey, StateKey, TraceKey,
};
use we_contracts::scales::{
    BearingKey, Channel, CostClass, DoorState, EntityKind, Feel, FrameSource, HearLevel, ItemKind,
    ItemState, RefuseReason, Role, SightLevel, SmellLevel, WoundKind,
};
use we_contracts::simple::SimpleValue;
use we_core::id::{CreatureId, IdAlloc, WorldSeed};
use we_core::scale::{BodyPart, Degree, Difficulty, SkillId};
use we_core::time::{Instant, Span};

/// The core with one durative class of a family that heats, as the food family has (`food.cook`).
fn cat() -> ActsCatalog {
    let id = FamilyId::new("food").unwrap();
    let row = "cook\theat(patient,instrument)\t5\tcooking-45.3\tdurative atus:020201\n";
    let food = FamilyData {
        classes: parse_classes(row, &id).unwrap(),
        id: Some(id),
        ..FamilyData::default()
    };
    ActsCatalog::load(&CoreData::embedded(), &[food]).unwrap()
}
fn item(n: u64) -> EntityId {
    EntityId::Item(ItemId(n))
}
fn person(n: u64) -> ActorId {
    ActorId::Person(PersonId(n))
}
fn pk(s: &str) -> PropKey {
    PropKey::new(s).unwrap()
}
fn frame(cls: &str, roles: &[(Role, EntityId)]) -> ActFrame {
    ActFrame {
        cls: ClassId::new(cls).unwrap(),
        lemma: None,
        roles: roles
            .iter()
            .map(|(r, e)| (*r, RoleFill::Entity(e.clone())))
            .collect(),
        unbound: vec![],
        source: FrameSource::Free,
    }
}
fn with_text(mut f: ActFrame, role: Role, t: &str) -> ActFrame {
    f.roles.insert(role, RoleFill::Text(t.into()));
    f
}
fn held(mut e: EntityFacts) -> EntityFacts {
    e.held = true;
    e
}
/// s11 6 judge facts: bread i1 in reach, knife i2 held, branch i3 in reach, light.
fn kitchen() -> Facts {
    let mut f = human_facts()
        .with_entity(
            item(1),
            entity(EntityKind::Thing, &["grabbable", "cuttable", "edible"]),
        )
        .with_entity(
            item(2),
            held(entity(EntityKind::Thing, &["grabbable", "sharp"])),
        )
        .with_entity(
            item(3),
            entity(EntityKind::Thing, &["grabbable", "breakable"]),
        );
    f.place.id = Some(PlaceId(9));
    f
}
fn plan_of(c: &ActsCatalog, f: &ActFrame) -> Plan {
    decompose(c, f).unwrap()
}

// ------------------------------------------------------------------------------------------- catalog

#[test]
fn primitive_table_is_the_closed_set() {
    let c = cat();
    assert_eq!(Prim::ALL.len(), PRIM_COUNT);
    assert_eq!(c.prims().len(), 65);
    for (i, d) in c.prims().iter().enumerate() {
        assert_eq!(d.prim.index(), i);
        assert!(d.base_s > 0.0);
        assert_eq!(
            d.door,
            matches!(d.prim, Prim::Open | Prim::Close),
            "{}",
            d.prim
        );
        for n in &d.needs {
            if let Some(r) = n.role() {
                assert!(d.roles.contains(&r));
            }
        }
        assert_eq!(Prim::from_key(d.prim.key()), Some(d.prim));
    }
    assert!((c.prim(Prim::Open).base_s - 1.2852).abs() < 1e-12);
    assert!((c.prim(Prim::Close).base_s - 1.0908).abs() < 1e-12);
    assert_eq!(c.prim(Prim::ControlCreature).group, PrimGroup::Society);
    assert_eq!(c.prim(Prim::Carry).group, PrimGroup::Body);
    assert_eq!(c.prim(Prim::Cut).skill, Some(SkillId::CRAFT));
    assert_eq!(c.prim(Prim::Cut).diff, Difficulty::Easy);
    assert_eq!(c.prim(Prim::Say).diff, Difficulty::Average);
}

#[test]
fn primitive_table_load_errors() {
    let core = CoreData::embedded();
    let missing: String = core
        .primitives_tsv
        .lines()
        .filter(|l| !l.starts_with("stop\t"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(ActsCatalog::load(
        &CoreData {
            primitives_tsv: missing,
            ..core.clone()
        },
        &[]
    )
    .is_err());
    let dup = format!(
        "{}\n{}",
        core.primitives_tsv,
        core.primitives_tsv
            .lines()
            .find(|l| l.starts_with("stop\t"))
            .unwrap()
    );
    assert!(ActsCatalog::load(
        &CoreData {
            primitives_tsv: dup,
            ..core.clone()
        },
        &[]
    )
    .is_err());
    let zero = core.primitives_tsv.replace("grasp\tbody\tpatient,source\tawake hands:1 grip reach:patient lift:patient\thold:patient\tfigure\tquiet\t\t1.0", "grasp\tbody\tpatient,source\tawake hands:1 grip reach:patient lift:patient\thold:patient\tfigure\tquiet\t\t0");
    assert_ne!(zero, core.primitives_tsv);
    assert!(ActsCatalog::load(
        &CoreData {
            primitives_tsv: zero,
            ..core.clone()
        },
        &[]
    )
    .is_err());
    let role = core.primitives_tsv.replace(
        "awake held:patient\tdrop:patient",
        "awake held:instrument\tdrop:patient",
    );
    assert_ne!(role, core.primitives_tsv);
    assert!(ActsCatalog::load(
        &CoreData {
            primitives_tsv: role,
            ..core
        },
        &[]
    )
    .is_err());
}

#[test]
fn classes_parse_and_decompose() {
    let c = cat();
    // 65 primitives + 21 core classes.
    assert_eq!(c.classes().count(), 65 + 21);
    let full = frame(
        "x",
        &[
            (Role::Patient, item(1)),
            (Role::Instrument, item(2)),
            (Role::Destination, item(3)),
        ],
    );
    for class in c.classes() {
        for f in [
            ActFrame {
                cls: class.id.clone(),
                ..full.clone()
            },
            frame(class.id.as_str(), &[]),
        ] {
            let p = decompose(&c, &f).unwrap();
            assert_eq!(p.steps.len(), class.plan.len());
            assert!(p.steps.iter().all(|s| s.work == class.work));
        }
    }
    assert_eq!(
        decompose(&c, &frame("dance", &[])).unwrap_err().reason,
        RefuseReason::Unclear
    );
    // fetch: move_self(destination=source) > grasp(patient,source)
    let p = plan_of(
        &c,
        &frame(
            "fetch",
            &[(Role::Patient, item(1)), (Role::Source, item(3))],
        ),
    );
    assert_eq!(p.steps[0].prim, Prim::MoveSelf);
    assert_eq!(p.steps[0].entity(Role::Destination), Some(&item(3)));
    assert_eq!(p.steps[0].entity(Role::Source), None);
    assert_eq!(p.steps[1].entity(Role::Source), Some(&item(3)));
    // fill: pour(patient=material, destination=patient)
    let p = plan_of(
        &c,
        &frame(
            "fill",
            &[(Role::Patient, item(1)), (Role::Material, item(2))],
        ),
    );
    assert_eq!(p.steps[0].entity(Role::Patient), Some(&item(2)));
    assert_eq!(p.steps[0].entity(Role::Destination), Some(&item(1)));
    // AllKnown takes only roles the primitive understands.
    let p = plan_of(
        &c,
        &frame(
            "break",
            &[(Role::Patient, item(3)), (Role::Recipient, item(1))],
        ),
    );
    assert_eq!(p.steps[0].roles.len(), 1);
}

#[test]
fn duplicate_class_and_family_are_load_errors() {
    let fam = FamilyId::new("food").unwrap();
    let dup = FamilyData {
        id: Some(fam.clone()),
        classes: vec![ClassDef::new("wash", &fam, "wet(patient)", 2.0).unwrap()],
        ..FamilyData::default()
    };
    assert_eq!(
        ActsCatalog::load(&CoreData::embedded(), &[dup]).unwrap_err(),
        CatalogError::DuplicateClass("wash".into())
    );
    let ok = FamilyData {
        id: Some(fam.clone()),
        classes: vec![ClassDef::new(
            "bake",
            &fam,
            "mix(material,destination) > heat(patient)",
            4.0,
        )
        .unwrap()],
        ..FamilyData::default()
    };
    let c = ActsCatalog::load(&CoreData::embedded(), std::slice::from_ref(&ok)).unwrap();
    assert_eq!(c.class(&ClassId::new("bake").unwrap()).unwrap().family, fam);
    assert!(matches!(
        ActsCatalog::load(&CoreData::embedded(), &[ok.clone(), ok]),
        Err(CatalogError::DuplicateFamily(_))
    ));
    assert!(parse_plan("fly(patient)").is_err());
    assert!(parse_plan("cut(thing)").is_err());
    assert!(parse_plan("cut(patient").is_err());
    use crate::error::CatalogError;
}

#[test]
fn props_and_rules() {
    let c = cat();
    let knife = c.thing_props(Some(ItemKind::Tool), &["knife".into()], None, &[]);
    assert!(knife.contains(&pk("sharp")) && knife.contains(&pk("grabbable")));
    let bread = c.thing_props(Some(ItemKind::Food), &["bread".into()], None, &[]);
    assert_eq!(
        c.rule_for(Prim::Cut, &bread, None, &[]).unwrap().to,
        Some(StateKey::new("cut").unwrap())
    );
    assert_eq!(
        c.rule_for(Prim::Heat, &bread, None, &[])
            .unwrap()
            .to
            .unwrap()
            .as_str(),
        "hot",
        "how done it is, the food family says"
    );
    assert_eq!(
        c.rule_for(Prim::Heat, &knife, None, &[])
            .unwrap()
            .to
            .unwrap()
            .as_str(),
        "hot"
    );
    assert!(c.rule_for(Prim::Cut, &knife, None, &[]).is_none());
    // multiword label: the last word counts; a state adds props; whole adds nothing.
    let lit = c.thing_props(
        None,
        &["kitchen knife".into()],
        Some(&StateKey::new("lit").unwrap()),
        &[pk("heavy_tool")],
    );
    assert!(
        lit.contains(&pk("sharp"))
            && lit.contains(&pk("burning"))
            && lit.contains(&pk("heavy_tool"))
    );
    assert_eq!(
        c.thing_props(None, &[], Some(&StateKey::new("whole").unwrap()), &[]),
        vec![pk("grabbable")]
    );
    // sharpening needs a sharpener; washing a knife only cleans it.
    assert_eq!(
        c.rule_for(Prim::RemoveSubstance, &knife, None, &[pk("sharpener")])
            .unwrap()
            .to
            .unwrap()
            .as_str(),
        "sharpened"
    );
    assert_eq!(
        c.rule_for(Prim::RemoveSubstance, &knife, None, &[])
            .unwrap()
            .to
            .unwrap()
            .as_str(),
        "clean"
    );
    let yard = c.place_props(
        Some(we_contracts::scales::PlaceKind::Yard),
        None,
        &[],
        &["rain"],
    );
    assert!(yard.contains(&pk("ground")) && yard.contains(&pk("water")));
    assert!(c.living_props(false, true).contains(&pk("tame")));
    for r in c.rules() {
        assert!(Prim::ALL.contains(&r.prim));
    }
    for r in RefuseReason::ALL {
        assert!(!r.key().is_empty());
    }
}

/// [NEW] row of the prop table: what 'attach' left can be detached, and only that. How a thing is joined
/// ('attached', 'worn') holds next to its condition, so the menu offers the acts of both.
#[test]
fn an_attached_thing_can_be_detached() {
    let c = cat();
    assert_eq!(c.props_of("state:attached"), [pk("attached")]);
    assert_eq!(
        c.offers_of("state:attached"),
        [ClassId::new("detach").unwrap()]
    );
    let thing = |kind: ItemKind, word: &str, state: Option<&str>, joined: &[&str]| {
        let state = state.map(|s| StateKey::new(s).unwrap());
        let joined: Vec<PropKey> = joined.iter().map(|p| pk(p)).collect();
        let mut e = held(entity(EntityKind::Thing, &[]));
        e.words = vec![word.into()];
        e.props = c.thing_props(Some(kind), &e.words, state.as_ref(), &joined);
        e.state = state;
        e.item_kind = Some(kind);
        human_facts().with_entity(item(1), e)
    };
    let detach = plan_of(&c, &frame("detach", &[(Role::Patient, item(1))]));
    let offered = |f: &Facts| -> Vec<String> {
        offer(&c, f, 20, &PlainUtility)
            .into_iter()
            .map(|r| r.class.as_str().to_string())
            .collect()
    };
    let has = |f: &Facts, class: &str| offered(f).iter().any(|x| x == class);
    let loose = thing(ItemKind::Rope, "rope", None, &[]);
    assert_eq!(
        judge(&c, &detach, &loose).reason,
        Some(RefuseReason::ThingUnfit)
    );
    assert!(!has(&loose, "detach"));
    let tied = thing(ItemKind::Rope, "rope", Some("attached"), &[]);
    assert!(judge(&c, &detach, &tied).ok);
    assert!(has(&tied, "detach"));
    let wet = thing(ItemKind::Rope, "rope", Some("wet"), &["attached"]);
    assert!(
        has(&wet, "detach") && has(&wet, "dry"),
        "{:?}",
        offered(&wet)
    );
    let cloak = thing(ItemKind::Clothing, "cloak", Some("wet"), &["worn"]);
    assert!(
        has(&cloak, "undress") && has(&cloak, "dry"),
        "{:?}",
        offered(&cloak)
    );
}

#[test]
fn species_gate_reference_lists() {
    let c = cat();
    let keys = |v: Vec<Prim>| v.into_iter().map(Prim::key).collect::<Vec<_>>();
    assert_eq!(c.available_prims(&human_caps()).len(), 65);
    // A species that cannot keep a fire lights none; it does everything else.
    let fireless = c.available_prims(&we_contracts::acts::SpeciesCaps {
        fire: false,
        ..human_caps()
    });
    assert_eq!(fireless.len(), 64);
    assert!(!fireless.contains(&Prim::Ignite));
    assert_eq!(
        keys(c.available_prims(&beast_caps())),
        vec![
            "move_self",
            "posture",
            "grasp",
            "release",
            "carry",
            "exert_force",
            "strike",
            "ingest",
            "expel",
            "breathe_hold",
            "rest",
            "sleep",
            "groom",
            "body_contact",
            "perceive",
            "search",
            "recall",
            "gesture",
            "emit_sound",
            "express",
            "wait",
            "keep_doing",
            "stop"
        ]
    );
    let mut digger = beast_caps();
    digger.mouth = false;
    digger.dig = true;
    assert_eq!(
        keys(c.available_prims(&digger)),
        vec![
            "move_self",
            "posture",
            "dig",
            "expel",
            "breathe_hold",
            "rest",
            "sleep",
            "perceive",
            "search",
            "recall",
            "gesture",
            "emit_sound",
            "express",
            "wait",
            "keep_doing",
            "stop"
        ]
    );
}

// ---------------------------------------------------------------------------------------------- cost

#[test]
fn step_cost_scaling() {
    let c = cat();
    for d in c.prims() {
        let step = Step {
            prim: d.prim,
            roles: BTreeMap::new(),
            work: 1.5,
        };
        let mut f = human_facts();
        f.body.tempo = 2.0;
        assert!((step_seconds(&c, &step, &f) - d.base_s * 1.5 / 2.0).abs() < 1e-12);
        f.body.manual = 3.0;
        let k = if d.door { 3.0 } else { 1.0 };
        assert!(
            (step_seconds(&c, &step, &f) - d.base_s * 1.5 / 2.0 * k).abs() < 1e-12,
            "{}",
            d.prim
        );
    }
    let grasp = Step {
        prim: Prim::Grasp,
        roles: BTreeMap::new(),
        work: 1.0,
    };
    let open = Step {
        prim: Prim::Open,
        roles: BTreeMap::new(),
        work: 1.0,
    };
    let mut f = human_facts();
    f.body.manual = 5.0;
    assert_eq!(step_seconds(&c, &grasp, &f), 1.0);
    for bad in [0.0, -1.0, f64::INFINITY, f64::NAN] {
        f.body.manual = bad;
        assert!((step_seconds(&c, &open, &f) - 1.2852).abs() < 1e-12);
        f.body.tempo = bad;
        assert_eq!(step_seconds(&c, &grasp, &f), 1.0);
    }
    let neg = Step {
        prim: Prim::Grasp,
        roles: BTreeMap::new(),
        work: -2.0,
    };
    assert_eq!(step_seconds(&c, &neg, &human_facts()), 0.0);
}

#[test]
fn plan_cost_examples() {
    let c = cat();
    let f = kitchen();
    let bring = plan_of(
        &c,
        &frame(
            "bring",
            &[(Role::Patient, item(1)), (Role::Destination, item(3))],
        ),
    );
    assert!((plan_seconds(&c, &bring, &f) - 2.3).abs() < 1e-12);
    assert!((plan_met(&c, &bring, &f).unwrap() - 6.69 / 2.3).abs() < 1e-9);
    assert!((plan_met(&c, &bring, &f).unwrap() - 2.9087).abs() < 1e-4);
    let cook = plan_of(&c, &frame("cook", &[(Role::Patient, item(1))]));
    assert_eq!(plan_seconds(&c, &cook, &f), 300.0);
    assert_eq!(plan_met(&c, &cook, &f), Some(2.0));
    // [NEW] carried mass sets the carry MET.
    let mut heavy = kitchen();
    heavy.entities.get_mut(&item(1)).unwrap().mass_kg = Some(20.0);
    assert!(plan_met(&c, &bring, &heavy).unwrap() > plan_met(&c, &bring, &f).unwrap());
    // zero work: plain mean of the METs.
    let mut zero = bring.clone();
    zero.steps.iter_mut().for_each(|s| s.work = 0.0);
    assert!((plan_met(&c, &zero, &f).unwrap() - (1.3 + 5.0 + 1.3) / 3.0).abs() < 1e-12);
    // wait(amount) lasts the amount.
    let wait = plan_of(&c, &with_text(frame("wait", &[]), Role::Amount, "90"));
    assert_eq!(plan_seconds(&c, &wait, &f), 90.0);
    assert_eq!(duration_class(0.5), CostClass::Instant);
    assert_eq!(duration_class(30.0), CostClass::Moments);
    assert_eq!(duration_class(300.0), CostClass::Minutes);
    assert_eq!(minutes_charged(61.0), 2);
    assert_eq!(minutes_charged(0.0), 0);
}

// --------------------------------------------------------------------------------------------- judge

#[test]
fn judge_cut_with_knife() {
    let c = cat();
    let r = judge(
        &c,
        &plan_of(
            &c,
            &frame(
                "cut",
                &[(Role::Patient, item(1)), (Role::Instrument, item(2))],
            ),
        ),
        &kitchen(),
    );
    assert!(r.ok);
    assert_eq!(r.skill, Some(SkillId::CRAFT));
    assert_eq!(r.difficulty, Difficulty::Easy);
    assert!(r.quals.is_empty());
}

#[test]
fn judge_unknown_and_unbound() {
    let c = cat();
    let f = kitchen();
    let r = judge(
        &c,
        &plan_of(&c, &frame("break", &[(Role::Patient, item(77))])),
        &f,
    );
    assert_eq!(
        (r.ok, r.reason, r.role),
        (false, Some(RefuseReason::ThingNotSeen), Some(Role::Patient))
    );
    let mut fr = frame("break", &[]);
    assert_eq!(
        judge(&c, &plan_of(&c, &fr), &f).reason,
        Some(RefuseReason::ThingNone)
    );
    fr.unbound = vec![Unbound::any("ghost")];
    assert_eq!(
        judge(&c, &plan_of(&c, &fr), &f).reason,
        Some(RefuseReason::ThingNotSeen)
    );
    // per-role unbound names (PY-BUG-10): a name left unresolved for another role does not count.
    fr.unbound = vec![Unbound::role(Role::Instrument, "ghost")];
    assert_eq!(
        judge(&c, &plan_of(&c, &fr), &f).reason,
        Some(RefuseReason::ThingNone)
    );
    fr.unbound = vec![Unbound::role(Role::Patient, "ghost")];
    assert_eq!(
        judge(&c, &plan_of(&c, &fr), &f).reason,
        Some(RefuseReason::ThingNotSeen)
    );
}

#[test]
fn judge_species_and_body_gates() {
    let c = cat();
    let brk = plan_of(&c, &frame("break", &[(Role::Patient, item(3))]));
    let mut f = kitchen();
    f.species.hands = 0;
    f.species.grip = 0.0;
    f.body.free_hands = 0;
    assert_eq!(
        judge(&c, &brk, &f).reason,
        Some(RefuseReason::SpeciesCannot)
    );
    let mut f = kitchen();
    f.body.asleep = true;
    assert_eq!(judge(&c, &brk, &f).reason, Some(RefuseReason::BodyDown));
    assert!(judge(&c, &plan_of(&c, &frame("sleep", &[])), &f).ok);
    let mut f = kitchen();
    f.body.tired = 4;
    assert_eq!(judge(&c, &brk, &f).reason, Some(RefuseReason::BodyTired));
    assert!(judge(&c, &plan_of(&c, &frame("say", &[])), &f).ok);
    let bread = frame("ingest", &[(Role::Patient, item(1))]);
    for way_out in [frame("sleep", &[]), frame("rest", &[]), bread] {
        let r = judge(&c, &plan_of(&c, &way_out), &f);
        assert!(r.ok, "nobody gets over being spent without it: {r:?}");
    }
    let mut f = kitchen();
    f.body.free_hands = 0;
    assert_eq!(judge(&c, &brk, &f).reason, Some(RefuseReason::BodyNoHands));
    f.body.free_hands = 2;
    f.body.hurt_hands = true;
    let r = judge(&c, &brk, &f);
    assert_eq!((r.reason, r.attempt), (Some(RefuseReason::BodyHurt), true));
    let mut f = kitchen();
    f.species.speech = false;
    assert_eq!(
        judge(&c, &plan_of(&c, &frame("say", &[])), &f).reason,
        Some(RefuseReason::SpeciesCannot)
    );
}

#[test]
fn judge_difficulty_piles_up() {
    let c = cat();
    let p = plan_of(
        &c,
        &frame(
            "cut",
            &[(Role::Patient, item(1)), (Role::Instrument, item(2))],
        ),
    );
    let mut f = kitchen();
    f.place.lux_ok = false;
    f.body.cold_hands = true;
    f.body.tired = 3;
    assert_eq!(judge(&c, &p, &f).difficulty, Difficulty::VeryHard);
    f.body.pain = 0.9;
    f.body.posture = we_contracts::scales::CoarsePosture::InWater;
    assert_eq!(judge(&c, &p, &f).difficulty, Difficulty::Extreme);
}

#[test]
fn judge_tools() {
    let c = cat();
    let f = kitchen();
    // auto-found tool is bound.
    let r = judge(
        &c,
        &plan_of(&c, &frame("cut", &[(Role::Patient, item(1))])),
        &f,
    );
    assert!(r.ok);
    assert_eq!(r.bind.get(&Role::Instrument), Some(&item(2)));
    // PY-BUG-4: a named but unseen instrument is not silently replaced...
    let ghost = plan_of(
        &c,
        &frame(
            "cut",
            &[(Role::Patient, item(1)), (Role::Instrument, item(99))],
        ),
    );
    assert_eq!(
        judge(&c, &ghost, &f).reason,
        Some(RefuseReason::ThingNotSeen)
    );
    // a named thing that is no tool; no tool at all.
    let blunt = plan_of(
        &c,
        &frame(
            "cut",
            &[(Role::Patient, item(1)), (Role::Instrument, item(3))],
        ),
    );
    assert_eq!(
        judge(&c, &blunt, &f).reason,
        Some(RefuseReason::ThingNoTool)
    );
    let mut bare = kitchen();
    bare.entities.remove(&item(2));
    assert_eq!(
        judge(
            &c,
            &plan_of(&c, &frame("cut", &[(Role::Patient, item(1))])),
            &bare
        )
        .reason,
        Some(RefuseReason::ThingNoTool)
    );
    // the patient itself is never taken as its own tool.
    let mut selfcut = human_facts().with_entity(
        item(1),
        held(entity(EntityKind::Thing, &["cuttable", "sharp"])),
    );
    assert_eq!(
        judge(
            &c,
            &plan_of(&c, &frame("cut", &[(Role::Patient, item(1))])),
            &selfcut
        )
        .reason,
        Some(RefuseReason::ThingNoTool)
    );
    // [NEW] own tools make craft one step easier.
    selfcut = kitchen();
    selfcut.entities.get_mut(&item(2)).unwrap().mine = true;
    assert_eq!(
        judge(
            &c,
            &plan_of(&c, &frame("cut", &[(Role::Patient, item(1))])),
            &selfcut
        )
        .difficulty,
        Difficulty::Routine
    );
    // find_tool: held first, then reach, ids sorted.
    let two = kitchen().with_entity(item(0), entity(EntityKind::Thing, &["sharp"]));
    assert_eq!(find_tool(&two, &[pk("sharp")], &[]), Some(item(2)));
    assert_eq!(find_tool(&two, &[pk("sharp")], &[&item(2)]), Some(item(0)));
}

#[test]
fn judge_tool_quality_makeshift() {
    let c = cat();
    let fam = FamilyId::new("craft").unwrap();
    let nail = ClassDef::new("drive_nail", &fam, "attach(patient,destination)", 1.0)
        .unwrap()
        .with_need(Need::parse("tool:instrument:hammer|hard").unwrap());
    let c2 = ActsCatalog::load(
        &CoreData::embedded(),
        &[FamilyData {
            id: Some(fam),
            classes: vec![nail],
            ..FamilyData::default()
        }],
    )
    .unwrap();
    let base = human_facts().with_entity(
        item(1),
        held(entity(EntityKind::Thing, &["attachable", "grabbable"])),
    );
    let fr = frame("drive_nail", &[(Role::Patient, item(1))]);
    let stone = base
        .clone()
        .with_entity(item(5), entity(EntityKind::Thing, &["hard"]));
    let hammer = stone
        .clone()
        .with_entity(item(6), entity(EntityKind::Thing, &["hammer", "hard"]));
    let r = judge(&c2, &plan_of(&c2, &fr), &stone);
    assert_eq!(
        (r.ok, r.difficulty, r.bind.get(&Role::Instrument)),
        (true, Difficulty::Average, Some(&item(5)))
    );
    // the proper tool is preferred even with a larger id, and costs no step.
    let r = judge(&c2, &plan_of(&c2, &fr), &hammer);
    assert_eq!(
        (r.difficulty, r.bind.get(&Role::Instrument)),
        (Difficulty::Easy, Some(&item(6)))
    );
    assert_eq!(
        judge(&c2, &plan_of(&c2, &fr), &base).reason,
        Some(RefuseReason::ThingNoTool)
    );
    drop(c);
}

#[test]
fn judge_reach_held_lift_place() {
    let c = cat();
    let mut f = kitchen();
    f.entities.get_mut(&item(3)).unwrap().reach = false;
    assert_eq!(
        judge(
            &c,
            &plan_of(&c, &frame("break", &[(Role::Patient, item(3))])),
            &f
        )
        .reason,
        Some(RefuseReason::ThingNoReach)
    );
    assert_eq!(
        judge(
            &c,
            &plan_of(&c, &frame("throw", &[(Role::Patient, item(3))])),
            &f
        )
        .reason,
        Some(RefuseReason::ThingNotHeld)
    );
    let f = kitchen().with_entity(item(4), entity(EntityKind::Thing, &["heavy"]));
    assert_eq!(
        judge(
            &c,
            &plan_of(&c, &frame("throw", &[(Role::Patient, item(4))])),
            &f
        )
        .reason,
        Some(RefuseReason::ThingUnfit)
    );
    assert!(
        judge(
            &c,
            &plan_of(&c, &frame("throw", &[(Role::Patient, item(3))])),
            &f
        )
        .ok
    );
    let mut f = kitchen();
    f.body.lift_kg = Some(30.0);
    f.entities.get_mut(&item(3)).unwrap().mass_kg = Some(80.0);
    let r = judge(
        &c,
        &plan_of(&c, &frame("grasp", &[(Role::Patient, item(3))])),
        &f,
    );
    assert_eq!(
        (r.reason, r.attempt, r.failed_step),
        (Some(RefuseReason::BodyWeak), true, Some(0))
    );
    assert_eq!(
        judge(
            &c,
            &plan_of(&c, &frame("open", &[(Role::Patient, item(3))])),
            &f
        )
        .reason,
        Some(RefuseReason::ThingUnfit)
    );
    // place needs: water, fire (a burning thing at hand counts), ground, light.
    let f = kitchen();
    assert_eq!(
        judge(
            &c,
            &plan_of(&c, &frame("wet", &[(Role::Patient, item(1))])),
            &f
        )
        .reason,
        Some(RefuseReason::PlaceNoWater)
    );
    assert_eq!(
        judge(
            &c,
            &plan_of(&c, &frame("heat", &[(Role::Patient, item(1))])),
            &f
        )
        .reason,
        Some(RefuseReason::PlaceNoFire)
    );
    assert_eq!(
        judge(&c, &plan_of(&c, &frame("dig", &[])), &f).reason,
        Some(RefuseReason::PlaceNoGround)
    );
    // A flint in the bag strikes a spark and heats nothing.
    let flint = kitchen().with_entity(
        item(8),
        entity(EntityKind::Thing, &["grabbable", "fire_starter"]),
    );
    assert_eq!(
        judge(
            &c,
            &plan_of(&c, &frame("cook", &[(Role::Patient, item(1))])),
            &flint
        )
        .reason,
        Some(RefuseReason::PlaceNoFire)
    );
    let hearth = kitchen().with_entity(item(8), entity(EntityKind::Thing, &["heat_source"]));
    assert!(
        judge(
            &c,
            &plan_of(&c, &frame("cook", &[(Role::Patient, item(1))])),
            &hearth
        )
        .ok
    );
    let mut yard = kitchen();
    yard.place.props = vec![pk("ground"), pk("water")];
    assert!(judge(&c, &plan_of(&c, &frame("dig", &[])), &yard).ok);
    assert!(
        judge(
            &c,
            &plan_of(&c, &frame("wash", &[(Role::Patient, item(1))])),
            &yard
        )
        .ok
    );
    yard.place.lux_ok = false;
    let text = yard
        .clone()
        .with_entity(item(7), entity(EntityKind::Text, &["text"]));
    assert_eq!(
        judge(
            &c,
            &plan_of(&c, &frame("read_mark", &[(Role::Patient, item(7))])),
            &text
        )
        .reason,
        Some(RefuseReason::PlaceDark)
    );
    // the hardest skilled step sets the roll: lead_creature = control_creature (average) > move_self (routine).
    let beast = EntityId::Actor(ActorId::Creature(CreatureId(4)));
    let f = kitchen().with_entity(beast.clone(), entity(EntityKind::Beast, &["alive", "tame"]));
    let r = judge(
        &c,
        &plan_of(
            &c,
            &frame(
                "lead_creature",
                &[
                    (Role::Patient, beast),
                    (Role::Destination, EntityId::Place(PlaceId(2))),
                ],
            ),
        ),
        &f,
    );
    assert_eq!(
        (r.ok, r.skill, r.difficulty),
        (true, Some(SkillId::ATHLETICS), Difficulty::Average)
    );
}

#[test]
fn sharpen_works_on_a_knife() {
    // PY-BUG-3.
    let c = cat();
    let f = kitchen();
    let fr = frame("sharpen", &[(Role::Patient, item(2))]);
    assert_eq!(
        judge(&c, &plan_of(&c, &fr), &f).reason,
        Some(RefuseReason::ThingNoTool)
    );
    let f = f.with_entity(item(5), entity(EntityKind::Thing, &["sharpener", "hard"]));
    let p = plan_of(&c, &fr);
    let r = judge(&c, &p, &f);
    assert!(r.ok);
    assert_eq!(r.bind.get(&Role::Instrument), Some(&item(5)));
    let res = outcome(
        &OutcomeCtx {
            cat: &c,
            actor: person(1),
            facts: &f,
            ruling: Some(&r),
            place: None,
            n: 1,
        },
        &p,
        None,
        150.0,
    );
    assert!(res
        .effects
        .iter()
        .any(|e| matches!(e, ActEffect::StateChange { to, .. } if to.as_str() == "sharpened")));
}

#[test]
fn mouth_grasp_for_handless_animals() {
    // PY-BUG-5.
    let c = cat();
    let mut f = kitchen();
    f.species = beast_caps();
    f.body.free_hands = 0;
    let p = plan_of(&c, &frame("grasp", &[(Role::Patient, item(3))]));
    assert!(judge(&c, &p, &f).ok);
    f.body.mouth_free = false;
    assert_eq!(judge(&c, &p, &f).reason, Some(RefuseReason::BodyNoHands));
    f.body.mouth_free = true;
}

// -------------------------------------------------------------------------------------------- system

struct World {
    facts: Facts,
    tempo: f64,
    obs: Vec<ObserverView>,
}

struct Smithy {
    classes: Vec<ClassDef>,
}

struct Spy(std::sync::Mutex<Vec<RollSpec>>);

/// A family whose failed act also bruises the actor: the wound is named only by what the hook is told.
struct Clumsy(Vec<ClassDef>);

/// A family whose act wounds this body when it goes badly wrong.
struct Reckless(Vec<ClassDef>, ActorId);

mod props;

const PRED_SAMPLE: &str = "# comment\npred\tkind\tprims\tnote\nmotion\tevent\tmove_self,carry\tmoving\ncause\tabstract\t\tlink\nhas_location\tstate\tplace\twhere\n";

struct Gate(Vec<ClassDef>, std::sync::atomic::AtomicBool);

/// A family that judges its own plans, by the switch: the core asks for a deformable patient.
struct Alone(Vec<ClassDef>, bool);

// ------------------------------------------------------------------- integration v2: state and day

/// A stateful family: every plow adds a plot; the day upkeep grows each plot by the day's rain.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct GardenState {
    plots: u32,
    growth_mm: f64,
    last_day: Option<i64>,
}
struct Garden(Vec<ClassDef>, std::sync::Mutex<GardenState>);

struct Rainy;

mod outcomes_and_offences;
use outcomes_and_offences::*;

mod attempts;

mod grasp_coverage_lowering;
use grasp_coverage_lowering::*;

mod families_and_daily_state;
