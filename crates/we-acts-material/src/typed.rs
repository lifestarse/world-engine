//! [NEW] Typed family facts for the act pipeline (pass 3; works around requests 2, 3 and 5).
//!
//! The `we_acts::ActFamily` hooks only see the generic `we_acts::Facts`, which cannot carry food
//! labels and spoilage, craft materials and tool caps, element conditions or land plots and herd
//! records. This module wraps the six full family engines behind one enum, `Typed`, so that an
//! adapter (`family::MaterialFamily`) can run them from inside the shared pipeline once the world
//! has *staged* the typed facts for an actor and class (`MaterialFamily::stage`).
//!
//! - `judge_typed` runs the family judge and its cost: a refusal, or the check, the seconds and
//!   the MET of the act.
//! - `outcome_typed` runs the family outcome for a rolled degree and returns the family effects
//!   (`MatEffect`); the land family runs `land::run_step` against a `LandStore`. Work the engine
//!   does not do itself is never dropped: a chained step for another class and a delegated act each
//!   leave a symbolic row (`REF_STEP`, `DELEGATED`) for the world. An engine that cannot resolve the
//!   act returns its error: the caller must record it, an empty outcome would read as an act that did
//!   nothing.
//!
//! Everything here is pure apart from the land store the caller passes in; randomness goes through
//! the given `Dice` only.

use crate::common::*;
use crate::{body_care, craft, elements, food, land, trades};
use std::collections::BTreeMap;
use we_contracts::actions::EntityId;
use we_contracts::scales::Role;
use we_core::id::ActorId;
use we_core::scale::Degree;

#[cfg(test)]
#[path = "typed_tests.rs"]
mod tests;

#[cfg(test)]
mod outcome_errors {
    use super::*;
    use we_core::id::{ItemId, PersonId};

    const ME: ActorId = ActorId::Person(PersonId(1));

    /// An error of the body-care engine reaches the caller; it is not an act without effects.
    #[test]
    fn a_body_care_engine_error_is_returned() {
        let act = |tempo: f64| {
            let mut facts = body_care::BcFacts::new(ME);
            facts.tempo = tempo;
            Typed::BodyCare {
                frame: body_care::BcFrame::new("wash_hands"),
                facts,
            }
        };
        assert!(!outcome_typed(&act(1.0), None, &NoDice, None)
            .unwrap()
            .is_empty());
        assert_eq!(
            outcome_typed(&act(0.0), None, &NoDice, None),
            Err("tempo must be > 0".to_string())
        );
    }

    /// An error of the elements engine reaches the caller: degree -4 is a refusal, not an outcome.
    #[test]
    fn an_elements_engine_error_is_returned() {
        let mut facts = elements::ElFacts::human(ME);
        facts.materials = elements::ElFacts::place_materials("yard", Some("dry"), false);
        facts.held.push(elements::ElItem::of(
            EntityId::Item(ItemId(1)),
            "firewood",
            None,
            1.0,
        ));
        facts.held.push(elements::ElItem::of(
            EntityId::Item(ItemId(2)),
            "flint_steel",
            None,
            1.0,
        ));
        let t = Typed::Elements {
            frame: elements::ElFrame::new("kindle"),
            facts,
        };
        assert!(!outcome_typed(&t, Some(Degree::Success), &NoDice, None)
            .unwrap()
            .is_empty());
        let e = outcome_typed(&t, Some(Degree::Impossible), &NoDice, None).unwrap_err();
        assert!(e.contains("degree -4"), "{e}");
    }
}

#[cfg(test)]
mod elements_roles {
    use super::*;
    use we_core::id::{ItemId, PersonId, PlaceId};

    /// The pipeline gets the things the elements engine works with, not only the named ones.
    #[test]
    fn bound_roles_gives_the_things_an_elements_act_found() {
        let thing = |n: u64| EntityId::Item(ItemId(n));
        let mut facts = elements::ElFacts::human(ActorId::Person(PersonId(1)));
        facts.materials = elements::ElFacts::place_materials("yard", Some("dry"), false);
        facts.at = Some(EntityId::Place(PlaceId(4)));
        facts.held = [(1, "firewood"), (2, "flint_steel"), (3, "spade")]
            .map(|(n, s)| elements::ElItem::of(thing(n), s, None, 1.0))
            .to_vec();
        let act = |class: &str| Typed::Elements {
            frame: elements::ElFrame::new(class),
            facts: facts.clone(),
        };
        assert_eq!(
            bound_roles(&act("kindle"), None),
            BTreeMap::from([
                (Role::Patient, thing(1)),
                (Role::Material, thing(1)),
                (Role::Instrument, thing(2))
            ])
        );
        assert_eq!(
            bound_roles(&act("dig_pit"), None),
            BTreeMap::from([
                (Role::Instrument, thing(3)),
                (Role::Place, EntityId::Place(PlaceId(4)))
            ])
        );
        // A named role is kept.
        let mut frame = elements::ElFrame::new("kindle");
        frame.roles.insert("instrument".into(), thing(9));
        assert_eq!(
            bound_roles(
                &Typed::Elements {
                    frame,
                    facts: facts.clone()
                },
                None
            )[&Role::Instrument],
            thing(9)
        );
    }
}

/// Default seconds of one land step when the class is billed by the hour (s12 7: "h" units).
/// [NEW] one world step of an hour; the world passes its own step length through `Typed::Land`.
pub const LAND_STEP_S: f64 = 3600.0;

/// [NEW] 'what' of the symbolic row of a chained trades step the engine did not run: 'key' is the
/// class that has to run it ("body_care:shave_other", "tr.take_payment"), 'delta' the trades class
/// that owes it, 'who' the client, None when the act names none (s12 3.4.2 "caller runs the other
/// family").
pub const REF_STEP: &str = "ref";
/// [NEW] 'what' of the symbolic row of an act the engine delegates (tr.shift); 'key' and 'delta' are
/// the delegating class.
pub const DELEGATED: &str = "delegate";
/// The typed facts and frame of one family act.
#[derive(Clone, Debug, PartialEq)]
pub enum Typed {
    Food {
        frame: food::FoodFrame,
        facts: food::FoodFacts,
    },
    BodyCare {
        frame: body_care::BcFrame,
        facts: body_care::BcFacts,
    },
    Craft {
        frame: craft::CraftFrame,
        facts: craft::CraftFacts,
    },
    Trades {
        frame: trades::TradesFrame,
        facts: trades::TradesFacts,
    },
    Elements {
        frame: elements::ElFrame,
        facts: elements::ElFacts,
    },
    /// 'seconds' is the length of the step for hour-billed classes (None = LAND_STEP_S); job
    /// classes take their own job time.
    Land {
        frame: land::LaFrame,
        facts: land::LaFacts,
        seconds: Option<f64>,
    },
}

impl Typed {
    /// The family id this payload belongs to (common::FOOD, ...).
    pub fn family(&self) -> &'static str {
        match self {
            Typed::Food { .. } => FOOD,
            Typed::BodyCare { .. } => BODY_CARE,
            Typed::Craft { .. } => CRAFT,
            Typed::Trades { .. } => TRADES,
            Typed::Elements { .. } => ELEMENTS,
            Typed::Land { .. } => LAND,
        }
    }
    /// The acting actor.
    pub fn actor(&self) -> ActorId {
        match self {
            Typed::Food { facts, .. } => facts.actor.id,
            Typed::BodyCare { facts, .. } => facts.actor,
            Typed::Craft { facts, .. } => facts.actor.id,
            Typed::Trades { facts, .. } => facts.actor,
            Typed::Elements { facts, .. } => facts.actor,
            Typed::Land { facts, .. } => facts.actor.id,
        }
    }
}

/// An allowed typed act: the roll (None = no roll, an automatic success), seconds and MET.
#[derive(Clone, Debug, PartialEq)]
pub struct TypedVerdict {
    pub check: Option<CheckSpec>,
    /// Seconds of the actor's own work (None = the family leaves it to the pipeline / a port).
    pub seconds: Option<f64>,
    pub met: Option<f64>,
    /// The act becomes a process (passive tail, long work).
    pub process: bool,
}

fn met_key(k: &str) -> Option<f64> {
    met_of(k)
}

/// Judge and price a typed act. 'store' is the land store (land only; None reads an empty store).
pub fn judge_typed(t: &Typed, store: Option<&land::LandStore>) -> Result<TypedVerdict, FamRefusal> {
    match t {
        Typed::Food { frame, facts } => {
            let v = food::judge(frame, facts)?;
            // Who has to stand by works as long as it takes.
            let own_s = v.cost.active_s + if v.cost.attend { v.cost.passive_s } else { 0.0 };
            Ok(TypedVerdict {
                check: v.check.clone(),
                seconds: Some(own_s),
                met: met_key(&v.cost.met),
                process: v.cost.process,
            })
        }
        Typed::BodyCare { frame, facts } => {
            if let Some(code) = body_care::judge_reason(frame, facts) {
                return Err(FamRefusal::new(BODY_CARE, &code));
            }
            let c =
                body_care::cost(frame, facts).map_err(|_| FamRefusal::new(BODY_CARE, "unknown"))?;
            Ok(TypedVerdict {
                check: body_care::check_spec(frame, facts),
                seconds: Some(c.minutes * 60.0),
                met: met_key(&c.met),
                process: c.process,
            })
        }
        Typed::Craft { frame, facts } => {
            let r = craft::judge(frame, facts)?;
            let met = craft::data()
                .actions
                .classes
                .get(&r.class)
                .and_then(|c| met_key(&c.met));
            Ok(TypedVerdict {
                check: Some(r.check.clone()),
                seconds: Some(r.seconds),
                met,
                process: r.passive_s > 0.0,
            })
        }
        Typed::Trades { frame, facts } => {
            if let Some(code) = trades::judge(frame, facts) {
                return Err(FamRefusal::new(TRADES, &code));
            }
            match &frame.target {
                trades::Target::Own(id) => {
                    let Some(c) = trades::data().classes.get(id) else {
                        return Err(FamRefusal::new(TRADES, "unknown"));
                    };
                    let (minutes, process) = trades::cost(c, facts);
                    Ok(TypedVerdict {
                        check: trades::check_spec(frame, facts),
                        seconds: Some(minutes * 60.0),
                        met: met_key(&c.met),
                        process,
                    })
                }
                // A ref is handed to a sibling family: no roll and no time of its own here.
                trades::Target::Ref { .. } => Ok(TypedVerdict {
                    check: None,
                    seconds: None,
                    met: None,
                    process: false,
                }),
            }
        }
        Typed::Elements { frame, facts } => {
            let r = elements::judge(frame, facts)?;
            let c = elements::cost(frame, facts);
            Ok(TypedVerdict {
                check: r.check.clone(),
                seconds: c.seconds,
                met: c.met_detail.or_else(|| met_key(&c.met)),
                process: c.process,
            })
        }
        Typed::Land {
            frame,
            facts,
            seconds,
        } => {
            let empty = land::LandStore::default();
            let st = store.unwrap_or(&empty);
            let r = land::judge(frame, facts, st)?;
            let Some(c) = land::data().classes.get(&r.class) else {
                return Err(FamRefusal::new(LAND, "not_understood"));
            };
            let rate = land::rate_per_h(c, &r, facts);
            let s = if c.unit == "job" {
                land::job_seconds(rate)
            } else {
                let step = seconds.unwrap_or(LAND_STEP_S);
                land::cut_left_s(&r, facts, st, rate).map_or(step, |left| left.min(step))
            };
            let (met, _) = land::met_kcal(c, &r, facts.actor.kg, s);
            Ok(TypedVerdict {
                check: r.check.clone(),
                seconds: Some(s),
                met: Some(met),
                process: c.unit == "h",
            })
        }
    }
}

/// The trades outcome: the class's own effects, then one row per step the engine leaves to another
/// class ('refs' of the family result, which is the one place that reads the chain). An act that
/// did not reach its goal owes no chained step. An engine error is returned.
fn trades_outcome(
    frame: &trades::TradesFrame,
    facts: &trades::TradesFacts,
    degree: Option<Degree>,
) -> Result<Vec<MatEffect>, String> {
    let class = frame.target.key();
    let r = trades::resolve(frame, facts, degree)?;
    let mut effects = r.effects;
    if r.done == Some(false) {
        return Ok(effects);
    }
    let client = trades::client_of(frame);
    let row = |what: &str, key: String| MatEffect::Symbolic {
        who: client.clone(),
        role: "recipient".into(),
        what: what.into(),
        key,
        delta: class.clone(),
    };
    if r.reason.as_deref() == Some("delegate") {
        effects.push(row(DELEGATED, class.clone()));
        return Ok(effects);
    }
    effects.extend(r.refs.into_iter().map(|step| row(REF_STEP, step)));
    Ok(effects)
}

/// Outcome of a typed act for a rolled degree (None = no roll). A refusal at outcome time (the
/// world changed between judge and outcome) gives the refusal's attempt time only. An error of the
/// family engine (a bad table row, a degree that is no outcome, a tempo of 0) is returned.
/// A land act that goes on with the actor's work (same class and patient) keeps the degree in the store
/// (s12 3.6.2 rolls once per work) and does not read 'degree': the caller makes no roll for it, passes
/// None and reports the stored degree ('ActFamily::kept_degree').
pub fn outcome_typed(
    t: &Typed,
    degree: Option<Degree>,
    dice: &dyn Dice,
    store: Option<&mut land::LandStore>,
) -> Result<Vec<MatEffect>, String> {
    let me = t.actor();
    let tried = |e: FamRefusal| {
        if e.attempted && e.seconds > 0.0 {
            vec![MatEffect::Time {
                who: me,
                seconds: e.seconds,
            }]
        } else {
            Vec::new()
        }
    };
    Ok(match t {
        Typed::Food { frame, facts } => match food::judge(frame, facts) {
            Ok(v) => food::outcome(&v, degree, facts, dice).effects,
            Err(e) => tried(e),
        },
        Typed::BodyCare { frame, facts } => {
            body_care::resolve(
                frame,
                facts,
                degree.or(body_care::check_spec(frame, facts).map(|_| Degree::Success)),
            )?
            .effects
        }
        Typed::Trades { frame, facts } => trades_outcome(
            frame,
            facts,
            degree.or(trades::check_spec(frame, facts).map(|_| Degree::Success)),
        )?,
        Typed::Craft { frame, facts } => match craft::judge(frame, facts) {
            Ok(r) => craft::outcome(&r, degree.unwrap_or(Degree::Success), facts).1,
            Err(e) => tried(e),
        },
        Typed::Elements { frame, facts } => match elements::judge(frame, facts) {
            Ok(r) => {
                let o = elements::outcome(frame, &r, degree, facts)?;
                let mut v = o.effects;
                for c in o.port_calls {
                    if !v
                        .iter()
                        .any(|e| matches!(e, MatEffect::Port(p) if **p == c))
                    {
                        v.push(MatEffect::Port(Box::new(c)));
                    }
                }
                v
            }
            Err(e) => tried(e),
        },
        Typed::Land {
            frame,
            facts,
            seconds,
        } => {
            let mut local = land::LandStore::default();
            let st: &mut land::LandStore = match store {
                Some(s) => s,
                None => &mut local,
            };
            let s = match judge_typed(t, Some(st)) {
                Ok(v) => v.seconds.unwrap_or(seconds.unwrap_or(LAND_STEP_S)),
                Err(e) => return Ok(tried(e)),
            };
            let d = degree.unwrap_or(Degree::Success);
            // Asked for a new work only; a continued one has its degree in the store.
            let mut roll = |_: &CheckSpec, _: &str| d;
            land::run_step(
                frame,
                facts,
                st,
                land::StepEnv {
                    seconds: s,
                    dice,
                    roll: &mut roll,
                },
            )
            .effects
        }
    })
}

fn put(m: &mut BTreeMap<Role, EntityId>, r: Role, e: Option<&EntityId>) {
    if let Some(e) = e {
        m.entry(r).or_insert_with(|| e.clone());
    }
}

fn put_named(m: &mut BTreeMap<Role, EntityId>, roles: &BTreeMap<String, EntityId>) {
    for (k, v) in roles {
        if let Some(r) = Role::from_key(k) {
            put(m, r, Some(v));
        }
    }
}

/// [NEW] Local workaround for request 9: the pipeline roles the family engine binds for a typed act
/// (explicit roles first, then what the family's own binder or judge picks: the knife in hand for
/// food.cut, the patient of a body-care class, the craft tool and first input, the fuel, flame, fire
/// and vessel of an elements class, the land patient, tool and material). 'MaterialFamily::prebind'
/// copies them into the 'ActFrame' before the core judge sees it, so a core step bound to a role the
/// user left open is not refused.
pub fn bound_roles(t: &Typed, store: Option<&land::LandStore>) -> BTreeMap<Role, EntityId> {
    let mut m = BTreeMap::new();
    match t {
        Typed::Food { frame, facts } => {
            let b = food::bind(&frame.class, frame, facts);
            for (r, v) in &b.roles {
                put(&mut m, *r, v.entity());
            }
        }
        Typed::BodyCare { frame, facts } => {
            let bound = body_care::data()
                .classes
                .get(&frame.class)
                .map_or_else(|| frame.clone(), |c| body_care::bind(c, frame, facts));
            put_named(&mut m, &bound.roles);
        }
        Typed::Craft { frame, facts } => {
            put(&mut m, Role::Patient, frame.patient.as_ref());
            put(&mut m, Role::Instrument, frame.instrument.as_ref());
            put(&mut m, Role::Material, frame.material.first());
            if let Ok(r) = craft::judge(frame, facts) {
                put(&mut m, Role::Patient, r.patient.as_ref());
                put(&mut m, Role::Instrument, r.tool.as_ref());
                put(&mut m, Role::Material, r.inputs.first().map(|(e, _)| e));
            }
        }
        Typed::Trades { frame, .. } => put_named(&mut m, &frame.roles),
        Typed::Elements { frame, facts } => put_named(&mut m, &elements::bind(frame, facts).roles),
        Typed::Land { frame, facts, .. } => {
            let la_ent = |r: &land::LaRef| -> Option<EntityId> {
                match r {
                    land::LaRef::Plot(e)
                    | land::LaRef::Tree(e, _)
                    | land::LaRef::Forage(e, _)
                    | land::LaRef::Creature(e)
                    | land::LaRef::Carcass(e) => Some(e.clone()),
                    land::LaRef::Herd(v) => v.first().cloned(),
                    #[allow(unreachable_patterns)]
                    _ => None,
                }
            };
            put(
                &mut m,
                Role::Patient,
                frame.patient.as_ref().and_then(la_ent).as_ref(),
            );
            put(&mut m, Role::Instrument, frame.instrument.as_ref());
            put(&mut m, Role::Material, frame.material.as_ref());
            let empty = land::LandStore::default();
            if let Ok(r) = land::judge(frame, facts, store.unwrap_or(&empty)) {
                put(&mut m, Role::Patient, la_ent(&r.patient).as_ref());
                put(
                    &mut m,
                    Role::Instrument,
                    r.tool.as_ref().and_then(|p| p.item.as_ref()),
                );
                put(&mut m, Role::Material, r.material.as_ref());
            }
        }
    }
    m
}

#[cfg(test)]
mod handoff_tests {
    use super::*;
    use crate::family::MaterialFamily;
    use we_acts::{ActFamily, Plan};
    use we_contracts::acts::ActFrame;
    use we_contracts::keys::ClassId;
    use we_contracts::scales::FrameSource;
    use we_core::id::{ItemId, PersonId};

    fn me() -> ActorId {
        ActorId::Person(PersonId(1))
    }
    fn client() -> EntityId {
        EntityId::Actor(ActorId::Person(PersonId(2)))
    }
    fn trade(key: &str) -> Typed {
        let roles = BTreeMap::from([
            ("recipient".to_string(), client()),
            ("patient".to_string(), client()),
        ]);
        Typed::Trades {
            frame: trades::frame(key, roles, None).unwrap(),
            facts: trades::TradesFacts::new(me()),
        }
    }
    /// (what, key, delta) of the rows left to the world.
    fn left(effects: &[MatEffect]) -> Vec<(&str, &str, &str)> {
        effects
            .iter()
            .filter_map(|e| match e {
                MatEffect::Symbolic {
                    what, key, delta, ..
                } if [REF_STEP, DELEGATED].contains(&what.as_str()) => {
                    Some((what.as_str(), key.as_str(), delta.as_str()))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_trades_chain_leaves_its_unrun_steps() {
        let t = trade("tr.shave_client");
        let e = outcome_typed(&t, Some(Degree::Success), &NoDice, None).unwrap();
        assert_eq!(
            left(&e),
            vec![
                (REF_STEP, "body_care:shave_other", "tr.shave_client"),
                (REF_STEP, "tr.take_payment", "tr.shave_client")
            ]
        );
        assert!(e.iter().all(|x| !matches!(x, MatEffect::Symbolic { what, who, .. } if what == REF_STEP && *who != Some(client()))), "{e:?}");
        // a botched shave owes nothing
        assert!(left(&outcome_typed(&t, Some(Degree::Failure), &NoDice, None).unwrap()).is_empty());
        // a related class in the 'refs' column is not a step of the chain
        assert!(!trades::data().classes["tr.take_payment"].refs.is_empty());
        assert!(
            left(&outcome_typed(&trade("tr.take_payment"), None, &NoDice, None).unwrap())
                .is_empty()
        );
    }

    /// The family result and the rows left to the world name the same steps: the '@' steps of the
    /// class's plan in order, and never a class of its 'refs' column (review: two readings of the chain).
    #[test]
    fn the_rows_are_the_refs_of_the_family_result() {
        let cases: [(&str, &[&str]); 5] = [
            (
                "tr.shave_client",
                &["body_care:shave_other", "tr.take_payment"],
            ),
            ("tr.ferry_fare", &["tr.take_payment"]),
            ("tr.escort", &["motion:lead"]),
            ("tr.take_payment", &[]),
            ("craft:build", &["craft:build"]),
        ];
        for (key, want) in cases {
            let t = trade(key);
            let Typed::Trades { frame, facts } = &t else {
                panic!("{key}: not a trades act")
            };
            assert_eq!(
                trades::resolve(frame, facts, Some(Degree::Success))
                    .unwrap()
                    .refs,
                want,
                "{key}"
            );
            let e = outcome_typed(&t, Some(Degree::Success), &NoDice, None).unwrap();
            assert_eq!(
                left(&e),
                want.iter().map(|s| (REF_STEP, *s, key)).collect::<Vec<_>>(),
                "{key}"
            );
        }
    }

    /// (role, who) of every chained step of a successful act with only a patient bound.
    fn clients(key: &str, patient: EntityId) -> Vec<(String, Option<EntityId>)> {
        let frame = trades::frame(
            key,
            BTreeMap::from([("patient".to_string(), patient)]),
            None,
        )
        .unwrap();
        let t = Typed::Trades {
            frame,
            facts: trades::TradesFacts::new(me()),
        };
        outcome_typed(&t, Some(Degree::Success), &NoDice, None)
            .unwrap()
            .into_iter()
            .filter_map(|e| match e {
                MatEffect::Symbolic {
                    who, role, what, ..
                } if what == REF_STEP => Some((role, who)),
                _ => None,
            })
            .collect()
    }

    /// With no recipient bound, a person patient is the client; a load or a thing for sale is not.
    #[test]
    fn a_chained_step_never_names_the_load_as_the_client() {
        for key in ["tr.porter", "tr.make_for_sale"] {
            assert_eq!(
                clients(key, EntityId::Item(ItemId(5))),
                vec![("recipient".to_string(), None::<EntityId>); 2],
                "{key}"
            );
        }
        assert_eq!(
            clients("tr.shave_client", client()),
            vec![("recipient".to_string(), Some(client())); 2]
        );
    }

    #[test]
    fn a_ref_target_and_a_delegated_shift_are_reported() {
        assert_eq!(
            left(&outcome_typed(&trade("craft:build"), None, &NoDice, None).unwrap()),
            vec![(REF_STEP, "craft:build", "craft:build")]
        );
        assert_eq!(
            left(&outcome_typed(&trade("tr.shift"), None, &NoDice, None).unwrap()),
            vec![(DELEGATED, "tr.shift", "tr.shift")]
        );
    }

    #[test]
    fn a_staged_chain_reaches_the_residue() {
        let fam = MaterialFamily::trades().unwrap();
        let cls = ClassId::new("tr.shave_client").unwrap();
        fam.stage(&cls, trade("tr.shave_client")).unwrap();
        let plan = Plan {
            frame: ActFrame {
                cls,
                lemma: None,
                roles: BTreeMap::new(),
                unbound: vec![],
                source: FrameSource::Free,
            },
            steps: vec![],
        };
        let mut out = Vec::new();
        fam.outcome_extra(
            &plan,
            Degree::Success,
            &we_acts::human_facts(),
            me(),
            4,
            &mut out,
        );
        let res = fam.drain_residue();
        assert_eq!(res.len(), 1);
        assert_eq!((res[0].seq, res[0].actor), (4, me()));
        assert_eq!(
            left(&res[0].effects),
            vec![
                (REF_STEP, "body_care:shave_other", "tr.shave_client"),
                (REF_STEP, "tr.take_payment", "tr.shave_client")
            ]
        );
    }
}
