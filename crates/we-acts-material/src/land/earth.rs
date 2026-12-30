//! \[NEW\] Earth and stone that people took out of the ground and built up: what is dug around a settlement stands in its
//! walls and lies in the yards again when they crumble. The store keeps both ends, so that no wall is made of nothing.

use super::*;

/// Earth out of the ground, kg, with the carbon, nitrogen and phosphorus that are in it, g.
#[derive(Copy, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Earth {
    pub kg: f64,
    pub matter: Matter,
}

/// What was built up.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Built {
    /// Stands in walls and on roofs.
    pub earth: Earth,
    /// Stones that lie on a ground, kg: those of fallen walls are taken first.
    #[serde(with = "crate::common::pairs", default)]
    pub stones: BTreeMap<EntityId, f64>,
    /// Broken out of the rock below, kg in all.
    pub rock_kg: f64,
}

impl Built {
    pub(super) fn is_none(&self) -> bool {
        *self == Built::default()
    }
}

impl LandStore {
    /// So many kg of earth are dug out of the ground of a place for walls. Gives what there was.
    pub fn dig_out(&mut self, place: &EntityId, kg: f64) -> f64 {
        let place = self.ground_of(place).clone();
        let Some(p) = self.plots.get_mut(&place).filter(|_| kg > 0.0) else {
            return 0.0;
        };
        let area = p.area_m2.max(1.0);
        let (dug, with) = p.ground.dig(kg / area);
        self.built.earth.kg += dug * area;
        self.built.earth.matter.add(with.times(area));
        dug * area
    }
    /// So many kg of stone for a house: what lies in its yard, then what the rock below gives.
    pub fn quarry(&mut self, yard: &EntityId, kg: f64) {
        let lies = self.built.stones.entry(yard.clone()).or_default();
        let old = kg.min(*lies).max(0.0);
        *lies -= old;
        if *lies <= 0.0 {
            self.built.stones.remove(yard);
        }
        self.built.rock_kg += (kg - old).max(0.0);
    }
    /// Earth and stone of a wall or a pot fall on a ground. Earth that was dug here comes with all that is in it.
    pub(super) fn crumble(&mut self, place: &EntityId, earth_kg: f64, rock_kg: f64) {
        if rock_kg > 0.0 {
            *self.built.stones.entry(place.clone()).or_default() += rock_kg;
        }
        if earth_kg > 0.0 {
            let all = &mut self.built.earth;
            let matter = if all.kg > 0.0 {
                all.matter.take(earth_kg / all.kg)
            } else {
                Matter::NONE
            };
            all.kg = (all.kg - earth_kg).max(0.0);
            let p = self.plot(place);
            let area = p.area_m2.max(1.0);
            p.ground.heap(earth_kg / area, matter.times(1.0 / area));
        }
    }
    /// Stalks are cut for so many kg of straw: what stands green, then what stands and lies dry. Gives the share of it
    /// that was there.
    pub(super) fn mow(&mut self, place: &EntityId, kg: f64) -> f64 {
        let Some(want) = Matter::in_spec("straw", kg) else {
            return 0.0;
        };
        self.draw(place, want, |g, m| {
            let got = g.pick(m, false);
            got + (1.0 - got) * dry_stalks(g, m.times(1.0 - got))
        })
    }
}

/// Dry stalks are taken off the ground in which there is `want`, g/m2, at most the loose part of what lies there. Gives
/// the share of it that was there.
pub(super) fn dry_stalks(g: &mut Ground, want: Matter) -> f64 {
    let loose = g.litter.times(data().ground.carry.burns_share);
    let part = |has: f64, want: f64| if want > 0.0 { has / want } else { 1.0 };
    let share = part(loose.c, want.c)
        .min(part(loose.n, want.n))
        .min(part(loose.p, want.p))
        .clamp(0.0, 1.0);
    let took = want.times(-share);
    g.litter.add(took);
    g.book.entry(End::Taken).or_default().matter.add(took);
    share
}
