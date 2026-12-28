//! Query facade of the polity simulator (s04 B.5, "PolityWorld"): exact sub-year time, settlement and
//! state cards, events by place, ledgers, monthly and daily rows, summary and level-of-detail views,
//! figures with pinning, validation, fingerprint and save/load.
//!
//! "The future is never revealed": pre-drawn death dates and term ends are hidden until they have passed,
//! and events of the running year come from stepping a clone (a peek), cut at "now".

use crate::card::{self, CardInput, SettlementCard};
use crate::culture::Authority;
use crate::geo::{PolityGeo, Reason};
use crate::polity::{
    make_name, Gov, Journal, LedgerRow, PEvent, PKind, PolitySim, PolityState, Role, Scope,
    SimConfig, TreatyKind, Year, TRAITS,
};
use crate::rngx;
use crate::tech::{tier_of, SizeTier};
use crate::{DOM_PLACE, DOM_POLITY};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use we_contracts::polity::{PeopleFactor, PolityYearInput, ProvinceSpot, RulerCard};
use we_contracts::scales::Sex;
use we_core::canon::Hash128;
use we_core::id::{CellId, SiteId};
use we_core::math;

/// Time ticks per year: exact fixed-point time, so ten steps of 0.1 are exactly one year (B.5 uses a
/// Fraction; one micro-year is finer than any query needs).
pub const TICKS: i64 = 1_000_000;

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum PolityError {
    #[error("time only runs forward and must be finite")]
    BadAdvance,
    #[error("unknown state {0}")]
    UnknownState(u32),
    #[error("unknown settlement {0}")]
    UnknownSettlement(u32),
    #[error("unknown province {0}")]
    UnknownProvince(u32),
    #[error("save belongs to another geography or model")]
    Mismatch,
    #[error("bad save: {0}")]
    Decode(String),
}

/// A place for 'events_for' and 'observe' (the contract type of the polity port).
pub use we_contracts::polity::PolityPlace as PlaceRef;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SettlementView {
    pub id: u32,
    pub name: String,
    pub cell: u32,
    pub lat: f64,
    /// Size tier key, or "capital".
    pub tier: &'static str,
    pub population: u64,
    pub urban: u64,
    pub rural: u64,
    pub state: Option<u32>,
    pub province: u32,
    pub reasons: Vec<Reason>,
    pub card: SettlementCard,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct StateCard {
    pub id: u32,
    pub name: String,
    pub alive: bool,
    pub gov: Gov,
    pub laws: crate::polity::Laws,
    pub tax: f64,
    pub treasury: f64,
    pub army: f64,
    pub stability: f64,
    pub legitimacy: f64,
    pub food: f64,
    pub language: u32,
    pub faith: u32,
    pub faith_kind: &'static str,
    pub factions: Vec<crate::polity::Faction>,
    pub house: u32,
    /// \[NEW\] s04b F.5: the generated name of the state's currency (the home's CurrencyKey is currency.<state>).
    pub currency_name: String,
    pub house_name: String,
    pub capital: u32,
    pub capital_name: String,
    pub founded: Year,
    pub died: Option<Year>,
    pub cause: Option<crate::polity::DeathCause>,
    pub parent: Option<u32>,
    pub overlord: Option<u32>,
    pub population: u64,
    pub urban: u64,
    /// \[NEW\] (requests we-sim law) the state's guards: the sum of its settlements' card guards (s04 B.5
    /// guard = floor(urban x (0.004 + 0.004 x stability))).
    pub guard: u64,
    pub provinces: Vec<u32>,
    pub cells: usize,
    pub area_km2: f64,
    pub vassals: Vec<u32>,
    pub wars: Vec<u32>,
    pub allies: Vec<u32>,
    pub treaties: Vec<(TreatyKind, u32, Option<Year>)>,
    pub neighbours: Vec<u32>,
    /// \[NEW\] who rules it (the last ruler of a dead state).
    pub ruler: RulerCard,
}

/// The levy way of a conscription law (the contract scale of the polity port).
impl From<crate::culture::Conscription> for we_contracts::world_acts::LevyWay {
    fn from(c: crate::culture::Conscription) -> Self {
        use crate::culture::Conscription as C;
        use we_contracts::world_acts::LevyWay as L;
        match c {
            C::Levy => L::Levy,
            C::Feudal => L::Feudal,
            C::Standing => L::Standing,
        }
    }
}

/// The port's view of a state card (s04 B.5): the numbers and links other systems read.
impl From<&StateCard> for we_contracts::polity::PolityCard {
    fn from(c: &StateCard) -> Self {
        we_contracts::polity::PolityCard {
            id: c.id,
            name: c.name.clone(),
            alive: c.alive,
            population: c.population,
            urban: c.urban,
            army: c.army,
            guard: c.guard,
            tax: c.tax,
            treasury: c.treasury,
            stability: c.stability,
            legitimacy: c.legitimacy,
            food: c.food,
            conscription: c.laws.conscription.into(),
            law: c.laws.code,
            land: c.laws.land,
            capital: c.capital,
            founded: c.founded,
            died: c.died,
            overlord: c.overlord,
            provinces: c.provinces.clone(),
            vassals: c.vassals.clone(),
            wars: c.wars.clone(),
            allies: c.allies.clone(),
            neighbours: c.neighbours.clone(),
            ruler: c.ruler,
            language: c.language,
            faith: c.faith,
            faith_kind: c.faith_kind.to_string(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct MonthRow {
    /// From 0; the planet's months laid over the polity year.
    pub month: u32,
    pub people: f64,
    pub tax: i64,
    pub food: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DayRow {
    pub year: Year,
    /// Local day of the polity year, from 0.
    pub day: u32,
    pub population: u64,
    /// The price of the card with the season and the noise of a market day: a forecast of the society alone. It does
    /// not know the open hazards of the site; what is paid is we-sim `prices::site_prices`.
    pub grain_price: f64,
    pub food: f64,
    pub market: bool,
    pub crimes: u32,
    /// After "today": the last known population, a forecast.
    pub forecast: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FigureCard {
    pub id: u64,
    pub state: u32,
    pub role: Role,
    /// Rank among the living heirs (0 = first).
    pub rank: Option<u32>,
    pub name: String,
    pub family: String,
    pub house: Option<u32>,
    pub sex: Sex,
    pub birth: Year,
    /// Hidden until it has passed.
    pub death: Option<Year>,
    pub since: Year,
    /// Hidden until it has passed.
    pub until: Option<Year>,
    pub traits: Vec<String>,
    pub skill: f64,
    pub loyalty: f64,
    pub pinned: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SummaryLine {
    pub id: u32,
    pub name: String,
    pub gov: Gov,
    pub population: u64,
    pub provinces: usize,
    pub at_war: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Summary {
    pub year: Year,
    pub population: u64,
    pub unowned_population: u64,
    pub alive: usize,
    pub wars: usize,
    pub states: Vec<SummaryLine>,
}

/// Level of detail by political distance (s04 8.5 \[NEW\] observe).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Detail {
    Daily,
    Monthly,
    Yearly,
    Summary,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct View {
    pub home: SettlementView,
    pub days: Vec<DayRow>,
    pub own: Option<(StateCard, Option<Vec<MonthRow>>)>,
    pub neighbours: Vec<(u32, Option<LedgerRow>)>,
    pub far: Vec<SummaryLine>,
}

#[derive(Serialize, Deserialize)]
struct Save {
    version: u32,
    geo: String,
    cfg: SimConfig,
    st: PolityState,
    log: Journal,
    now: i64,
    pinned: BTreeMap<u64, FigureCard>,
}

/// The facade.
#[derive(Clone, Debug)]
pub struct PolityWorld {
    pub sim: PolitySim,
    now: i64,
    pinned: BTreeMap<u64, FigureCard>,
}

/// Hash of a geography (save identity).
pub fn geo_hash(g: &PolityGeo) -> Hash128 {
    let b = we_core::canon::to_canon_bytes(g)
        .unwrap_or_else(|_| serde_json::to_vec(g).unwrap_or_default());
    we_core::canon::hash128(&b)
}

impl PolityWorld {
    /// Wrap a simulator; 'now' starts at the simulator's year.
    pub fn new(sim: PolitySim) -> PolityWorld {
        let now = sim.st.year * TICKS;
        PolityWorld {
            sim,
            now,
            pinned: BTreeMap::new(),
        }
    }

    /// Current time in years.
    pub fn now(&self) -> f64 {
        self.now as f64 / TICKS as f64
    }

    pub fn year(&self) -> Year {
        self.now.div_euclid(TICKS)
    }

    /// Local day of the polity year of "now".
    pub fn today(&self) -> u32 {
        let day = (self.now.rem_euclid(TICKS) as f64 * self.sim.cfg.days_per_year / TICKS as f64)
            .floor() as u32;
        day.min(self.sim.cfg.local_days() - 1)
    }

    /// advance(years >= 0), only forward.
    pub fn advance(&mut self, years: f64) -> Result<(), PolityError> {
        if !years.is_finite() || years < 0.0 {
            return Err(PolityError::BadAdvance);
        }
        self.now += math::round_half_even(years * TICKS as f64) as i64;
        let y = self.year();
        self.sim.run_to(y);
        Ok(())
    }

    fn geo(&self) -> &PolityGeo {
        &self.sim.geo
    }

    fn seed(&self) -> u64 {
        self.sim.cfg.seed
    }

    pub fn state_name(&self, id: u32) -> String {
        let lang = self.sim.state(id).map_or(0, |s| s.language);
        make_name(self.seed(), lang, "state", u64::from(id))
    }

    pub fn settlement_name(&self, i: u32) -> String {
        let lang = self.geo().provs[self.geo().sites[i as usize].prov as usize].lang;
        make_name(self.seed(), lang, "settlement", u64::from(i))
    }

    pub fn province_name(&self, p: u32) -> String {
        make_name(
            self.seed(),
            self.geo().provs[p as usize].lang,
            "province",
            u64::from(p),
        )
    }

    pub fn state_of(&self, cell: u32) -> Option<u32> {
        self.province_of(cell).and_then(|p| self.sim.owner(p))
    }

    pub fn province_of(&self, cell: u32) -> Option<u32> {
        self.geo()
            .pcell
            .get(cell as usize)
            .copied()
            .filter(|p| *p >= 0)
            .map(|p| p as u32)
    }

    pub fn states(&self, alive_only: bool) -> Vec<u32> {
        self.sim
            .st
            .states
            .iter()
            .filter(|s| !alive_only || s.alive)
            .map(|s| s.id)
            .collect()
    }

    /// Roads of a settlement (all roads for None): indices into geo.roads.
    pub fn roads(&self, s: Option<u32>) -> Vec<usize> {
        self.geo()
            .roads
            .iter()
            .enumerate()
            .filter(|(_, r)| s.is_none_or(|x| r.a == x || r.b == x))
            .map(|(i, _)| i)
            .collect()
    }

    fn border_province(&self, p: u32) -> bool {
        let o = self.sim.owner(p);
        self.geo().padj[p as usize]
            .iter()
            .any(|(q, _)| self.sim.owner(*q) != o)
    }

    /// \[NEW\] The number of the settlement at a site of the map (its cell and its place in the cell); None
    /// for a site this geography does not have.
    pub fn settlement_at(&self, site: SiteId) -> Option<u32> {
        self.geo()
            .sites
            .iter()
            .position(|s| (s.cell, s.slot) == (site.cell.0, site.nth))
            .map(|i| i as u32)
    }

    /// \[NEW\] The kind of a faith ("sky_cult", ...).
    pub fn faith_kind(&self, faith: u32) -> &'static str {
        crate::geo::FAITH_KINDS
            [usize::from(self.geo().faiths.get(faith as usize).copied().unwrap_or(0)).min(6)]
    }

    /// \[NEW\] The input of the year that the next step simulates; replaces one fed before. 'peek' and 'events_for' of the
    /// running year show it only once it was fed; `MapPolity` feeds right before it steps and asks neither.
    pub fn feed(&mut self, input: PolityYearInput) {
        self.sim.st.input = input;
    }

    /// \[NEW\] All provinces with a settlement, ascending: the number and the cell of the main settlement.
    pub fn province_spots(&self) -> Vec<ProvinceSpot> {
        let g = self.geo();
        (0u32..)
            .zip(&g.provs)
            .filter(|(_, p)| !p.sites.is_empty())
            .map(|(id, p)| ProvinceSpot {
                id,
                cell: CellId(g.sites[p.main as usize].cell),
            })
            .collect()
    }

    /// \[NEW\] How far the people of settlement 'i' are from the undisturbed history of the map.
    pub fn people_factor(&self, i: u32) -> Result<PeopleFactor, PolityError> {
        let p = self
            .geo()
            .sites
            .get(i as usize)
            .ok_or(PolityError::UnknownSettlement(i))?
            .prov as usize;
        Ok(PeopleFactor {
            moved: self.sim.st.moved[p],
            lost: self.sim.st.lost[p],
        })
    }

    /// settlement(id) card (B.5).
    pub fn settlement(&self, i: u32) -> Result<SettlementView, PolityError> {
        let g = self.geo();
        let site = g
            .sites
            .get(i as usize)
            .ok_or(PolityError::UnknownSettlement(i))?;
        let owner = self.sim.settlement_owner(i as usize);
        let st = owner.and_then(|o| self.sim.state(o));
        let capital = st.is_some_and(|s| s.capital == i);
        let (urban, rural) = self.sim.urban_rural(i as usize);
        let r = self.sim.cfg.res[i as usize];
        let m = self
            .sim
            .cfg
            .res_more
            .get(i as usize)
            .copied()
            .unwrap_or([0.0; 3]);
        let card = card::card(&CardInput {
            seed: self.seed(),
            id: i,
            urban,
            capital,
            stateless: st.is_none(),
            border_province: self.border_province(site.prov),
            tier: self.sim.cfg.tier,
            fire: self.sim.cfg.fire,
            reasons: &site.reasons,
            roads: site.roads,
            food: st.map_or(card::STATELESS_FOOD, |s| s.food),
            stability: st.map_or(card::STATELESS_STABILITY, |s| s.stability),
            grain_index: self.sim.grain_index(site.prov),
            goods_index: self.sim.goods_index(site.prov),
            res_salt: r[0],
            res_iron: r[1],
            res_coal: r[2],
            res_copper: r[3],
            res_tin: m[0],
            res_fertile: m[1],
            res_fresh: m[2],
        });
        let tier = if capital {
            "capital"
        } else {
            tier_of(urban).key()
        };
        Ok(SettlementView {
            id: i,
            name: self.settlement_name(i),
            cell: site.cell,
            lat: self.sim.cfg.lat[i as usize],
            tier,
            population: urban + rural,
            urban,
            rural,
            state: owner,
            province: site.prov,
            reasons: site.reasons.clone(),
            card,
        })
    }

    /// state(id) card (B.5); dead states are readable.
    pub fn state_card(&self, id: u32) -> Result<StateCard, PolityError> {
        let s = self.sim.state(id).ok_or(PolityError::UnknownState(id))?;
        let g = self.geo();
        let sites: Vec<usize> = s
            .provinces
            .iter()
            .flat_map(|p| g.provs[*p as usize].sites.iter().map(|x| *x as usize))
            .collect();
        let population = sites.iter().map(|i| self.sim.pop(*i)).sum();
        let urban = sites.iter().map(|i| self.sim.urban_rural(*i).0).sum();
        let guard = sites
            .iter()
            .map(|i| card::guard_of(self.sim.urban_rural(*i).0, s.stability))
            .sum();
        let wars = self
            .sim
            .st
            .wars
            .iter()
            .filter_map(|w| {
                if w.a == id {
                    Some(w.b)
                } else if w.b == id {
                    Some(w.a)
                } else {
                    None
                }
            })
            .collect();
        let treaties: Vec<(TreatyKind, u32, Option<Year>)> = self
            .sim
            .st
            .treaties
            .iter()
            .filter_map(|t| {
                if t.a == id {
                    Some((t.kind, t.b, t.until))
                } else if t.b == id {
                    Some((t.kind, t.a, t.until))
                } else {
                    None
                }
            })
            .collect();
        let allies = treaties
            .iter()
            .filter(|t| t.0 == TreatyKind::Alliance)
            .map(|t| t.1)
            .collect();
        Ok(StateCard {
            id,
            name: self.state_name(id),
            alive: s.alive,
            gov: s.gov,
            laws: s.laws.clone(),
            tax: s.tax,
            treasury: s.treasury,
            army: s.army,
            stability: s.stability,
            legitimacy: s.legitimacy,
            food: s.food,
            language: s.language,
            faith: s.faith,
            faith_kind: self.faith_kind(s.faith),
            factions: s.factions.clone(),
            house: s.house,
            house_name: make_name(self.seed(), s.language, "family", u64::from(s.house)),
            currency_name: make_name(self.seed(), s.language, "currency", u64::from(id)),
            capital: s.capital,
            capital_name: self.settlement_name(s.capital),
            founded: s.founded,
            died: s.died,
            cause: s.cause,
            parent: s.parent,
            overlord: s.overlord,
            population,
            urban,
            guard,
            provinces: s.provinces.clone(),
            cells: s
                .provinces
                .iter()
                .map(|p| g.provs[*p as usize].cells.len())
                .sum(),
            area_km2: s
                .provinces
                .iter()
                .map(|p| g.provs[*p as usize].area_km2)
                .sum(),
            vassals: self.sim.vassals(id),
            wars,
            allies,
            treaties,
            neighbours: if s.alive {
                self.sim.neighbours(id)
            } else {
                vec![]
            },
            ruler: RulerCard {
                figure: s.ruler.fig,
                since: s.ruler.since,
                sex: self.sim.st.figures[s.ruler.fig as usize].sex,
                house: s.house,
            },
        })
    }

    /// Owner of a province in a year, from the ownership journal.
    pub fn owner_at(&self, p: u32, year: Year) -> Option<u32> {
        let log = &self.sim.log.own_log[p as usize];
        log.iter().rev().find(|(y, _)| *y <= year).and_then(|x| x.1)
    }

    fn touches(&self, e: &PEvent, place: PlaceRef) -> bool {
        match place {
            PlaceRef::World => true,
            PlaceRef::State(s) => e.state == Some(s) || e.other == Some(s),
            PlaceRef::Province(p) | PlaceRef::Settlement(p) => {
                let (prov, set) = match place {
                    PlaceRef::Settlement(i) => (self.geo().sites[i as usize].prov, Some(i)),
                    _ => (p, None),
                };
                if e.scope == Scope::World {
                    return true;
                }
                if set.is_some() && e.settlement == set {
                    return true;
                }
                if e.prov == Some(prov)
                    && (set.is_none() || e.scope != Scope::Place || e.settlement.is_none())
                {
                    return true;
                }
                e.scope == Scope::State
                    && e.prov.is_none()
                    && e.state.is_some()
                    && self.owner_at(prov, e.year) == e.state
            }
        }
    }

    /// The running year stepped on a clone (the world itself is not advanced).
    pub fn peek(&self) -> PolitySim {
        let mut c = self.sim.clone();
        c.step();
        c
    }

    /// The place exists. A state first named by an event of the running year is in the simulator only from
    /// the next year on: it is known as soon as that event has passed, and not before.
    fn check_place(&self, place: PlaceRef) -> Result<(), PolityError> {
        match place {
            PlaceRef::World => Ok(()),
            PlaceRef::Settlement(i) => self
                .geo()
                .sites
                .get(i as usize)
                .map(|_| ())
                .ok_or(PolityError::UnknownSettlement(i)),
            PlaceRef::Province(p) => self
                .geo()
                .provs
                .get(p as usize)
                .map(|_| ())
                .ok_or(PolityError::UnknownProvince(p)),
            PlaceRef::State(s) => {
                let now = self.now();
                let known = self.sim.state(s).is_some()
                    || (self.now.rem_euclid(TICKS) > 0
                        && self.peek().log.events[self.sim.log.events.len()..]
                            .iter()
                            .any(|e| e.t() < now && self.touches(e, place)));
                known.then_some(()).ok_or(PolityError::UnknownState(s))
            }
        }
    }

    /// events_for(place, t0, t1): half-open \[t0, t1), never beyond now, sorted by (t, kind, state, place).
    /// An unknown place is an error whatever the window; an empty list means that nothing happened there.
    pub fn events_for(
        &self,
        place: PlaceRef,
        t0: f64,
        t1: f64,
    ) -> Result<Vec<PEvent>, PolityError> {
        self.check_place(place)?;
        let now = self.now();
        let t1 = t1.min(now);
        if !(t0 < t1) {
            return Ok(vec![]);
        }
        let mut out: Vec<PEvent> = self
            .sim
            .log
            .events
            .iter()
            .filter(|e| e.t() >= t0 && e.t() < t1 && self.touches(e, place))
            .cloned()
            .collect();
        if t1 > self.year() as f64 && self.now.rem_euclid(TICKS) > 0 {
            let p = self.peek();
            let n = self.sim.log.events.len();
            out.extend(
                p.log.events[n..]
                    .iter()
                    .filter(|e| e.t() >= t0 && e.t() < t1 && e.t() < now && self.touches(e, place))
                    .cloned(),
            );
        }
        out.sort_by(|a, b| {
            a.t()
                .total_cmp(&b.t())
                .then(a.kind.cmp(&b.kind))
                .then(a.state.cmp(&b.state))
                .then(a.settlement.cmp(&b.settlement))
                .then(a.prov.cmp(&b.prov))
                .then(a.id.cmp(&b.id))
        });
        Ok(out)
    }

    /// ledger(state, year): the yearly row of a finished year.
    pub fn ledger(&self, id: u32, year: Year) -> Option<LedgerRow> {
        let (first, rows) = self.sim.log.ledger.get(&id)?;
        if year < *first || year >= self.year() {
            return None;
        }
        rows.get((year - first) as usize).copied()
    }

    /// monthly(state, year): one row per month of the planet in the polity year; taxes peak after harvest,
    /// population interpolates linearly, food + 0.5 cos(2 pi (m - harvest) / months of a planet year). A
    /// planet without seasons has neither the peak nor the wave.
    pub fn monthly(&self, id: u32, year: Year) -> Option<Vec<MonthRow>> {
        let row = self.ledger(id, year)?;
        let s = self.sim.state(id)?;
        let north = self.sim.cfg.lat[s.capital as usize] >= 0.0;
        let cfg = &self.sim.cfg;
        let (peak, cycle) = (cfg.harvest_month(year, north), cfg.season_months());
        let tax = card::monthly_tax(
            math::round_half_even(row.tax) as i64,
            cfg.months,
            peak,
            cycle,
        );
        let rows = (0..cfg.months).zip(tax).map(|(month, tax)| {
            let mf = f64::from(month);
            let wave = peak.map_or(0.0, |p| {
                0.5 * math::cos(2.0 * std::f64::consts::PI * (mf - p) / cycle)
            });
            MonthRow {
                month,
                people: row.p0 + (row.p1 - row.p0) * mf / f64::from(cfg.months),
                tax,
                food: (row.food + wave).max(0.0),
            }
        });
        Some(rows.collect())
    }

    /// daily(settlement, start_day, days) of the running year, in local days of the planet: population
    /// interpolated between this year and the next (clone step); days after today are forecast and hold
    /// today's population.
    pub fn daily(&self, i: u32, start_day: u32, days: u32) -> Result<Vec<DayRow>, PolityError> {
        let v = self.settlement(i)?;
        let year = self.year();
        let next = self.peek().pop(i as usize) as f64;
        let p0 = v.population as f64;
        let today = self.today();
        let north = v.lat >= 0.0;
        let food = v
            .state
            .and_then(|s| self.sim.state(s))
            .map_or(card::STATELESS_FOOD, |s| s.food);
        let kd = rngx::key(self.seed(), DOM_PLACE, ("grain", i, year));
        let cfg = &self.sim.cfg;
        let (per_year, last) = (cfg.days_per_year, cfg.local_days());
        let share = |d: u32| (f64::from(d) / per_year).min(1.0);
        let pop_on = |d: u32| math::round_half_even(p0 + (next - p0) * share(d)).max(0.0) as u64;
        Ok(
            (start_day.min(last)..start_day.saturating_add(days).min(last))
                .map(|d| {
                    let forecast = d > today;
                    let population = pop_on(if forecast { today } else { d });
                    let (pf, df) = card::season(cfg.season_phase(year, share(d)), north);
                    let urban = if v.population > 0 {
                        (v.urban as f64 * population as f64 / v.population as f64) as u64
                    } else {
                        0
                    };
                    DayRow {
                        year,
                        day: d,
                        population,
                        grain_price: v.card.prices.grain
                            * pf
                            * (0.97 + 0.06 * rngx::unit(kd, u64::from(d), 0)),
                        food: (food + df).max(0.0),
                        market: v.card.market != card::Market::None
                            && card::market_day(self.seed(), i, d),
                        crimes: card::crimes_on(
                            self.seed(),
                            i,
                            year,
                            d,
                            v.card.crime_per_1000_y,
                            urban,
                            per_year,
                        ),
                        forecast,
                    }
                })
                .collect(),
        )
    }

    pub fn summary(&self) -> Summary {
        let n = self.geo().sites.len();
        let unowned = (0..n)
            .filter(|i| self.sim.settlement_owner(*i).is_none())
            .map(|i| self.sim.pop(i))
            .sum();
        let states = self
            .sim
            .alive()
            .into_iter()
            .map(|id| self.line(id))
            .collect();
        Summary {
            year: self.year(),
            population: self.sim.world_population(),
            unowned_population: unowned,
            alive: self.sim.alive().len(),
            wars: self.sim.st.wars.len(),
            states,
        }
    }

    fn line(&self, id: u32) -> SummaryLine {
        let s = &self.sim.st.states[id as usize];
        let population = s
            .provinces
            .iter()
            .flat_map(|p| self.geo().provs[*p as usize].sites.iter())
            .map(|i| self.sim.pop(*i as usize))
            .sum();
        SummaryLine {
            id,
            name: self.state_name(id),
            gov: s.gov,
            population,
            provinces: s.provinces.len(),
            at_war: self.sim.wars_of(id) > 0,
        }
    }

    /// observe(home, place) \[NEW\] s04 8.5: Daily at home, Monthly for the own state, Yearly for its
    /// neighbours, Summary beyond.
    pub fn observe(&self, home: u32, place: PlaceRef) -> Detail {
        let g = self.geo();
        let Some(site) = g.sites.get(home as usize) else {
            return Detail::Summary;
        };
        let own = self.sim.settlement_owner(home as usize);
        let state_of = |p: PlaceRef| -> (Option<u32>, Option<u32>) {
            match p {
                PlaceRef::World => (None, None),
                PlaceRef::State(s) => (Some(s), None),
                PlaceRef::Province(q) => (self.sim.owner(q), Some(q)),
                PlaceRef::Settlement(i) => (
                    g.sites
                        .get(i as usize)
                        .and_then(|_| self.sim.settlement_owner(i as usize)),
                    g.sites.get(i as usize).map(|x| x.prov),
                ),
            }
        };
        if place == PlaceRef::Settlement(home) {
            return Detail::Daily;
        }
        let (st, prov) = state_of(place);
        if prov == Some(site.prov) {
            return Detail::Monthly;
        }
        match (own, st) {
            (Some(o), Some(s)) if o == s => Detail::Monthly,
            (Some(o), Some(s)) if self.sim.neighbours(o).contains(&s) => Detail::Yearly,
            (None, _)
                if prov
                    .is_some_and(|q| g.padj[site.prov as usize].iter().any(|(x, _)| *x == q)) =>
            {
                Detail::Yearly
            }
            _ => Detail::Summary,
        }
    }

    /// view(home): nested levels of detail.
    pub fn view(&self, home: u32) -> Result<View, PolityError> {
        let hv = self.settlement(home)?;
        let days = self.daily(home, self.today(), 7)?;
        let last = self.year() - 1;
        let own = match hv.state {
            Some(s) => Some((self.state_card(s)?, self.monthly(s, last))),
            None => None,
        };
        let nb: Vec<u32> = hv.state.map(|s| self.sim.neighbours(s)).unwrap_or_default();
        let neighbours = nb.iter().map(|s| (*s, self.ledger(*s, last))).collect();
        let skip: BTreeSet<u32> = nb.iter().copied().chain(hv.state).collect();
        let far = self
            .sim
            .alive()
            .into_iter()
            .filter(|s| !skip.contains(s))
            .map(|s| self.line(s))
            .collect();
        Ok(View {
            home: hv,
            days,
            own,
            neighbours,
            far,
        })
    }

    // ------------------------------------------------------------ figures

    fn tenure(&self) -> i64 {
        ((0.22 * self.sim.cfg.lifespan_y).floor() as i64).max(6)
    }

    fn card_of(
        &self,
        id: u64,
        state: u32,
        role: Role,
        rank: Option<u32>,
        house: Option<u32>,
        sex: Sex,
        birth: Year,
        death: Year,
        since: Year,
        until: Option<Year>,
    ) -> FigureCard {
        if let Some(p) = self.pinned.get(&id) {
            return p.clone();
        }
        let year = self.year();
        let k = rngx::key(self.seed(), DOM_POLITY, ("card", id));
        let a = rngx::pick(k, 0, 0, 12) as usize;
        let b = (a + 1 + rngx::pick(k, 0, 1, 11) as usize) % 12;
        let lang = self.sim.state(state).map_or(0, |s| s.language);
        let family = match house {
            Some(h) => make_name(self.seed(), lang, "family", u64::from(h)),
            None => make_name(self.seed(), lang, "family", id ^ 0xFA),
        };
        FigureCard {
            id,
            state,
            role,
            rank,
            name: make_name(self.seed(), lang, "person", id),
            family,
            house,
            sex,
            birth,
            death: (death <= year).then_some(death),
            since,
            until: until.filter(|u| *u <= year),
            traits: vec![TRAITS[a].to_string(), TRAITS[b].to_string()],
            skill: 0.25 + 0.7 * rngx::unit(k, 0, 3),
            loyalty: 0.2 + 0.75 * rngx::unit(k, 0, 4),
            pinned: false,
        }
    }

    /// figures(state): ruler, living heirs (rank), one holder per office with tenure
    /// max(6, floor(0.22 lifespan)) and a per-(state, role) phase.
    pub fn figures(&self, id: u32) -> Result<Vec<FigureCard>, PolityError> {
        let s = self.sim.state(id).ok_or(PolityError::UnknownState(id))?;
        let year = self.year();
        let mut out = Vec::new();
        let r = &self.sim.st.figures[s.ruler.fig as usize];
        out.push(self.card_of(
            u64::from(r.id),
            id,
            Role::Ruler,
            None,
            Some(r.house),
            r.sex,
            r.birth,
            r.death,
            s.ruler.since,
            None,
        ));
        if !s.alive {
            return Ok(out);
        }
        let mut rank = 0;
        for h in &s.ruler.heirs {
            let f = &self.sim.st.figures[*h as usize];
            if f.birth <= year && year < f.death {
                out.push(self.card_of(
                    u64::from(f.id),
                    id,
                    Role::Heir,
                    Some(rank),
                    Some(f.house),
                    f.sex,
                    f.birth,
                    f.death,
                    f.birth,
                    None,
                ));
                rank += 1;
            }
        }
        let tenure = self.tenure();
        let (life, mat) = (self.sim.cfg.lifespan_y, self.sim.cfg.maturity_y);
        for (ri, role) in Role::OFFICES.iter().enumerate() {
            let phase = (rngx::u(self.seed(), DOM_POLITY, ("tenure", id, ri as u32))
                * tenure as f64) as i64;
            let n = (year + phase).div_euclid(tenure);
            let since = n * tenure - phase;
            let until = since + tenure;
            let k = rngx::key(self.seed(), DOM_POLITY, ("office", id, ri as u32, n));
            let fid = (1u64 << 63) | (rngx::mix(k, 0, 0) >> 1);
            let birth = since - (mat + rngx::unit(k, 0, 1) * 0.4 * life) as i64;
            let death = (until + 1).max(birth + (life * (0.55 + 0.6 * rngx::unit(k, 0, 2))) as i64);
            let sex = if rngx::unit(k, 0, 3) < 0.5 {
                Sex::Male
            } else {
                Sex::Female
            };
            out.push(self.card_of(
                fid,
                id,
                *role,
                None,
                None,
                sex,
                birth,
                death,
                since,
                Some(until),
            ));
        }
        Ok(out)
    }

    /// fix_figure(id): pin the card as it is now, so it never changes and is saved. False if unknown.
    pub fn fix_figure(&mut self, state: u32, id: u64) -> bool {
        let Ok(cards) = self.figures(state) else {
            return false;
        };
        match cards.into_iter().find(|c| c.id == id) {
            Some(mut c) => {
                c.pinned = true;
                self.pinned.insert(id, c);
                true
            }
            None => false,
        }
    }

    // ------------------------------------------------------------ checks and saves

    pub fn validate(&self) -> Vec<String> {
        let mut v = self.sim.validate();
        if self.sim.st.year != self.year() {
            v.push(format!(
                "simulated to {} but now is {}",
                self.sim.st.year,
                self.now()
            ));
        }
        v
    }

    /// Fingerprint of the world (state, time and pinned cards; journals excluded).
    pub fn fingerprint(&self) -> Hash128 {
        let b =
            we_core::canon::to_canon_bytes(&(self.sim.fingerprint().hex(), self.now, &self.pinned))
                .unwrap_or_default();
        we_core::canon::hash128(&b)
    }

    pub fn to_json(&self) -> String {
        let s = Save {
            version: crate::polity::POLITY_VERSION,
            geo: geo_hash(&self.sim.geo).hex(),
            cfg: self.sim.cfg.clone(),
            st: self.sim.st.clone(),
            log: self.sim.log.clone(),
            now: self.now,
            pinned: self.pinned.clone(),
        };
        serde_json::to_string(&s).unwrap_or_default()
    }

    /// Load a save onto its geography; refuses another geography or model version.
    pub fn from_json(geo: Arc<PolityGeo>, json: &str) -> Result<PolityWorld, PolityError> {
        let s: Save = serde_json::from_str(json).map_err(|e| PolityError::Decode(e.to_string()))?;
        if s.version != crate::polity::POLITY_VERSION
            || s.geo != geo_hash(&geo).hex()
            || s.st.own.len() != geo.provs.len()
            || s.st.t.len() != geo.sites.len()
        {
            return Err(PolityError::Mismatch);
        }
        Ok(PolityWorld {
            sim: PolitySim {
                geo,
                cfg: s.cfg,
                st: s.st,
                log: s.log,
            },
            now: s.now,
            pinned: s.pinned,
        })
    }

    /// The authority of a settlement (for scene code).
    pub fn authority(&self, i: u32) -> Option<Authority> {
        self.settlement(i).ok().map(|v| v.card.authority)
    }

    /// The size tier of a settlement.
    pub fn size_tier(&self, i: u32) -> Option<SizeTier> {
        self.settlement(i).ok().map(|v| tier_of(v.urban))
    }

    /// Count of events of a kind so far (diagnostics).
    pub fn count(&self, kind: PKind) -> usize {
        self.sim
            .log
            .events
            .iter()
            .filter(|e| e.kind == kind)
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::polity::tests::sim;
    use we_contracts::genesis::TechTier;

    fn world() -> PolityWorld {
        let mut w = PolityWorld::new(sim(TechTier::Medieval));
        w.advance(60.0).unwrap();
        w
    }

    #[test]
    fn tenths_make_a_year_and_queries_do_not_change_the_world() {
        let mut a = PolityWorld::new(sim(TechTier::Medieval));
        let mut b = a.clone();
        for _ in 0..10 {
            a.advance(0.1).unwrap();
        }
        b.advance(1.0).unwrap();
        assert_eq!(a.fingerprint(), b.fingerprint());
        assert_eq!(a.year(), 1001);
        let f = a.fingerprint();
        let _ = a.summary();
        let _ = a.events_for(PlaceRef::World, 0.0, 1e9).unwrap();
        let _ = a.daily(0, 0, 30).unwrap();
        let _ = a.figures(a.states(true)[0]).unwrap();
        assert_eq!(f, a.fingerprint());
        assert_eq!(a.advance(-1.0), Err(PolityError::BadAdvance));
        assert!(a.validate().is_empty());
    }

    #[test]
    fn cards_ledgers_and_months_add_up() {
        let w = world();
        let id = w.states(true)[0];
        let c = w.state_card(id).unwrap();
        assert!(c.population > 0 && c.urban <= c.population);
        assert!(!c.provinces.is_empty());
        let row = w.ledger(id, w.year() - 1).unwrap();
        let m = w.monthly(id, w.year() - 1).unwrap();
        assert_eq!(
            m.iter().map(|r| r.tax).sum::<i64>(),
            math::round_half_even(row.tax) as i64
        );
        assert!(
            w.ledger(id, w.year()).is_none(),
            "the running year is not in the ledger"
        );
        let s = w.settlement(c.capital).unwrap();
        assert_eq!(s.tier, "capital");
        assert_eq!(s.state, Some(id));
        assert_eq!(s.urban + s.rural, s.population);
        let sum = w.summary();
        assert_eq!(
            sum.population,
            sum.states.iter().map(|l| l.population).sum::<u64>() + sum.unowned_population
        );
        // A state's guard is the sum of its settlements' card guards.
        let n = w.geo().sites.len() as u32;
        let mut any = false;
        for id in w.states(true) {
            let card = w.state_card(id).unwrap();
            let want: u64 = (0..n)
                .map(|i| w.settlement(i).unwrap())
                .filter(|s| s.state == Some(id))
                .map(|s| s.card.guard)
                .sum();
            assert_eq!(card.guard, want, "state {id}");
            any |= card.guard > 0;
        }
        assert!(any, "some state keeps a guard");
    }

    #[test]
    fn events_never_reveal_the_future_and_peek_is_cut_at_now() {
        let mut w = world();
        w.advance(0.5).unwrap();
        let now = w.now();
        let all = w.events_for(PlaceRef::World, 0.0, 1e12).unwrap();
        assert!(!all.is_empty());
        assert!(all.iter().all(|e| e.t() < now));
        assert!(all.windows(2).all(|p| p[0].t() <= p[1].t()));
        // a settlement sees its own events and the state events of its owner.
        let id = w.states(true)[0];
        let cap = w.state_card(id).unwrap().capital;
        let here = w.events_for(PlaceRef::Settlement(cap), 0.0, 1e12).unwrap();
        let st = w.events_for(PlaceRef::State(id), 0.0, 1e12).unwrap();
        assert!(here.len() <= all.len() && st.len() <= all.len());
        // events of the running half year are the peek's events.
        let before = w
            .events_for(PlaceRef::World, w.year() as f64, now)
            .unwrap()
            .len();
        w.advance(0.5).unwrap();
        let after = w
            .events_for(PlaceRef::World, (w.year() - 1) as f64, w.year() as f64)
            .unwrap()
            .len();
        assert!(after >= before);
    }

    /// An unknown place is an error, not a panic and not the empty list of a quiet place.
    #[test]
    fn events_of_an_unknown_place_are_an_error() {
        let w = world();
        let (sites, provs, states) = (
            w.geo().sites.len() as u32,
            w.geo().provs.len() as u32,
            w.sim.st.states.len() as u32,
        );
        for (place, err) in [
            (
                PlaceRef::Settlement(sites),
                PolityError::UnknownSettlement(sites),
            ),
            (
                PlaceRef::Settlement(9_999_999),
                PolityError::UnknownSettlement(9_999_999),
            ),
            (
                PlaceRef::Province(provs),
                PolityError::UnknownProvince(provs),
            ),
            (
                PlaceRef::Province(9_999_999),
                PolityError::UnknownProvince(9_999_999),
            ),
            (PlaceRef::State(states), PolityError::UnknownState(states)),
            (
                PlaceRef::State(9_999_999),
                PolityError::UnknownState(9_999_999),
            ),
        ] {
            assert_eq!(
                w.events_for(place, 0.0, 1e12).as_ref(),
                Err(&err),
                "{place:?}"
            );
            assert_eq!(
                w.events_for(place, 5.0, 5.0).as_ref(),
                Err(&err),
                "{place:?}, empty window"
            );
        }
        for place in [
            PlaceRef::Settlement(sites - 1),
            PlaceRef::Province(provs - 1),
        ] {
            assert!(w.events_for(place, 0.0, 1e12).is_ok(), "{place:?}");
        }
        // Every state of the history is known, the fallen ones too.
        for id in w.states(false) {
            assert!(
                !w.events_for(PlaceRef::State(id), 0.0, 1e12)
                    .unwrap()
                    .is_empty(),
                "state {id} was founded"
            );
        }
    }

    /// A state founded in the running year is unknown before its founding and known after it.
    #[test]
    fn a_state_of_the_running_year_is_known_once_it_is_founded() {
        let mut w = world();
        let mut new = None;
        for _ in 0..100 {
            for s in &mut w.sim.st.states {
                s.stability = 0.0;
            }
            let n = w.sim.st.states.len();
            if w.peek().st.states.len() > n {
                new = Some(n as u32);
                break;
            }
            w.advance(1.0).unwrap();
        }
        let new = new.expect("a world without stability splits within a century");
        let (y, place) = (w.year() as f64, PlaceRef::State(new));
        assert_eq!(
            w.events_for(place, 0.0, 1e12),
            Err(PolityError::UnknownState(new)),
            "the future is not revealed"
        );
        w.advance(0.999).unwrap();
        assert!(w.sim.state(new).is_none(), "the year is not finished");
        let seen = w.events_for(place, 0.0, 1e12).unwrap();
        assert!(seen
            .iter()
            .any(|e| e.kind == PKind::StateFounded && e.state == Some(new)));
        assert_eq!(
            w.events_for(place, 0.0, y),
            Ok(vec![]),
            "nothing happened to it before this year"
        );
        assert_eq!(
            w.events_for(PlaceRef::State(9_999_999), 0.0, 1e12),
            Err(PolityError::UnknownState(9_999_999))
        );
    }

    #[test]
    fn figures_hide_the_future_and_pin() {
        let mut w = world();
        let id = w.states(true)[0];
        let f = w.figures(id).unwrap();
        assert_eq!(f[0].role, Role::Ruler);
        assert!(f.iter().filter(|c| c.role != Role::Heir).count() >= 5);
        let y = w.year();
        assert!(f
            .iter()
            .all(|c| c.death.is_none_or(|d| d <= y) && c.until.is_none_or(|u| u <= y)));
        assert!(f.iter().all(|c| (0.25..=0.95).contains(&c.skill)
            && (0.2..=0.95).contains(&c.loyalty)
            && c.traits.len() == 2
            && c.traits[0] != c.traits[1]));
        let general = f.iter().find(|c| c.role == Role::General).unwrap().clone();
        assert!(w.fix_figure(id, general.id));
        w.advance(200.0).unwrap();
        let (y0, y) = (y, w.year());
        let later = w.figures(id).unwrap();
        assert_eq!(later[0].role, Role::Ruler);
        assert!(
            later
                .iter()
                .all(|c| c.death.is_none_or(|d| d <= y) && c.until.is_none_or(|u| u <= y)),
            "year {y}: {later:?}"
        );
        // Two centuries are many tenures: every office of a living state has a holder whose term began
        // after the old "now" and covers the new one. A dead state shows only its last ruler.
        let tenure = w.tenure();
        assert!(!w.states(true).is_empty(), "no state is alive in {y}");
        for s in w.states(false) {
            let cards = w.figures(s).unwrap();
            if !w.sim.state(s).unwrap().alive {
                assert_eq!(cards.len(), 1, "dead state {s}: {cards:?}");
                continue;
            }
            for role in Role::OFFICES {
                let c = cards.iter().find(|c| c.role == role).unwrap();
                assert!(
                    c.since > y0 && c.since <= y && y < c.since + tenure,
                    "state {s}, year {y}, tenure {tenure}: {c:?}"
                );
                assert_ne!(c.id, general.id, "the pinned general's term is over");
            }
        }
        assert_eq!(
            w.pinned.get(&general.id).map(|c| c.name.clone()),
            Some(general.name.clone())
        );
    }

    #[test]
    fn daily_rows_and_level_of_detail() {
        let mut w = world();
        w.advance(0.25).unwrap();
        let id = w.states(true)[0];
        let cap = w.state_card(id).unwrap().capital;
        let n = w.sim.cfg.local_days();
        assert!((365..=366).contains(&n), "an Earth has {n} days");
        let rows = w.daily(cap, 0, n + 100).unwrap();
        assert_eq!(rows.len(), n as usize);
        let today = w.today();
        assert_eq!(today, (0.25 * w.sim.cfg.days_per_year).floor() as u32);
        assert!(rows.iter().all(|r| r.forecast == (r.day > today)));
        assert!(rows.iter().any(|r| r.market));
        assert_eq!(w.observe(cap, PlaceRef::Settlement(cap)), Detail::Daily);
        assert_eq!(w.observe(cap, PlaceRef::State(id)), Detail::Monthly);
        for n in w.sim.neighbours(id) {
            assert_eq!(w.observe(cap, PlaceRef::State(n)), Detail::Yearly);
        }
        let v = w.view(cap).unwrap();
        assert_eq!(v.days.len(), 7);
        assert!(v.own.is_some());
    }

    /// The Earth's harvest falls in the ninth month of the north and in the third of the south.
    #[test]
    fn the_months_of_an_earth() {
        let mut w = world();
        let id = w.states(true)[0];
        let cap = w.sim.state(id).unwrap().capital as usize;
        for (lat, peak) in [(40.0, 8), (-40.0, 2)] {
            w.sim.cfg.lat[cap] = lat;
            // The first year of the sky: the two years differ by a quarter of a day a year.
            w.sim.cfg.season_origin = w.year() - 1;
            let m = w.monthly(id, w.year() - 1).unwrap();
            assert_eq!(m.len(), 12);
            assert_eq!(
                m.iter().max_by_key(|r| r.tax).unwrap().month,
                peak,
                "latitude {lat}: {m:?}"
            );
        }
    }

    /// Days, months and harvests are the planet's: a day of 12 h and a year of 100 standard days give 730
    /// days, 15 months of 4 to the year and 3 or 4 harvests in one polity year.
    #[test]
    fn a_fast_planet_has_its_own_days_months_and_harvests() {
        let sim = crate::polity::tests::sim_on(|c| {
            (c.solar_day_h, c.year_days) = (12.0, 100.0);
            c.calendar = Some(we_contracts::world::PlanetCalendar {
                months: 4,
                equinox_offset_s: -20.0 * 86_400.0,
                obliquity_deg: 25.0,
                tidally_locked: false,
            });
        });
        let mut w = PolityWorld::new(sim);
        w.advance(3.5).unwrap();
        assert_eq!(
            (w.sim.cfg.local_days(), w.sim.cfg.months, w.today()),
            (730, 15, 365)
        );
        let id = w.states(true)[0];
        let m = w.monthly(id, w.year() - 1).unwrap();
        let row = w.ledger(id, w.year() - 1).unwrap();
        assert_eq!(
            (m.len(), m.iter().map(|r| r.tax).sum::<i64>()),
            (15, math::round_half_even(row.tax) as i64)
        );
        // Grain is cheapest at each harvest: once every 200 local days, not once in the polity year.
        let cfg = &w.sim.cfg;
        let price = |d: u32| {
            card::season(
                cfg.season_phase(w.year(), f64::from(d) / cfg.days_per_year),
                true,
            )
            .0
        };
        let harvests: Vec<u32> = (1..729)
            .filter(|d| price(*d) < price(d - 1) && price(*d) <= price(d + 1))
            .collect();
        assert!(
            (3..=4).contains(&harvests.len())
                && harvests
                    .windows(2)
                    .all(|h| (199..=201).contains(&(h[1] - h[0]))),
            "{harvests:?}"
        );
        let cap = w.state_card(id).unwrap().capital;
        assert_eq!(
            w.daily(cap, 700, 100)
                .unwrap()
                .iter()
                .map(|r| r.day)
                .collect::<Vec<_>>(),
            (700..730).collect::<Vec<_>>()
        );
        assert_eq!(w.daily(cap, u32::MAX, 7).unwrap(), vec![]);
    }

    /// Without a tilt, with a locked sun or without a sky there is no season: equal taxes, a steady price.
    #[test]
    fn a_planet_without_seasons_has_none() {
        use we_contracts::world::PlanetCalendar;
        let cal = PlanetCalendar {
            months: 12,
            equinox_offset_s: 0.0,
            obliquity_deg: 23.0,
            tidally_locked: false,
        };
        for (what, calendar) in [
            (
                "no tilt",
                Some(PlanetCalendar {
                    obliquity_deg: 1.0,
                    ..cal
                }),
            ),
            (
                "upside down without a tilt",
                Some(PlanetCalendar {
                    obliquity_deg: 179.0,
                    ..cal
                }),
            ),
            (
                "locked",
                Some(PlanetCalendar {
                    tidally_locked: true,
                    ..cal
                }),
            ),
            ("no sky", None),
        ] {
            let sim =
                crate::polity::tests::sim_on(|c| (c.solar_day_h, c.calendar) = (30.0, calendar));
            let mut w = PolityWorld::new(sim);
            w.advance(2.0).unwrap();
            // The day of a locked planet is the accounting day.
            assert_eq!(
                w.sim.cfg.local_days(),
                if what == "locked" { 365 } else { 292 },
                "{what}"
            );
            assert_eq!(w.sim.cfg.season_phase(w.year(), 0.3), None, "{what}");
            let m = w.monthly(w.states(true)[0], w.year() - 1).unwrap();
            assert_eq!(m.len(), 12, "{what}");
            assert!(
                m.iter()
                    .all(|r| (r.tax - m[0].tax).abs() <= 12 && r.food == m[0].food),
                "{what}: {m:?}"
            );
        }
    }

    #[test]
    fn save_load_round_trips_and_refuses_another_geo() {
        let mut w = world();
        let id = w.states(true)[0];
        let fid = w.figures(id).unwrap()[0].id;
        assert!(w.fix_figure(id, fid));
        let j = w.to_json();
        let mut back = PolityWorld::from_json(w.sim.geo.clone(), &j).unwrap();
        assert_eq!(back.fingerprint(), w.fingerprint());
        back.advance(20.0).unwrap();
        w.advance(20.0).unwrap();
        assert_eq!(back.fingerprint(), w.fingerprint());
        let other = sim(TechTier::Iron);
        assert_eq!(
            PolityWorld::from_json(other.geo.clone(), &j).err(),
            Some(PolityError::Mismatch)
        );
    }
}
