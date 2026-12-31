//! \[NEW\] The houses of a roster before the industrial level. They are those of the lived generations of the settlement
//! (`we_society::village`): who was born to whom there, married and inherited. Neighbours on the roster are kin, a house goes on
//! with the trade of the house it came from as long as the place has work for it, and what it holds of the field and
//! has saved is what marriages, deaths and harvests have left it.

use super::*;
use we_sim::det::person_id;
use we_society::household::{lived_means, HouseholdPack};
use we_society::village::{Kin, Quarter, KEEPS_HOUSE_Y};

/// A parent in another house is known by its number on the roster only below this one, so that a longer roster tells the
/// same of its first houses.
const KNOWN: u32 = 4096;

/// A quarter of the settlement, all of one species, with the number each of its houses has on the roster.
#[derive(Clone, Debug, PartialEq)]
struct Lines {
    quarter: Quarter,
    numbers: BTreeMap<u32, u32>,
    /// The trade each house keeps.
    trades: BTreeMap<u32, String>,
}

/// A house of the roster.
#[derive(Clone, Debug, PartialEq)]
struct House {
    species: Option<SpeciesId>,
    lines: usize,
    house: u32,
    in_town: bool,
    /// The trade of everybody who works, by his number in the quarter.
    works: BTreeMap<u32, String>,
}

/// The houses of a roster and the generations they come from.
#[derive(Clone, Debug, PartialEq, Default)]
pub(super) struct Lived {
    lines: Vec<Lines>,
    houses: Vec<House>,
}

/// What a house of the roster holds and has saved.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Holds {
    pub trade: String,
    pub in_town: bool,
    /// Its part of the ground of its trade, 1 = that of the mean house.
    pub land: f64,
    /// It lives on the ground of others.
    pub rents: bool,
    /// Months of income laid by.
    pub saved_months: f64,
}

/// Hands by trade in one part of the settlement, so far.
#[derive(Default)]
struct Hands {
    of: BTreeMap<String, f64>,
    all: f64,
}

impl Hands {
    /// So many more hands: to the trade of their parents while the place has work for them in it, else to the one that lacks
    /// the most, by the demand of the place.
    fn take(
        &mut self,
        rows: &[(&'static JobSpec, f64)],
        n: f64,
        wants: Option<&str>,
    ) -> Option<String> {
        let all: f64 = rows.iter().map(|r| r.1).sum();
        if !(all > 0.0) {
            return None;
        }
        self.all += n;
        let lacks = |row: &(&'static JobSpec, f64)| {
            row.1 / all * self.all - self.of.get(&row.0.occupation).copied().unwrap_or(0.0)
        };
        let own = rows
            .iter()
            .find(|r| wants == Some(r.0.occupation.as_str()) && lacks(r) >= 0.0);
        let row = own.or_else(|| {
            rows.iter()
                .rev()
                .max_by(|a, b| lacks(a).total_cmp(&lacks(b)))
        })?;
        let trade = row.0.occupation.clone();
        *self.of.entry(trade.clone()).or_insert(0.0) += n;
        Some(trade)
    }
}

/// The people of a house as the roster names them: the head first, then his partner, the children by age and the others.
fn named(q: &Quarter, house: u32) -> Vec<(u32, Kin, String)> {
    let Some(h) = q.houses.get(house as usize) else {
        return Vec::new();
    };
    let rank = |k: Kin| match k {
        Kin::Head => 0,
        Kin::Partner => 1,
        Kin::Child => 2,
        Kin::Parent => 3,
        Kin::Sibling | Kin::Grandchild | Kin::Other => 4,
    };
    let mut rows: Vec<(u32, Kin)> = h.members.iter().map(|m| (*m, q.kin(*m))).collect();
    rows.sort_by_key(|(_, k)| rank(*k));
    let mut seen = [0u32; 5];
    rows.into_iter()
        .map(|(m, k)| {
            let n = &mut seen[rank(k)];
            let name = match (k, *n) {
                (Kin::Head, _) => "head".to_string(),
                (Kin::Partner, _) => "partner".to_string(),
                (Kin::Child, j) => format!("child.{j}"),
                (Kin::Parent, 0) => "elder".to_string(),
                (Kin::Parent, j) => format!("elder.{j}"),
                (_, j) => format!("kin.{j}"),
            };
            *n += 1;
            (m, k, name)
        })
        .collect()
}

/// The trade a house keeps, else that of the house it came from.
fn trade_of(l: &Lines, house: Option<u32>) -> Option<&String> {
    let mut at = house;
    while let Some(h) = at {
        if let Some(t) = l.trades.get(&h) {
            return Some(t);
        }
        at = l.quarter.houses.get(h as usize)?.from;
    }
    None
}

impl Roster {
    /// Whether the houses of this roster come from lived generations; from the industrial level on they are drawn by tables.
    fn is_lived(&self) -> bool {
        usize::from(self.epoch.place.tier) < TechTier::Industrial.index()
    }

    fn species_of(&self, k: u32) -> Option<SpeciesId> {
        let u = self.stream(k).unit("species");
        we_sim::species::pick(&self.epoch.species, u).or(self.epoch.lead)
    }

    /// Takes houses of the lived generations until `want` persons are placed after `placed`. False = this roster is drawn.
    pub(super) fn live(&mut self, mut placed: u32) -> bool {
        if !self.is_lived() {
            return false;
        }
        let tier = self.epoch.place.tier;
        let work_age = we_sim::life::work_age_y(tier_at(tier));
        // The numbers of the houses of each species.
        let mut of: BTreeMap<Option<SpeciesId>, Vec<u32>> = BTreeMap::new();
        let one = self.epoch.species.len() < 2;
        let only = one.then(|| self.species_of(0));
        for k in 0..KNOWN {
            let species = only.unwrap_or_else(|| self.species_of(k));
            of.entry(species).or_default().push(k);
        }
        // Of each species: its houses so far, its quarters, and what is left of the last one.
        let mut lines: BTreeMap<Option<SpeciesId>, (usize, u32, Vec<(usize, u32)>)> =
            BTreeMap::new();
        let mut hands = [Hands::default(), Hands::default()];
        while placed < self.epoch.want {
            let k = self.households.len() as u32;
            let species = self.species_of(k);
            let in_town = self.stream(k).unit("in_town") < self.epoch.place.urban_share;
            let (taken, quarters, row) = lines.entry(species).or_default();
            if row.is_empty() {
                let life = self.root().sub("lived").sub(species.map_or(0, |s| s.0));
                let quarter = Quarter::live(life.sub(*quarters));
                *quarters += 1;
                let here = quarter.row();
                let known = of.get(&species).map_or(&[][..], Vec::as_slice);
                let numbers = known.iter().skip(*taken);
                self.lived.lines.push(Lines {
                    numbers: here.iter().copied().zip(numbers.copied()).collect(),
                    quarter,
                    trades: BTreeMap::new(),
                });
                let at = self.lived.lines.len() - 1;
                row.extend(here.into_iter().rev().map(|h| (at, h)));
            }
            let Some((at, house)) = row.pop() else {
                break;
            };
            *taken += 1;
            let l = &mut self.lived.lines[at];
            let people = named(&l.quarter, house);
            let works = |m: u32| {
                let age = l.quarter.person(m).map_or(0.0, |p| p.age);
                l.quarter.works(m, tier == 0) && age >= work_age
            };
            let partner = people
                .iter()
                .find(|x| x.1 == Kin::Partner && works(x.0))
                .map(|x| x.0);
            let others: Vec<u32> = people
                .iter()
                .filter(|x| x.1 != Kin::Partner && (x.1 == Kin::Head || works(x.0)))
                .map(|x| x.0)
                .collect();
            let rows = &self.jobs[usize::from(in_town)];
            let hands = &mut hands[usize::from(in_town)];
            let from = l.quarter.houses.get(house as usize).and_then(|h| h.from);
            let own = trade_of(l, from).cloned();
            let mut works = BTreeMap::new();
            if let Some(t) = hands.take(rows, others.len() as f64, own.as_deref()) {
                works.extend(others.iter().map(|m| (*m, t.clone())));
                // Who married in goes on with the work of the house she grew up in, or works beside the other.
                if let Some(p) = partner {
                    let reared = l.quarter.person(p).and_then(|p| p.reared);
                    let hers = trade_of(l, reared).unwrap_or(&t).clone();
                    works.extend(hands.take(rows, 1.0, Some(hers.as_str())).map(|t| (p, t)));
                }
                l.trades.insert(house, t);
            }
            let left = self.epoch.want - placed;
            let size = (people.len() as u32).min(left);
            self.lived.houses.push(House {
                species,
                lines: at,
                house,
                in_town,
                works,
            });
            self.households.push(RosterHousehold { left, size });
            placed += size;
        }
        true
    }

    /// The people of the lived house `k`, the first `left` of them; None = this roster is drawn.
    pub(super) fn lived_members(
        &self,
        k: u32,
        left: u32,
    ) -> Option<Result<Vec<PersonInit>, GenesisError>> {
        if !self.is_lived() {
            return None;
        }
        let Some(h) = self.lived.houses.get(k as usize) else {
            return Some(Ok(Vec::new()));
        };
        let l = &self.lived.lines[h.lines];
        let tier = self.epoch.place.tier;
        let head = l.quarter.houses.get(h.house as usize).map(|x| x.head);
        if head.is_none_or(|x| !h.works.contains_key(&x)) {
            let why = format!("no household job at tech tier {tier}");
            return Some(Err(GenesisError::Sim(why)));
        }
        let kind = self.kind(h.species);
        let people = named(&l.quarter, h.house);
        let rows = people.into_iter().take(left as usize);
        let made = rows.filter_map(|(m, kin, name)| {
            let p = l.quarter.person(m)?;
            let mut init = PersonInit::new(self.key(k, &name), self.epoch.site);
            let by_sex = |f: Relation, m: Relation| if p.sex == Sex::Female { f } else { m };
            let relation = match kin {
                Kin::Head => Relation::Head,
                Kin::Partner => by_sex(Relation::Wife, Relation::Husband),
                Kin::Child => by_sex(Relation::Daughter, Relation::Son),
                Kin::Parent => by_sex(Relation::Mother, Relation::Father),
                Kin::Sibling => by_sex(Relation::Sister, Relation::Brother),
                Kin::Grandchild => by_sex(Relation::Granddaughter, Relation::Grandson),
                Kin::Other if p.age < KEEPS_HOUSE_Y => by_sex(Relation::Daughter, Relation::Son),
                Kin::Other => Relation::Cousin,
            };
            init.relation = Some(kind.relation(relation));
            init.lives_in = matches!(kin, Kin::Parent | Kin::Sibling | Kin::Other);
            init.species = h.species;
            init.sex = Some(kind.body_sex(p.sex));
            init.age = Some(kind.years(p.age.max(0.1)));
            init.in_town = Some(h.in_town);
            init.food = FoodStock::Of(self.epoch.food_months);
            init.occupation = h.works.get(&m).cloned();
            if init.occupation.is_some() {
                init.belongings = HouseholdPack::builtin().outfit(tier, init.occupation.as_deref());
            }
            init.mother = p.mother.map(|x| self.lived_parent(l, x, (k, &name), 'm'));
            init.father = p.father.map(|x| self.lived_parent(l, x, (k, &name), 'f'));
            Some(init)
        });
        Some(Ok(made.collect()))
    }

    fn key(&self, k: u32, name: &str) -> String {
        format!("{}{k}.{name}", self.key_prefix())
    }

    /// The id of a parent: his own when he lives in a house of the roster; of one who is dead or away that of an ancestor out of
    /// the world, the same for all his children.
    fn lived_parent(&self, l: &Lines, who: u32, of: (u32, &str), side: char) -> PersonId {
        let key = |i: u32| {
            let p = l.quarter.person(i).filter(|p| p.alive)?;
            let house = p.house?;
            let k = l.numbers.get(&house)?;
            let row = named(&l.quarter, house).into_iter().find(|x| x.0 == i)?;
            Some(self.key(*k, &row.2))
        };
        let own = key(who).unwrap_or_else(|| {
            let eldest = l.quarter.children(who).find_map(key);
            let child = eldest.unwrap_or_else(|| self.key(of.0, of.1));
            format!("anc:{child}:{side}")
        });
        person_id(self.seed, &own)
    }

    /// What the lived house `i` holds; None = this roster is drawn.
    pub(super) fn holds(&self, i: usize) -> Option<Holds> {
        let h = self.lived.houses.get(i)?;
        let l = &self.lived.lines[h.lines];
        let of = l.quarter.houses.get(h.house as usize)?;
        let (rents, saved_months) = lived_means(of.land, of.store, 1.0);
        Some(Holds {
            trade: h.works.get(&of.head)?.clone(),
            in_town: h.in_town,
            land: of.land,
            rents,
            saved_months,
        })
    }
}
