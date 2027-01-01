//! \[NEW\] The lived generations of a settlement: who was born to whom, married, died and got what, year by year, by the law of
//! the living ([crate::people]). The families of a new world are taken from this count, that of its first person like
//! those of his neighbours; so are the field and the stores of each house, which marriages and deaths have divided.
//!
//! Ages are human years. Nobody here has a name or a body: a house is a person of the world only when it is needed.
use crate::hist::par::FREE_LAND;
use crate::people;
use std::collections::BTreeSet;
use we_contracts::scales::Sex;
use we_core::math;
use we_core::rng::{SeqRng, Stream};

/// \[A\] People who marry among one another: fewer than some 300 do not find partners who are no kin.
pub const QUARTER: usize = 300;
/// \[A\] Years that are lived before today: longer than any life, so that everybody alive was born in the count.
const YEARS: u32 = 160;

/// Share of those who never look for a partner, and the age from which each of the others does, by one draw over a span:
/// the one marriage rule, of the count and of the followed people. \[A\]
pub const NEVER_WED: f64 = 0.1;
pub const READY_F_Y: (f64, f64) = (17.0, 10.0);
pub const READY_M_Y: (f64, f64) = (20.0, 12.0);
/// Most years between two who marry, the age up to which one looks for a partner, and how often a year. \[A\]
pub const WED_GAP_Y: f64 = 15.0;
pub const SEEK_TO_Y: f64 = 60.0;
pub const SEEK_PER_YEAR: f64 = 1.0;
/// \[A\] From this age somebody without a partner goes to live with a child of his.
pub const OLD_Y: f64 = 60.0;
/// Below this age nobody keeps a house (that of the work, 12).
pub const KEEPS_HOUSE_Y: f64 = 12.0;
/// \[A\] A mother stays at home with a child below this age, unless somebody else there can mind it.
const MINDED_TO_Y: f64 = 3.0;
/// \[A\] From this age a child minds a smaller one.
const MINDS_Y: f64 = 8.0;
/// \[A\] Whose field is smaller than this part of a mean one has none: he works that of others and lives on their ground.
pub const LANDLESS: f64 = 0.1;

/// \[A\] The ground gives half of a harvest and the work the other half, as where a field is worked for half the crop.
const GROUND_PART: f64 = 0.5;
/// Whose ground is so many mean ones lives off it without working: it brings him the food of a mean house.
pub const LIVES_OFF: f64 = 1.0 / GROUND_PART;
/// \[A\] What a child eats of the food of a grown-up.
const CHILD_EATS: f64 = 0.5;
/// \[A\] Spread of the logarithm of the harvest of a house from year to year.
const LUCK: f64 = 0.25;
/// \[A\] Part of the food in store that is still food after a year, and the most a house stores, years of its food.
const KEEPS: f64 = 0.7;
const STORE_Y: f64 = 1.0;
/// \[A\] A field is given away for so many years of what its ground brings.
const FIELD_PRICE_Y: f64 = 10.0;

/// Somebody of the count, by his number of birth.
#[derive(Clone, Debug, PartialEq)]
pub struct Lived {
    pub sex: Sex,
    /// Years since his birth.
    pub age: f64,
    pub alive: bool,
    /// He married into another settlement.
    pub away: bool,
    pub mother: Option<u32>,
    pub father: Option<u32>,
    pub partner: Option<u32>,
    /// The house he grew up in, and the one he lives in (None = he is dead or away).
    pub reared: Option<u32>,
    pub house: Option<u32>,
    /// He has got his part of the field of his parents.
    portioned: bool,
    /// The age he looks for a partner from; None = never.
    ready: Option<f64>,
}

/// A house of the count.
#[derive(Clone, Debug, PartialEq)]
pub struct House {
    /// The house its founder grew up in.
    pub from: Option<u32>,
    pub head: u32,
    /// Everybody under its roof, the head among them, by age, the eldest first. Empty = the house has died out.
    pub members: Vec<u32>,
    /// Its part of the field: 1 = that of the mean house.
    pub land: f64,
    /// Food in store, years of what it eats.
    pub store: f64,
}

/// What somebody is to the head of his house.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Kin {
    Head,
    Partner,
    Child,
    Parent,
    Sibling,
    Grandchild,
    /// Other kin, taken in: a child as a child of the house.
    Other,
}

impl Kin {
    /// The order in which people of a house are named.
    pub fn rank(self) -> usize {
        match self {
            Kin::Head => 0,
            Kin::Partner => 1,
            Kin::Child => 2,
            Kin::Parent => 3,
            Kin::Sibling | Kin::Grandchild | Kin::Other => 4,
        }
    }
}

/// The people of one quarter of a settlement and their houses.
#[derive(Clone, Debug, PartialEq)]
pub struct Quarter {
    pub people: Vec<Lived>,
    pub houses: Vec<House>,
    /// In the order of birth: everybody who lived when the year began, and who came since. Most of `people` are long dead.
    living: Vec<u32>,
}

impl Quarter {
    /// Lives the generations of a quarter that its land keeps. The same draws give the same people.
    pub fn live(draws: Stream) -> Quarter {
        let mut q = Quarter {
            people: Vec::new(),
            houses: Vec::new(),
            living: Vec::new(),
        };
        let mut r = draws.seq();
        // Young couples come to free land. Nobody of them is alive today.
        for _ in 0..QUARTER / 6 {
            let him = q.newcomer(Sex::Male, 24.0, &mut r);
            let her = q.newcomer(Sex::Female, 21.0, &mut r);
            q.join(him, her);
            q.found(him, None, 1.0);
            q.move_in(her, q.people[him as usize].house);
        }
        for _ in 0..YEARS {
            q.year(&mut r);
        }
        let houses = q.houses.iter().filter(|h| !h.members.is_empty()).count();
        let all: f64 = q.houses.iter().map(|h| h.land).sum();
        for h in &mut q.houses {
            h.land *= houses as f64 / all.max(1e-9);
            h.members.sort_by(|a, b| {
                let age = |i: &u32| q.people[*i as usize].age;
                age(b).total_cmp(&age(a)).then(a.cmp(b))
            });
        }
        q
    }

    pub fn person(&self, i: u32) -> Option<&Lived> {
        self.people.get(i as usize)
    }

    /// The living houses, each after the one its founder grew up in: neighbours are kin.
    pub fn row(&self) -> Vec<u32> {
        let n = self.houses.len();
        let mut of: Vec<Vec<u32>> = vec![Vec::new(); n];
        let mut stack: Vec<u32> = Vec::new();
        for (i, h) in self.houses.iter().enumerate().rev() {
            match h.from {
                Some(f) => of[f as usize].push(i as u32),
                None => stack.push(i as u32),
            }
        }
        // The founding couples stand in their order, and what grew out of each right behind it.
        let mut out = Vec::new();
        while let Some(i) = stack.pop() {
            if !self.houses[i as usize].members.is_empty() {
                out.push(i);
            }
            stack.extend(of[i as usize].iter().copied());
        }
        out
    }

    /// What a member is to the head of his house.
    pub fn kin(&self, member: u32) -> Kin {
        let Some(p) = self.person(member) else {
            return Kin::Other;
        };
        let Some(head) = p.house.map(|h| self.houses[h as usize].head) else {
            return Kin::Other;
        };
        let child_of = |c: u32, p: u32| {
            let c = &self.people[c as usize];
            c.mother == Some(p) || c.father == Some(p)
        };
        let couple = [Some(head), self.people[head as usize].partner];
        let mut couple_ids = couple.into_iter().flatten();
        if member == head {
            Kin::Head
        } else if p.partner == Some(head) {
            Kin::Partner
        } else if couple_ids.clone().any(|x| child_of(member, x)) {
            Kin::Child
        } else if couple_ids.any(|x| child_of(x, member)) {
            Kin::Parent
        } else if self.siblings(member, head) {
            Kin::Sibling
        } else if [p.mother, p.father]
            .into_iter()
            .flatten()
            .any(|x| child_of(x, head))
        {
            Kin::Grandchild
        } else {
            Kin::Other
        }
    }

    /// Everybody under the roof of a house with what he is to its head: the head first, then his partner, the children by age,
    /// the parents and the others.
    pub fn table(&self, house: u32) -> Vec<(u32, Kin)> {
        let members = self.houses.get(house as usize).map(|h| &h.members[..]);
        let mut rows: Vec<(u32, Kin)> = (members.into_iter().flatten())
            .map(|m| (*m, self.kin(*m)))
            .collect();
        rows.sort_by_key(|(_, k)| k.rank());
        rows
    }

    /// The word for what a member is to the head of his house. A child of nobody there is a child of the house.
    pub fn word(&self, member: u32) -> &'static str {
        let Some(p) = self.person(member) else {
            return "acquaintance";
        };
        let by_sex = |f, m| if p.sex == Sex::Female { f } else { m };
        match self.kin(member) {
            Kin::Head => "head",
            Kin::Partner => by_sex("wife", "husband"),
            Kin::Child => by_sex("daughter", "son"),
            Kin::Parent => by_sex("mother", "father"),
            Kin::Sibling => by_sex("sister", "brother"),
            Kin::Grandchild => by_sex("granddaughter", "grandson"),
            Kin::Other if p.age < KEEPS_HOUSE_Y => by_sex("daughter", "son"),
            Kin::Other => "cousin",
        }
    }

    /// The food a house has laid by against that of the mean house. Where nobody has any all are alike.
    pub fn stored(&self, house: u32) -> f64 {
        let live = self.houses.iter().filter(|h| !h.members.is_empty());
        let (n, all) = live.fold((0.0, 0.0), |(n, all), h| (n + 1.0, all + h.store));
        match self.houses.get(house as usize) {
            Some(h) if all > 0.0 => h.store * n / all,
            _ => 1.0,
        }
    }

    /// Whether somebody goes to work: who keeps the house always, else who is neither a child nor old, a mother of a small
    /// child only when somebody at home minds it. `all`: where nobody has coin everybody grown works for the food.
    pub fn works(&self, who: u32, all: bool) -> bool {
        let Some(p) = self.person(who) else {
            return false;
        };
        // Who married into another settlement has a house there that nobody here counts.
        if p.away {
            return p.alive && (KEEPS_HOUSE_Y..OLD_Y).contains(&p.age);
        }
        let Some(house) = p.house.and_then(|h| self.houses.get(h as usize)) else {
            return false;
        };
        if house.head == who {
            return true;
        }
        if !(KEEPS_HOUSE_Y..OLD_Y).contains(&p.age) {
            return false;
        }
        let there = || {
            house
                .members
                .iter()
                .map(|m| (*m, &self.people[*m as usize]))
        };
        let nurses = there().any(|(_, c)| c.mother == Some(who) && c.age < MINDED_TO_Y);
        let minded = || {
            there().any(|(m, o)| {
                m != house.head && (o.age >= OLD_Y || (MINDS_Y..KEEPS_HOUSE_Y).contains(&o.age))
            })
        };
        all || !nurses || minded()
    }

    /// Somebody of a sex and an age whose house is his own, his partner's or his parent's: the nearest in age.
    pub fn like(&self, sex: Sex, age: f64, child: bool) -> Option<u32> {
        let fits = |i: u32, p: &Lived| {
            let Some(h) = p.house.filter(|_| p.alive && p.sex == sex) else {
                return false;
            };
            let head = self.houses[h as usize].head;
            let parent = p.mother == Some(head) || p.father == Some(head);
            if child {
                parent
            } else {
                head == i || p.partner == Some(head) || parent
            }
        };
        (0u32..)
            .zip(&self.people)
            .filter(|(i, p)| fits(*i, p))
            .min_by(|(_, a), (_, b)| {
                let off = |p: &Lived| (p.age - age).abs();
                off(a).total_cmp(&off(b))
            })
            .map(|(i, _)| i)
    }

    /// Children of one mother or one father.
    pub fn siblings(&self, a: u32, b: u32) -> bool {
        let same = |x: Option<u32>, y: Option<u32>| x.is_some() && x == y;
        let (x, y) = (&self.people[a as usize], &self.people[b as usize]);
        a != b && (same(x.mother, y.mother) || same(x.father, y.father))
    }

    /// The living children of somebody, the eldest first.
    pub fn children(&self, of: u32) -> impl Iterator<Item = u32> + '_ {
        let mine = move |p: &Lived| p.alive && (p.mother == Some(of) || p.father == Some(of));
        let mut all = self.living.iter().copied();
        std::iter::from_fn(move || all.find(|i| mine(&self.people[*i as usize])))
    }

    fn newcomer(&mut self, sex: Sex, age: f64, r: &mut SeqRng) -> u32 {
        let (from, width) = ready_from(sex);
        let (never, ready) = (r.unit(), r.unit());
        self.people.push(Lived {
            sex,
            age,
            alive: true,
            away: false,
            mother: None,
            father: None,
            partner: None,
            reared: None,
            house: None,
            portioned: false,
            ready: (never >= NEVER_WED).then_some(from + width * ready),
        });
        let new = self.people.len() as u32 - 1;
        self.living.push(new);
        new
    }

    fn join(&mut self, a: u32, b: u32) {
        self.people[a as usize].partner = Some(b);
        self.people[b as usize].partner = Some(a);
    }

    fn found(&mut self, head: u32, from: Option<u32>, land: f64) {
        self.leave(head);
        self.houses.push(House {
            from,
            head,
            members: vec![head],
            land,
            store: 0.0,
        });
        self.people[head as usize].house = Some(self.houses.len() as u32 - 1);
    }

    fn leave(&mut self, who: u32) {
        if let Some(h) = self.people[who as usize].house.take() {
            self.houses[h as usize].members.retain(|m| *m != who);
        }
    }

    fn move_in(&mut self, who: u32, house: Option<u32>) {
        self.leave(who);
        if let Some(h) = house {
            self.houses[h as usize].members.push(who);
            self.people[who as usize].house = Some(h);
        }
    }

    /// Who lives here, in the order of birth.
    fn here(&self) -> Vec<u32> {
        let here = |i: &u32| {
            let p = &self.people[*i as usize];
            p.alive && !p.away
        };
        self.living.iter().copied().filter(here).collect()
    }

    fn year(&mut self, r: &mut SeqRng) {
        self.living.retain(|i| self.people[*i as usize].alive);
        let here = self.here();
        let fed = people::fed_on(here.len() as f64, QUARTER as f64, FREE_LAND, 1.0);
        self.deaths(fed, r);
        self.weddings(r);
        self.births(fed, r);
        self.harvest(r);
        self.elders();
        self.commons();
    }

    /// Everybody grows a year older or dies of it, those who are away too.
    fn deaths(&mut self, fed: f64, r: &mut SeqRng) {
        let table = people::life_table(fed);
        for i in self.living.clone() {
            let p = &mut self.people[i as usize];
            if !p.alive {
                continue;
            }
            let from = table.hazard_to(p.age);
            p.age += 1.0;
            let dies = r.unit() < 1.0 - math::exp(from - table.hazard_to(p.age));
            if dies {
                self.dies(i);
            }
        }
    }

    fn dies(&mut self, who: u32) {
        self.people[who as usize].alive = false;
        let partner = self.people[who as usize].partner.take();
        if let Some(p) = partner {
            self.people[p as usize].partner = None;
        }
        let Some(h) = self.people[who as usize].house else {
            return;
        };
        self.leave(who);
        if self.houses[h as usize].head != who {
            return;
        }
        let members = self.houses[h as usize].members.clone();
        let eldest = |from: f64| {
            members
                .iter()
                .copied()
                .filter(|m| self.people[*m as usize].age >= from)
                .max_by(|a, b| {
                    let age = |i: &u32| self.people[*i as usize].age;
                    age(a).total_cmp(&age(b)).then(b.cmp(a))
                })
        };
        let widow = partner.filter(|p| members.contains(p));
        if let Some(w) = widow {
            self.houses[h as usize].head = w;
            return;
        }
        // The last of the couple is dead: the field and the store go to the children, those who had their part already
        // only when nobody else is left.
        let (land, store) = {
            let h = &mut self.houses[h as usize];
            (
                std::mem::take(&mut h.land),
                h.store * (members.len() + 1) as f64,
            )
        };
        self.houses[h as usize].store = 0.0;
        let next = eldest(KEEPS_HOUSE_Y);
        if let Some(n) = next {
            self.houses[h as usize].head = n;
        } else {
            self.orphans(who, &members);
        }
        let all: Vec<u32> = self
            .children(who)
            .filter(|c| self.people[*c as usize].house.is_some())
            .collect();
        let waiting: Vec<u32> = all
            .iter()
            .copied()
            .filter(|c| !self.people[*c as usize].portioned)
            .collect();
        let mut heirs = if waiting.is_empty() { all } else { waiting };
        if heirs.is_empty() {
            // No child: who keeps the house, else the brothers and sisters.
            heirs = next.map_or_else(
                || {
                    let kin = self.here();
                    kin.into_iter().filter(|x| self.siblings(*x, who)).collect()
                },
                |n| vec![n],
            );
        }
        let part = 1.0 / heirs.len().max(1) as f64;
        for x in heirs {
            if let Some(to) = self.people[x as usize].house {
                let to = &mut self.houses[to as usize];
                to.land += land * part;
                to.store = (to.store + store * part / to.members.len().max(1) as f64).min(STORE_Y);
            }
        }
    }

    /// The children of a house without a grown-up go to the nearest kin, else to the next house.
    fn orphans(&mut self, dead: u32, left: &[u32]) {
        let near = {
            let d = &self.people[dead as usize];
            let up = [d.mother, d.father];
            let grown = |x: &u32| {
                let p = &self.people[*x as usize];
                p.house.is_some() && p.age >= KEEPS_HOUSE_Y && !left.contains(x)
            };
            let here = self.here();
            up.into_iter()
                .flatten()
                .find(|x| self.people[*x as usize].alive && grown(x))
                .or_else(|| self.children(dead).find(grown))
                .or_else(|| {
                    here.iter()
                        .copied()
                        .find(|x| grown(x) && self.siblings(*x, dead))
                })
                .or_else(|| here.iter().copied().find(grown))
        };
        let to = near.and_then(|x| self.people[x as usize].house);
        for c in left {
            self.move_in(*c, to);
        }
    }

    fn near_kin(&self, a: u32, b: u32) -> bool {
        let up = |i: u32| {
            let p = &self.people[i as usize];
            [p.mother, p.father].into_iter().flatten()
        };
        let near = |i: u32| -> BTreeSet<u32> {
            let mut out = BTreeSet::from([i]);
            for u in up(i) {
                out.insert(u);
                out.extend(up(u));
            }
            out
        };
        !near(a).is_disjoint(&near(b))
    }

    /// Whom nobody follows into a wedding but children.
    fn keeps_house(&self, who: u32) -> bool {
        let h = self.people[who as usize].house;
        h.is_some_and(|h| self.houses[h as usize].head == who)
    }

    fn weddings(&mut self, r: &mut SeqRng) {
        let seeks = 1.0 - math::exp(-SEEK_PER_YEAR);
        let free: Vec<u32> = self
            .here()
            .into_iter()
            .filter(|i| {
                let p = &self.people[*i as usize];
                p.partner.is_none() && p.age < SEEK_TO_Y && p.ready.is_some_and(|y| p.age >= y)
            })
            .collect();
        for who in free {
            let p = &self.people[who as usize];
            let (sex, age) = (p.sex, p.age);
            if r.unit() >= seeks || p.partner.is_some() {
                continue;
            }
            let gap = |x: u32| {
                let d = self.people[x as usize].age - age;
                if sex == Sex::Female {
                    d
                } else {
                    -d
                }
            };
            let best = self
                .here()
                .into_iter()
                .filter(|x| {
                    let o = &self.people[*x as usize];
                    o.sex != sex
                        && o.partner.is_none()
                        && o.ready.is_some_and(|y| o.age >= y)
                        && gap(*x).abs() <= WED_GAP_Y
                        && !self.near_kin(who, *x)
                })
                .min_by(|a, b| {
                    let off = |x: &u32| (gap(*x) - 3.0).abs();
                    off(a).total_cmp(&off(b)).then(a.cmp(b))
                });
            match best {
                Some(other) => self.wed(who, other),
                // Another settlement has somebody: he comes, or the one from here goes.
                None if r.unit() < 0.5 => {
                    let years = if sex == Sex::Female { 3.0 } else { -3.0 };
                    let other = if sex == Sex::Female {
                        Sex::Male
                    } else {
                        Sex::Female
                    };
                    let new = self.newcomer(other, (age + years).max(17.0), r);
                    self.wed(who, new);
                }
                None if !self.keeps_house(who) => {
                    self.leave(who);
                    self.people[who as usize].away = true;
                }
                None => {}
            }
        }
    }

    /// Two marry: who keeps a house takes the other in, two who live with their kin found a new house, two who both keep
    /// one live in the larger. Each brings his part of the field of his parents.
    fn wed(&mut self, a: u32, b: u32) {
        self.join(a, b);
        let size = |q: &Quarter, x: u32| {
            let h = q.people[x as usize].house;
            h.map_or(0, |h| q.houses[h as usize].members.len())
        };
        let land = self.portion(a) + self.portion(b);
        let (host, guest) = match (self.keeps_house(a), self.keeps_house(b)) {
            (true, false) => (a, b),
            (false, true) => (b, a),
            (true, true) if size(self, a) >= size(self, b) => (a, b),
            (true, true) => (b, a),
            (false, false) => {
                let (pa, pb) = (&self.people[a as usize], &self.people[b as usize]);
                let host = if pa.house.is_some() && (pb.house.is_none() || pa.age >= pb.age) {
                    a
                } else {
                    b
                };
                let from = self.people[host as usize].house;
                self.found(host, from, 0.0);
                (host, if host == a { b } else { a })
            }
        };
        let to = self.people[host as usize].house;
        if let Some(h) = to {
            self.houses[h as usize].land += land;
        }
        if self.keeps_house(guest) {
            // The whole house comes along.
            if let Some(old) = self.people[guest as usize].house {
                let (land, store) = {
                    let h = &mut self.houses[old as usize];
                    (std::mem::take(&mut h.land), std::mem::take(&mut h.store))
                };
                for m in self.houses[old as usize].members.clone() {
                    self.move_in(m, to);
                }
                if let Some(h) = to {
                    let h = &mut self.houses[h as usize];
                    h.land += land;
                    h.store = h.store.max(store);
                }
            }
        } else {
            self.move_in(guest, to);
        }
    }

    /// What a child takes out of the field of the house when he leaves it to marry: an equal part among those who still
    /// wait for theirs and the old couple.
    fn portion(&mut self, who: u32) -> f64 {
        let p = &self.people[who as usize];
        let Some(h) = p.house.filter(|_| !p.portioned && !self.keeps_house(who)) else {
            return 0.0;
        };
        if self.kin(who) != Kin::Child {
            return 0.0;
        }
        let head = self.houses[h as usize].head;
        let wait = self
            .children(head)
            .filter(|c| {
                let c = &self.people[*c as usize];
                !c.portioned && c.house == Some(h)
            })
            .count();
        self.people[who as usize].portioned = true;
        let part = self.houses[h as usize].land / (wait.max(1) + 1) as f64;
        self.houses[h as usize].land -= part;
        part
    }

    fn births(&mut self, fed: f64, r: &mut SeqRng) {
        let chance = 1.0 - math::exp(-people::births_wed(fed));
        let table = people::life_table(fed);
        for mother in self.here() {
            let m = &self.people[mother as usize];
            let (father, house) = (m.partner, m.house);
            let bears = m.sex == Sex::Female
                && father.is_some()
                && (people::FERTILE_Y.0..people::FERTILE_Y.1).contains(&m.age);
            if !bears || r.unit() >= chance {
                continue;
            }
            let sex = if r.unit() < 0.5 {
                Sex::Female
            } else {
                Sex::Male
            };
            // Born some time in the year, and many do not see its end.
            let age = r.unit();
            let lives = r.unit() < table.survival(age);
            let child = self.newcomer(sex, age, r);
            let c = &mut self.people[child as usize];
            (c.mother, c.father, c.reared) = (Some(mother), father, house);
            c.alive = lives;
            if lives {
                self.move_in(child, house);
            }
        }
    }

    /// The harvest of each house by its hands and its ground, what it lays up, and what it borrows on its field.
    fn harvest(&mut self, r: &mut SeqRng) {
        let live: Vec<usize> = (0..self.houses.len())
            .filter(|h| !self.houses[*h].members.is_empty())
            .collect();
        // (hands, mouths) of a house.
        let table = |q: &Quarter, h: usize| {
            let m = q.houses[h].members.iter();
            m.fold((0.0, 0.0), |(hands, eat), i| {
                if q.people[*i as usize].age >= KEEPS_HOUSE_Y {
                    (hands + 1.0, eat + 1.0)
                } else {
                    (hands, eat + CHILD_EATS)
                }
            })
        };
        let rows: Vec<(usize, f64, f64)> = live
            .iter()
            .map(|h| {
                let (hands, eat) = table(self, *h);
                (*h, hands, eat)
            })
            .collect();
        let all_hands: f64 = rows.iter().map(|x| x.1).sum();
        let all_eat: f64 = rows.iter().map(|x| x.2).sum();
        let all_land: f64 = live.iter().map(|h| self.houses[*h].land).sum();
        if !(all_hands > 0.0 && all_land > 0.0) {
            return;
        }
        let crop = people::even_fed() * all_eat;
        // What each has beyond its food (in food of a grown-up for a year), before anybody gives.
        let mut over = 0.0;
        let mut short: Vec<(usize, f64)> = Vec::new();
        for (h, hands, eat) in &rows {
            let luck = math::exp(LUCK * r.normal() - 0.5 * LUCK * LUCK);
            let house = &mut self.houses[*h];
            let won = (1.0 - GROUND_PART) * hands / all_hands + GROUND_PART * house.land / all_land;
            let left = house.store * KEEPS * eat + crop * luck * won - eat;
            house.store = (left / eat).clamp(0.0, STORE_Y);
            over += (left - STORE_Y * eat).max(0.0);
            if left < 0.0 {
                short.push((*h, -left));
            }
        }
        // What nobody can store is given for work and for thanks; it goes round among all who lack.
        let lack: f64 = short.iter().map(|x| x.1).sum();
        let given = if lack > 0.0 {
            (over / lack).min(1.0)
        } else {
            0.0
        };
        // For the rest there is the field: who has most in store gives, and is paid in ground.
        let eats: Vec<(usize, f64)> = rows.iter().map(|x| (x.0, x.2)).collect();
        for (h, lack) in short {
            let lack = lack * (1.0 - given);
            let has = |x: &(usize, f64)| self.houses[x.0].store * x.1;
            let rich = eats
                .iter()
                .filter(|x| x.0 != h)
                .max_by(|a, b| has(a).total_cmp(&has(b)).then(b.0.cmp(&a.0)));
            let Some((rich, eat)) = rich.copied().filter(|_| lack > 0.0) else {
                return;
            };
            let gives = lack.min(self.houses[rich].store * eat);
            let price = crop * GROUND_PART / all_land * FIELD_PRICE_Y;
            let ground = (gives / price).min(self.houses[h].land);
            self.houses[rich].store = (self.houses[rich].store - gives / eat).max(0.0);
            self.houses[rich].land += ground;
            self.houses[h].land -= ground;
        }
    }

    /// The old who are left alone go to a child of theirs with what they have.
    fn elders(&mut self) {
        for h in 0..self.houses.len() {
            let &[old] = self.houses[h].members.as_slice() else {
                continue;
            };
            if self.people[old as usize].age < OLD_Y {
                continue;
            }
            let child = self
                .children(old)
                .find(|c| self.people[*c as usize].house.is_some());
            let Some(to) = child.and_then(|c| self.people[c as usize].house) else {
                continue;
            };
            let land = std::mem::take(&mut self.houses[h].land);
            self.houses[to as usize].land += land;
            self.move_in(old, Some(to));
        }
    }

    /// The field of a house that died out is free, and those who have least of their own take it to work it.
    fn commons(&mut self) {
        let free: f64 = self
            .houses
            .iter_mut()
            .filter(|h| h.members.is_empty())
            .map(|h| std::mem::take(&mut h.land))
            .sum();
        if !(free > 0.0) {
            return;
        }
        let live = self.houses.iter().filter(|h| !h.members.is_empty());
        let mut land: Vec<f64> = live.map(|h| h.land).collect();
        land.sort_by(f64::total_cmp);
        let Some(low) = land.get(land.len() / 4).copied() else {
            return;
        };
        let poor = |h: &House| !h.members.is_empty() && h.land <= low;
        let n = self.houses.iter().filter(|h| poor(h)).count().max(1);
        for h in self.houses.iter_mut().filter(|h| poor(h)) {
            h.land += free / n as f64;
        }
    }
}

/// From which age on somebody looks for a partner: the first year and the span of the draw.
pub fn ready_from(sex: Sex) -> (f64, f64) {
    match sex {
        Sex::Female => READY_F_Y,
        Sex::Male => READY_M_Y,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quarter(n: u64) -> Quarter {
        Quarter::live(crate::stream(n, crate::DOM_HOME).sub("test"))
    }

    #[test]
    fn a_quarter_holds_its_number_and_its_families_fit() {
        for n in 0..4 {
            let q = quarter(n);
            assert_eq!(q, quarter(n));
            let here = q.here();
            assert!((150..450).contains(&here.len()), "{}", here.len());
            let row = q.row();
            let housed: usize = row
                .iter()
                .map(|h| q.houses[*h as usize].members.len())
                .sum();
            assert_eq!(housed, here.len());
            let stored: f64 = row.iter().map(|h| q.stored(*h)).sum();
            assert!((stored / row.len() as f64 - 1.0).abs() < 1e-9);
            for h in &row {
                let house = &q.houses[*h as usize];
                let table = q.table(*h);
                assert_eq!((table[0].0, q.word(house.head)), (house.head, "head"));
                assert_eq!(table.len(), house.members.len());
                assert!(house.members.contains(&house.head));
                assert!(q.people[house.head as usize].age >= KEEPS_HOUSE_Y);
                assert!(house.land >= 0.0 && (0.0..=STORE_Y).contains(&house.store));
            }
            for i in here {
                let p = &q.people[i as usize];
                if let Some(m) = p.mother {
                    let gap = q.people[m as usize].age - p.age;
                    assert!(
                        !q.people[m as usize].alive || (15.0..=46.0).contains(&gap),
                        "{gap}"
                    );
                }
                assert!(p
                    .partner
                    .is_none_or(|x| q.people[x as usize].partner == Some(i)));
            }
        }
    }

    #[test]
    fn who_married_into_another_settlement_works_there_by_his_age() {
        let mut met = [0; 2];
        for n in 0..8 {
            let q = quarter(n);
            for (i, p) in (0u32..).zip(&q.people).filter(|(_, p)| p.away) {
                let grown = p.alive && (KEEPS_HOUSE_Y..OLD_Y).contains(&p.age);
                for all in [false, true] {
                    assert_eq!(q.works(i, all), grown, "{p:?}");
                }
                met[usize::from(grown)] += 1;
            }
        }
        assert!(met[0] > 0 && met[1] > 0, "{met:?}");
    }

    #[test]
    fn rich_and_poor_come_of_it() {
        let q = quarter(9);
        let mut land: Vec<f64> = q.row().iter().map(|h| q.houses[*h as usize].land).collect();
        land.sort_by(f64::total_cmp);
        let n = land.len();
        let mean = land.iter().sum::<f64>() / n as f64;
        assert!((mean - 1.0).abs() < 1e-9);
        assert!(land[n / 10] < 0.5 && land[n - 1 - n / 10] > 1.5, "{land:?}");
    }
}
