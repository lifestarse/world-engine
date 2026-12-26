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
use we_contracts::keys::{ActorId, ClassId, DoorId, ItemId, PersonId, PlaceId, PropKey, StateKey, TraceKey};
use we_contracts::scales::{BearingKey, Channel, CostClass, DoorState, EntityKind, Feel, FrameSource, HearLevel, ItemKind, ItemState, RefuseReason, Role, SightLevel, SmellLevel, WoundKind};
use we_contracts::simple::SimpleValue;
use we_core::id::{CreatureId, IdAlloc, WorldSeed};
use we_core::scale::{BodyPart, Degree, Difficulty, SkillId};
use we_core::time::{Instant, Span};

fn cat() -> ActsCatalog {
    ActsCatalog::standard()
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
    ActFrame { cls: ClassId::new(cls).unwrap(), lemma: None, roles: roles.iter().map(|(r, e)| (*r, RoleFill::Entity(e.clone()))).collect(), unbound: vec![], source: FrameSource::Free }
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
        .with_entity(item(1), entity(EntityKind::Thing, &["grabbable", "cuttable", "edible"]))
        .with_entity(item(2), held(entity(EntityKind::Thing, &["grabbable", "sharp"])))
        .with_entity(item(3), entity(EntityKind::Thing, &["grabbable", "breakable"]));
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
        assert_eq!(d.door, matches!(d.prim, Prim::Open | Prim::Close), "{}", d.prim);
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
    let missing: String = core.primitives_tsv.lines().filter(|l| !l.starts_with("stop\t")).collect::<Vec<_>>().join("\n");
    assert!(ActsCatalog::load(&CoreData { primitives_tsv: missing, ..core.clone() }, &[]).is_err());
    let dup = format!("{}\n{}", core.primitives_tsv, core.primitives_tsv.lines().find(|l| l.starts_with("stop\t")).unwrap());
    assert!(ActsCatalog::load(&CoreData { primitives_tsv: dup, ..core.clone() }, &[]).is_err());
    let zero = core.primitives_tsv.replace("grasp\tbody\tpatient,source\tawake hands:1 grip reach:patient lift:patient\thold:patient\tfigure\tquiet\t\t1.0", "grasp\tbody\tpatient,source\tawake hands:1 grip reach:patient lift:patient\thold:patient\tfigure\tquiet\t\t0");
    assert_ne!(zero, core.primitives_tsv);
    assert!(ActsCatalog::load(&CoreData { primitives_tsv: zero, ..core.clone() }, &[]).is_err());
    let role = core.primitives_tsv.replace("awake held:patient\tdrop:patient", "awake held:instrument\tdrop:patient");
    assert_ne!(role, core.primitives_tsv);
    assert!(ActsCatalog::load(&CoreData { primitives_tsv: role, ..core }, &[]).is_err());
}

#[test]
fn classes_parse_and_decompose() {
    let c = cat();
    // 65 primitives + 21 core classes.
    assert_eq!(c.classes().count(), 65 + 21);
    let full = frame("x", &[(Role::Patient, item(1)), (Role::Instrument, item(2)), (Role::Destination, item(3))]);
    for class in c.classes() {
        for f in [ActFrame { cls: class.id.clone(), ..full.clone() }, frame(class.id.as_str(), &[])] {
            let p = decompose(&c, &f).unwrap();
            assert_eq!(p.steps.len(), class.plan.len());
            assert!(p.steps.iter().all(|s| s.work == class.work));
        }
    }
    assert_eq!(decompose(&c, &frame("dance", &[])).unwrap_err().reason, RefuseReason::Unclear);
    // fetch: move_self(destination=source) > grasp(patient,source)
    let p = plan_of(&c, &frame("fetch", &[(Role::Patient, item(1)), (Role::Source, item(3))]));
    assert_eq!(p.steps[0].prim, Prim::MoveSelf);
    assert_eq!(p.steps[0].entity(Role::Destination), Some(&item(3)));
    assert_eq!(p.steps[0].entity(Role::Source), None);
    assert_eq!(p.steps[1].entity(Role::Source), Some(&item(3)));
    // fill: pour(patient=material, destination=patient)
    let p = plan_of(&c, &frame("fill", &[(Role::Patient, item(1)), (Role::Material, item(2))]));
    assert_eq!(p.steps[0].entity(Role::Patient), Some(&item(2)));
    assert_eq!(p.steps[0].entity(Role::Destination), Some(&item(1)));
    // AllKnown takes only roles the primitive understands.
    let p = plan_of(&c, &frame("break", &[(Role::Patient, item(3)), (Role::Recipient, item(1))]));
    assert_eq!(p.steps[0].roles.len(), 1);
}

#[test]
fn duplicate_class_and_family_are_load_errors() {
    let fam = FamilyId::new("food").unwrap();
    let dup = FamilyData { id: Some(fam.clone()), classes: vec![ClassDef::new("cook", &fam, "heat(patient)", 2.0).unwrap()], ..FamilyData::default() };
    assert_eq!(ActsCatalog::load(&CoreData::embedded(), &[dup]).unwrap_err(), CatalogError::DuplicateClass("cook".into()));
    let ok = FamilyData { id: Some(fam.clone()), classes: vec![ClassDef::new("bake", &fam, "mix(material,destination) > heat(patient)", 4.0).unwrap()], ..FamilyData::default() };
    let c = ActsCatalog::load(&CoreData::embedded(), std::slice::from_ref(&ok)).unwrap();
    assert_eq!(c.class(&ClassId::new("bake").unwrap()).unwrap().family, fam);
    assert!(matches!(ActsCatalog::load(&CoreData::embedded(), &[ok.clone(), ok]), Err(CatalogError::DuplicateFamily(_))));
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
    assert_eq!(c.rule_for(Prim::Cut, &bread, None, &[]).unwrap().to, Some(StateKey::new("cut").unwrap()));
    assert_eq!(c.rule_for(Prim::Heat, &bread, None, &[]).unwrap().to.unwrap().as_str(), "cooked");
    assert_eq!(c.rule_for(Prim::Heat, &knife, None, &[]).unwrap().to.unwrap().as_str(), "hot");
    assert!(c.rule_for(Prim::Cut, &knife, None, &[]).is_none());
    // multiword label: the last word counts; a state adds props; whole adds nothing.
    let lit = c.thing_props(None, &["kitchen knife".into()], Some(&StateKey::new("lit").unwrap()), &[pk("heavy_tool")]);
    assert!(lit.contains(&pk("sharp")) && lit.contains(&pk("burning")) && lit.contains(&pk("heavy_tool")));
    assert_eq!(c.thing_props(None, &[], Some(&StateKey::new("whole").unwrap()), &[]), vec![pk("grabbable")]);
    // sharpening needs a sharpener; washing a knife only cleans it.
    assert_eq!(c.rule_for(Prim::RemoveSubstance, &knife, None, &[pk("sharpener")]).unwrap().to.unwrap().as_str(), "sharpened");
    assert_eq!(c.rule_for(Prim::RemoveSubstance, &knife, None, &[]).unwrap().to.unwrap().as_str(), "clean");
    let yard = c.place_props(Some(we_contracts::scales::PlaceKind::Yard), None, &[], &["rain"]);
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
    assert_eq!(c.offers_of("state:attached"), [ClassId::new("detach").unwrap()]);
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
        offer(&c, f, 20, &PlainUtility, &JudgeRules::default()).into_iter().map(|r| r.class.as_str().to_string()).collect()
    };
    let has = |f: &Facts, class: &str| offered(f).iter().any(|x| x == class);
    let loose = thing(ItemKind::Rope, "rope", None, &[]);
    assert_eq!(judge(&c, &detach, &loose).reason, Some(RefuseReason::ThingUnfit));
    assert!(!has(&loose, "detach"));
    let tied = thing(ItemKind::Rope, "rope", Some("attached"), &[]);
    assert!(judge(&c, &detach, &tied).ok);
    assert!(has(&tied, "detach"));
    let wet = thing(ItemKind::Rope, "rope", Some("wet"), &["attached"]);
    assert!(has(&wet, "detach") && has(&wet, "dry"), "{:?}", offered(&wet));
    let cloak = thing(ItemKind::Clothing, "cloak", Some("wet"), &["worn"]);
    assert!(has(&cloak, "undress") && has(&cloak, "dry"), "{:?}", offered(&cloak));
}

#[test]
fn species_gate_reference_lists() {
    let c = cat();
    let keys = |v: Vec<Prim>| v.into_iter().map(Prim::key).collect::<Vec<_>>();
    assert_eq!(c.available_prims(&human_caps()).len(), 65);
    assert_eq!(
        keys(c.available_prims(&beast_caps())),
        vec!["move_self", "posture", "grasp", "release", "carry", "exert_force", "strike", "ingest", "expel", "breathe_hold", "rest", "sleep", "groom", "body_contact", "perceive", "search", "recall", "gesture", "emit_sound", "express", "wait", "keep_doing", "stop"]
    );
    let mut digger = beast_caps();
    digger.mouth = false;
    digger.dig = true;
    assert_eq!(
        keys(c.available_prims(&digger)),
        vec!["move_self", "posture", "dig", "expel", "breathe_hold", "rest", "sleep", "perceive", "search", "recall", "gesture", "emit_sound", "express", "wait", "keep_doing", "stop"]
    );
}

// ---------------------------------------------------------------------------------------------- cost

#[test]
fn step_cost_scaling() {
    let c = cat();
    for d in c.prims() {
        let step = Step { prim: d.prim, roles: BTreeMap::new(), work: 1.5 };
        let mut f = human_facts();
        f.body.tempo = 2.0;
        assert!((step_seconds(&c, &step, &f) - d.base_s * 1.5 / 2.0).abs() < 1e-12);
        f.body.manual = 3.0;
        let k = if d.door { 3.0 } else { 1.0 };
        assert!((step_seconds(&c, &step, &f) - d.base_s * 1.5 / 2.0 * k).abs() < 1e-12, "{}", d.prim);
    }
    let grasp = Step { prim: Prim::Grasp, roles: BTreeMap::new(), work: 1.0 };
    let open = Step { prim: Prim::Open, roles: BTreeMap::new(), work: 1.0 };
    let mut f = human_facts();
    f.body.manual = 5.0;
    assert_eq!(step_seconds(&c, &grasp, &f), 1.0);
    for bad in [0.0, -1.0, f64::INFINITY, f64::NAN] {
        f.body.manual = bad;
        assert!((step_seconds(&c, &open, &f) - 1.2852).abs() < 1e-12);
        f.body.tempo = bad;
        assert_eq!(step_seconds(&c, &grasp, &f), 1.0);
    }
    let neg = Step { prim: Prim::Grasp, roles: BTreeMap::new(), work: -2.0 };
    assert_eq!(step_seconds(&c, &neg, &human_facts()), 0.0);
}

#[test]
fn plan_cost_examples() {
    let c = cat();
    let f = kitchen();
    let bring = plan_of(&c, &frame("bring", &[(Role::Patient, item(1)), (Role::Destination, item(3))]));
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
    let r = judge(&c, &plan_of(&c, &frame("cut", &[(Role::Patient, item(1)), (Role::Instrument, item(2))])), &kitchen());
    assert!(r.ok);
    assert_eq!(r.skill, Some(SkillId::CRAFT));
    assert_eq!(r.difficulty, Difficulty::Easy);
    assert!(r.quals.is_empty());
}

#[test]
fn judge_unknown_and_unbound() {
    let c = cat();
    let f = kitchen();
    let r = judge(&c, &plan_of(&c, &frame("break", &[(Role::Patient, item(77))])), &f);
    assert_eq!((r.ok, r.reason, r.role), (false, Some(RefuseReason::ThingNotSeen), Some(Role::Patient)));
    let mut fr = frame("break", &[]);
    assert_eq!(judge(&c, &plan_of(&c, &fr), &f).reason, Some(RefuseReason::ThingNone));
    fr.unbound = vec![Unbound::any("ghost")];
    assert_eq!(judge(&c, &plan_of(&c, &fr), &f).reason, Some(RefuseReason::ThingNotSeen));
    // per-role unbound names (PY-BUG-10): a name left unresolved for another role does not count.
    fr.unbound = vec![Unbound::role(Role::Instrument, "ghost")];
    assert_eq!(judge(&c, &plan_of(&c, &fr), &f).reason, Some(RefuseReason::ThingNone));
    fr.unbound = vec![Unbound::role(Role::Patient, "ghost")];
    assert_eq!(judge(&c, &plan_of(&c, &fr), &f).reason, Some(RefuseReason::ThingNotSeen));
}

#[test]
fn judge_species_and_body_gates() {
    let c = cat();
    let brk = plan_of(&c, &frame("break", &[(Role::Patient, item(3))]));
    let mut f = kitchen();
    f.species.hands = 0;
    f.species.grip = 0.0;
    f.body.free_hands = 0;
    assert_eq!(judge(&c, &brk, &f).reason, Some(RefuseReason::SpeciesCannot));
    let mut f = kitchen();
    f.body.asleep = true;
    assert_eq!(judge(&c, &brk, &f).reason, Some(RefuseReason::BodyDown));
    assert!(judge(&c, &plan_of(&c, &frame("sleep", &[])), &f).ok);
    let mut f = kitchen();
    f.body.tired = 4;
    assert_eq!(judge(&c, &brk, &f).reason, Some(RefuseReason::BodyTired));
    assert!(judge(&c, &plan_of(&c, &frame("say", &[])), &f).ok);
    let mut f = kitchen();
    f.body.free_hands = 0;
    assert_eq!(judge(&c, &brk, &f).reason, Some(RefuseReason::BodyNoHands));
    f.body.free_hands = 2;
    f.body.hurt_hands = true;
    let r = judge(&c, &brk, &f);
    assert_eq!((r.reason, r.attempt), (Some(RefuseReason::BodyHurt), true));
    let mut f = kitchen();
    f.species.speech = false;
    assert_eq!(judge(&c, &plan_of(&c, &frame("say", &[])), &f).reason, Some(RefuseReason::SpeciesCannot));
}

#[test]
fn judge_difficulty_piles_up() {
    let c = cat();
    let p = plan_of(&c, &frame("cut", &[(Role::Patient, item(1)), (Role::Instrument, item(2))]));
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
    let r = judge(&c, &plan_of(&c, &frame("cut", &[(Role::Patient, item(1))])), &f);
    assert!(r.ok);
    assert_eq!(r.bind.get(&Role::Instrument), Some(&item(2)));
    // PY-BUG-4: a named but unseen instrument is not silently replaced...
    let ghost = plan_of(&c, &frame("cut", &[(Role::Patient, item(1)), (Role::Instrument, item(99))]));
    assert_eq!(judge(&c, &ghost, &f).reason, Some(RefuseReason::ThingNotSeen));
    // ...unless Python parity is asked for.
    let r = judge_with(&c, &ghost, &f, &JudgeRules::python_parity());
    assert_eq!(r.bind.get(&Role::Instrument), Some(&item(2)));
    // a named thing that is no tool; no tool at all.
    let blunt = plan_of(&c, &frame("cut", &[(Role::Patient, item(1)), (Role::Instrument, item(3))]));
    assert_eq!(judge(&c, &blunt, &f).reason, Some(RefuseReason::ThingNoTool));
    let mut bare = kitchen();
    bare.entities.remove(&item(2));
    assert_eq!(judge(&c, &plan_of(&c, &frame("cut", &[(Role::Patient, item(1))])), &bare).reason, Some(RefuseReason::ThingNoTool));
    // the patient itself is never taken as its own tool.
    let mut selfcut = human_facts().with_entity(item(1), held(entity(EntityKind::Thing, &["cuttable", "sharp"])));
    assert_eq!(judge(&c, &plan_of(&c, &frame("cut", &[(Role::Patient, item(1))])), &selfcut).reason, Some(RefuseReason::ThingNoTool));
    // [NEW] own tools make craft one step easier.
    selfcut = kitchen();
    selfcut.entities.get_mut(&item(2)).unwrap().mine = true;
    assert_eq!(judge(&c, &plan_of(&c, &frame("cut", &[(Role::Patient, item(1))])), &selfcut).difficulty, Difficulty::Routine);
    // find_tool: held first, then reach, ids sorted.
    let two = kitchen().with_entity(item(0), entity(EntityKind::Thing, &["sharp"]));
    assert_eq!(find_tool(&two, &[pk("sharp")], &[]), Some(item(2)));
    assert_eq!(find_tool(&two, &[pk("sharp")], &[&item(2)]), Some(item(0)));
}

#[test]
fn judge_tool_quality_makeshift() {
    let c = cat();
    let fam = FamilyId::new("craft").unwrap();
    let nail = ClassDef::new("drive_nail", &fam, "attach(patient,destination)", 1.0).unwrap().with_need(Need::parse("tool:instrument:hammer|hard").unwrap());
    let c2 = ActsCatalog::load(&CoreData::embedded(), &[FamilyData { id: Some(fam), classes: vec![nail], ..FamilyData::default() }]).unwrap();
    let base = human_facts().with_entity(item(1), held(entity(EntityKind::Thing, &["attachable", "grabbable"])));
    let fr = frame("drive_nail", &[(Role::Patient, item(1))]);
    let stone = base.clone().with_entity(item(5), entity(EntityKind::Thing, &["hard"]));
    let hammer = stone.clone().with_entity(item(6), entity(EntityKind::Thing, &["hammer", "hard"]));
    let r = judge(&c2, &plan_of(&c2, &fr), &stone);
    assert_eq!((r.ok, r.difficulty, r.bind.get(&Role::Instrument)), (true, Difficulty::Average, Some(&item(5))));
    // the proper tool is preferred even with a larger id, and costs no step.
    let r = judge(&c2, &plan_of(&c2, &fr), &hammer);
    assert_eq!((r.difficulty, r.bind.get(&Role::Instrument)), (Difficulty::Easy, Some(&item(6))));
    assert_eq!(judge(&c2, &plan_of(&c2, &fr), &base).reason, Some(RefuseReason::ThingNoTool));
    drop(c);
}

#[test]
fn judge_reach_held_lift_place() {
    let c = cat();
    let mut f = kitchen();
    f.entities.get_mut(&item(3)).unwrap().reach = false;
    assert_eq!(judge(&c, &plan_of(&c, &frame("break", &[(Role::Patient, item(3))])), &f).reason, Some(RefuseReason::ThingNoReach));
    assert_eq!(judge(&c, &plan_of(&c, &frame("throw", &[(Role::Patient, item(3))])), &f).reason, Some(RefuseReason::ThingNotHeld));
    let f = kitchen().with_entity(item(4), entity(EntityKind::Thing, &["heavy"]));
    assert_eq!(judge(&c, &plan_of(&c, &frame("throw", &[(Role::Patient, item(4))])), &f).reason, Some(RefuseReason::ThingUnfit));
    assert!(judge(&c, &plan_of(&c, &frame("throw", &[(Role::Patient, item(3))])), &f).ok);
    let mut f = kitchen();
    f.body.lift_kg = Some(30.0);
    f.entities.get_mut(&item(3)).unwrap().mass_kg = Some(80.0);
    let r = judge(&c, &plan_of(&c, &frame("grasp", &[(Role::Patient, item(3))])), &f);
    assert_eq!((r.reason, r.attempt, r.failed_step), (Some(RefuseReason::BodyWeak), true, Some(0)));
    assert_eq!(judge(&c, &plan_of(&c, &frame("open", &[(Role::Patient, item(3))])), &f).reason, Some(RefuseReason::ThingUnfit));
    // place needs: water, fire (a burning thing at hand counts), ground, light.
    let f = kitchen();
    assert_eq!(judge(&c, &plan_of(&c, &frame("wet", &[(Role::Patient, item(1))])), &f).reason, Some(RefuseReason::PlaceNoWater));
    assert_eq!(judge(&c, &plan_of(&c, &frame("heat", &[(Role::Patient, item(1))])), &f).reason, Some(RefuseReason::PlaceNoFire));
    assert_eq!(judge(&c, &plan_of(&c, &frame("dig", &[])), &f).reason, Some(RefuseReason::PlaceNoGround));
    let hearth = kitchen().with_entity(item(8), entity(EntityKind::Thing, &["heat_source"]));
    assert!(judge(&c, &plan_of(&c, &frame("cook", &[(Role::Patient, item(1))])), &hearth).ok);
    let mut yard = kitchen();
    yard.place.props = vec![pk("ground"), pk("water")];
    assert!(judge(&c, &plan_of(&c, &frame("dig", &[])), &yard).ok);
    assert!(judge(&c, &plan_of(&c, &frame("wash", &[(Role::Patient, item(1))])), &yard).ok);
    yard.place.lux_ok = false;
    let text = yard.clone().with_entity(item(7), entity(EntityKind::Text, &["text"]));
    assert_eq!(judge(&c, &plan_of(&c, &frame("read_mark", &[(Role::Patient, item(7))])), &text).reason, Some(RefuseReason::PlaceDark));
    // the hardest skilled step sets the roll: lead_creature = control_creature (average) > move_self (routine).
    let beast = EntityId::Actor(ActorId::Creature(CreatureId(4)));
    let f = kitchen().with_entity(beast.clone(), entity(EntityKind::Beast, &["alive", "tame"]));
    let r = judge(&c, &plan_of(&c, &frame("lead_creature", &[(Role::Patient, beast), (Role::Destination, EntityId::Place(PlaceId(2)))])), &f);
    assert_eq!((r.ok, r.skill, r.difficulty), (true, Some(SkillId::ATHLETICS), Difficulty::Average));
}

#[test]
fn sharpen_works_on_a_knife() {
    // PY-BUG-3.
    let c = cat();
    let f = kitchen();
    let fr = frame("sharpen", &[(Role::Patient, item(2))]);
    assert_eq!(judge(&c, &plan_of(&c, &fr), &f).reason, Some(RefuseReason::ThingNoTool));
    let f = f.with_entity(item(5), entity(EntityKind::Thing, &["sharpener", "hard"]));
    let p = plan_of(&c, &fr);
    let r = judge(&c, &p, &f);
    assert!(r.ok);
    assert_eq!(r.bind.get(&Role::Instrument), Some(&item(5)));
    let res = outcome(&OutcomeCtx { cat: &c, actor: person(1), facts: &f, ruling: Some(&r), place: None, n: 1 }, &p, None, 150.0);
    assert!(res.effects.iter().any(|e| matches!(e, ActEffect::StateChange { to, .. } if to.as_str() == "sharpened")));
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
    assert_eq!(judge_with(&c, &p, &f, &JudgeRules::python_parity()).reason, Some(RefuseReason::BodyNoHands));
}

#[test]
fn social_qualification() {
    let c = cat();
    let b = person(2);
    let mut owned = entity(EntityKind::Thing, &["grabbable"]);
    owned.owner = Some(b);
    let other = EntityId::Actor(b);
    let f = kitchen().with_entity(item(10), owned).with_entity(other.clone(), entity(EntityKind::Person, &["alive"]));
    let grasp = plan_of(&c, &frame("grasp", &[(Role::Patient, item(10))]));
    let r = judge(&c, &grasp, &f);
    assert!(r.ok, "society never forbids");
    assert_eq!(r.quals, vec![Offence { kind: OffenceKind::Stole, victim: b }]);
    let mut consent = f.clone();
    consent.consent.insert(b);
    assert!(judge(&c, &grasp, &consent).quals.is_empty());
    let mut mine = f.clone();
    mine.entities.get_mut(&item(10)).unwrap().mine = true;
    assert!(judge(&c, &grasp, &mine).quals.is_empty());
    assert!(judge(&c, &plan_of(&c, &frame("grasp", &[(Role::Patient, item(3))])), &f).quals.is_empty(), "unowned");
    let strike = judge(&c, &plan_of(&c, &frame("strike", &[(Role::Patient, other.clone())])), &f);
    assert_eq!(strike.quals, vec![Offence { kind: OffenceKind::Struck, victim: b }]);
    let express = frame("express", &[(Role::Patient, other.clone())]);
    assert!(quals(&c, &plan_of(&c, &express), &f, &JudgeRules::default()).is_empty());
    // express takes only manner: the patient is not a role of the primitive, so even a hard manner tags nothing.
    assert!(quals(&c, &plan_of(&c, &with_text(express, Role::Manner, "hard")), &f, &JudgeRules::default()).is_empty());
    // PY-BUG-6: a touch is an insult only when rude, or always under Python parity.
    let touch = frame("body_contact", &[(Role::Patient, other.clone())]);
    assert!(quals(&c, &plan_of(&c, &touch), &f, &JudgeRules::default()).is_empty());
    assert_eq!(quals(&c, &plan_of(&c, &touch), &f, &JudgeRules::python_parity()), vec![Offence { kind: OffenceKind::Insulted, victim: b }]);
    assert_eq!(quals(&c, &plan_of(&c, &with_text(touch, Role::Manner, "insult")), &f, &JudgeRules::default()).len(), 1);
    // bring = grasp > carry > release of an owned thing: one offence, not three.
    let bring = plan_of(&c, &frame("bring", &[(Role::Patient, item(10)), (Role::Destination, other)]));
    assert_eq!(quals(&c, &bring, &f, &JudgeRules::default()).len(), 1);
}

#[test]
fn an_owner_who_gets_his_thing_back_is_not_robbed() {
    // DECISIONS.md 68 (s11 3.5 tags every 'transfer_possession' of a thing that is not the actor's): given to
    // its owner it is no theft; given to anybody else, or to nobody known, it is one.
    let c = cat();
    let (owner, other) = (person(2), person(3));
    let mut loan = held(entity(EntityKind::Thing, &["grabbable"]));
    loan.owner = Some(owner);
    let mut f = kitchen().with_entity(item(10), loan);
    for who in [owner, other] {
        f = f.with_entity(EntityId::Actor(who), entity(EntityKind::Person, &["alive"]));
    }
    let stolen = vec![Offence { kind: OffenceKind::Stole, victim: owner }];
    for (to, want) in [(Some(owner), vec![]), (Some(other), stolen.clone()), (None, stolen)] {
        let mut roles = vec![(Role::Patient, item(10))];
        roles.extend(to.map(|who| (Role::Recipient, EntityId::Actor(who))));
        let plan = plan_of(&c, &frame("transfer_possession", &roles));
        assert_eq!(quals(&c, &plan, &f, &JudgeRules::default()), want, "to {to:?}");
    }
    // Taking it out of the owner's hands stays a theft, whoever is named beside it.
    let grasp = plan_of(&c, &frame("grasp", &[(Role::Patient, item(10)), (Role::Recipient, EntityId::Actor(owner))]));
    assert_eq!(quals(&c, &grasp, &f, &JudgeRules::default()).len(), 1);
}

#[test]
fn putting_on_what_another_owns_takes_it() {
    // DECISIONS.md 28 (s11 3.5 does not list 'wear'): a cloak that is not in the hand is taken before it is
    // put on, so it is a theft like 'grasp'.
    let c = cat();
    let dress = plan_of(&c, &frame("dress", &[(Role::Patient, item(10))]));
    let ruled = |change: fn(&mut EntityFacts), consent: bool| {
        let mut cloak = entity(EntityKind::Thing, &["grabbable", "wearable"]);
        cloak.owner = Some(person(2));
        change(&mut cloak);
        let mut f = kitchen().with_entity(item(10), cloak);
        if consent {
            f.consent.insert(person(2));
        }
        let r = judge(&c, &dress, &f);
        assert!(r.ok, "society never forbids: {r:?}");
        r.quals
    };
    assert_eq!(ruled(|_| {}, false), vec![Offence { kind: OffenceKind::Stole, victim: person(2) }]);
    assert_eq!(ruled(|e| e.held = true, false), vec![], "held: whoever took it took it before");
    assert_eq!(ruled(|e| e.mine = true, false), vec![]);
    assert_eq!(ruled(|e| e.owner = None, false), vec![]);
    assert_eq!(ruled(|_| {}, true), vec![]);
}

#[test]
fn frame_validation() {
    let c = cat();
    let f = kitchen();
    assert!(frame_faults(&c, &frame("cut", &[(Role::Patient, item(1))]), &f).is_empty());
    let unseen = frame_faults(&c, &frame("cut", &[(Role::Patient, item(50))]), &f);
    assert_eq!(unseen[0].refusal().reason, RefuseReason::ThingNotSeen);
    assert_eq!(frame_faults(&c, &frame("dance", &[]), &f)[0].refusal().reason, RefuseReason::Unclear);
    // a thing cannot be a recipient.
    assert_eq!(frame_faults(&c, &frame("feed", &[(Role::Patient, item(1)), (Role::Recipient, item(3))]), &f), vec![FrameFault::Kind(Role::Recipient)]);
    assert_eq!(frame_faults(&c, &with_text(frame("wait", &[]), Role::Amount, "soon"), &f), vec![FrameFault::Amount]);
    let mut bad = frame("cut", &[]);
    bad.roles.insert(Role::Patient, RoleFill::Text("bread".into()));
    assert_eq!(frame_faults(&c, &bad, &f)[0].refusal().reason, RefuseReason::Unclear);
}

// ------------------------------------------------------------------------------------------- outcome

fn cut_outcome(d: Option<i8>) -> ActResult {
    let c = cat();
    let f = kitchen();
    let p = plan_of(&c, &frame("cut", &[(Role::Patient, item(1)), (Role::Instrument, item(2))]));
    outcome(&OutcomeCtx { cat: &c, actor: person(1), facts: &f, ruling: None, place: Some(PlaceId(9)), n: 7 }, &p, d.map(|v| Degree::from_value(v).unwrap()), 4.0)
}

#[test]
fn outcome_table_cut() {
    let cut = StateKey::new("cut").unwrap();
    for d in [None, Some(3), Some(2)] {
        let r = cut_outcome(d);
        assert_eq!((r.done, r.feel), (true, Feel::Done));
        assert_eq!(r.effects.len(), 2);
        assert_eq!(r.effects[0], ActEffect::StateChange { entity: item(1), from: None, to: cut.clone() });
        assert!(matches!(&r.effects[1], ActEffect::Trace { place: Some(PlaceId(9)), kind: TraceKind::Shavings, life: Some(l), .. } if *l == Span::std_days(14)));
    }
    let r = cut_outcome(Some(1));
    assert_eq!((r.done, r.feel, r.effects.len()), (true, Feel::DoneSlow, 2));
    let r = cut_outcome(Some(-1));
    assert_eq!((r.done, r.feel, r.effects.len()), (false, Feel::Partial, 0));
    let r = cut_outcome(Some(-2));
    assert_eq!(r.feel, Feel::Spoiled);
    assert_eq!(r.effects, vec![ActEffect::StateChange { entity: item(1), from: None, to: StateKey::new("spoiled").unwrap() }]);
    let r = cut_outcome(Some(-3));
    assert_eq!(r.feel, Feel::Hurt);
    assert_eq!(r.effects, vec![ActEffect::Wound { who: person(1), by: person(1), n: 7, kind: ActWound::Cut, site: WoundSite::Hand, severity: Severity::Minor }]);
    let r = cut_outcome(Some(-4));
    assert_eq!(r.effects, vec![ActEffect::Wound { who: person(1), by: person(1), n: 7, kind: ActWound::Cut, site: WoundSite::Hand, severity: Severity::Moderate }]);
    assert!(!r.done);
}

#[test]
fn a_fumbled_cut_wounds_the_living_patient_not_the_actor() {
    // spec-acts ACTS-2: the core mishap wound names the body it lands on.
    let c = cat();
    let other = person(2);
    let f = kitchen().with_entity(EntityId::Actor(other), entity(EntityKind::Person, &["alive"]));
    let p = plan_of(&c, &frame("cut", &[(Role::Patient, EntityId::Actor(other)), (Role::Instrument, item(2))]));
    let ctx = OutcomeCtx { cat: &c, actor: person(1), facts: &f, ruling: None, place: Some(PlaceId(9)), n: 5 };
    let r = outcome(&ctx, &p, Some(Degree::Fumble), 4.0);
    assert_eq!(r.effects, vec![ActEffect::Wound { who: other, by: person(1), n: 5, kind: ActWound::Cut, site: WoundSite::Body, severity: Severity::Minor }]);
    assert_eq!(r.feel, Feel::Spoiled, "the actor himself is not hurt");
    // Lowered onto the patient's body, not onto the actor's working arm.
    let low = lower(&r.effects, &f);
    assert!(matches!(&low[..], [Effect::Wound { who, wound }] if *who == other && wound.part == Some(BodyPart::Chest)), "{low:?}");
    // Cutting a thing stays a cut to the actor's own hand; a strain (break) on a person stays the actor's.
    assert!(matches!(&cut_outcome(Some(-3)).effects[..], [ActEffect::Wound { who, by, site: WoundSite::Hand, .. }] if *who == person(1) && *by == person(1)));
    let brk = plan_of(&c, &frame("break", &[(Role::Patient, EntityId::Actor(other))]));
    let r = outcome(&ctx, &brk, Some(Degree::Fumble), 4.0);
    assert!(r.effects.iter().all(|e| !matches!(e, ActEffect::Wound { who, .. } if *who == other)), "{:?}", r.effects);
    // Cutting oneself (Myself patient) wounds the actor.
    let me = kitchen().with_entity(EntityId::Actor(person(1)), entity(EntityKind::Myself, &[]));
    let own = plan_of(&c, &frame("cut", &[(Role::Patient, EntityId::Actor(person(1))), (Role::Instrument, item(2))]));
    let r = outcome(&OutcomeCtx { facts: &me, ..ctx }, &own, Some(Degree::Fumble), 4.0);
    assert!(matches!(&r.effects[..], [ActEffect::Wound { who, .. }] if *who == person(1)), "{:?}", r.effects);
    assert_eq!(r.feel, Feel::Hurt);
}

#[test]
fn outcome_dig_and_feel_fallbacks() {
    let c = cat();
    let f = kitchen();
    let ctx = OutcomeCtx { cat: &c, actor: person(1), facts: &f, ruling: None, place: Some(PlaceId(9)), n: 3 };
    let dig = plan_of(&c, &frame("dig", &[]));
    let r = outcome(&ctx, &dig, None, 120.0);
    let kinds: Vec<TraceKind> = r.effects.iter().filter_map(|e| if let ActEffect::Trace { kind, .. } = e { Some(*kind) } else { None }).collect();
    assert_eq!(kinds, vec![TraceKind::Hole, TraceKind::Dug]);
    let r = outcome(&ctx, &dig, Some(Degree::Fumble), 120.0);
    assert_eq!(r.effects, vec![ActEffect::Wound { who: person(1), by: person(1), n: 3, kind: ActWound::Strain, site: WoundSite::Hand, severity: Severity::Minor }]);
    // -2 without a state effect: partial. -3 without a risk: spoiled if a thing was spoiled, else partial.
    assert_eq!(outcome(&ctx, &dig, Some(Degree::BadFailure), 1.0).feel, Feel::Partial);
    let say = plan_of(&c, &frame("say", &[]));
    assert_eq!(outcome(&ctx, &say, Some(Degree::Fumble), 1.0).feel, Feel::Partial);
    let f2 = kitchen().with_entity(item(4), entity(EntityKind::Thing, &["deformable"]));
    let ctx2 = OutcomeCtx { facts: &f2, ..ctx };
    let deform = plan_of(&c, &frame("deform", &[(Role::Patient, item(4))]));
    assert_eq!(outcome(&ctx2, &deform, Some(Degree::Fumble), 1.0).feel, Feel::Spoiled);
    // [NEW] a spill is a stain, never a bruise.
    let f3 = kitchen().with_entity(item(4), held(entity(EntityKind::Substance, &["liquid"])));
    let ctx3 = OutcomeCtx { facts: &f3, ..ctx };
    let pour = plan_of(&c, &frame("pour", &[(Role::Patient, item(4))]));
    let r = outcome(&ctx3, &pour, Some(Degree::Impossible), 3.0);
    assert!(r.effects.iter().all(|e| !matches!(e, ActEffect::Wound { .. })));
    assert!(r.effects.iter().any(|e| matches!(e, ActEffect::Trace { kind: TraceKind::Stain, .. })));
    assert_eq!(r.feel, Feel::Spoiled);
}

#[test]
fn declared_effects_are_emitted() {
    // PY-BUG-1 and PY-BUG-2.
    let c = cat();
    let b = EntityId::Actor(person(2));
    let room = EntityId::Place(PlaceId(3));
    let mut crop = entity(EntityKind::Thing, &["ripe"]);
    crop.mass_kg = Some(2.0);
    let f = kitchen().with_entity(b.clone(), entity(EntityKind::Person, &["alive"])).with_entity(room.clone(), entity(EntityKind::Place, &[])).with_entity(item(6), crop);
    let ctx = OutcomeCtx { cat: &c, actor: person(1), facts: &f, ruling: None, place: Some(PlaceId(9)), n: 1 };
    let run = |fr: ActFrame| outcome(&ctx, &plan_of(&c, &fr), None, 1.0).effects;
    let fx = run(frame("bring", &[(Role::Patient, item(1)), (Role::Destination, room.clone())]));
    assert!(matches!(&fx[0], ActEffect::Hold { entity, .. } if *entity == item(1)));
    assert!(fx.iter().any(|e| matches!(e, ActEffect::MoveEntity { to: MoveTo::WithActor(_), .. })));
    assert!(fx.iter().any(|e| matches!(e, ActEffect::Drop { at: Some(at), .. } if *at == room)));
    assert!(fx.iter().any(|e| matches!(e, ActEffect::Trace { kind: TraceKind::Footprint, .. })));
    let fx = run(frame("move_self", &[(Role::Destination, room.clone())]));
    assert!(matches!(&fx[0], ActEffect::MoveSelf { to, .. } if *to == room));
    assert_eq!(lower(&fx, &f).iter().filter(|e| matches!(e, Effect::Move { .. })).count(), 1);
    let fx = run(frame("ingest", &[(Role::Patient, item(1))]));
    assert!(matches!(&fx[0], ActEffect::Need { need: BodyNeed::Food, source: Some(_), .. }));
    let fx = run(with_text(frame("say", &[(Role::Recipient, b.clone())]), Role::Topic, "weather"));
    assert!(matches!(&fx[0], ActEffect::Signal { kind: SignalKind::Say, to: Some(_), topic: Some(t), .. } if t == "weather"));
    let fx = run(frame("look", &[(Role::Patient, item(3))]));
    assert_eq!(fx, vec![ActEffect::Learn { who: person(1), about: KnowRef::Entity(item(3)) }]);
    // REQ-ACTS-2: handed over means into the hand; the other's by the item record only when it was the
    // actor's to give, not when it is someone else's.
    let feed = frame("feed", &[(Role::Patient, item(2)), (Role::Recipient, b.clone())]);
    let hand_over = ActEffect::MoveEntity { entity: item(2), to: MoveTo::At(b.clone()) };
    let fed = |mine: bool, owner: ActorId| {
        let mut facts = f.clone();
        let e = facts.entities.get_mut(&item(2)).unwrap();
        (e.mine, e.owner) = (mine, Some(owner));
        let ctx = OutcomeCtx { cat: &c, actor: person(1), facts: &facts, ruling: None, place: Some(PlaceId(9)), n: 1 };
        (outcome(&ctx, &plan_of(&c, &feed), None, 1.0).effects, facts)
    };
    let (fx, theirs) = fed(false, person(3));
    assert_eq!(fx, vec![hand_over.clone()]);
    assert!(matches!(&lower(&fx, &theirs)[..], [Effect::ItemMoved { item: ItemId(2), .. }]));
    let (fx, own) = fed(true, person(1));
    assert_eq!(fx, vec![hand_over, ActEffect::OwnerChange { entity: item(2), to: b.clone() }]);
    assert!(matches!(&lower(&fx, &own)[..], [Effect::ItemMoved { .. }, Effect::ItemOwner { to: Some(o), .. }] if Some(*o) == b.actor()));
    let fx = run(with_text(frame("posture", &[]), Role::Manner, "sit"));
    assert_eq!(lower(&fx, &f), vec![Effect::Posture { who: person(1), to: we_contracts::scales::Posture::Sit }]);
    assert!(matches!(run(frame("bind", &[(Role::Recipient, b.clone())]))[0], ActEffect::Obligation { .. }));
    assert!(matches!(run(frame("search", &[]))[0], ActEffect::Found { .. }));
    assert!(matches!(run(frame("stop", &[]))[0], ActEffect::ProcessControl { ask: ProcessAsk::Stop, .. }));
    assert!(matches!(run(with_text(frame("practice", &[]), Role::Topic, "lute"))[0], ActEffect::Practice { .. }));
    // harvest: rule sets "picked" and yields produce exactly once.
    let fx = run(frame("harvest", &[(Role::Patient, item(6))]));
    assert_eq!(fx.iter().filter(|e| matches!(e, ActEffect::Made { .. })).count(), 1);
    assert!(fx.iter().any(|e| matches!(e, ActEffect::StateChange { to, .. } if to.as_str() == "picked")));
    let low = lower(&fx, &f);
    // The open state goes to the entity-state store, then the thing is used up by the product.
    assert!(matches!(&low[0], Effect::EntityState { entity, from: None, to } if *entity == item(6) && to.as_str() == "picked"), "{low:?}");
    assert!(matches!(&low[1], Effect::ItemMade { spec, .. } if spec.mass_kg == 2.0 && spec.kind == ItemKind::Food), "{low:?}");
    // a strike on a person leaves the state to the fight family; on a thing it marks it.
    assert!(run(frame("strike", &[(Role::Patient, b)])).is_empty());
    assert!(matches!(&run(frame("strike", &[(Role::Patient, item(3))]))[0], ActEffect::StateChange { to, .. } if to.as_str() == "struck"));
    for e in lower(&run(frame("break", &[(Role::Patient, item(3))])), &f) {
        assert!(we_contracts::Record::check(&e).is_ok());
    }
}

#[test]
fn wound_mapping() {
    let w = body_wound(ActWound::Cut, WoundSite::Hand, Severity::Minor).unwrap();
    assert_eq!((w.kind, w.part, w.severity), (WoundKind::Cut, Some(BodyPart::RightArm), 1));
    let w = body_wound(ActWound::Strain, WoundSite::Body, Severity::Moderate).unwrap();
    assert_eq!((w.kind, w.part, w.severity), (WoundKind::Blunt, Some(BodyPart::Chest), 2));
    assert!(body_wound(ActWound::Choke, WoundSite::Body, Severity::Minor).is_none());
}

// ---------------------------------------------------------------------------------- process, traces

#[test]
fn process_lifecycle() {
    let c = cat();
    let p0 = plan_of(&c, &frame("cook", &[(Role::Patient, item(1))]));
    let fx = vec![ActEffect::StateChange { entity: item(1), from: None, to: StateKey::new("cooked").unwrap() }, ActEffect::Wait { who: person(1), seconds: 1.0 }];
    let data = SimpleValue::text("recipe");
    let mut p = Process::start(we_contracts::keys::ProcessId(1), person(1), p0.clone(), 100.0, None, fx.clone(), FamilyId::new("food").unwrap(), data.clone(), Instant::ZERO);
    assert!(!p.advance(40.0, 1.0));
    assert_eq!((p.left_s(), p.state, &p.data), (60.0, ProcState::Going, &data));
    let half = p.interrupt();
    assert_eq!(half, vec![ActEffect::StateChange { entity: item(1), from: None, to: StateKey::new("half").unwrap() }]);
    assert_eq!((p.state, p.left_s()), (ProcState::Stopped, 0.0));
    assert!(p.interrupt().is_empty() && !p.advance(100.0, 1.0));
    let mut q = Process::start(we_contracts::keys::ProcessId(2), person(1), p0.clone(), 100.0, None, fx.clone(), FamilyId::core(), SimpleValue::NULL, Instant::ZERO);
    assert!(q.interrupt().is_empty(), "nothing done, nothing half-made");
    let mut r = Process::start(we_contracts::keys::ProcessId(3), person(1), p0, 100.0, None, fx, FamilyId::core(), SimpleValue::NULL, Instant::ZERO);
    assert!(!r.advance(1000.0, 0.0), "tempo floor 0.05: 50 work-seconds");
    assert_eq!(r.done_s, 50.0);
    assert!(!r.advance(-5.0, 1.0));
    assert!(r.advance(50.0, 1.0));
    assert_eq!(r.state, ProcState::Done);
    assert_eq!(r.current_step(&[1.0, 1.0]), 1);
}

#[test]
fn trace_lifetimes_and_store() {
    let out = TraceEnv::default();
    assert_eq!(life_of(TraceKind::Footprint, TraceEnv { rain: true, ..out }), Span::seconds(2160));
    assert_eq!(life_of(TraceKind::Smell, TraceEnv { rain: true, wind: true, ..out }), Span::seconds(216));
    assert_eq!(life_of(TraceKind::Other, out), Span::seconds(3600));
    assert_eq!(life_of(TraceKind::Footprint, TraceEnv { indoors: true, rain: true, wind: true }), Span::hours(24));
    assert_eq!(life_of(TraceKind::Hole, TraceEnv { rain: true, wind: true, ..out }), Span::std_days(90));
    assert_eq!(channel_of(TraceKind::Smell), Channel::Smell);
    assert_eq!(channel_of(TraceKind::Ash), Channel::Sight);
    let mut s = TraceStore::default();
    let pl = PlaceId(1);
    let t0 = Instant::ZERO;
    let fam = FamilyId::new("elements").unwrap();
    s.add(pl, TraceKind::Ash, TraceKey::from(TraceKind::Ash), Channel::Sight, person(1), t0, fam.clone(), Some(Span::seconds(600)), SimpleValue::text("on"));
    let alive = s.alive(pl, t0 + Span::seconds(300), None);
    assert_eq!(alive.len(), 1);
    assert_eq!(alive[0].1, 0.5);
    assert_eq!((alive[0].0.kind, alive[0].0.at), (TraceKind::Ash, t0));
    assert!(s.alive(pl, t0 + Span::seconds(700), None).is_empty());
    assert!(s.alive(pl, t0 + Span::seconds(300), Some(&FamilyId::core())).is_empty());
    assert_eq!(s.alive(pl, t0 + Span::seconds(300), Some(&fam)).len(), 1);
    // future-dated: hidden now, kept by decay; expired: dropped with its place.
    s.add(PlaceId(2), TraceKind::Smell, TraceKey::new("smoke_smell").unwrap(), Channel::Smell, person(1), t0 + Span::hours(1), FamilyId::core(), Some(life_of(TraceKind::Smell, out)), SimpleValue::NULL);
    assert!(s.present(PlaceId(2), t0).is_empty());
    s.decay(t0 + Span::seconds(700));
    assert_eq!(s.len(), 1);
    assert!(!s.by_place.contains_key(&pl));
    let seen = s.present(PlaceId(2), t0 + Span::hours(2));
    assert_eq!((seen[0].kind, seen[0].channel, seen[0].fresh), (TraceKind::Smell, Channel::Smell, 0.5));
    // The exact key survives next to the coarse kind (REQ-TRACEKEY).
    assert_eq!(seen[0].key.as_str(), "smoke_smell");
    // permanent family trace.
    s.add(pl, TraceKind::Other, TraceKey::new("pyre_ash").unwrap(), Channel::Sight, person(1), t0, fam, None, SimpleValue::NULL);
    s.decay(t0 + Span::std_days(10_000));
    assert_eq!(s.alive(pl, t0 + Span::std_days(10_000), None)[0].1, 1.0);
    // The sense is the trace's own, not the one of its coarse kind (s12 trace tables).
    let far = PlaceId(3);
    for (kind, key, channel) in [(TraceKind::Other, "vomit", Channel::Smell), (TraceKind::Smell, "steam", Channel::Sight)] {
        s.add(far, kind, TraceKey::new(key).unwrap(), channel, person(1), t0, FamilyId::core(), Some(life_of(kind, out)), SimpleValue::NULL);
    }
    let senses: Vec<(String, Channel)> = s.present(far, t0).into_iter().map(|t| (t.key.as_str().to_string(), t.channel)).collect();
    assert_eq!(senses, [("vomit".to_string(), Channel::Smell), ("steam".to_string(), Channel::Sight)]);
}

// -------------------------------------------------------------------------------------------- notice

#[test]
fn notice_examples() {
    let sig = ActSignature { sight: SightSig::Figure, sound: SoundSig::Quiet, smell: SmellSig::Clear };
    assert_eq!(noticed(&sig, SightLevel::Motion, HearLevel::Voice, SmellLevel::None), Some(Channel::Hearing));
    assert_eq!(noticed(&sig, SightLevel::Motion, HearLevel::Noise, SmellLevel::None), None);
    assert_eq!(noticed(&sig, SightLevel::Face, HearLevel::None, SmellLevel::None), Some(Channel::Sight));
    assert_eq!(noticed(&sig, SightLevel::None, HearLevel::None, SmellLevel::Clear), Some(Channel::Smell));
    assert_eq!(noticed(&sig, SightLevel::None, HearLevel::None, SmellLevel::Faint), None);
    let c = cat();
    let f = frame("ignite", &[(Role::Patient, item(1))]);
    assert_eq!(signature(&c, &plan_of(&c, &f)), ActSignature { sight: SightSig::Figure, sound: SoundSig::Quiet, smell: SmellSig::Clear });
    // strongest per channel over the steps; [NEW] manner shifts the sound.
    let wash = plan_of(&c, &frame("wash", &[(Role::Patient, item(1))]));
    assert_eq!(signature(&c, &wash).sight, SightSig::Figure);
    let brk = frame("exert_force", &[(Role::Patient, item(1))]);
    assert_eq!(signature(&c, &plan_of(&c, &brk)).sound, SoundSig::Noise);
    assert_eq!(signature(&c, &plan_of(&c, &with_text(brk.clone(), Role::Manner, "covert"))).sound, SoundSig::Quiet);
    assert_eq!(signature(&c, &plan_of(&c, &with_text(brk, Role::Manner, "loud"))).sound, SoundSig::Loud);
    let obs = [
        ObserverView { observer: person(3), seen: SightLevel::Figure, heard: HearLevel::None, smelt: SmellLevel::None, bearing: BearingKey::Left },
        ObserverView { observer: person(2), seen: SightLevel::None, heard: HearLevel::None, smelt: SmellLevel::None, bearing: BearingKey::Ahead },
        ObserverView { observer: person(1), seen: SightLevel::Detail, heard: HearLevel::Words, smelt: SmellLevel::Clear, bearing: BearingKey::Near },
    ];
    let n = notices(&sig, person(1), &ClassId::new("ignite").unwrap(), Some("torch"), &obs);
    assert_eq!(n.len(), 1);
    assert_eq!((n[0].observer, n[0].channel, n[0].bearing), (person(3), Channel::Sight, BearingKey::Left));
}

// --------------------------------------------------------------------------------------------- offer

#[test]
fn offer_ranks_feasible_rows() {
    let c = cat();
    let mut bread = entity(EntityKind::Thing, &["grabbable", "edible", "cuttable", "cookable"]);
    bread.words = vec!["bread".into()];
    let mut torch = held(entity(EntityKind::Thing, &["grabbable", "flammable"]));
    torch.words = vec!["torch".into()];
    let mut far = entity(EntityKind::Thing, &["grabbable", "edible"]);
    far.words = vec!["apple".into()];
    far.reach = false;
    let mut f = human_facts().with_entity(item(1), bread).with_entity(item(2), torch).with_entity(item(3), far).with_entity(EntityId::Actor(person(2)), entity(EntityKind::Person, &["alive"]));
    f.entities.get_mut(&item(1)).unwrap().item_kind = Some(ItemKind::Food);
    f.needs.hunger = 1.0;
    let rows = offer(&c, &f, 10, &PlainUtility, &JudgeRules::default());
    // ingest bread: reach 1 + hunger 3 = 4; ignite torch is infeasible (no fire) and dropped; cook needs fire too.
    assert_eq!(rows[0].class.as_str(), "ingest");
    assert_eq!((rows[0].label.as_str(), rows[0].weight), ("bread", 4.0));
    assert!(rows.iter().all(|r| r.class.as_str() != "ignite" && r.class.as_str() != "cook"));
    assert!(rows.iter().all(|r| r.target != Some(item(3))), "out of reach things are skipped");
    assert!(rows.iter().any(|r| r.class.as_str() == "body_contact" && r.weight == 1.0));
    let mut far_person = entity(EntityKind::Person, &["alive"]);
    far_person.reach = false;
    let crowd = f.clone().with_entity(EntityId::Actor(person(5)), far_person);
    assert_eq!(offer(&c, &crowd, 10, &PlainUtility, &JudgeRules::default()), rows, "a far person is a candidate, but a touch out of reach is not feasible");
    assert_eq!(rows.iter().filter(|r| r.class.as_str() == "ingest").count(), 1, "one row per (class, label)");
    assert_eq!(offer(&c, &f, 1, &PlainUtility, &JudgeRules::default()).len(), 1);
    for r in &rows {
        assert!(judge(&c, &plan_of(&c, &r.frame()), &f).ok);
    }
    // fire at hand: the torch can be lit, held things weigh 3.
    let lit = f.clone().with_entity(item(9), entity(EntityKind::Thing, &["heat_source"]));
    let rows2 = offer_default(&c, &lit);
    assert_eq!(rows2.len(), OFFER_LIMIT);
    assert!(rows2.iter().any(|r| r.class.as_str() == "ignite" && r.weight == 3.0));
    // [NEW] own needs offer acts on oneself; a utility hook can reorder.
    f.needs.sleep = 0.9;
    let rows3 = offer(&c, &f, 10, &PlainUtility, &JudgeRules::default());
    assert!(rows3.iter().any(|r| r.class.as_str() == "sleep" && r.target.is_none()));
    struct Sleepy;
    impl OfferUtility for Sleepy {
        fn score(&self, class: &ClassId, _: Option<&EntityId>, _: &Facts, base: f64) -> f64 {
            if class.as_str() == "sleep" { 100.0 } else { base }
        }
    }
    assert_eq!(offer(&c, &f, 10, &Sleepy, &JudgeRules::default())[0].class.as_str(), "sleep");
    assert_eq!(rows, offer(&c, &{ let mut g = f.clone(); g.needs.sleep = 0.0; g }, 10, &PlainUtility, &JudgeRules::default()), "deterministic");
}

// -------------------------------------------------------------------------------------------- system

struct World {
    facts: Facts,
    tempo: f64,
    obs: Vec<ObserverView>,
}
impl ProcessWorld for World {
    fn tempo(&self, _: ActorId) -> f64 {
        self.tempo
    }
    fn facts(&self, _: ActorId) -> Option<Facts> {
        Some(self.facts.clone())
    }
    fn observers(&self, _: ActorId) -> Vec<ObserverView> {
        self.obs.clone()
    }
}

fn ctx<'a>(c: &'a ActsCatalog, fams: &'a Families<'a>, roller: &'a dyn SkillPort, step_s: Option<f64>, obs: &'a [ObserverView]) -> AttemptCtx<'a> {
    AttemptCtx { cat: c, families: fams, rules: JudgeRules::default(), now: Instant::at_minute(100), step_s, roller, observers: obs }
}

#[test]
fn attempt_commits_at_once() {
    let c = cat();
    let fams = Families::new();
    let roller = FixedRoller(Rolled::Degree(Degree::Great));
    let obs = [ObserverView { observer: person(2), seen: SightLevel::Detail, heard: HearLevel::Words, smelt: SmellLevel::None, bearing: BearingKey::Ahead }];
    let a = ctx(&c, &fams, &roller, None, &obs);
    let mut store = ActsStore::new();
    let mut ids = IdAlloc::default();
    let f = kitchen();
    let rep = store.attempt(&a, &mut ids, person(1), &f, &frame("cut", &[(Role::Patient, item(1))]));
    assert!(rep.observation.done);
    assert_eq!((rep.observation.feel, rep.observation.duration, rep.observation.going), (Feel::Done, CostClass::Moments, false));
    assert_eq!((rep.ledger.n, rep.ledger.degree, rep.ledger.seconds, rep.ledger.skill), (1, Some(Degree::Great), 4.0, Some(SkillId::CRAFT)));
    assert_eq!(store.n, 1);
    assert_eq!(store.traces.present(PlaceId(9), a.now).len(), 1);
    assert_eq!(store.log.len(), 1);
    assert_eq!(rep.noticed.len(), 1);
    assert!(rep.effects.iter().any(|e| matches!(e, ActEffect::SkillUsed { skill: SkillId::CRAFT, .. })));
    assert!(rep.effects.iter().any(|e| matches!(e, ActEffect::Time { seconds, .. } if *seconds == 4.0)));
    // A core trace carries its kind as its exact key, in the contract effect, the store and the event.
    assert!(rep.contract.iter().any(|e| matches!(e, Effect::Trace { kind: TraceKind::Shavings, key, .. } if key.as_str() == "shavings")));
    assert_eq!(store.traces.present(PlaceId(9), a.now)[0].key.as_str(), "shavings");
    assert!(rep.events.iter().any(|e| matches!(e, ActEvent::TraceLeft { kind: TraceKind::Shavings, key, .. } if key.as_str() == "shavings")));
    assert!(rep.contract.iter().any(|e| matches!(e, Effect::Skill { .. })));
    assert!(rep.contract.iter().any(|e| matches!(e, Effect::Time { spent, .. } if *spent == Span::seconds(4))));
    for e in &rep.contract {
        assert!(we_contracts::Record::check(e).is_ok(), "{e:?}");
    }
    assert_eq!(store.met_now(person(1), a.now), Some(2.3));
    assert_eq!(store.met_now(person(1), a.now + Span::seconds(60)), Some(2.3));
    assert_eq!(store.met_now(person(1), a.now + Span::seconds(61)), None);
    let kinds: Vec<&str> = rep.events.iter().map(ActEvent::kind).collect();
    assert_eq!(kinds, vec!["acts.attempted", "acts.noticed", "acts.entity_state_changed", "acts.trace_left", "acts.energy_spent"]);
    we_core::event::check_kinds(&[crate::KIND_AUDIENCES, we_core::event::KIND_AUDIENCES, we_checks::KIND_AUDIENCES]).unwrap();
    for ev in &rep.events {
        let env = ev.envelope(a.now, we_core::event::Scope::World, Some(PlaceId(9))).unwrap();
        assert!(crate::KIND_AUDIENCES.iter().any(|(k, _)| *k == env.kind));
        assert!(env.body.is_object());
    }
    // PY-BUG-9: done with difficulty takes 1.5 times longer.
    let slow = FixedRoller(Rolled::Degree(Degree::Success));
    let rep = store.attempt(&ctx(&c, &fams, &slow, None, &[]), &mut ids, person(1), &f, &frame("cut", &[(Role::Patient, item(1))]));
    assert_eq!((rep.ledger.seconds, rep.observation.feel), (6.0, Feel::DoneSlow));
    // no skill, no roll: the roller is never asked.
    let none = FixedRoller(Rolled::NoSheet);
    let rep = store.attempt(&ctx(&c, &fams, &none, None, &[]), &mut ids, person(1), &f, &frame("grasp", &[(Role::Patient, item(3))]));
    assert!(rep.observation.done && rep.ledger.degree.is_none());
    let rep = store.attempt(&ctx(&c, &fams, &none, None, &[]), &mut ids, person(1), &f, &frame("cut", &[(Role::Patient, item(1))]));
    assert_eq!(rep.observation.refused.unwrap().reason, RefuseReason::BodyDown);
    // the store round-trips through JSON.
    let json = serde_json::to_string(&store).unwrap();
    assert_eq!(serde_json::from_str::<ActsStore>(&json).unwrap(), store);
    we_core::canon::to_value(&store).unwrap();
    assert_eq!(store.drain_log().len(), 4);
}

#[test]
fn attempt_refusals_and_time() {
    let c = cat();
    let fams = Families::new();
    let roller = FixedRoller(Rolled::Degree(Degree::Critical));
    let a = ctx(&c, &fams, &roller, None, &[]);
    let mut store = ActsStore::new();
    let mut ids = IdAlloc::default();
    let mut f = kitchen();
    let rep = store.attempt(&a, &mut ids, person(1), &f, &frame("dance", &[]));
    assert_eq!((rep.observation.feel, rep.ledger.seconds, rep.observation.duration), (Feel::Refused, 0.0, CostClass::Instant));
    assert_eq!(rep.observation.refused.as_ref().unwrap().reason, RefuseReason::Unclear);
    let rep = store.attempt(&a, &mut ids, person(1), &f, &frame("cut", &[(Role::Patient, item(40))]));
    assert_eq!(rep.observation.refused.as_ref().unwrap().reason, RefuseReason::ThingNotSeen);
    assert_eq!(store.n, 0, "refusals do not consume roll numbers");
    // PY-BUG-11: too heavy to carry: the grasp was tried, its time is charged.
    f.body.lift_kg = Some(10.0);
    f.entities.get_mut(&item(3)).unwrap().mass_kg = Some(50.0);
    let f = f.with_entity(EntityId::Place(PlaceId(9)), entity(EntityKind::Place, &[]));
    let rep = store.attempt(&a, &mut ids, person(1), &f, &frame("fetch", &[(Role::Patient, item(3)), (Role::Source, EntityId::Place(PlaceId(9)))]));
    let r = rep.observation.refused.unwrap();
    assert_eq!((r.reason, r.role), (RefuseReason::BodyWeak, Some(Role::Patient)));
    assert!((rep.ledger.seconds - 1.75).abs() < 1e-12);
    assert!(rep.contract.iter().any(|e| matches!(e, Effect::Time { .. })));
    assert!(matches!(rep.events[0], ActEvent::Refused { attempt: true, .. }));
    assert_eq!(ActsStore::price(&a, &kitchen(), &frame("cook", &[(Role::Patient, item(1))])), None, "no fire");
    assert_eq!(ActsStore::price(&a, &kitchen(), &frame("cut", &[(Role::Patient, item(1))])), Some(4.0));
}

#[test]
fn offences_reach_the_contract() {
    let c = cat();
    let fams = Families::new();
    let roller = FixedRoller(Rolled::Degree(Degree::Critical));
    let obs = [ObserverView { observer: person(3), seen: SightLevel::Figure, heard: HearLevel::None, smelt: SmellLevel::None, bearing: BearingKey::Ahead }];
    let a = ctx(&c, &fams, &roller, None, &obs);
    let mut owned = entity(EntityKind::Thing, &["grabbable"]);
    owned.owner = Some(person(2));
    let f = kitchen().with_entity(item(10), owned);
    let mut store = ActsStore::new();
    let rep = store.attempt(&a, &mut IdAlloc::default(), person(1), &f, &frame("grasp", &[(Role::Patient, item(10))]));
    assert!(rep.observation.done, "theft is possible");
    assert_eq!(rep.contract[0], Effect::Offence { kind: OffenceKind::Stole, actor: PersonId(1), victim: Some(PersonId(2)) });
    assert!(rep.events.iter().any(|e| matches!(e, ActEvent::OffenceCommitted { witnesses, .. } if witnesses == &vec![person(3)])));
}

#[test]
fn long_acts_run_as_processes() {
    // PY-BUG-7 and s11 8.6.
    let c = cat();
    let fams = Families::new();
    let roller = FixedRoller(Rolled::Degree(Degree::Great));
    let a = ctx(&c, &fams, &roller, Some(60.0), &[]);
    let mut store = ActsStore::new();
    let mut ids = IdAlloc::default();
    let mut f = kitchen().with_entity(item(8), entity(EntityKind::Thing, &["heat_source"]));
    f.entities.get_mut(&item(1)).unwrap().props.push(pk("cookable"));
    let rep = store.attempt(&a, &mut ids, person(1), &f, &frame("cook", &[(Role::Patient, item(1))]));
    let pid = rep.process.unwrap();
    assert_eq!((rep.observation.done, rep.observation.feel, rep.observation.going), (false, Feel::Going, true));
    assert!(rep.effects.is_empty(), "the outcome is deferred");
    assert!(matches!(&rep.contract[0], Effect::Process { op: we_contracts::effect::ProcessOp::Start { until, .. } } if *until == a.now + Span::seconds(300)));
    let world = World { facts: f.clone(), tempo: 1.0, obs: vec![ObserverView { observer: person(2), seen: SightLevel::Figure, heard: HearLevel::None, smelt: SmellLevel::None, bearing: BearingKey::Ahead }] };
    let rules = JudgeRules::default();
    let reps = store.advance_processes(&c, &rules, &world, a.now + Span::seconds(60), 60.0);
    assert_eq!((reps.len(), reps[0].state, reps[0].feel), (1, ProcState::Going, Feel::Going));
    assert_eq!(reps[0].noticed.len(), 1, "visible to others each step");
    assert!(matches!(&reps[0].contract[0], Effect::Process { op: we_contracts::effect::ProcessOp::Progress { done, .. } } if done.0 == 200));
    assert_eq!(store.met_now(person(1), a.now + Span::seconds(100)), Some(2.0));
    // a short act in the same scene commits at once.
    let quick = store.attempt(&a, &mut ids, person(1), &f, &frame("grasp", &[(Role::Patient, item(3))]));
    assert!(quick.process.is_none() && quick.observation.done);
    // four more minutes finish it and commit the deferred effects.
    let reps = store.advance_processes(&c, &rules, &world, a.now + Span::seconds(300), 240.0);
    assert_eq!((reps[0].state, reps[0].feel), (ProcState::Done, Feel::Done));
    assert!(reps[0].effects.iter().any(|e| matches!(e, ActEffect::StateChange { to, .. } if to.as_str() == "cooked")));
    assert!(reps[0].events.iter().any(|e| e.kind() == "acts.process_finished"));
    assert!(store.advance_processes(&c, &rules, &world, a.now + Span::seconds(360), 60.0).is_empty());
    assert_eq!(store.procs_of(None, Some(person(1)), false).len(), 1);
    assert_eq!(store.sweep_processes(), 1);
    assert!(!store.log.iter().find(|r| r.process == Some(pid)).unwrap().effects.is_empty());
    // the fire goes out mid-way: the re-check refuses, the food is left half-cooked.
    let rep = store.attempt(&a, &mut ids, person(1), &f, &frame("cook", &[(Role::Patient, item(1))]));
    let pid2 = rep.process.unwrap();
    assert_ne!(pid, pid2);
    store.advance_processes(&c, &rules, &world, a.now + Span::seconds(60), 60.0);
    let mut cold = world.facts.clone();
    cold.entities.remove(&item(8));
    let world2 = World { facts: cold, tempo: 1.0, obs: vec![] };
    let reps = store.advance_processes(&c, &rules, &world2, a.now + Span::seconds(120), 60.0);
    assert_eq!((reps[0].state, reps[0].feel), (ProcState::Stopped, Feel::Stopped));
    assert_eq!(reps[0].refused.as_ref().unwrap().reason, RefuseReason::PlaceNoFire);
    assert!(matches!(&reps[0].effects[0], ActEffect::StateChange { to, .. } if to.as_str() == "half"));
    assert!(store.interrupt(pid2, a.now, None).is_none());
    // a slow body takes longer: tempo 0.5 halves the progress.
    let rep = store.attempt(&a, &mut ids, person(1), &f, &frame("cook", &[(Role::Patient, item(1))]));
    let slow = World { facts: f.clone(), tempo: 0.5, obs: vec![] };
    store.advance_processes(&c, &rules, &slow, a.now + Span::seconds(60), 60.0);
    assert_eq!(store.processes[&rep.process.unwrap()].done_s, 30.0);
}

#[test]
fn an_offence_that_first_arises_at_the_end_of_a_long_act_is_tagged_then() {
    // DECISIONS.md 28: the owner takes his cloak back while person 1 is dressing in it; at the end person 1
    // takes it from him.
    let c = cat();
    let fams = Families::new();
    let roller = FixedRoller(Rolled::NoSheet);
    let obs = [ObserverView { observer: person(3), seen: SightLevel::Figure, heard: HearLevel::None, smelt: SmellLevel::None, bearing: BearingKey::Ahead }];
    let a = ctx(&c, &fams, &roller, Some(10.0), &obs);
    let stole = Offence { kind: OffenceKind::Stole, victim: person(2) };
    let tagged = |es: &[Effect]| es.iter().filter(|e| matches!(e, Effect::Offence { .. })).cloned().collect::<Vec<_>>();
    let theft = Effect::Offence { kind: OffenceKind::Stole, actor: PersonId(1), victim: Some(PersonId(2)) };
    let with = |held: bool, reach: bool| {
        let mut cloak = entity(EntityKind::Thing, &["grabbable", "wearable"]);
        (cloak.owner, cloak.held, cloak.reach) = (Some(person(2)), held, reach);
        World { facts: kitchen().with_entity(item(10), cloak), tempo: 1.0, obs: obs.to_vec() }
    };
    // Held at the start, then at the end: held and in reach; thefts at the start and at the end.
    for (first, last, at_start, at_end) in [
        (true, (false, true), 0, 1),
        (true, (true, true), 0, 0),
        (false, (false, true), 1, 0),
        // Carried off: the act is broken off and takes nothing.
        (true, (false, false), 0, 0),
    ] {
        let mut store = ActsStore::new();
        let start = with(first, true);
        let rep = store.attempt(&a, &mut IdAlloc::default(), person(1), &start.facts, &frame("dress", &[(Role::Patient, item(10))]));
        let pid = rep.process.expect("longer than the step");
        assert_eq!(tagged(&rep.contract), vec![theft.clone(); at_start]);
        let rules = JudgeRules::default();
        let reps = store.advance_processes(&c, &rules, &start, a.now + Span::seconds(5), 5.0);
        assert_eq!((reps[0].state, tagged(&reps[0].contract)), (ProcState::Going, vec![]));
        let reps = store.advance_processes(&c, &rules, &with(last.0, last.1), a.now + Span::seconds(65), 60.0);
        assert_eq!(reps[0].state, if last.0 || last.1 { ProcState::Done } else { ProcState::Stopped });
        assert_eq!(tagged(&reps[0].contract), vec![theft.clone(); at_end], "held {first}, then {last:?}");
        let seen_by: Vec<&Vec<ActorId>> = reps[0].events.iter().filter_map(|e| if let ActEvent::OffenceCommitted { witnesses, .. } = e { Some(witnesses) } else { None }).collect();
        assert_eq!(seen_by, vec![&vec![person(3)]; at_end]);
        let row = store.log.iter().find(|r| r.process == Some(pid)).expect("logged");
        assert_eq!(row.quals, vec![stole; at_start + at_end]);
    }
}

#[test]
fn advance_processes_of_moves_only_the_named_actors() {
    // [NEW] One scene clock per scene: a moment advances the long acts of its own cast only.
    let c = cat();
    let fams = Families::new();
    let roller = FixedRoller(Rolled::Degree(Degree::Great));
    let a = ctx(&c, &fams, &roller, Some(60.0), &[]);
    let mut store = ActsStore::new();
    let mut ids = IdAlloc::default();
    let mut f = kitchen().with_entity(item(8), entity(EntityKind::Thing, &["heat_source"]));
    f.entities.get_mut(&item(1)).unwrap().props.push(pk("cookable"));
    let mine = store.attempt(&a, &mut ids, person(1), &f, &frame("cook", &[(Role::Patient, item(1))])).process.unwrap();
    let other = store.attempt(&a, &mut ids, person(2), &f, &frame("cook", &[(Role::Patient, item(1))])).process.unwrap();
    let world = World { facts: f.clone(), tempo: 1.0, obs: vec![] };
    let only: std::collections::BTreeSet<ActorId> = [person(1)].into_iter().collect();
    let reps = store.advance_processes_of(&c, &JudgeRules::default(), None, &world, &only, a.now + Span::seconds(60), 60.0);
    assert_eq!(reps.iter().map(|r| r.id).collect::<Vec<_>>(), vec![mine]);
    assert_eq!(store.processes[&mine].done_s, 60.0);
    assert_eq!(store.processes[&other].done_s, 0.0, "another scene's act is not advanced");
}

struct Smithy {
    classes: Vec<ClassDef>,
}
impl ActFamily for Smithy {
    fn id(&self) -> FamilyId {
        FamilyId::new("craft").unwrap()
    }
    fn classes(&self) -> &[ClassDef] {
        &self.classes
    }
    fn judge_extra(&self, plan: &Plan, _: &Facts, core: &ActRuling) -> Option<ActRuling> {
        plan.steps[0].entity(Role::Instrument).is_none().then(|| ActRuling { failed_step: Some(0), ..ActRuling::refuse(RefuseReason::ThingNoMaterial, Some(Role::Instrument)) }).or_else(|| Some(core.clone()))
    }
    fn cost_extra(&self, _: &Plan, _: &Facts, base_s: f64) -> f64 {
        base_s * 2.0
    }
    fn difficulty_shift(&self, _: &Plan, _: &Facts) -> i8 {
        2
    }
    fn outcome_extra(&self, _: &Plan, degree: Degree, facts: &Facts, actor: ActorId, _: u64, out: &mut Vec<ActEffect>) {
        if degree.is_success() {
            out.push(ActEffect::Practice { who: actor, topic: Some("smithing".into()), seconds: 1.0 });
            out.push(ActEffect::Trace { place: facts.place.id, kind: TraceKind::Debris, key: TraceKey::new("lock_scratches").unwrap(), channel: Channel::Sight, by: actor, life: Some(Span::seconds(3600)) });
        }
    }
}

struct Spy(std::sync::Mutex<Vec<RollSpec>>);
impl SkillPort for Spy {
    fn roll(&self, spec: &RollSpec) -> Rolled {
        self.0.lock().unwrap().push(spec.clone());
        Rolled::Degree(Degree::Great)
    }
}

#[test]
fn family_hooks() {
    let fam_id = FamilyId::new("craft").unwrap();
    let smithy = Smithy { classes: vec![ClassDef::new("forge", &fam_id, "deform(patient,instrument)", 2.0).unwrap()] };
    let mut fams = Families::new();
    fams.register(&smithy).unwrap();
    assert!(fams.register(&smithy).is_err());
    let c = fams.catalog().unwrap();
    assert!(c.families().contains(&fam_id));
    let spy = Spy(std::sync::Mutex::new(Vec::new()));
    let a = ctx(&c, &fams, &spy, None, &[]);
    let f = kitchen().with_entity(item(4), entity(EntityKind::Thing, &["deformable"]));
    let mut store = ActsStore::new();
    let mut ids = IdAlloc::default();
    let rep = store.attempt(&a, &mut ids, person(1), &f, &frame("forge", &[(Role::Patient, item(4))]));
    assert_eq!(rep.observation.refused.unwrap().reason, RefuseReason::ThingNoMaterial);
    let rep = store.attempt(&a, &mut ids, person(1), &f, &frame("forge", &[(Role::Patient, item(4)), (Role::Instrument, item(2))]));
    assert!(rep.observation.done);
    assert_eq!(rep.ledger.seconds, 30.0 * 2.0 * 2.0);
    assert_eq!(rep.ledger.family, fam_id);
    let rolls = spy.0.lock().unwrap();
    assert_eq!((rolls[0].difficulty, rolls[0].family.as_str(), rolls[0].n), (Difficulty::VeryHard, "craft", 1));
    assert!(rep.effects.iter().any(|e| matches!(e, ActEffect::Practice { .. })));
    // REQ-TRACEKEY: a family trace keeps its exact key, not its coarse kind, in the event, the contract
    // effect and the store.
    let exact = |kind: TraceKind, key: &TraceKey| kind == TraceKind::Debris && key.as_str() == "lock_scratches";
    assert!(rep.events.iter().any(|e| matches!(e, ActEvent::TraceLeft { kind, key, .. } if exact(*kind, key))), "{:?}", rep.events);
    assert!(rep.contract.iter().any(|e| matches!(e, Effect::Trace { kind, key, .. } if exact(*kind, key))), "{:?}", rep.contract);
    assert!(store.traces.present(PlaceId(9), a.now).iter().any(|t| exact(t.kind, &t.key)));
    assert_eq!(ActsStore::price(&a, &f, &frame("forge", &[(Role::Patient, item(4)), (Role::Instrument, item(2))])), Some(120.0));
}

/// A family whose failed act also bruises the actor: the wound is named only by what the hook is told.
struct Clumsy(Vec<ClassDef>);
impl ActFamily for Clumsy {
    fn id(&self) -> FamilyId {
        FamilyId::new("clumsy").unwrap()
    }
    fn classes(&self) -> &[ClassDef] {
        &self.0
    }
    fn outcome_extra(&self, _: &Plan, degree: Degree, _: &Facts, actor: ActorId, n: u64, out: &mut Vec<ActEffect>) {
        if !degree.is_success() {
            out.push(ActEffect::Wound { who: actor, by: actor, n, kind: ActWound::Bruise, site: WoundSite::Body, severity: Severity::Minor });
        }
    }
}

#[test]
fn a_family_hook_is_told_the_actor_and_the_act_number() {
    // spec-acts ACTS-2: a family wound names the acting actor and carries the number of its act.
    let clumsy = Clumsy(vec![ClassDef::new("whittle", &FamilyId::new("clumsy").unwrap(), "cut(patient,instrument)", 1.0).unwrap()]);
    let mut fams = Families::new();
    fams.register(&clumsy).unwrap();
    let c = fams.catalog().unwrap();
    let f = kitchen();
    assert_eq!(f.myself(), None, "nothing in the facts names the actor");
    let mut store = ActsStore::new();
    let mut ids = IdAlloc::default();
    let whittle = frame("whittle", &[(Role::Patient, item(1))]);
    let family_wound = |actor: ActorId, n: u64| ActEffect::Wound { who: actor, by: actor, n, kind: ActWound::Bruise, site: WoundSite::Body, severity: Severity::Minor };
    // A plain failure has no core effect the hook could read the actor or the number from.
    let fail = FixedRoller(Rolled::Degree(Degree::Failure));
    let rep = store.attempt(&ctx(&c, &fams, &fail, None, &[]), &mut ids, person(1), &f, &whittle);
    assert_eq!(rep.ledger.n, 1);
    assert_eq!(rep.effects[0], family_wound(person(1), rep.ledger.n));
    // The next act, by another actor: a fumble. The core wound and the family wound agree.
    let fumble = FixedRoller(Rolled::Degree(Degree::Fumble));
    let rep = store.attempt(&ctx(&c, &fams, &fumble, None, &[]), &mut ids, person(5), &f, &whittle);
    assert_eq!(rep.ledger.n, 2);
    assert_eq!(rep.effects[0], ActEffect::Wound { who: person(5), by: person(5), n: rep.ledger.n, kind: ActWound::Cut, site: WoundSite::Hand, severity: Severity::Minor });
    assert_eq!(rep.effects[1], family_wound(person(5), rep.ledger.n));
    assert_eq!(rep.events.iter().filter(|e| matches!(e, ActEvent::WoundInflicted { actor, victim, .. } if *actor == person(5) && *victim == person(5))).count(), 2, "{:?}", rep.events);
}

/// A family whose act wounds this body when it goes badly wrong.
struct Reckless(Vec<ClassDef>, ActorId);
impl ActFamily for Reckless {
    fn id(&self) -> FamilyId {
        FamilyId::new("reckless").unwrap()
    }
    fn classes(&self) -> &[ClassDef] {
        &self.0
    }
    fn outcome_extra(&self, _: &Plan, _: Degree, _: &Facts, actor: ActorId, n: u64, out: &mut Vec<ActEffect>) {
        out.push(ActEffect::Wound { who: self.1, by: actor, n, kind: ActWound::Cut, site: WoundSite::Hand, severity: Severity::Minor });
    }
}

#[test]
fn a_wound_by_the_family_hook_is_felt_as_hurt() {
    // s11 3.9: the actor's own wound is felt as hurt. The last step of the plan (a release) has no risk, so
    // the wound comes from the family alone, after the core has judged the feeling.
    let me = person(1);
    for (victim, degree, want) in [(me, Degree::Fumble, Feel::Hurt), (me, Degree::Failure, Feel::Partial), (person(2), Degree::Fumble, Feel::Partial)] {
        let plan = "cut(patient,instrument) > release(patient=instrument)";
        let reckless = Reckless(vec![ClassDef::new("hack", &FamilyId::new("reckless").unwrap(), plan, 1.0).unwrap()], victim);
        let mut fams = Families::new();
        fams.register(&reckless).unwrap();
        let c = fams.catalog().unwrap();
        let f = kitchen();
        let roller = FixedRoller(Rolled::Degree(degree));
        let hack = frame("hack", &[(Role::Patient, item(1)), (Role::Instrument, item(2))]);
        let wounded = |es: &[ActEffect]| es.iter().any(|e| matches!(e, ActEffect::Wound { who, .. } if *who == victim));
        // At once.
        let rep = ActsStore::new().attempt(&ctx(&c, &fams, &roller, None, &[]), &mut IdAlloc::default(), me, &f, &hack);
        assert!(wounded(&rep.effects), "{:?}", rep.effects);
        assert_eq!((rep.observation.feel, rep.observation.done), (want, false), "{victim:?} {degree:?}");
        // As a long act he feels it when it ends.
        let mut store = ActsStore::new();
        let a = ctx(&c, &fams, &roller, Some(1.0), &[]);
        let rep = store.attempt(&a, &mut IdAlloc::default(), me, &f, &hack);
        assert_eq!(rep.observation.feel, Feel::Going);
        let world = World { facts: f, tempo: 1.0, obs: vec![] };
        let reps = store.advance_processes(&c, &JudgeRules::default(), &world, a.now + Span::seconds(60), 60.0);
        assert!(wounded(&reps[0].effects), "{:?}", reps[0].effects);
        assert_eq!((reps[0].state, reps[0].feel), (ProcState::Done, want), "{victim:?} {degree:?}");
    }
}

#[test]
fn an_attempt_that_burns_a_living_patient_wounds_the_patient() {
    // spec-acts ACTS-2 through the whole pipeline: effects, event and contract name the patient's body.
    let c = cat();
    let fams = Families::new();
    let roller = FixedRoller(Rolled::Degree(Degree::Fumble));
    let (me, other) = (person(1), person(2));
    let mut f = kitchen().with_entity(EntityId::Actor(other), entity(EntityKind::Person, &["alive"]));
    f.place.props = vec![pk("fire")];
    let mut store = ActsStore::new();
    let rep = store.attempt(&ctx(&c, &fams, &roller, None, &[]), &mut IdAlloc::default(), me, &f, &frame("heat", &[(Role::Patient, EntityId::Actor(other))]));
    assert_eq!((rep.observation.refused.as_ref(), rep.ledger.degree), (None, Some(Degree::Fumble)));
    assert_eq!(rep.observation.feel, Feel::Spoiled, "the actor is not told that he is hurt");
    let wounds: Vec<&ActEffect> = rep.effects.iter().filter(|e| matches!(e, ActEffect::Wound { .. })).collect();
    assert_eq!(wounds, vec![&ActEffect::Wound { who: other, by: me, n: rep.ledger.n, kind: ActWound::Burn, site: WoundSite::Body, severity: Severity::Minor }]);
    let told: Vec<(ActorId, ActorId)> = rep.events.iter().filter_map(|e| if let ActEvent::WoundInflicted { actor, victim, .. } = e { Some((*actor, *victim)) } else { None }).collect();
    assert_eq!(told, vec![(me, other)]);
    let hurt: Vec<(ActorId, WoundKind)> = rep.contract.iter().filter_map(|e| if let Effect::Wound { who, wound } = e { Some((*who, wound.kind)) } else { None }).collect();
    assert_eq!(hurt, vec![(other, WoundKind::Burn)], "the patient is wounded and the actor is not");
}

#[test]
fn an_attempt_that_sews_a_living_patient_wounds_the_patient() {
    // spec-acts ACTS-2: 'sew' (assemble) is how a cut of the rule reaches a living body.
    let c = cat();
    let fams = Families::new();
    let roller = FixedRoller(Rolled::Degree(Degree::Fumble));
    let (me, other) = (person(1), person(2));
    let f = kitchen().with_entity(EntityId::Actor(other), entity(EntityKind::Person, &["alive"]));
    let mut store = ActsStore::new();
    let rep = store.attempt(&ctx(&c, &fams, &roller, None, &[]), &mut IdAlloc::default(), me, &f, &frame("sew", &[(Role::Patient, EntityId::Actor(other))]));
    assert_eq!((rep.observation.refused.as_ref(), rep.ledger.degree), (None, Some(Degree::Fumble)));
    assert_eq!(rep.observation.feel, Feel::Spoiled, "the actor is not told that he is hurt");
    let wounds: Vec<&ActEffect> = rep.effects.iter().filter(|e| matches!(e, ActEffect::Wound { .. })).collect();
    assert_eq!(wounds, vec![&ActEffect::Wound { who: other, by: me, n: rep.ledger.n, kind: ActWound::Cut, site: WoundSite::Body, severity: Severity::Minor }]);
    let hurt: Vec<(ActorId, WoundKind)> = rep.contract.iter().filter_map(|e| if let Effect::Wound { who, wound } = e { Some((*who, wound.kind)) } else { None }).collect();
    assert_eq!(hurt, vec![(other, WoundKind::Cut)], "the patient is wounded and the actor is not");
}

/// DECISIONS 39: a living body has none of the props these primitives need, so no attempt gets as far as a
/// mishap (`a_fumbled_cut_wounds_the_living_patient_not_the_actor` tests the rule without the judge).
#[test]
fn the_judge_refuses_to_cut_a_living_body() {
    let c = cat();
    let other = EntityId::Actor(person(2));
    let mut f = kitchen().with_entity(other.clone(), entity(EntityKind::Person, &["alive"]));
    f.place.props = vec![pk("fire")];
    for class in ["cut", "ignite", "extinguish", "dismantle"] {
        let r = judge(&c, &plan_of(&c, &frame(class, &[(Role::Patient, other.clone())])), &f);
        assert_eq!((r.ok, r.reason, r.role), (false, Some(RefuseReason::ThingUnfit), Some(Role::Patient)), "{class}");
    }
}

#[test]
fn same_seed_same_outcome() {
    let c = cat();
    let fams = Families::new();
    let judge_k = Judge::standard();
    let mut sheets = BTreeMap::new();
    sheets.insert(person(1), we_checks::actor::sheet(person(1), 30.0, &[(SkillId::CRAFT, 40)], &[]).unwrap());
    let run = |seed: u64| {
        let roller = SheetRoller { judge: &judge_k, dice: DiceSource::new(WorldSeed(seed), DiceScope::Act), sheets: &sheets };
        let a = ctx(&c, &fams, &roller, None, &[]);
        let mut store = ActsStore::new();
        let mut ids = IdAlloc::default();
        let f = kitchen();
        let reps: Vec<AttemptReport> = (0..40).map(|_| store.attempt(&a, &mut ids, person(1), &f, &frame("cut", &[(Role::Patient, item(1))]))).collect();
        (reps, store)
    };
    let (r1, s1) = run(7);
    let (r2, s2) = run(7);
    assert_eq!(r1, r2);
    assert_eq!(s1, s2);
    assert_eq!(serde_json::to_string(&s1).unwrap(), serde_json::to_string(&s2).unwrap());
    let (r3, _) = run(8);
    let degs = |r: &[AttemptReport]| r.iter().map(|x| x.ledger.degree.unwrap().value()).collect::<Vec<_>>();
    assert_ne!(degs(&r1), degs(&r3), "another seed, other dice");
    assert!(degs(&r1).iter().any(|d| *d > 0) && degs(&r1).iter().any(|d| *d < 0), "a level-40 crafter both succeeds and fails");
    // each attempt has its own roll number, so repeated attempts are independent draws.
    assert_eq!(s1.n, 40);
    // an actor without a sheet cannot roll.
    let roller = SheetRoller { judge: &judge_k, dice: DiceSource::new(WorldSeed(7), DiceScope::Act), sheets: &sheets };
    assert_eq!(roller.roll(&RollSpec { actor: person(9), skill: SkillId::CRAFT, difficulty: Difficulty::Easy, family: FamilyId::core(), n: 1 }), Rolled::NoSheet);
    let p = roller.expect(&RollSpec { actor: person(1), skill: SkillId::CRAFT, difficulty: Difficulty::Easy, family: FamilyId::core(), n: 1 }).unwrap();
    assert!(p > 0.0 && p < 1.0);
}

mod props {
    use super::*;
    use proptest::prelude::*;

    fn arb_facts() -> impl Strategy<Value = Facts> {
        (0u8..=4, 0u8..=2, any::<bool>(), any::<bool>(), 0.0f64..1.0, proptest::collection::vec((0u64..6, any::<bool>(), any::<bool>(), 0usize..6), 0..6)).prop_map(|(tired, hands, lux, cold, pain, ents)| {
            let all = ["grabbable", "cuttable", "sharp", "breakable", "edible", "flammable"];
            let mut f = human_facts();
            f.body.tired = tired;
            f.body.free_hands = hands;
            f.place.lux_ok = lux;
            f.body.cold_hands = cold;
            f.body.pain = pain;
            for (id, reach, is_held, np) in ents {
                let mut e = entity(EntityKind::Thing, &all[..np]);
                e.reach = reach;
                e.held = is_held;
                f.entities.insert(item(id), e);
            }
            f
        })
    }

    proptest! {
        #[test]
        fn pipeline_is_total_and_pure(f in arb_facts(), ci in 0usize..86, pat in 0u64..8, deg in proptest::sample::select(vec![3i8, 2, 1, -1, -2, -3, -4])) {
            let c = cat();
            let class = c.classes().nth(ci).unwrap().id.clone();
            let fr = ActFrame { cls: class, ..frame("x", &[(Role::Patient, item(pat))]) };
            let plan = decompose(&c, &fr).unwrap();
            let r1 = judge(&c, &plan, &f);
            prop_assert_eq!(&r1, &judge(&c, &plan, &f));
            prop_assert_eq!(r1.ok, r1.reason.is_none());
            if r1.skill.is_none() { prop_assert_eq!(r1.difficulty, Difficulty::Average); }
            let s = plan_seconds(&c, &plan, &f);
            prop_assert!(s.is_finite() && s >= 0.0);
            if let Some(m) = plan_met(&c, &plan, &f) { prop_assert!((1.0..=10.3).contains(&m)); }
            let d = Degree::from_value(deg).unwrap();
            let ctx = OutcomeCtx { cat: &c, actor: person(1), facts: &f, ruling: Some(&r1), place: Some(PlaceId(1)), n: 1 };
            let o = outcome(&ctx, &plan, Some(d), s);
            prop_assert_eq!(o.done, deg >= 1);
            if deg == -1 { prop_assert!(o.effects.is_empty()); }
            if deg < 0 { prop_assert!(o.effects.len() <= 2); }
            for e in lower(&o.effects, &f) { prop_assert!(we_contracts::Record::check(&e).is_ok()); }
            // a refused frame never commits anything but a log row and, at most, time.
            let fams = Families::new();
            let roller = FixedRoller(Rolled::Degree(d));
            let a = ctx_of(&c, &fams, &roller);
            let mut store = ActsStore::new();
            let rep = store.attempt(&a, &mut IdAlloc::default(), person(1), &f, &fr);
            if rep.observation.refused.is_some() {
                prop_assert!(store.traces.is_empty() && store.made.is_empty() && store.processes.is_empty());
                let only_time = rep.effects.iter().all(|e| matches!(e, ActEffect::Time { .. }));
                prop_assert!(only_time);
            }
            prop_assert_eq!(store.log.len(), 1);
        }
    }

    fn ctx_of<'a>(c: &'a ActsCatalog, fams: &'a Families<'a>, roller: &'a dyn SkillPort) -> AttemptCtx<'a> {
        ctx(c, fams, roller, None, &[])
    }
}

// ------------------------------------------------------------------------------- pass 2 additions

#[test]
fn grasp_slots_two_handed_and_torch() {
    // s11 8.4: Hands(n) consumes hand slots; the thing the step acts on does not block its own slot.
    let c = cat();
    let clay = item(4);
    let torch = item(7);
    let f0 = kitchen().with_entity(clay.clone(), entity(EntityKind::Thing, &["grabbable", "deformable"])).with_entity(torch.clone(), held(entity(EntityKind::Thing, &["grabbable", "flammable"])));
    let p = plan_of(&c, &frame("deform", &[(Role::Patient, clay.clone())]));
    // derived slots: two free hands -> fine
    assert_eq!(f0.grasp_slots().len(), 3);
    assert_eq!(f0.hands_for(&[]), 2);
    assert!(judge(&c, &p, &f0).ok);
    // holding a torch in the right hand: a two-handed act is refused
    let mut f = f0.clone();
    f.body.slots = Some([GraspSlot::new(SlotKind::RightHand, SlotUse::Holds(torch.clone())), GraspSlot::new(SlotKind::LeftHand, SlotUse::Free), GraspSlot::new(SlotKind::Mouth, SlotUse::Free)].into_iter().collect());
    assert_eq!(f.hands_for(&[]), 1);
    assert_eq!(judge(&c, &p, &f).reason, Some(RefuseReason::BodyNoHands));
    // a one-handed grasp still works
    assert!(judge(&c, &plan_of(&c, &frame("grasp", &[(Role::Patient, item(3))])), &f).ok);
    // the right hand already holds the clay: the slot counts for the act on it
    f.body.slots.as_mut().unwrap()[0].state = SlotUse::Holds(clay.clone());
    assert!(judge(&c, &p, &f).ok);
    // a lost left hand
    f.body.slots.as_mut().unwrap()[1].state = SlotUse::Lost;
    assert_eq!(f.hands_for(&[&clay]), 1);
    assert_eq!(judge(&c, &p, &f).reason, Some(RefuseReason::BodyNoHands));
    // derived slots of a handless beast: mouth only
    let mut b = kitchen();
    b.species = beast_caps();
    b.body.free_hands = 0;
    let s = b.grasp_slots();
    assert!(s.iter().all(|s| !s.kind.is_hand()));
    assert!(b.mouth_for(&[]));
    // serde round trip keeps the slots
    let js = serde_json::to_string(&f).unwrap();
    let back: Facts = serde_json::from_str(&js).unwrap();
    assert_eq!(back, f);
}

#[test]
fn hand_wound_lands_on_the_working_arm() {
    let knife = item(2);
    let mut f = kitchen();
    let w = ActEffect::Wound { who: person(1), by: person(1), n: 1, kind: ActWound::Cut, site: WoundSite::Hand, severity: Severity::Minor };
    let part = |f: &Facts| match lower(std::slice::from_ref(&w), f).as_slice() {
        [Effect::Wound { wound, .. }] => wound.part,
        other => panic!("{other:?}"),
    };
    // derived slots: right arm (Python's choice)
    assert_eq!(part(&f), Some(BodyPart::RightArm));
    f.body.slots = Some([GraspSlot::new(SlotKind::RightHand, SlotUse::Free), GraspSlot::new(SlotKind::LeftHand, SlotUse::Holds(knife.clone()))].into_iter().collect());
    assert_eq!(f.working_arm(Some(&knife)), BodyPart::LeftArm);
    assert_eq!(part(&f), Some(BodyPart::LeftArm));
    f.body.slots = Some([GraspSlot::new(SlotKind::RightHand, SlotUse::Lost), GraspSlot::new(SlotKind::LeftHand, SlotUse::Free)].into_iter().collect());
    assert_eq!(part(&f), Some(BodyPart::LeftArm));
}

#[test]
fn walking_met_by_speed() {
    // s11 8.10: Compendium walking rows, interpolated.
    assert_eq!(walk_met(3.0 * MPH), Some(3.5));
    assert_eq!(walk_met(4.0 * MPH), Some(5.0));
    assert_eq!(walk_met(0.1), Some(2.0));
    assert_eq!(walk_met(10.0), Some(8.3));
    assert_eq!(walk_met(f64::NAN), None);
    assert_eq!(walk_met(0.0), None);
    let mid = walk_met(3.25 * MPH).unwrap();
    assert!((mid - 3.9).abs() < 1e-9, "{mid}");
    for w in WALK_MET.windows(2) {
        assert!(w[0].0 < w[1].0 && w[0].1 <= w[1].1);
    }
    // a walking plan uses the speed when the facts carry one, the flat 3.5 otherwise
    let c = cat();
    let f = kitchen();
    let p = plan_of(&c, &frame("move_self", &[(Role::Destination, EntityId::Place(PlaceId(9)))]));
    let flat = plan_met(&c, &p, &f);
    let mut fast = f.clone();
    fast.body.speed_m_s = Some(4.0 * MPH);
    let mut bad = f.clone();
    bad.body.speed_m_s = Some(f64::INFINITY);
    if c.prim(Prim::MoveSelf).met == Some(MetKey::Walk) {
        assert_eq!(flat, Some(3.5));
        assert_eq!(plan_met(&c, &p, &fast), Some(5.0));
        assert_eq!(plan_met(&c, &p, &bad), Some(3.5));
    }
}

#[test]
fn atus_codes_and_time_use() {
    use crate::timeuse::*;
    let c = cat();
    assert_eq!(c.class(&ClassId::new("cook").unwrap()).unwrap().atus, vec![20_201]);
    assert_eq!(c.class(&ClassId::new("sleep").unwrap()).unwrap().atus, vec![10_101]);
    for cl in c.classes() {
        for code in &cl.atus {
            assert!(valid_code(*code), "{} {code}", cl.id);
        }
    }
    // a bad code is a load error
    let mut core = CoreData::embedded();
    core.classes_tsv.push_str("odd\tgrasp(patient)\t1\t\tatus:12\n");
    assert!(ActsCatalog::load(&core, &[]).is_err());
    let mut core = CoreData::embedded();
    core.classes_tsv.push_str("odd\tgrasp(patient)\t1\t\tatus:990101\n");
    assert!(ActsCatalog::load(&core, &[]).is_err());
    // time use over a log
    let entry = |cls: &str, s: f64| ActLogEntry { n: 1, at: Instant::at_minute(0), actor: person(1), class: ClassId::new(cls).unwrap(), family: FamilyId::core(), ok: true, refusal: None, skill: None, difficulty: Difficulty::Average, degree: None, seconds: s, met: None, effects: vec![], quals: vec![], process: None };
    let log = vec![entry("cook", 1800.0), entry("sleep", 3600.0), entry("look", 60.0), entry("sew", 600.0), entry("cook", f64::NAN)];
    let t = time_use(&c, &log);
    assert_eq!(t.acts, 5);
    assert_eq!(t.total_s, 6060.0);
    assert_eq!(t.by_major.get(&2), Some(&2400.0));
    assert_eq!(t.by_major.get(&1), Some(&3600.0));
    assert_eq!(t.by_code.get(&20_201), Some(&1800.0));
    assert_eq!(t.uncoded_s, 60.0);
    assert_eq!(t.uncoded.len(), 1);
    assert!((t.share(1) - 3600.0 / 6060.0).abs() < 1e-12);
    assert_eq!(t.hours_per_day(1.0).get(&1), Some(&1.0));
    assert!(t.hours_per_day(0.0).is_empty());
    assert_eq!(major_name(18), Some("Traveling"));
    // the same log twice gives the same report
    assert_eq!(time_use(&c, &log), t);
}

#[test]
fn translated_word_rows() {
    let c = cat();
    let props = |w: &str| c.thing_props(None, &[w.to_string()], None, &[]);
    assert!(props("scythe").contains(&pk("sharp")));
    assert!(props("rag").contains(&pk("dressing")));
    assert!(props("lantern").contains(&pk("flammable")));
    // same key rows union: the door is both lockable (hand-written) and breakable (Python)
    let door = props("door");
    assert!(door.contains(&pk("lockable")) && door.contains(&pk("breakable")));
    assert!(c.offers_of("word:broom").contains(&ClassId::new("sweep").unwrap()));
    assert!(c.offers_of("word:bandage").contains(&ClassId::new("treat").unwrap()));
    let words = include_str!("../data/props.tsv").lines().filter_map(|l| l.strip_prefix("word:")).map(|l| l.split('\t').next().unwrap()).collect::<std::collections::BTreeSet<_>>();
    assert!(words.len() >= 93, "{}", words.len());
    // every word row's props are clean keys (no Cyrillic left)
    assert!(include_str!("../data/props.tsv").lines().filter(|l| !l.starts_with('#')).all(|l| l.is_ascii()));
}

const PRED_SAMPLE: &str = "# comment\npred\tkind\tprims\tnote\nmotion\tevent\tmove_self,carry\tmoving\ncause\tabstract\t\tlink\nhas_location\tstate\tplace\twhere\n";

#[test]
fn coverage_report_on_samples() {
    use crate::coverage::*;
    let c = cat();
    let rows = parse_pred_prims(PRED_SAMPLE).unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].prims, vec![Prim::MoveSelf, Prim::Carry]);
    assert!(parse_pred_prims("a\tevent\t\t\na\tstate\t\t\n").is_err());
    assert!(parse_pred_prims("a\tnonsense\t\t\n").is_err());
    let bad = report(&c, "fly\tevent\t\t\nzap\tevent\tteleport\t\n", None, None).unwrap();
    // an event predicate whose only listed name is unknown has no primitive either
    assert_eq!(bad.event_without_prims, vec!["fly".to_string(), "zap".to_string()]);
    assert_eq!(bad.unknown_prims, vec![("zap".to_string(), "teleport".to_string())]);
    assert_eq!(bad.faults().len(), 3);
    let vn = r#"{"bring-11.3": {"preds": ["motion", "has_location"], "frames": [["NP V NP", "x", ["!cause(e1,Agent)", "motion(e2,Theme)"]]]}}"#;
    let atus = "code\tmajor\ttier2\ttitle\n020201\tHousehold Activities\tFood\tFood and drink preparation\n020101\tHousehold Activities\tHousework\tInterior cleaning\n130124\tSports\tSports\tRunning\n";
    let r = report(&c, PRED_SAMPLE, Some(vn), Some(atus)).unwrap();
    assert!(r.missing_preds.is_empty(), "{:?}", r.missing_preds);
    assert!(r.missing_vn_classes.iter().any(|(cl, _)| cl == "cook"));
    let a = r.atus.as_ref().unwrap();
    assert_eq!(a.codes, 3);
    assert!(a.covered.get(&20_201).unwrap().contains(&"cook".to_string()));
    assert_eq!(a.by_major.get(&2), Some(&(2, 2)));
    assert_eq!(a.by_major.get(&13), Some(&(1, 0)));
    assert!(!a.unknown_refs.is_empty()); // codes the 3-row sample lexicon lacks
    let missing = report(&c, "cause\tabstract\t\t\n", Some(vn), None).unwrap();
    assert!(missing.missing_preds.iter().any(|(_, _, p)| p == "motion"));
    assert_eq!(report(&c, PRED_SAMPLE, Some(vn), Some(atus)).unwrap(), r);
}

/// Invariant 6 over the real reference corpora when they are present (read-only, never embedded).
#[test]
fn coverage_invariant_on_reference_corpora() {
    use crate::coverage::*;
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../books/ryu-an/engine/sim/acts/data/sources");
    let (Ok(pp), Ok(vn), Ok(at)) = (std::fs::read_to_string(dir.join("vn_pred_prims.tsv")), std::fs::read_to_string(dir.join("verbnet.json")), std::fs::read_to_string(dir.join("atus.tsv"))) else {
        return;
    };
    let r = report(&cat(), &pp, Some(&vn), Some(&at)).unwrap();
    assert!(r.pred_rows >= 150, "{}", r.pred_rows);
    assert!(r.missing_vn_classes.is_empty(), "{:?}", r.missing_vn_classes);
    assert_eq!(r.faults(), Vec::<String>::new());
}


#[test]
fn bls_comparison() {
    use crate::timeuse::*;
    let total: f64 = BLS_2023.iter().map(|g| g.hours).sum();
    // published ATUS 2023 Table 1 anchors
    let h = |k: &str| BLS_2023.iter().find(|g| g.key == k).unwrap().hours;
    assert_eq!((h("personal_care"), h("work"), h("leisure")), (9.84, 3.56, 5.15));
    assert!((total - 24.0).abs() < 1e-9, "{total}");
    // every lexicon major except travel falls in exactly one group
    for (m, _) in ATUS_MAJORS {
        let n = BLS_2023.iter().filter(|g| g.majors.contains(m)).count();
        assert_eq!(n, usize::from(*m != 18), "major {m}");
    }
    let mut t = TimeUse::default();
    t.by_major.insert(1, 10.0 * 3600.0);
    t.by_major.insert(5, 4.0 * 3600.0);
    t.by_major.insert(18, 1.4 * 3600.0);
    t.total_s = 15.4 * 3600.0;
    let c = compare_bls(&t, 1.0);
    assert_eq!(c.rows.len(), BLS_2023.len());
    let row = |k: &str| c.rows.iter().find(|r| r.key == k).unwrap().clone();
    // travel 1.4 h spread 10:4 over personal care and work
    assert!((row("personal_care").sim_h - 11.0).abs() < 1e-9);
    assert!((row("work").sim_h - 4.4).abs() < 1e-9);
    assert!((row("leisure").diff_h + 5.15).abs() < 1e-9);
    assert!((c.travel_h - 1.4).abs() < 1e-9);
    assert!((c.unlogged_h - 8.6).abs() < 1e-9);
    let spread: f64 = c.rows.iter().map(|r| r.sim_h).sum();
    assert!((spread - 15.4).abs() < 1e-9);
    // two actor-days halve the hours
    assert!((compare_bls(&t, 2.0).rows[0].sim_h - 5.5).abs() < 1e-9);
    assert_eq!(compare_bls(&t, 0.0), BlsComparison::default());
    assert_eq!(compare_bls(&t, f64::NAN), BlsComparison::default());
    assert_eq!(compare_bls(&t, 1.0), c);
}

#[test]
fn verb_lemmas_and_text_verbs() {
    use crate::coverage::*;
    let verbs = ["sleep", "cook", "make", "run", "take", "take_off", "dress", "fry", "chop", "wash"];
    let is = |w: &str| verbs.contains(&w);
    assert_eq!(verb_lemma("Sleeping", is).as_deref(), Some("sleep"));
    assert_eq!(verb_lemma("making", is).as_deref(), Some("make"));
    assert_eq!(verb_lemma("running", is).as_deref(), Some("run"));
    assert_eq!(verb_lemma("chopped", is).as_deref(), Some("chop"));
    assert_eq!(verb_lemma("fried", is).as_deref(), Some("fry"));
    assert_eq!(verb_lemma("took", is).as_deref(), Some("take"));
    assert_eq!(verb_lemma("washes", is).as_deref(), Some("wash"));
    assert_eq!(verb_lemma("table", is), None);
    assert_eq!(verb_lemma("", is), None);
    let v = text_verbs("Food preparation | cooking dinner, washing dishes / taking off coat", is, true);
    assert_eq!(v, vec!["cook".to_string(), "wash".to_string(), "take_off".to_string()]);
    // first words count unless gerund_only
    assert_eq!(text_verbs("chop wood", is, true), Vec::<String>::new());
    assert_eq!(text_verbs("chop wood", is, false), vec!["chop".to_string()]);
}

#[test]
fn verb_coverage_on_samples() {
    use crate::coverage::*;
    let c = cat();
    let pp = "motion\tevent\tmove_self\t\nheat\tevent\theat\t\nhas_location\tstate\t\t\nalive\tstate\t\t\nzorp\tevent\t\t\n";
    let vn = r#"{
      "cooking-45.3": {"preds": ["heat"], "parent": null, "members": [["cook", ""], ["fry", ""]]},
      "run-51.3.2": {"preds": ["motion"], "parent": null, "members": [["run", ""], ["jog", ""]]},
      "run-51.3.2-1": {"preds": [], "parent": "run-51.3.2", "members": [["sprint", ""]]},
      "exist-47.1": {"preds": ["alive"], "parent": null, "members": [["exist", ""]]},
      "odd-1": {"preds": ["zorp"], "parent": "odd-1", "members": [["zorp", ""]]},
      "nod-40.3": {"preds": ["bow"], "parent": null, "members": [["nod", ""]]}
    }"#;
    let ix = VnIndex::parse(vn).unwrap();
    assert_eq!(ix.lineage("run-51.3.2-1"), vec!["run-51.3.2-1", "run-51.3.2"]);
    assert_eq!(ix.lineage("odd-1"), vec!["odd-1"]); // self-parent dropped, no loop
    let atus = "code\tmajor\ttier2\ttitle\tnote\texamples\n020201\tHousehold Activities\tFood\tFood and drink preparation\t\tcooking | frying eggs\n130124\tSports\tSports\tRunning\t\tsprinting | jogging\n010101\tPersonal Care Activities\tSleeping\tSleeping\t\tdozing\n120399\tSocializing\tRelaxing\tBeing\t\texisting\n";
    let comp = "code\tmet\theading\tactivity\n05050\t2.0\thome activities\tCooking or food preparation\n12150\t8.0\trunning\tRunning, general\n99999\t1.0\tmisc\tzorping about\n";
    let r = verb_coverage(&c, pp, vn, Some(atus), Some(comp)).unwrap();
    assert_eq!(r.verbnet["cooking-45.3"].0, VnStatus::Prims);
    assert_eq!(r.verbnet["run-51.3.2-1"].1, vec![Prim::MoveSelf]); // inherited from the parent
    assert!(r.verbnet["run-51.3.2-1"].2.contains(&"climb".to_string())); // engine class on the parent
    assert_eq!(r.verbnet["exist-47.1"].0, VnStatus::StateOnly);
    assert_eq!(r.verbnet["odd-1"].0, VnStatus::Gap);
    assert_eq!(r.verbnet["nod-40.3"].0, VnStatus::Gap); // unmapped predicate
    let a = r.atus.as_ref().unwrap();
    assert_eq!(a.total, 4);
    assert_eq!(a.items["020201"].level, Reach::Class); // cook carries 020201
    assert_eq!(a.items["130124"].level, Reach::VnClass); // sprinting -> run-51.3.2-1 -> climb, crawl
    assert_eq!(a.items["010101"].level, Reach::Class); // sleep class
    assert_eq!(a.items["120399"].level, Reach::Gap); // state-only class gives no primitive
    let cp = r.compendium.as_ref().unwrap();
    assert_eq!(cp.items["05050"].level, Reach::VnClass);
    assert_eq!(cp.items["99999"].level, Reach::Gap);
    assert_eq!(cp.levels.values().sum::<usize>(), 3);
    assert!(parse_compendium("x\tnope\th\ta\n").is_err());
    assert_eq!(verb_coverage(&c, pp, vn, Some(atus), Some(comp)).unwrap(), r);
}

/// Verb-level coverage over the real corpora when present: every ATUS row is classified and most
/// are reached by some engine class or primitive.
#[test]
fn verb_coverage_on_reference_corpora() {
    use crate::coverage::*;
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../books/ryu-an/engine/sim/acts/data/sources");
    let rd = |f: &str| std::fs::read_to_string(dir.join(f));
    let (Ok(pp), Ok(vn), Ok(at), Ok(cp)) = (rd("vn_pred_prims.tsv"), rd("verbnet.json"), rd("atus.tsv"), rd("compendium.tsv")) else {
        return;
    };
    let r = verb_coverage(&cat(), &pp, &vn, Some(&at), Some(&cp)).unwrap();
    let a = r.atus.as_ref().unwrap();
    assert!(a.total >= 400, "{}", a.total);
    assert_eq!(a.levels.values().sum::<usize>(), a.total);
    let gap = a.levels.get(&Reach::Gap).copied().unwrap_or(0);
    assert!(gap * 2 < a.total, "{:?}", a.levels);
    assert!(r.verbnet.len() >= 600);
    let c = r.compendium.as_ref().unwrap();
    assert!(c.total >= 1000, "{}", c.total);
    eprintln!("atus {:?} verbnet {:?} compendium {:?}", a.levels, r.verbnet_levels, c.levels);
}

#[test]
fn state_changes_lower_in_batch_order() {
    // REQ-ACTS-2: open keys go to EntityState, closed ones to the item record; every step reads the
    // facts from before the act, so the second change expects what the first one left.
    let key = |s: &str| StateKey::new(s).unwrap();
    let change = |n: u64, from: Option<&str>, to: &str| ActEffect::StateChange { entity: item(n), from: from.map(key), to: key(to) };
    let open = |n: u64, from: Option<&str>, to: &str| Effect::EntityState { entity: item(n), from: from.map(key), to: key(to) };
    let f = kitchen();
    let low = lower(&[change(1, Some("cut"), "cooked"), change(1, Some("cut"), "coated"), change(1, Some("cut"), "wet"), change(1, Some("cut"), "worn")], &f);
    let wet = Effect::ItemState { item: ItemId(1), from: None, to: ItemState::Wet };
    assert_eq!(low, vec![open(1, Some("cut"), "cooked"), open(1, Some("cooked"), "coated"), wet, open(1, None, "worn")]);
    // A closed 'from' is not in the open-state store.
    assert_eq!(lower(&[change(1, Some("wet"), "worn")], &f), vec![open(1, None, "worn")]);
    // What the act does to a thing is said before the product that uses it up, whatever the order of the rows.
    let mut crop = entity(EntityKind::Thing, &[]);
    crop.mass_kg = Some(2.0);
    let f = f.with_entity(item(6), crop);
    let made = ActEffect::Made { key: MadeKey { n: 1, k: 0 }, kind: we_contracts::keys::SpecKey::new("mixture").unwrap(), from: vec![item(6)], by: person(1), at: Some(PlaceId(9)) };
    let low = lower(&[made, change(6, None, "cooked"), change(6, None, "wet")], &f);
    assert_eq!(low[..2], [open(6, None, "cooked"), Effect::ItemState { item: ItemId(6), from: None, to: ItemState::Wet }]);
    assert!(matches!(&low[2..], [Effect::ItemMade { spec, .. }] if spec.from == [ItemId(6)]), "{low:?}");
}

#[test]
fn closed_states_never_reach_the_open_state_store() {
    // The keys of 'ItemState' and 'DoorState' are records of we-space: as 'to' they lower to its effects,
    // as 'from' of an open key they are not a state the open-state store can be expected to hold.
    let key = |s: &str| StateKey::new(s).unwrap();
    let door = EntityId::Door(DoorId(4));
    let f = kitchen();
    let check = |entity: &EntityId, from: Option<&str>, to: &str, want: Effect| {
        let fx = ActEffect::StateChange { entity: entity.clone(), from: from.map(key), to: key(to) };
        assert_eq!(lower(std::slice::from_ref(&fx), &f), vec![want], "{fx:?}");
    };
    let open = |entity: &EntityId, from: Option<&str>, to: &str| Effect::EntityState { entity: entity.clone(), from: from.map(key), to: key(to) };
    for &st in ItemState::ALL {
        check(&item(1), None, st.key(), Effect::ItemState { item: ItemId(1), from: None, to: st });
        check(&item(1), Some(st.key()), "struck", open(&item(1), None, "struck"));
    }
    for &st in DoorState::ALL {
        check(&door, None, st.key(), Effect::Door { door: DoorId(4), to: st });
        check(&door, Some(st.key()), "struck", open(&door, None, "struck"));
    }
    // The rule keys that mean a closed item state are closed for items too.
    for k in ["apart", "spoiled", "burning", "dry", "out"] {
        check(&item(1), Some(k), "struck", open(&item(1), None, "struck"));
    }
    // A door has its own scale: an item key is open for it, and an open 'from' is kept.
    check(&door, Some("struck"), "wet", open(&door, Some("struck"), "wet"));
}

#[test]
fn effect_owners_match_lowering() {
    use we_contracts::effect::StoreOwner;
    let me = person(1);
    let change = |entity: EntityId, to: &str| ActEffect::StateChange { entity, from: None, to: StateKey::new(to).unwrap() };
    // A typed effect reaches the store that keeps its record by the owner of what it lowers to.
    for (fx, owners) in [
        (ActEffect::Time { who: me, seconds: 5.0 }, vec![StoreOwner::Clock]),
        (change(EntityId::Place(PlaceId(3)), "swept"), vec![StoreOwner::Acts]),
        (change(item(1), "cut"), vec![StoreOwner::Acts]),
        (change(item(1), "wet"), vec![StoreOwner::Space]),
        (change(EntityId::Door(DoorId(4)), "open"), vec![StoreOwner::Space]),
        (ActEffect::OwnerChange { entity: item(1), to: EntityId::Actor(person(2)) }, vec![StoreOwner::Space]),
        // No contract variant: the need stays typed, for the world to route.
        (ActEffect::Need { who: me, need: BodyNeed::Food, seconds: 60.0, source: None }, vec![]),
    ] {
        assert_eq!(lower(std::slice::from_ref(&fx), &kitchen()).iter().map(Effect::owner).collect::<Vec<_>>(), owners, "{fx:?}");
    }
}


// ----------------------------------------------------------------------------- review regressions

fn pers(n: u64) -> EntityId {
    EntityId::Actor(person(n))
}

#[test]
fn derived_slots_name_what_they_hold() {
    // s11 8.4 under derived slots (body.slots None): a held patient does not block its own slot.
    let c = cat();
    let mut f = human_facts()
        .with_entity(item(1), held(entity(EntityKind::Thing, &["grabbable"])))
        .with_entity(item(2), held(entity(EntityKind::Thing, &["grabbable"])))
        .with_entity(item(5), entity(EntityKind::Thing, &["surface", "container"]))
        .with_entity(pers(2), entity(EntityKind::Person, &[]));
    f.body.free_hands = 0;
    let slots = f.grasp_slots();
    assert_eq!(slots[0].state, SlotUse::Holds(item(1)));
    assert_eq!(slots[1].state, SlotUse::Holds(item(2)));
    for fr in [
        frame("place", &[(Role::Patient, item(1)), (Role::Destination, item(5))]),
        frame("throw", &[(Role::Patient, item(1))]),
        frame("transfer_possession", &[(Role::Patient, item(2)), (Role::Recipient, pers(2))]),
        frame("show", &[(Role::Patient, item(1)), (Role::Recipient, pers(2))]),
    ] {
        let r = judge(&c, &plan_of(&c, &fr), &f);
        assert_ne!(r.reason, Some(RefuseReason::BodyNoHands), "{}", fr.cls.as_str());
    }
    // a new thing still needs a free hand.
    let f = f.with_entity(item(3), entity(EntityKind::Thing, &["grabbable"]));
    assert_eq!(judge(&c, &plan_of(&c, &frame("grasp", &[(Role::Patient, item(3))])), &f).reason, Some(RefuseReason::BodyNoHands));
}

#[test]
fn beast_grasps_then_carries_in_its_mouth() {
    // PY-BUG-5 across two acts: the mouth holds the stick, so carrying the stick is allowed.
    let c = cat();
    let mut f = human_facts()
        .with_entity(item(3), entity(EntityKind::Thing, &["grabbable"]))
        .with_entity(item(5), entity(EntityKind::Thing, &[]));
    f.species = beast_caps();
    f.body.free_hands = 0;
    assert!(judge(&c, &plan_of(&c, &frame("grasp", &[(Role::Patient, item(3))])), &f).ok);
    f.entities.get_mut(&item(3)).unwrap().held = true;
    f.body.mouth_free = false;
    assert_eq!(f.grasp_slots().last().unwrap().state, SlotUse::Holds(item(3)));
    let r = judge(&c, &plan_of(&c, &frame("carry", &[(Role::Patient, item(3)), (Role::Destination, item(5))])), &f);
    assert_ne!(r.reason, Some(RefuseReason::BodyNoHands));
    // something else cannot be picked up with a full mouth.
    let f = f.with_entity(item(4), entity(EntityKind::Thing, &["grabbable"]));
    assert_eq!(judge(&c, &plan_of(&c, &frame("grasp", &[(Role::Patient, item(4))])), &f).reason, Some(RefuseReason::BodyNoHands));
}

fn deferred(degree: Degree) -> (Process, Vec<ActEffect>) {
    let c = cat();
    let p0 = plan_of(&c, &frame("cook", &[(Role::Patient, item(1))]));
    let fx = vec![
        ActEffect::StateChange { entity: item(1), from: None, to: StateKey::new("spoiled").unwrap() },
        ActEffect::SkillUsed { who: person(1), skill: SkillId::CRAFT },
        ActEffect::Wait { who: person(1), seconds: 1.0 },
    ];
    let mut p = Process::start(we_contracts::keys::ProcessId(1), person(1), p0, 100.0, None, fx.clone(), FamilyId::core(), SimpleValue::NULL, Instant::ZERO);
    p.degree = Some(degree);
    (p, fx)
}

#[test]
fn interrupting_a_failed_process_keeps_the_mishap() {
    // s11 3.9: the degree decides the effects; stopping early does not hide a spoil.
    let (mut p, fx) = deferred(Degree::BadFailure);
    p.advance(10.0, 1.0);
    let out = p.interrupt();
    assert!(out.contains(&fx[0]), "spoiled stays spoiled");
    assert!(out.contains(&fx[1]), "skill use kept");
    assert!(!out.iter().any(|e| matches!(e, ActEffect::StateChange { to, .. } if to.as_str() == HALF_STATE)));
    // Fumble: the wound stands too.
    let (mut q, _) = deferred(Degree::Fumble);
    let wound = ActEffect::Wound { who: person(1), by: person(1), n: 1, kind: ActWound::Cut, site: WoundSite::Hand, severity: Severity::Minor };
    q.effects.push(wound.clone());
    q.advance(5.0, 1.0);
    let out = q.interrupt();
    assert!(out.contains(&wound) && out.iter().any(|e| matches!(e, ActEffect::SkillUsed { .. })));
    // a successful process leaves half, and keeps the skill use.
    let (mut s, _) = deferred(Degree::Great);
    s.advance(5.0, 1.0);
    let out = s.interrupt();
    assert!(out.iter().any(|e| matches!(e, ActEffect::StateChange { to, .. } if to.as_str() == HALF_STATE)));
    assert!(out.iter().any(|e| matches!(e, ActEffect::SkillUsed { .. })));
    // nothing done: only the skill use.
    let (mut z, _) = deferred(Degree::Fumble);
    assert_eq!(z.interrupt(), vec![ActEffect::SkillUsed { who: person(1), skill: SkillId::CRAFT }]);
}

#[test]
fn class_need_refusal_charges_the_whole_plan() {
    // PY-BUG-11: a class-level need is judged after every step.
    let fam_id = FamilyId::new("haul").unwrap();
    struct Haul(Vec<ClassDef>);
    impl ActFamily for Haul {
        fn id(&self) -> FamilyId {
            FamilyId::new("haul").unwrap()
        }
        fn classes(&self) -> &[ClassDef] {
            &self.0
        }
    }
    let haul = Haul(vec![ClassDef::new("haul_look", &fam_id, "move_self(destination) > perceive(patient)", 1.0).unwrap().with_need(Need::Lift(Role::Patient))]);
    let mut fams = Families::new();
    fams.register(&haul).unwrap();
    let c = fams.catalog().unwrap();
    let mut f = kitchen().with_entity(item(5), entity(EntityKind::Thing, &[]));
    f.body.lift_kg = Some(30.0);
    f.entities.get_mut(&item(3)).unwrap().mass_kg = Some(80.0);
    let fr = frame("haul_look", &[(Role::Patient, item(3)), (Role::Destination, item(5))]);
    let plan = plan_of(&c, &fr);
    let r = judge(&c, &plan, &f);
    assert_eq!((r.reason, r.attempt, r.failed_step), (Some(RefuseReason::BodyWeak), true, Some(plan.steps.len() - 1)));
    let roller = FixedRoller(Rolled::Degree(Degree::Great));
    let a = ctx(&c, &fams, &roller, None, &[]);
    let rep = ActsStore::new().attempt(&a, &mut IdAlloc::default(), person(1), &f, &fr);
    assert!((rep.ledger.seconds - plan_seconds(&c, &plan, &f)).abs() < 1e-9);
    assert_eq!(rep.ledger.met, plan_met(&c, &plan, &f));
}

#[test]
fn nan_mass_is_unknown() {
    let c = cat();
    let mut f = kitchen().with_entity(item(5), entity(EntityKind::Thing, &[]));
    f.body.lift_kg = Some(30.0);
    f.entities.get_mut(&item(3)).unwrap().mass_kg = Some(f64::NAN);
    let p = plan_of(&c, &frame("carry", &[(Role::Patient, item(3)), (Role::Destination, item(5))]));
    let r = judge(&c, &p, &f);
    assert_ne!(r.reason, Some(RefuseReason::BodyWeak));
    let carry = p.steps.iter().find(|s| s.prim == Prim::Carry).unwrap();
    assert_eq!(step_met(&c, carry, &f), c.met_of(MetKey::Carry));
    assert_ne!(step_met(&c, carry, &f), Some(8.0));
}

struct Gate(Vec<ClassDef>, std::sync::atomic::AtomicBool);
impl ActFamily for Gate {
    fn id(&self) -> FamilyId {
        FamilyId::new("gate").unwrap()
    }
    fn classes(&self) -> &[ClassDef] {
        &self.0
    }
    fn judge_extra(&self, _: &Plan, _: &Facts, core: &ActRuling) -> Option<ActRuling> {
        if self.1.load(std::sync::atomic::Ordering::SeqCst) {
            Some(ActRuling::refuse(RefuseReason::ThingNoMaterial, None))
        } else {
            Some(core.clone())
        }
    }
}

#[test]
fn mid_process_recheck_runs_family_judge_and_energy_is_wall_time() {
    let fam_id = FamilyId::new("gate").unwrap();
    let gate = Gate(vec![ClassDef::new("vigil", &fam_id, "wait", 5.0).unwrap().durative()], std::sync::atomic::AtomicBool::new(false));
    let mut fams = Families::new();
    fams.register(&gate).unwrap();
    let c = fams.catalog().unwrap();
    let roller = FixedRoller(Rolled::Degree(Degree::Great));
    let a = ctx(&c, &fams, &roller, Some(60.0), &[]);
    let f = kitchen();
    let mut store = ActsStore::new();
    let mut ids = IdAlloc::default();
    let rules = JudgeRules::default();
    // tempo 0.5: the work takes twice the wall time, and energy is charged for the wall time.
    let rep = store.attempt(&a, &mut ids, person(1), &f, &frame("vigil", &[]));
    let pid = rep.process.expect("durative");
    let need = store.processes[&pid].need_s;
    let slow = World { facts: f.clone(), tempo: 0.5, obs: vec![] };
    let mut wall = 0.0;
    let mut energy = None;
    for _ in 0..1000 {
        let reps = store.advance_processes_with(&c, &rules, Some(&fams), &slow, a.now, 60.0);
        if reps.is_empty() {
            break;
        }
        let r = &reps[0];
        for e in &r.effects {
            if let ActEffect::Time { seconds, .. } = e {
                wall += seconds;
            }
        }
        for e in &r.events {
            if let ActEvent::EnergySpent { seconds, .. } = e {
                energy = Some(*seconds);
            }
        }
        if r.state == ProcState::Done {
            break;
        }
    }
    assert!((wall - need * 2.0).abs() < 1e-6, "wall {wall} need {need}");
    let e = energy.expect("waiting has a MET");
    assert!((e - need * 2.0).abs() < 1e-6, "energy is charged for wall time");
    // the family gate closes mid-way: the re-check with families interrupts.
    let rep = store.attempt(&a, &mut ids, person(1), &f, &frame("vigil", &[]));
    let pid2 = rep.process.unwrap();
    let world = World { facts: f.clone(), tempo: 1.0, obs: vec![] };
    store.advance_processes_with(&c, &rules, Some(&fams), &world, a.now, 60.0);
    gate.1.store(true, std::sync::atomic::Ordering::SeqCst);
    let reps = store.advance_processes(&c, &rules, &world, a.now, 60.0);
    assert_eq!(reps[0].state, ProcState::Going, "without families only the core judge runs");
    let reps = store.advance_processes_with(&c, &rules, Some(&fams), &world, a.now, 60.0);
    assert_eq!((reps[0].id, reps[0].state), (pid2, ProcState::Stopped));
    assert_eq!(reps[0].refused.as_ref().unwrap().reason, RefuseReason::ThingNoMaterial);
}


/// A family that judges its own plans, by the switch: the core asks for a deformable patient.
struct Alone(Vec<ClassDef>, bool);
impl Alone {
    fn new(alone: bool) -> Alone {
        let fam = FamilyId::new("alone").unwrap();
        Alone(vec![ClassDef::new("till", &fam, "deform(patient=instrument)", 5.0).unwrap().durative()], alone)
    }
}
impl ActFamily for Alone {
    fn id(&self) -> FamilyId {
        FamilyId::new("alone").unwrap()
    }
    fn classes(&self) -> &[ClassDef] {
        &self.0
    }
    fn judges_alone(&self, _: &Plan, _: &Facts) -> bool {
        self.1
    }
}

/// DECISIONS 43: a plan the family judges itself is not refused by the needs of the core primitives, but
/// the body gate and the presence of the named things still hold, at the start and while it runs.
#[test]
fn a_family_that_judges_alone_keeps_the_core_gate() {
    let roller = FixedRoller(Rolled::Degree(Degree::Great));
    let f = kitchen();
    let fr = frame("till", &[(Role::Instrument, item(2))]);
    let try_it = |alone: bool, f: &Facts, fr: &ActFrame| {
        let fam = Alone::new(alone);
        let mut fams = Families::new();
        fams.register(&fam).unwrap();
        let c = fams.catalog().unwrap();
        let a = ctx(&c, &fams, &roller, None, &[]);
        let priced = ActsStore::price(&a, f, fr).is_some();
        let rep = ActsStore::new().attempt(&a, &mut IdAlloc::default(), person(1), f, fr);
        assert_eq!(priced, rep.ledger.ok, "the price and the attempt judge alike");
        rep.ledger.refusal.map(|r| r.reason)
    };
    assert_eq!(try_it(false, &f, &fr), Some(RefuseReason::ThingUnfit), "a knife is not deformable");
    assert_eq!(try_it(true, &f, &fr), None);
    let mut asleep = f.clone();
    asleep.body.asleep = true;
    assert_eq!(try_it(true, &asleep, &fr), Some(RefuseReason::BodyDown));
    let mut spent = f.clone();
    spent.body.tired = 4;
    assert_eq!(try_it(true, &spent, &fr), Some(RefuseReason::BodyTired));
    let mut far = f.clone();
    let knife = far.entities.get_mut(&item(2)).unwrap();
    (knife.held, knife.reach) = (false, false);
    assert_eq!(try_it(true, &far, &fr), Some(RefuseReason::ThingNoReach));

    // while it runs the family no longer answers for the plan (its typed facts are used up): the process
    // remembers how it was judged, also after a save.
    let fam = Alone::new(true);
    let later = Alone::new(false);
    let (mut fams, mut fams_later) = (Families::new(), Families::new());
    fams.register(&fam).unwrap();
    fams_later.register(&later).unwrap();
    let c = fams.catalog().unwrap();
    let mut store = ActsStore::new();
    let rep = store.attempt(&ctx(&c, &fams, &roller, Some(60.0), &[]), &mut IdAlloc::default(), person(1), &f, &fr);
    let pid = rep.process.expect("a durative class is a process");
    store.processes.get_mut(&pid).unwrap().need_s = 600.0;
    let mut store: ActsStore = serde_json::from_str(&serde_json::to_string(&store).unwrap()).unwrap();
    let rules = JudgeRules::default();
    let world = World { facts: f.clone(), tempo: 1.0, obs: vec![] };
    let reps = store.advance_processes_with(&c, &rules, Some(&fams_later), &world, Instant::at_minute(101), 60.0);
    assert_eq!((reps[0].id, reps[0].state), (pid, ProcState::Going));
    let mut gone = f;
    gone.entities.remove(&item(2));
    let world = World { facts: gone, tempo: 1.0, obs: vec![] };
    let reps = store.advance_processes_with(&c, &rules, Some(&fams_later), &world, Instant::at_minute(102), 60.0);
    assert_eq!(reps[0].state, ProcState::Stopped);
    assert_eq!(reps[0].refused.as_ref().unwrap().reason, RefuseReason::ThingNotSeen);
}

// ------------------------------------------------------------------- integration v2: state and day

/// A stateful family: every plow adds a plot; the day upkeep grows each plot by the day's rain.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct GardenState {
    plots: u32,
    growth_mm: f64,
    last_day: Option<i64>,
}
struct Garden(Vec<ClassDef>, std::sync::Mutex<GardenState>);
impl Garden {
    fn new() -> Garden {
        let fam = FamilyId::new("garden").unwrap();
        Garden(vec![ClassDef::new("plow", &fam, "wait", 1.0).unwrap()], std::sync::Mutex::new(GardenState::default()))
    }
}
impl ActFamily for Garden {
    fn id(&self) -> FamilyId {
        FamilyId::new("garden").unwrap()
    }
    fn classes(&self) -> &[ClassDef] {
        &self.0
    }
    fn outcome_extra(&self, _: &Plan, _: Degree, _: &Facts, _: ActorId, _: u64, _: &mut Vec<ActEffect>) {
        self.1.lock().unwrap().plots += 1;
    }
    fn state(&self) -> Option<SimpleValue> {
        let s = self.1.lock().unwrap();
        Some(if *s == GardenState::default() { SimpleValue::NULL } else { SimpleValue::of(&*s).unwrap() })
    }
    fn load_state(&self, state: &SimpleValue) {
        *self.1.lock().unwrap() = if state.is_null() { GardenState::default() } else { serde_json::from_value(state.get().clone()).unwrap() };
    }
    fn daily(&self, ctx: &DailyCtx<'_>) {
        let mut s = self.1.lock().unwrap();
        if s.last_day.is_some_and(|d| d >= ctx.day) {
            return;
        }
        let Some(w) = ctx.world.weather(&EntityId::Place(PlaceId(9)), ctx.day) else { return };
        s.growth_mm += f64::from(s.plots) * w.rain_mm;
        s.last_day = Some(ctx.day);
    }
}
struct Rainy;
impl DailyWorld for Rainy {
    fn weather(&self, _: &EntityId, day: i64) -> Option<DayWeatherView> {
        Some(DayWeatherView { t_c: 12.0, rain_mm: if day % 2 == 0 { 3.0 } else { 1.0 }, density: BTreeMap::new() })
    }
}
fn garden_of(store: &ActsStore) -> GardenState {
    store.family_state.get(&FamilyId::new("garden").unwrap()).map_or_else(GardenState::default, |s| serde_json::from_value(s.get().clone()).unwrap())
}

#[test]
fn family_state_lives_in_the_store_and_ticks_daily() {
    let roller = FixedRoller(Rolled::Degree(Degree::Great));
    let f = kitchen();
    let mut store = ActsStore::new();
    let mut ids = IdAlloc::default();
    // an empty state is not written: the save of a world without stateful families is unchanged.
    let empty = serde_json::to_value(&store).unwrap();
    assert!(empty.get("family_state").is_none(), "{empty}");
    // each act gets a freshly built family (as the world rebuilds its registry per act): the state
    // still accumulates, because it lives in the store.
    for want in 1..=2u32 {
        let g = Garden::new();
        let mut fams = Families::new();
        fams.register(&g).unwrap();
        let c = fams.catalog().unwrap();
        let rep = store.attempt(&ctx(&c, &fams, &roller, None, &[]), &mut ids, person(1), &f, &frame("plow", &[]));
        assert!(rep.observation.done, "{:?}", rep.observation);
        assert_eq!(garden_of(&store).plots, want);
    }
    // save and restore, then two world days with a new family instance.
    let json = serde_json::to_string(&store).unwrap();
    let mut back: ActsStore = serde_json::from_str(&json).unwrap();
    assert_eq!(back, store);
    let g = Garden::new();
    let mut fams = Families::new();
    fams.register(&g).unwrap();
    for day in [10, 11] {
        back.daily(&fams, &DailyCtx { day, now: Instant::at_minute(day * 1440), world: &Rainy });
    }
    let st = garden_of(&back);
    assert_eq!((st.plots, st.growth_mm, st.last_day), (2, 2.0 * 3.0 + 2.0 * 1.0, Some(11)));
    // the same day again does nothing; the next one ticks.
    back.daily(&fams, &DailyCtx { day: 11, now: Instant::at_minute(11 * 1440), world: &Rainy });
    assert_eq!(garden_of(&back).growth_mm, 8.0);
    // a family instance holding another world's state is reset to this store's state.
    let stale = Garden::new();
    *stale.1.lock().unwrap() = GardenState { plots: 7, growth_mm: 1.0, last_day: Some(99) };
    let mut fams = Families::new();
    fams.register(&stale).unwrap();
    let c = fams.catalog().unwrap();
    let mut fresh = ActsStore::new();
    fresh.attempt(&ctx(&c, &fams, &roller, None, &[]), &mut ids, person(1), &f, &frame("plow", &[]));
    assert_eq!(garden_of(&fresh), GardenState { plots: 1, growth_mm: 0.0, last_day: None });
    // a stateless family leaves no entry.
    let fam_id = FamilyId::new("craft").unwrap();
    let smithy = Smithy { classes: vec![ClassDef::new("forge", &fam_id, "deform(patient,instrument)", 2.0).unwrap()] };
    let mut fams = Families::new();
    fams.register(&smithy).unwrap();
    let c = fams.catalog().unwrap();
    let mut plain = ActsStore::new();
    let f4 = kitchen().with_entity(item(4), entity(EntityKind::Thing, &["deformable"]));
    plain.attempt(&ctx(&c, &fams, &roller, None, &[]), &mut ids, person(1), &f4, &frame("forge", &[(Role::Patient, item(4)), (Role::Instrument, item(2))]));
    plain.daily(&fams, &DailyCtx { day: 1, now: Instant::at_minute(1440), world: &Rainy });
    assert!(plain.family_state.is_empty());
}

#[test]
fn close_day_bounds_the_log_and_keeps_going_processes() {
    let c = cat();
    let fams = Families::new();
    let roller = FixedRoller(Rolled::Degree(Degree::Great));
    let a = ctx(&c, &fams, &roller, Some(60.0), &[]);
    let mut store = ActsStore::new();
    let mut ids = IdAlloc::default();
    let mut f = kitchen().with_entity(item(8), entity(EntityKind::Thing, &["heat_source"]));
    f.entities.get_mut(&item(1)).unwrap().props.push(pk("cookable"));
    let cook = store.attempt(&a, &mut ids, person(1), &f, &frame("cook", &[(Role::Patient, item(1))]));
    let pid = cook.process.unwrap();
    const N: usize = 20;
    for _ in 0..N {
        assert!(store.attempt(&a, &mut ids, person(1), &f, &frame("grasp", &[(Role::Patient, item(3))])).observation.done);
    }
    let d0 = store.close_day(&c, 0);
    assert_eq!((d0.day, d0.rows.len(), d0.time_use.acts), (0, N, N as u64));
    assert!(d0.rows.iter().all(|r| r.process.is_none()));
    assert_eq!(store.log.len(), 1, "the row of the going process stays");
    assert_eq!(store.log[0].process, Some(pid));
    // the process finishes after the boundary and still fills its row in.
    let world = World { facts: f.clone(), tempo: 1.0, obs: vec![] };
    let reps = store.advance_processes(&c, &JudgeRules::default(), &world, a.now + Span::seconds(300), 300.0);
    assert_eq!(reps[0].state, ProcState::Done);
    assert!(!store.log[0].effects.is_empty());
    store.sweep_processes();
    let d1 = store.close_day(&c, 1);
    assert_eq!(d1.rows.len(), 1);
    assert_eq!(d1.rows[0].process, Some(pid));
    assert!((d1.time_use.total_s - cook.ledger.seconds).abs() < 1e-9, "the process time is counted once, when it closes");
    assert!(store.log.is_empty());
    // the save does not grow with the number of acts across days.
    let size = |s: &ActsStore| serde_json::to_string(s).unwrap().len();
    for _ in 0..N {
        store.attempt(&a, &mut ids, person(1), &f, &frame("grasp", &[(Role::Patient, item(3))]));
    }
    store.close_day(&c, 2);
    let after_n = size(&store);
    for _ in 0..(10 * N) {
        store.attempt(&a, &mut ids, person(1), &f, &frame("grasp", &[(Role::Patient, item(3))]));
    }
    assert!(size(&store) > after_n + 1000, "the open day holds its rows");
    store.close_day(&c, 3);
    assert!(store.log.is_empty());
    assert!(size(&store) <= after_n + 4, "only the roll counter may gain digits: {} vs {after_n}", size(&store));
}

/// Owner, 26 Dec 2026: plain going and carrying are not rolled. The roller has no sheet, so an act that asked it
/// would be refused. What stops the actor is a cause, and the refusal names it.
#[test]
fn an_able_person_arrives_without_a_roll() {
    let c = cat();
    let fams = Families::new();
    let none = FixedRoller(Rolled::NoSheet);
    let a = ctx(&c, &fams, &none, None, &[]);
    let room = EntityId::Place(PlaceId(3));
    let mut f = kitchen().with_entity(room.clone(), entity(EntityKind::Place, &[]));
    f.body.lift_kg = Some(30.0);
    f.entities.get_mut(&item(1)).unwrap().mass_kg = Some(20.0);
    let going = frame("move_self", &[(Role::Destination, room.clone())]);
    let fetch = frame("fetch", &[(Role::Patient, item(1)), (Role::Source, room.clone())]);
    let carry = frame("carry", &[(Role::Patient, item(1)), (Role::Destination, room.clone())]);
    let bring = frame("bring", &[(Role::Patient, item(1)), (Role::Destination, room.clone())]);
    let mut store = ActsStore::new();
    let mut ids = IdAlloc::default();
    let mut run = |f: &Facts, fr: &ActFrame| store.attempt(&a, &mut ids, person(1), f, fr);
    let mut dark = f.clone();
    dark.place.lux_ok = false;
    for facts in [&f, &dark] {
        for fr in [&going, &fetch, &carry, &bring] {
            let rep = run(facts, fr);
            assert_eq!((rep.observation.done, rep.observation.feel, rep.ledger.degree), (true, Feel::Done, None), "{}: {rep:?}", fr.cls);
        }
    }
    assert!(run(&f, &going).contract.iter().any(|e| matches!(e, Effect::Move { .. })));
    let why = |rep: AttemptReport| rep.observation.refused.map(|r| r.reason);
    let mut tired = f.clone();
    tired.body.tired = 4;
    assert_eq!(why(run(&tired, &going)), Some(RefuseReason::BodyTired));
    f.entities.get_mut(&item(1)).unwrap().mass_kg = Some(50.0);
    for fr in [&fetch, &carry, &bring] {
        assert_eq!(why(run(&f, fr)), Some(RefuseReason::BodyWeak), "{}", fr.cls);
    }
}

/// Climbing is still rolled, and who falls hurts a leg, not the chest.
#[test]
fn a_fall_hurts_a_leg() {
    let c = cat();
    let fams = Families::new();
    let fumble = FixedRoller(Rolled::Degree(Degree::Fumble));
    let a = ctx(&c, &fams, &fumble, None, &[]);
    let mut store = ActsStore::new();
    let mut ids = IdAlloc::default();
    let mut parts = Vec::new();
    for _ in 0..2 {
        let rep = store.attempt(&a, &mut ids, person(1), &kitchen(), &frame("climb", &[]));
        assert_eq!((rep.observation.done, rep.observation.feel), (false, Feel::Hurt));
        assert!(rep.effects.iter().any(|e| matches!(e, ActEffect::Wound { kind: ActWound::Bruise, site: WoundSite::Leg, .. })), "{:?}", rep.effects);
        parts.extend(rep.contract.iter().filter_map(|e| if let Effect::Wound { wound, .. } = e { wound.part } else { None }));
    }
    assert_eq!(parts, [BodyPart::LeftLeg, BodyPart::RightLeg]);
}

/// The need of an act lasts as long as the act, not as the base time of its step: a family makes a sleep 8 h long.
#[test]
fn a_need_is_served_for_the_length_of_the_act() {
    let c = cat();
    let f = kitchen();
    let ctx = OutcomeCtx { cat: &c, actor: person(1), facts: &f, ruling: None, place: None, n: 1 };
    let slept = |plan: &Plan, seconds: f64| -> Vec<f64> {
        let fx = outcome(&ctx, plan, None, seconds).effects;
        fx.iter().filter_map(|e| if let ActEffect::Need { need: BodyNeed::Sleep, seconds, .. } = e { Some(*seconds) } else { None }).collect()
    };
    let mut plan = plan_of(&c, &frame("sleep", &[]));
    assert_eq!(slept(&plan, 600.0), [600.0]);
    assert_eq!(slept(&plan, 28_800.0), [28_800.0]);
    // Lying down takes its own 1.5 s of it.
    plan.steps.insert(0, plan_of(&c, &frame("posture", &[])).steps.remove(0));
    let s = slept(&plan, 28_800.0);
    assert!(s.len() == 1 && (s[0] - 28_798.5).abs() < 1e-6, "{s:?}");
}
