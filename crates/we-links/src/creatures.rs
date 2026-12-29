//! Creatures in the scene (w2 3.11, link_creatures): the lookup and patch API over the scene's beasts, and
//! the reaction step.

use crate::error::LinkResult;
use crate::ids::LinkId;
use crate::registry::Link;
use crate::scene::{BeastInfo, Moves, Scene, SceneEvent, SceneEventKind};
use we_contracts::fight::SpeciesCard;
use we_core::id::ActorId;

/// Reaction of a creature to a person near it.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Reaction {
    Stay,
    Attack,
    Flee,
}

/// The reaction rule (w2 3.11 creature.react), in order: tame / restrained / trapped -> stay; a hungry
/// predator that eats humans -> attack; the person inside the flight distance -> flee; else stay.
pub fn react(s: &Scene, beast: ActorId, to: ActorId) -> Option<Reaction> {
    let b = s.actor(beast)?;
    let info = b.beast.as_ref()?;
    if !b.alive {
        return None;
    }
    if info.tame || info.restrained || info.trapped {
        return Some(Reaction::Stay);
    }
    if info.carnivore && info.full_min <= s.minute && info.eats_humans {
        return Some(Reaction::Attack);
    }
    if s.dist(beast, to).is_some_and(|d| d <= info.flee_m) {
        return Some(Reaction::Flee);
    }
    Some(Reaction::Stay)
}

/// Creatures on the arena near an actor, nearest first, with distances (w2 4 creatures_near).
pub fn creatures_near(s: &Scene, actor: ActorId) -> Vec<(ActorId, f64)> {
    let mut v: Vec<(ActorId, f64)> = s
        .actors
        .values()
        .filter(|b| b.beast.is_some() && b.id != actor && b.pos.is_some())
        .filter_map(|b| s.dist(actor, b.id).map(|d| (b.id, d)))
        .collect();
    v.sort_by(|x, y| x.1.total_cmp(&y.1).then(x.0.cmp(&y.0)));
    v
}

/// Patches the beast record of a creature (w2 4 set_creature). False when it is not a creature here.
pub fn set_creature(s: &mut Scene, cid: ActorId, patch: impl FnOnce(&mut BeastInfo)) -> bool {
    match s.actor_mut(cid).and_then(|b| b.beast.as_mut()) {
        Some(i) => {
            patch(i);
            true
        }
        None => false,
    }
}

/// The body sheet of a creature in the scene (w2 4 creature_body).
pub fn creature_body(s: &Scene, cid: ActorId) -> Option<&we_contracts::fight::ActorSheet> {
    s.actor(cid).filter(|b| b.beast.is_some()).map(|b| &b.sheet)
}

/// \[NEW\] A predator takes people when it is at least this share of the human anchor mass (a wolf
/// pack hunter of 35 kg on a 70 kg man: 0.5) // [unverified]
pub const MAN_EATER_MASS_SHARE: f64 = 0.5;

/// Height of an animal by its mass, m: that of a person of the same build.
pub fn height_m(kg: f64) -> f64 {
    let r = kg / we_body::animals::HUMAN_ANCHOR_KG;
    crate::geom::DEFAULT_HEIGHT_M * we_core::math::cbrt(r.max(1e-6))
}

/// Whether an animal of this mass goes for people when it is hungry.
pub fn man_eater(predator: bool, kg: f64) -> bool {
    predator && kg >= MAN_EATER_MASS_SHARE * we_body::animals::HUMAN_ANCHOR_KG
}

/// \[NEW\] Growth share (of the adult mass) from which a young animal runs and swims: the maturity shares
/// 0.15 and 0.25 of s03 3.34. The fauna has no age of adulthood, so the growth curve stands in for
/// `maturity`. // [unverified]
pub const RUN_MIN_GROWTH: f64 = 0.15;
pub const SWIM_MIN_GROWTH: f64 = 0.25;
/// Sprint from which a body runs, m/s (s03 3.34 Run).
pub const RUN_MIN_M_S: f64 = 1.0;

/// \[NEW\] What the body of an animal can do in a fight (s10 2.8 species_card) by the Run and Swim rules of
/// s03 3.34. The fauna knows the medium of a species, not a habitat and a body plan: a water species has
/// the Water habitat, and a land species counts as the Furred plan (every land species of we-body has a
/// hide). A water species swims at any age and never runs; a species of the air does not swim.
/// // [unverified] a land species without fur swims too
pub fn species_card(
    sp: &we_body::animals::AnimalSpecies,
    body: &we_body::animals::AnimalBody,
) -> SpeciesCard {
    use we_body::animals::{growth_frac, Medium};
    let grown = growth_frac(sp.kg, sp.lifespan_y, body.age_y);
    SpeciesCard {
        run: sp.medium != Medium::Water
            && grown >= RUN_MIN_GROWTH
            && body.sprint_m_s >= RUN_MIN_M_S,
        swim: match sp.medium {
            Medium::Water => true,
            Medium::Land => grown >= SWIM_MIN_GROWTH,
            Medium::Air => false,
        },
    }
}

/// \[NEW\] The body of one animal of the fauna and its species: the one answer for a scene, a hunt and a carcass.
/// `t_mean_c` is the yearly mean of the place. None when the species is not in the fauna or the body cannot be built.
pub fn body_of(
    seed: we_core::id::WorldSeed,
    rows: &[we_body::animals::EcologyRow],
    gravity_ms2: f64,
    t_mean_c: f64,
    species: &str,
    num: u64,
    age_y: f64,
) -> Option<(
    we_body::animals::AnimalSpecies,
    we_body::animals::AnimalBody,
)> {
    use we_body::animals::{animal_individual, fauna, HUMAN_ANCHOR_KG};
    let g = (gravity_ms2 / we_core::units::G0).max(0.1);
    let sp = fauna(seed, rows, g, t_mean_c).remove(species)?;
    let body = animal_individual(&sp, seed, num, age_y.max(0.0), HUMAN_ANCHOR_KG).ok()?;
    Some((sp, body))
}

/// A creature of the scene from the world's fauna (w2 3.11 link_creatures: `anatomy.individual(
/// fauna_of(seed, ANIMALS, g, t_mean)[sp], seed, id, age, human_mass)`): the species table is the
/// we-body fauna of the ecology rows at the planet's gravity and the yearly mean of the place (`body_of`); the
/// individual gets its sex, mass by age (von Bertalanffy) and scatter, its natural weapons and
/// hide; the scene actor carries a size-scaled check sheet (height by the cube root of the mass
/// ratio) and the beast record (carnivore = predator, prey = the fauna species of its ecology row's
/// diet, man-eater by mass, species card, speed = sprint). `flee_m`: the distance at which its species flees;
/// who is not `hungry` stays fed as long as the scene lasts. None when the species is not in the fauna or the
/// individual cannot be built.
pub fn individual(
    s: &Scene,
    rows: &[we_body::animals::EcologyRow],
    t_mean_c: f64,
    species: &str,
    cid: ActorId,
    num: u64,
    age_y: f64,
    flee_m: f64,
    hungry: bool,
    pos: we_core::geo::Xy,
) -> Option<crate::scene::SceneActor> {
    let (sp, body) = body_of(s.seed, rows, s.gravity, t_mean_c, species, num, age_y)?;
    let mut a = crate::scene::SceneActor::person(cid, pos);
    a.sheet.age_years = age_y.max(0.0);
    a.sheet.mass_kg = body.kg;
    a.sheet.height_m = height_m(body.kg);
    a.sheet.sex = Some(if body.female {
        we_contracts::scales::Sex::Female
    } else {
        we_contracts::scales::Sex::Male
    });
    a.hands = vec![];
    a.lost_hands = vec![];
    a.walk_ms = Some(body.sprint_m_s * 0.3); // [unverified] a walk is about a third of the sprint
    a.run_ms = Some(body.sprint_m_s);
    a.swim_ms = Some((body.sprint_m_s * 0.2).max(0.3)); // [unverified]
    a.langs = vec![];
    let keys: Vec<we_contracts::keys::WeaponKey> = sp
        .build
        .iter()
        .filter_map(|w| we_contracts::keys::WeaponKey::new(w.key()).ok())
        .collect();
    let hide = if body.hide.is_some() {
        we_contracts::keys::WeaponKey::new("hide")
            .ok()
            .into_iter()
            .collect()
    } else {
        vec![]
    };
    let diet = rows
        .iter()
        .filter(|r| r.name == species)
        .flat_map(|r| &r.diet);
    a.beast = Some(BeastInfo {
        species: Some(fauna_species_id(s.seed, species)),
        card: Some(species_card(&sp, &body)),
        carnivore: sp.predator,
        prey: diet
            .filter(|d| rows.iter().any(|r| r.name == **d))
            .map(|d| fauna_species_id(s.seed, d))
            .collect(),
        eats_humans: man_eater(sp.predator, body.kg),
        full_min: if hungry { s.minute } else { i64::MAX },
        tame: false,
        restrained: false,
        trapped: false,
        flee_m,
        speed_m_min: body.sprint_m_s * 60.0,
        weapons: keys,
        hide,
        fled: false,
    });
    Some(a)
}

/// Species id of a fauna name (w2 3.11 BeastInfo.species): `SpeciesId::of_fauna` of the contracts.
pub fn fauna_species_id(seed: we_core::id::WorldSeed, name: &str) -> we_contracts::keys::SpeciesId {
    we_contracts::keys::SpeciesId::of_fauna(seed, name)
}

/// The natural weapon of a key for a body mass (w2 3.11 static port 'natural weapons': physics
/// weapon names first, else the mass-scaled `natural_weapon` of we-body by the key's part, named
/// `<key>.<actor>` so that every beast keeps its own size).
pub fn natural_weapon_of(key: &str, kg: f64, who: ActorId) -> Option<we_checks::combat::Weapon> {
    use we_body::animals::{natural_weapon, NaturalWeapon, HUMAN_ANCHOR_KG};
    let w = [
        NaturalWeapon::Teeth,
        NaturalWeapon::Incisors,
        NaturalWeapon::Claws,
        NaturalWeapon::Beak,
        NaturalWeapon::Horns,
        NaturalWeapon::Hoof,
        NaturalWeapon::Tail,
    ]
    .into_iter()
    .find(|w| w.key() == key)?;
    let cat = we_checks::combat::Catalog::standard();
    let mut out = natural_weapon(w, kg.max(0.01), HUMAN_ANCHOR_KG, &cat).ok()?;
    out.name = format!("{key}.{who}");
    Some(out)
}

/// The hide of a beast as an armour row `hide.<actor>` (we-body `hide_of`), None when the beast is
/// too small to have a protective hide.
pub fn hide_layer_of(kg: f64, who: ActorId) -> Option<we_checks::combat::ArmorLayer> {
    let cat = we_checks::combat::Catalog::standard();
    let mut l =
        we_body::animals::hide_of(kg.max(0.01), we_body::animals::HUMAN_ANCHOR_KG, &cat).ok()??;
    l.name = format!("hide.{who}");
    Some(l)
}

/// The creatures link: a creature that would attack and is not in the fight is reported once, so
/// the host can open (or widen) the fight with it as a hostile side.
pub struct CreaturesLink;

impl Link for CreaturesLink {
    fn id(&self) -> LinkId {
        LinkId::Creatures
    }
    fn resolve(&self, s: &mut Scene, _m: &Moves) -> LinkResult<Vec<SceneEvent>> {
        let mut out = Vec::new();
        let beasts: Vec<ActorId> = s
            .actors
            .values()
            .filter(|a| a.beast.is_some() && a.alive && a.pos.is_some())
            .map(|a| a.id)
            .collect();
        for b in beasts {
            let Some((p, _)) = s.nearest_where(b, |x| x.beast.is_none() && x.alive) else {
                continue;
            };
            if react(s, b, p) != Some(Reaction::Attack)
                || s.fight.as_ref().is_some_and(|f| f.sides.contains_key(&b))
            {
                continue;
            }
            // told once: the event itself, kept by the scene, is the record. Scanned last: the log
            // grows with the scene, and only a beast about to attack needs the answer
            let told = s.events.iter().any(|e| e.actor == Some(b) && matches!(&e.kind, SceneEventKind::Fight { code, .. } if code == "beast_attacks"));
            if !told {
                out.push(
                    SceneEvent::new(
                        SceneEventKind::Fight {
                            code: "beast_attacks".to_string(),
                            forced: false,
                            weapon: None,
                            part: None,
                            cause: None,
                        },
                        Some(b),
                        s.moment,
                    )
                    .on(crate::ids::Target::Actor(p)),
                );
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::scene;
    use std::collections::BTreeSet;
    use we_body::animals::{EcologyRow, Medium};
    use we_core::geo::Xy;
    use we_core::id::CreatureId;

    fn row(
        name: &str,
        density_km2: f64,
        speed_m_s: f64,
        medium: Medium,
        diet: &[&str],
    ) -> EcologyRow {
        EcologyRow {
            name: name.into(),
            density_km2,
            lifespan_y: 10.0,
            speed_m_s,
            medium,
            diet: diet.iter().map(|d| d.to_string()).collect(),
        }
    }

    fn beast(s: &Scene, species: &str) -> BeastInfo {
        let rows = [
            row("deer", 5.0, 15.0, Medium::Land, &["grass"]),
            // a plant and a species that is not in the table are no prey
            row(
                "wolf",
                0.02,
                16.0,
                Medium::Land,
                &["deer", "berries", "unicorn"],
            ),
            row("trout", 200.0, 2.0, Medium::Water, &["algae"]),
            row("tortoise", 50.0, 0.5, Medium::Land, &["grass"]),
        ];
        let id = ActorId::Creature(CreatureId(1));
        individual(
            s,
            &rows,
            10.0,
            species,
            id,
            1,
            5.0,
            40.0,
            true,
            Xy::new(10.0, 10.0),
        )
        .expect("in the fauna")
        .beast
        .expect("a beast")
    }

    /// REQ-FIGHT-2: the prey of a beast is the fauna species of its ecology row's diet, and its card says
    /// what its body can do.
    #[test]
    fn prey_and_species_card_come_from_the_ecology_rows() {
        let s = scene("prey_and_card");
        let (wolf, deer, trout, tortoise) = (
            beast(&s, "wolf"),
            beast(&s, "deer"),
            beast(&s, "trout"),
            beast(&s, "tortoise"),
        );
        assert_eq!(
            wolf.prey,
            BTreeSet::from([fauna_species_id(s.seed, "deer")])
        );
        assert!(
            deer.prey.is_empty() && trout.prey.is_empty(),
            "plants are no prey"
        );
        assert_eq!(
            wolf.card,
            Some(SpeciesCard {
                run: true,
                swim: true
            })
        );
        assert_eq!(
            trout.card,
            Some(SpeciesCard {
                run: false,
                swim: true
            }),
            "a water species does not run, however fast it is"
        );
        assert_eq!(
            tortoise.card.map(|c| c.run),
            Some(false),
            "a sprint under 1 m/s is no run"
        );
    }

    /// A stored beast record without the two fields still reads: no known prey, no card.
    #[test]
    fn a_beast_record_without_prey_and_card_reads() {
        let wolf = beast(&scene("old_beast"), "wolf");
        let mut v = serde_json::to_value(&wolf).unwrap();
        let o = v.as_object_mut().unwrap();
        assert!(o.remove("prey").is_some() && o.remove("card").is_some());
        let back: BeastInfo = serde_json::from_value(v).unwrap();
        assert_eq!(
            back,
            BeastInfo {
                prey: BTreeSet::new(),
                card: None,
                ..wolf
            }
        );
    }
}
