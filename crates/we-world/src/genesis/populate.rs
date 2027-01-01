//! Creates the first state of a world and the residents of each generation, with their households, names, origins and starting knowledge.

use super::*;
use we_contracts::effect::Party;
use we_mind::person::money::{home_rent, Housing};
use we_mind::person::work::GivenHome;
use we_sim::det::person_id;
use we_sim::life::{child_parents, contact_years, kin_age, Family, KinAge};
use we_sim::state::Means;
use we_society::household::{has_money, on_others_ground, open_reasons, HouseholdPack, JobSite};
use we_society::tech::tier_of;

impl JobPlace {
    /// \[NEW\] Where the jobs of a settlement come from now, by its record.
    pub fn of_site(s: &SiteState) -> JobPlace {
        JobPlace {
            tier: s.tech.index() as u8,
            rank: tier_of(s.urban_people()).rank(),
            urban_share: s.urban_share,
            reasons: open_reasons(&s.reasons, s.ground.contains(&Ground::Water)),
            ground: s.ground.clone(),
        }
    }
}

impl Roster {
    /// The kind of a species that a household here can be of.
    pub(super) fn kind(&self, species: Option<SpeciesId>) -> PersonKind {
        self.kinds
            .get(&species)
            .copied()
            .unwrap_or_else(PersonKind::human)
    }

    /// \[NEW\] The people of household `k` with `left` persons still to place: before the industrial level those of a lived house
    /// (`lived`), from then on by draws: a working head,
    /// usually a partner, children and sometimes a parent of the head, all of one species and in one part of the
    /// settlement. Every draw is keyed by the generation and the household number, so the same seed gives the same
    /// people. The tables are in human years and are read through the kind of the species; ages come out in real years.
    pub(super) fn draw(&self, k: u32, left: u32) -> Result<Vec<PersonInit>, GenesisError> {
        let mut out: Vec<PersonInit> = Vec::new();
        if left == 0 {
            return Ok(out);
        }
        if let Some(lived) = self.lived_members(k, left) {
            return lived;
        }
        let site = self.epoch.site;
        let tier = self.epoch.place.tier;
        let s = self.stream(k);
        let key = format!("{}{k}", self.key_prefix());
        let species =
            we_sim::species::pick(&self.epoch.species, s.unit("species")).or(self.epoch.lead);
        let kind = self.kind(species);
        let in_town = s.unit("in_town") < self.epoch.place.urban_share;
        // F.5 weighted pick over the job rows of this part of the place (the same weights `Household::draw`
        // uses for the first household's occupation).
        let rows = &self.jobs[usize::from(in_town)];
        let job = |u: f64| -> Result<String, GenesisError> {
            we_society::household::weighted(rows, u)
                .map(|j| j.occupation.clone())
                .ok_or_else(|| GenesisError::Sim(format!("no household job at tech tier {tier}")))
        };
        // What every member has in common.
        let member =
            |who: &str, relation: Relation, sex: Sex, age: f64, occupation: Option<String>| {
                let mut init = PersonInit::new(format!("{key}.{who}"), site);
                init.relation = Some(kind.relation(relation));
                init.species = species;
                init.sex = Some(kind.body_sex(sex));
                init.age = Some(age);
                init.in_town = Some(in_town);
                init.food = FoodStock::Of(self.epoch.food_months);
                if occupation.is_some() {
                    init.belongings = HouseholdPack::builtin().outfit(tier, occupation.as_deref());
                }
                init.occupation = occupation;
                init
            };
        let id = |who: &str| person_id(self.seed, &format!("{key}.{who}"));
        let mut left = left;
        let head_sex = kind.body_sex(if s.unit("sex") < 0.5 {
            Sex::Female
        } else {
            Sex::Male
        });
        let head_age = kind.years(head_age(s.unit("age")));
        let head_occ = job(s.unit("occ"))?;
        out.push(member(
            "head",
            Relation::Head,
            head_sex,
            head_age,
            Some(head_occ),
        ));
        left -= 1;
        if left > 0 && s.unit("partnered") < HH_PARTNERED {
            let age = (kind.human_years(head_age) + 10.0 * (s.unit("partner_age") - 0.5))
                .clamp(MOTHER_FIRST, HH_MAX_AGE);
            let age = kind.years(age);
            let (word, partner_sex) = match head_sex {
                Sex::Male => (Relation::Wife, Sex::Female),
                Sex::Female => (Relation::Husband, kind.body_sex(Sex::Male)),
            };
            let occ = if s.unit("partner_works") < HH_PARTNER_WORKS {
                Some(job(s.unit("partner_occ"))?)
            } else {
                None
            };
            out.push(member("partner", word, partner_sex, age, occ));
            left -= 1;
            // Children at home: born inside the mother's fertile window and not yet grown.
            let mother_age = if head_sex == Sex::Female {
                head_age
            } else {
                age
            };
            let lo = (mother_age - kind.years(MOTHER_LAST)).max(0.0);
            let hi = (mother_age - kind.years(MOTHER_FIRST)).min(kind.years(CHILD_LEAVES));
            let kids = if hi - lo > kind.years(0.5) {
                s.below("kids", HH_MAX_CHILDREN + 1).min(u64::from(left)) as u32
            } else {
                0
            };
            let (mother, father) = child_parents(
                &kind,
                (id("head"), head_sex),
                Some((id("partner"), partner_sex)),
            );
            for j in 0..kids {
                let c = s.sub("kid").sub(j);
                let (word, sex) = if c.unit("sex") < 0.5 {
                    (Relation::Daughter, Sex::Female)
                } else {
                    (Relation::Son, Sex::Male)
                };
                let age = (lo + (hi - lo) * c.unit("age")).max(kind.years(0.1));
                let mut init = member(&format!("child.{j}"), word, sex, age, None);
                (init.mother, init.father) = (mother, father);
                out.push(init);
                left -= 1;
            }
        }
        // A parent of the head lives in only while the head is young enough to have one alive.
        let elder_age = head_age + kind.years(18.0 + 12.0 * s.unit("elder_age"));
        if left > 0 && s.unit("elder") < HH_ELDER && elder_age <= kind.years(HH_MAX_AGE) {
            let (word, sex) = if s.unit("elder_sex") < 0.5 {
                (Relation::Mother, Sex::Female)
            } else {
                (Relation::Father, Sex::Male)
            };
            let mut init = member("elder", word, sex, elder_age, None);
            init.lives_in = true;
            // The head knows this parent; the other one is not recorded.
            if init.sex == Some(Sex::Female) {
                out[0].mother = Some(id("elder"));
            } else {
                out[0].father = Some(id("elder"));
            }
            out.push(init);
        }
        Ok(out)
    }

    /// The roster that fills the site of `epoch` from the `epoch.base` persons who are there already up to
    /// `epoch.want`. `kinds` tells the kind of a species (`we_sim::life::kind_or_human`).
    pub fn plan(
        seed: WorldSeed,
        epoch: RosterEpoch,
        kinds: &dyn Fn(Option<SpeciesId>) -> PersonKind,
    ) -> Result<Roster, GenesisError> {
        let jobs = {
            let p = &epoch.place;
            [false, true].map(|in_town| {
                HouseholdPack::builtin().job_rows(&JobSite {
                    tier: p.tier,
                    rank: p.rank,
                    in_town,
                    reasons: &p.reasons,
                    ground: &p.ground,
                })
            })
        };
        let kinds = epoch
            .species
            .iter()
            .map(|c| Some(c.species_id))
            .chain([epoch.lead])
            .map(|id| (id, kinds(id)))
            .collect();
        let (mut placed, want) = (epoch.base, epoch.want);
        let mut r = Roster {
            epoch,
            jobs,
            kinds,
            households: Vec::new(),
            seed,
            lived: lived::Lived::default(),
        };
        if r.live(placed) {
            return Ok(r);
        }
        while placed < want {
            let left = want - placed;
            let size = r.draw(r.households.len() as u32, left)?.len() as u32;
            r.households.push(RosterHousehold { left, size });
            placed += size;
        }
        Ok(r)
    }

    /// Persons of the whole roster, materialised or not.
    pub fn persons(&self) -> u32 {
        self.households.iter().map(|h| h.size).sum()
    }

    /// What the natural keys of this generation start with; the household number follows.
    pub(super) fn key_prefix(&self) -> String {
        let s = self.epoch.site;
        let at = if self.epoch.home {
            String::new()
        } else {
            format!("at.{}-{}.", s.cell.0, s.nth)
        };
        match self.epoch.generation {
            0 => format!("genesis.{at}hh."),
            g => format!("gen.{g}.{at}hh."),
        }
    }

    /// The draws of household `k` of this generation.
    pub(super) fn stream(&self, k: u32) -> we_core::rng::Stream {
        self.root().sub(k)
    }

    /// The draws of this generation.
    pub(super) fn root(&self) -> we_core::rng::Stream {
        let mut s = we_core::rng::Stream::root(self.seed).domain(DOMAIN_GENESIS);
        if !self.epoch.home {
            s = s.sub("at").sub(self.epoch.site);
        }
        match self.epoch.generation {
            0 => s,
            g => s.sub("generation").sub(g),
        }
    }

    /// Roster position of a person's household: household `i` of this generation is at `i + 1`; the
    /// genesis household, the residents of other generations and everybody else at 0.
    pub fn position(&self, natural: &str) -> u32 {
        natural
            .strip_prefix(self.key_prefix().as_str())
            .and_then(|r| r.split('.').next())
            .and_then(|k| k.parse::<u32>().ok())
            .map_or(0, |k| k.saturating_add(1))
    }

    /// Households within `window` positions of any of the anchor positions, ascending.
    pub fn near(&self, anchors: &BTreeSet<u32>, window: u32) -> Vec<usize> {
        let n = self.households.len();
        let mut out = BTreeSet::new();
        for a in anchors {
            let lo = a.saturating_sub(window).max(1) as usize;
            let hi = (a.saturating_add(window) as usize).min(n);
            out.extend((lo..=hi).map(|q| q - 1));
        }
        out.into_iter().collect()
    }

    /// The persons of household `i` at `epoch.at`, head first; the others name no head yet.
    pub fn members(&self, i: usize) -> Result<Vec<PersonInit>, GenesisError> {
        match self.households.get(i) {
            Some(h) => self.draw(i as u32, h.left),
            None => Ok(Vec::new()),
        }
    }
}

/// The tier of an index of `TechTier`; one past the last is the last.
pub(super) fn tier_at(index: u8) -> TechTier {
    TechTier::ALL
        .get(usize::from(index))
        .copied()
        .unwrap_or(TechTier::Modern)
}

/// Persons of the genesis household (the head and the kin of the home record) who live at `site`: the roster
/// there starts after them. A relative who lives elsewhere is no resident of the home.
pub(super) fn genesis_household(st: &WorldState, site: SiteId) -> u32 {
    st.people
        .iter()
        .filter(|(_, p)| {
            p.core.site == site
                && (p.core.natural == HEAD_KEY || p.core.natural.starts_with(KIN_KEY))
        })
        .count() as u32
}

/// \[NEW\] The home settlement of a world.
pub fn home_site(d: &Derived) -> SiteId {
    d.home.as_ref().map_or(BARE_SITE, |h| h.city_id)
}

/// \[NEW\] A settlement of the genesis map as a site of the world, the one maker of such a site. None = the map has no
/// such settlement (or the world no map). The place of its jobs is what its record says ([`JobPlace::of_site`]).
pub fn map_site(
    d: &Derived,
    _cfg: &EngineConfig,
    id: SiteId,
    lod: Lod,
    now: Instant,
) -> Option<SiteState> {
    let (model, map, counts) = (d.model.as_ref()?, d.map.as_ref()?, d.counts.as_ref()?);
    let bio = model.biosphere.as_ref()?;
    let s = map.settlement(id)?;
    // `derive` has already asked the calendar for its day, so this one has one.
    let day = we_sim::time::SiteDay::of_planet(&model.calendar, s.lon).ok()?;
    let mut site = SiteState::on_day(id, s.lat, s.lon, now, day);
    site.name = Some(s.name.clone()).filter(|n| !n.is_empty());
    site.lod = lod;
    site.population = s.population;
    site.set_tech(map.tech);
    site.polity = s.country_id;
    site.province = Some(s.province_id);
    site.name_lang = d.prov_lang.get(s.province_id.0 as usize).copied();
    site.lang = site.name_lang.map(|l| LangId(u64::from(l)));
    site.urban_share = s.urban as f64 / s.population.max(1) as f64;
    site.species = counts.species.get(&id).cloned().unwrap_or_default();
    site.reasons = counts.reasons.get(&id).cloned().unwrap_or_default();
    site.ground = we_society::geo::ground_at(&*model.surface, s.lat, s.lon, &site.reasons);
    // [NEW] What a month of work brings: the coin with the same work in it (`MarketData::month_pay`); from the industrial
    // tier on (w1 8.9) the base of its country's money (F.5, drawn per country id, 0 = none) times the factor of its
    // size. Below the Bronze tier there is no coin.
    site.ref_income = if has_money(map.tech) && map.tech < TechTier::Industrial {
        we_contracts::larder::market().month_pay()
    } else if has_money(map.tech) {
        let money = CountryMoney::of(
            polity_seed(&model.conditions, bio),
            s.country_id.map_or(0, |c| c.0),
        );
        Money(money.reference(tier_of(s.urban).rank()))
    } else {
        Money::ZERO
    };
    Some(site)
}

/// \[NEW\] Generation `generation` of the residents of `site` from `at` on, after the `base` persons who live there
/// already, by the record of the site in `st`. None = no such site.
#[allow(clippy::too_many_arguments)]
pub fn epoch_at(
    spec: &GenesisSpec,
    cfg: &EngineConfig,
    d: &Derived,
    st: &WorldState,
    site: SiteId,
    generation: u32,
    at: Instant,
    base: u32,
    or: &WorldOracles,
) -> Option<RosterEpoch> {
    let s = st.sites.get(site)?;
    let home = site == home_site(d);
    let species = we_sim::species::housed(
        &s.species,
        d.model.as_ref().and_then(|m| m.biosphere.as_ref()),
    );
    // Nobody is counted by species in a bare world: then everybody of the settlement can be housed.
    let people = if s.species.is_empty() {
        s.population
    } else {
        species
            .iter()
            .map(|c| c.people)
            .sum::<u64>()
            .min(s.population)
    };
    let asked = if home {
        spec.persons
    } else {
        spec.persons.max(SURROUND_PERSONS)
    };
    let want = asked
        .min(cfg.max_genesis_persons.max(1))
        .min(u32::try_from(people).unwrap_or(u32::MAX));
    Some(RosterEpoch {
        site,
        home,
        generation,
        at,
        base,
        want,
        place: JobPlace::of_site(s),
        species,
        lead: d.species,
        food_months: we_sim::life::food_stock(st, or, site, at),
    })
}

/// \[NEW\] Generation 0 of the residents of every settlement that has any: the home, the active settlements and those
/// where somebody of the genesis household lives, in site order. It reads the genesis household only, so it is the
/// same before and after residents were added to `st`.
pub fn first_epochs(
    spec: &GenesisSpec,
    cfg: &EngineConfig,
    d: &Derived,
    st: &WorldState,
    or: &WorldOracles,
) -> Vec<RosterEpoch> {
    let home = home_site(d);
    let kin: BTreeSet<SiteId> = st
        .people
        .iter()
        .filter(|(_, p)| p.core.alive && p.core.natural.starts_with(KIN_KEY))
        .map(|(_, p)| p.core.site)
        .collect();
    st.sites
        .iter()
        .filter(|(id, s)| *id == home || s.lod == Lod::Active || kin.contains(id))
        .filter_map(|(id, _)| {
            epoch_at(
                spec,
                cfg,
                d,
                st,
                id,
                0,
                d.start(),
                genesis_household(st, id),
                or,
            )
        })
        .collect()
}

/// \[NEW\] The rosters of `epochs` by settlement.
pub fn plan_rosters(
    seed: WorldSeed,
    epochs: Vec<RosterEpoch>,
    or: &WorldOracles,
) -> Result<BTreeMap<SiteId, Roster>, GenesisError> {
    epochs
        .into_iter()
        .map(|e| {
            Ok((
                e.site,
                Roster::plan(seed, e, &|s| we_sim::life::kind_or_human(or, s))?,
            ))
        })
        .collect()
}

/// \[NEW\] (goldens:G6) The generation after `prev`: it fills the settlement at `now` around the residents
/// still living there, with the trades, the species and the numbers of its year. Everybody who has died by `now` must
/// be settled as dead in `st` already.
pub fn next_epoch(
    prev: &RosterEpoch,
    spec: &GenesisSpec,
    cfg: &EngineConfig,
    d: &Derived,
    st: &WorldState,
    now: Instant,
    or: &WorldOracles,
) -> Option<RosterEpoch> {
    let base = st.residents(prev.site).len() as u32;
    epoch_at(
        spec,
        cfg,
        d,
        st,
        prev.site,
        prev.generation + 1,
        now,
        base,
        or,
    )
}

/// \[NEW\] What the gap `world.genesis.persons` says when fewer people live in a settlement than the spec asks for.
pub fn short_of(spec: &GenesisSpec, e: &RosterEpoch) -> Option<String> {
    (spec.persons > e.want).then(|| {
        format!(
            "{:?}: {} asked, {} live there",
            e.site, spec.persons, e.want
        )
    })
}

/// What `rel` to a dead head becomes when the member who was `by` to him heads the household. The recorded parents do
/// not change.
fn under(by: Relation, rel: Relation) -> Relation {
    use Relation::{
        Brother, Daughter, Father, Granddaughter, Grandfather, Grandmother, Grandson, Mother,
        Sister, Son,
    };
    match (by, rel) {
        (Mother | Father, Son) => Grandson,
        (Mother | Father, Daughter) => Granddaughter,
        (Son | Daughter, Son) => Brother,
        (Son | Daughter, Daughter) => Sister,
        (Son | Daughter, Mother) => Grandmother,
        (Son | Daughter, Father) => Grandfather,
        // Under the partner: the children of the head are hers, and his parent keeps the word.
        _ => rel,
    }
}

/// A member of a household with the life he was given at the start of his generation.
struct Due {
    init: PersonInit,
    pid: PersonId,
    rel: Relation,
    age0: f64,
    span: f64,
    born: Instant,
    dies: Instant,
}

/// \[NEW\] Materialises household `i` of the roster at `now` (idempotent: persons that exist are
/// kept). Every person keeps the birth and life span it has at the start of its generation
/// (`roster.epoch.at`), so the same resident is the same whenever it is first observed; a resident
/// whose span ended before `now` died unobserved and is not created. When that is the head, his partner, else the
/// oldest who lives, heads the household. Returns the persons added.
pub fn materialise_household(
    st: &mut WorldState,
    or: &WorldOracles,
    roster: &Roster,
    i: usize,
    now: Instant,
    events: &mut Vec<SimEvent>,
) -> Result<Vec<PersonId>, GenesisError> {
    let start = roster.epoch.at;
    let elapsed_y =
        now.since(start).as_minutes_floor().max(0) as f64 / we_core::time::MINUTES_PER_YEAR as f64;
    // The span is that of the year the generation began in, whenever somebody is first seen.
    let tech = tier_at(roster.epoch.place.tier);
    let mut rows: Vec<Due> = Vec::new();
    let mut kind = PersonKind::human();
    for init in roster.members(i)? {
        // One species per household.
        kind = roster.kind(init.species);
        let pid = person_id(st.seed, &init.natural);
        let rel = init.relation.unwrap_or(Relation::Acquaintance);
        let age0 = init
            .age
            .filter(|a| a.is_finite() && *a >= 0.0)
            .ok_or_else(|| {
                GenesisError::Sim(format!("roster person {} has no age", init.natural))
            })?;
        let span = we_sim::life::span_of(&kind, st.seed, pid, tech, age0);
        let (born, dies) = we_sim::life::born_dies(start, age0, span);
        rows.push(Due {
            init,
            pid,
            rel,
            age0,
            span,
            born,
            dies,
        });
    }
    let Some((first, first_dies)) = rows.first().map(|r| (r.pid, r.dies)) else {
        return Ok(Vec::new());
    };
    let mut head = first;
    let mut heir: Option<Relation> = None;
    if !st.people.contains(first) && first_dies <= now {
        // The head died before anybody saw the household.
        let lives = |r: &Due| r.dies > now || st.people.contains(r.pid);
        let next = rows
            .iter()
            .position(|r| r.rel.is_partner() && lives(r))
            .or_else(|| {
                // The earliest birth is the oldest; ties by the place in the household.
                let living = rows.iter().enumerate().skip(1).filter(|(_, r)| lives(r));
                living.min_by_key(|(n, r)| (r.born, *n)).map(|(n, _)| n)
            });
        let Some(n) = next else {
            return Ok(Vec::new());
        };
        (head, heir) = (rows[n].pid, Some(rows[n].rel));
        // He is made first: the others need him.
        rows.swap(0, n);
    }
    let mut added = Vec::new();
    let holds = roster.holds(i);
    for (n, r) in rows.into_iter().enumerate() {
        if st.people.contains(r.pid) || r.dies <= now {
            continue;
        }
        let mut init = r.init;
        let age = r.age0 + elapsed_y;
        init.age = Some(age);
        // The body of the epoch of the roster, grown to today.
        init.body_age = Some(r.age0);
        // Only to pass the check of a life longer than the age: `born` and `dies` are set exactly below.
        init.span = Some(r.span.max(age + 1e-6));
        if n == 0 {
            init.relation = Some(Relation::Head);
            init.lives_in = false;
            if let Some(h) = &holds {
                init.means = lived_home(st, roster.epoch.site, tech, h.land)?;
            }
        } else {
            init.head = Some(head).filter(|h| st.people.contains(*h));
            if let Some(by) = heir {
                init.relation = Some(kind.relation(under(by, r.rel)));
                init.lives_in = true;
            }
        }
        let (id, ev) = st
            .add_person_at(or, init, now)
            .map_err(|e| GenesisError::Sim(e.to_string()))?;
        events.extend(ev);
        if let Some(p) = st.people.get_mut(id) {
            p.core.born = r.born;
            p.core.dies = r.dies;
            if let Some(t) = p.ext.trail.first_mut() {
                t.1 = r.born;
            }
            if n == 0 && heir.is_some() {
                p.core.succeeded = Some(first);
            }
        }
        if let Some(h) = holds.as_ref().filter(|_| n == 0) {
            let of = (h.trade.as_str(), h.in_town);
            we_sim::holdings::enter(st, roster.epoch.site, of, id, h.land);
        }
        added.push(id);
    }
    if let Some(h) = holds.filter(|_| added.contains(&head)) {
        we_sim::larder::laid_by(st, or, head, h.store, now);
    }
    Ok(added)
}

/// The means of a house of the lived generations: the pay of its place, and rent when it lives on the ground of others. What
/// it has laid by is food (`we_sim::larder::laid_by`).
fn lived_home(
    st: &WorldState,
    site: SiteId,
    tech: TechTier,
    land: f64,
) -> Result<Means, GenesisError> {
    let month = st.sites.get(site).map(|s| s.ref_income);
    let income = month.filter(|_| has_money(tech)).unwrap_or(Money::ZERO);
    let rent = if on_others_ground(land) && income > Money::ZERO {
        home_rent(income, 1.0).map_err(|e| GenesisError::Sim(e.to_string()))?
    } else {
        Money::ZERO
    };
    Ok(Means::Home(GivenHome {
        income,
        rent,
        landlord: Party::Place(st.yard(site)),
        savings: Money::ZERO,
    }))
}

/// \[NEW\] Gives every listed person without a name one from the names generator, in the language of the settlement.
/// A person the generator cannot name stays without one and is reported as a gap (`we_sim::vital::NAME_GAP`).
pub(super) fn name_people(
    st: &mut WorldState,
    or: &WorldOracles,
    ids: &BTreeSet<PersonId>,
    events: &mut Vec<SimEvent>,
) {
    let todo: Vec<(PersonId, SiteId, Sex)> = st
        .people
        .iter()
        .filter(|(id, _)| ids.contains(id))
        .filter(|(_, p)| p.core.name.is_none())
        .filter_map(|(id, p)| p.core.sex.map(|s| (id, p.core.site, s)))
        .collect();
    for (pid, site, sex) in todo {
        events.extend(we_sim::vital::name_person(st, or, site, pid, sex));
    }
}

/// A row of the autobiographical seeding (s08 3.21) for any genesis person: seen, with the
/// confidence of the seeding table (`SEED_CONF`) and the importance `imp` of the row.
pub(super) fn learn(
    st: &mut WorldState,
    who: PersonId,
    key: &str,
    value: String,
    imp: f64,
    events: &mut Vec<SimEvent>,
) {
    let Ok(fact) = FactId::new(key) else { return };
    let at = st.now;
    if let Err(e) = st.knowledge.learn(
        ActorId::Person(who),
        Learn::new(fact, Value::Str(value), at)
            .with_conf(SEED_CONF)
            .with_imp(imp),
    ) {
        events.extend(st.gap("world.genesis.knowledge", format!("{who:?}:{e}")));
    }
}

/// Radius of the planet in km (that of the bare place without a planet), for the gravity model of origins.
pub(super) fn radius_km(d: &Derived, or: &WorldOracles) -> f64 {
    d.model.as_ref().map_or(or.bare.radius_m / 1000.0, |m| {
        we_contracts::ports::PlanetHandle::card(&*m.surface).radius_m / 1000.0
    })
}

/// Origins (w1 3.17) and the carried items of the listed persons, in id order.
pub(super) fn origins_and_gear(
    st: &mut WorldState,
    ids: &BTreeSet<PersonId>,
    radius_km: f64,
) -> Vec<SimEvent> {
    let mut events = Vec::new();
    for pid in ids {
        let origin = we_sim::origin::assign(st, *pid, radius_km);
        if let (Some(o), Some(p)) = (origin, st.people.get_mut(*pid)) {
            if p.core.origin.is_none() {
                p.core.origin = Some(o);
            }
        }
        events.extend(we_sim::gear::sync_person(st, *pid));
    }
    events
}

/// What a person knows from the start: the rows `home.city`, `home.address` and `work.occupation`
/// of s08 3.21, under the keys and importances of `first_life_rows`. \[NEW\] And what everybody knows of the worlds beyond
/// this one in the year: `world.colonies`, `world.contacts`, `world.empire`, only when there is something to know.
pub(super) fn starting_knowledge(
    st: &mut WorldState,
    or: &WorldOracles,
    ids: &BTreeSet<PersonId>,
    events: &mut Vec<SimEvent>,
) {
    let beyond = match or.polity.as_ref().map(|p| p.space(st.now.year())) {
        Some(Ok(Some(s))) => space_texts(&s),
        Some(Err(why)) => {
            events.extend(st.gap("world.genesis.space", why));
            Vec::new()
        }
        Some(Ok(None)) | None => Vec::new(),
    };
    for pid in ids {
        let Some(p) = st.people.get(*pid) else {
            continue;
        };
        let site_name = st.sites.get(p.core.site).and_then(|s| s.name.clone());
        let occ = p.core.occupation.clone();
        let addr = p.ext.address.as_ref().map(|a| a.to_string());
        if let Some(v) = site_name {
            learn(st, *pid, "home.city", v, 0.95, events);
        }
        if let Some(v) = addr {
            learn(st, *pid, "home.address", v, 0.85, events);
        }
        if let Some(v) = occ {
            learn(st, *pid, "work.occupation", v, 0.85, events);
        }
        for (key, text) in &beyond {
            learn(st, *pid, key, text.clone(), 0.6, events);
        }
    }
}

/// \[NEW\] The facts of the space branch of the chronicle as people tell them.
pub(super) fn space_texts(s: &SpaceLore) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    if let Some(near) = s.colonies.iter().map(|c| c.ly).min_by(f64::total_cmp) {
        let free = s.colonies.iter().filter(|c| c.free).count();
        let n = s.colonies.len();
        out.push((
            "world.colonies",
            format!(
                "{n} settled worlds, {free} of them free; the nearest {near:.1} light years away"
            ),
        ));
    }
    if !s.contacts.is_empty() {
        out.push((
            "world.contacts",
            format!("{} worlds with minds of their own", s.contacts.len()),
        ));
    }
    if s.empire {
        out.push((
            "world.empire",
            "one realm holds worlds of several stars".to_string(),
        ));
    }
    out
}

/// The larders of the new households: what each eats until it shops, out of the fields and stores of the country. It runs when
/// all members stand in their homes, because the larder is as large as the household. Who lives under the roof of his head, as
/// one of his kin, eats from the larder of the head (`we_sim::household::purse_head`; the places of the homes come
/// with the first place graph, so the address is asked here).
fn fill_larders(st: &mut WorldState, or: &WorldOracles, new: &BTreeSet<PersonId>) {
    let at = st.now;
    let keeps_house = |pid: &PersonId| {
        let Some(p) = st.people.get(*pid).filter(|p| p.core.alive) else {
            return false;
        };
        let head = p.core.head.filter(|h| h != pid);
        !head.and_then(|h| st.people.get(h)).is_some_and(|h| {
            h.core.alive
                && h.is_at(p.core.site)
                && h.ext.address == p.ext.address
                && we_sim::household::of_the_house(&p.core)
        })
    };
    let heads: Vec<PersonId> = new.iter().copied().filter(keeps_house).collect();
    for head in heads {
        we_sim::larder::start(st, or, head, at);
        // The things of the home and its wood come with the first place graph (`home_goods::furnish_new`).
        if let Some(p) = st.people.get_mut(head) {
            p.ext.furnish = true;
        }
    }
}

/// \[NEW\] Completes residents materialised after genesis (w1 8.5) the way genesis completes its
/// persons: names, homes (nobody who already lives somewhere moves), origins, items, languages,
/// literacy and the starting knowledge. Only the new persons are touched.
pub fn settle_new(
    st: &mut WorldState,
    or: &WorldOracles,
    d: &Derived,
    new: &BTreeSet<PersonId>,
    events: &mut Vec<SimEvent>,
) {
    let now = st.now;
    name_people(st, or, new, events);
    for pid in new {
        we_sim::vital::start_maternity(st, or, *pid, now);
    }
    events.extend(we_sim::homes::assign_new(st, new));
    fill_larders(st, or, new);
    let geared = origins_and_gear(st, new, radius_km(d, or));
    events.extend(geared);
    we_sim::learning::years_before(st, or, new, now);
    we_sim::customs::years_before(st, or, new, now);
    for pid in new {
        let Some(site) = st.people.get(*pid).map(|p| p.core.site) else {
            continue;
        };
        let tech_k = st.sites.get(site).and_then(|s| s.tech_k);
        let langs = we_sim::langs::langs_of(st, or, *pid, now);
        let lit = we_sim::langs::literacy_of(st, or, *pid, tech_k, now);
        if let Some(p) = st.people.get_mut(*pid) {
            p.langs = langs;
            p.literacy = lit;
        }
    }
    starting_knowledge(st, or, new, events);
}

/// Creates the state of the first instant (w1 3.2 steps 3-7).
pub fn populate(
    seed: WorldSeed,
    spec: &GenesisSpec,
    cfg: &EngineConfig,
    d: &Derived,
    or: &WorldOracles,
) -> Result<(WorldState, Vec<SimEvent>, GenesisInfo), GenesisError> {
    let now = d.start();
    let mut st = WorldState::new(seed, now);
    let mut events = Vec::new();
    let head = match (&d.model, &d.map, &d.home) {
        (Some(model), Some(map), Some(home)) => {
            st.planet = Some(model.refs.clone());
            let bio = model
                .biosphere
                .as_ref()
                .ok_or_else(|| GenesisError::Sim("the home planet has no biosphere".into()))?;
            // Names given in the world are of the languages of the names on its map.
            st.lang_seed = we_society::engine::name_seed(&model.conditions, bio);
            let home_state = map_site(d, cfg, home.city_id, Lod::Active, now)
                .ok_or_else(|| GenesisError::Sim("home settlement is not on the map".into()))?;
            let (hlat, hlon) = (home_state.lat, home_state.lon);
            st.add_site(home_state);
            for k in &home.people {
                if !st.sites.contains(k.settlement_id) {
                    if let Some(s) = map_site(d, cfg, k.settlement_id, Lod::Background, now) {
                        st.add_site(s);
                    }
                }
            }
            // Further active settlements: the nearest ones by chord distance, ties by id.
            if spec.active_settlements > 1 {
                for id in nearest_settlements(map, home.city_id, (hlat, hlon))
                    .into_iter()
                    .take(spec.active_settlements as usize - 1)
                {
                    if let Some(there) = st.sites.get_mut(id) {
                        there.lod = Lod::Active;
                    } else if let Some(s) = map_site(d, cfg, id, Lod::Active, now) {
                        st.add_site(s);
                    }
                }
            }
            we_sim::homes::lay_villages(&mut st, Some(&model.planet));
            // People of a species that lives in water are counted, but no household here can be of them.
            let mut wet = Vec::new();
            for (id, s) in st.sites.iter() {
                let housed = we_sim::species::housed(&s.species, Some(bio));
                let of_water = s
                    .species
                    .iter()
                    .filter(|c| housed.iter().all(|h| h.species_id != c.species_id));
                wet.extend(
                    of_water.map(|c| format!("{id:?}: {} people of {:?}", c.people, c.species_id)),
                );
            }
            for about in wet {
                events.extend(st.gap("world.genesis.species_in_water", about));
            }
            home_people(&mut st, or, spec, d, home, &mut events)?
        }
        _ => {
            let mut site =
                SiteState::new(BARE_SITE, or.bare.lat, or.bare.lon, now, or.bare.day_min);
            site.lod = Lod::Active;
            // A bare site is never smaller than the persons placed in it.
            site.population = cfg
                .bare_population
                .max(u64::from(spec.persons.min(cfg.max_genesis_persons.max(1))));
            site.set_tech(spec.tier());
            // The bare place is an open plain without water.
            site.ground =
                BTreeSet::from([Ground::Field, Ground::Pasture, Ground::Wood, Ground::Game]);
            if !has_money(spec.tier()) {
                site.ref_income = Money::ZERO;
            }
            st.add_site(site);
            we_sim::homes::lay_villages(&mut st, None);
            let (init, _, _) = head_init(d, spec, BARE_SITE, seed, spec.tier());
            add(&mut st, or, init, &mut events)?
        }
    };
    // Further residents: in every settlement with a roster the households near the genesis household
    // are materialised from natural keys (w1 3.16) as whole households; the rest of the roster
    // stays statistical until an observed agent comes near (owner decision 10, w1 8.5).
    for epoch in first_epochs(spec, cfg, d, &st, or) {
        if let Some(about) = short_of(spec, &epoch) {
            events.extend(st.gap("world.genesis.persons", about));
        }
        let site = epoch.site;
        let active = st.sites.get(site).is_some_and(|s| s.lod == Lod::Active);
        let roster = Roster::plan(seed, epoch, &|s| we_sim::life::kind_or_human(or, s))?;
        if roster.epoch.place.tier < 5 && !roster.jobs[0].iter().any(|(j, _)| j.food) {
            events.extend(st.gap("world.genesis.no_food_trade", format!("{site:?}")));
        }
        for i in roster.near(
            &BTreeSet::from([0]),
            if active { RESIDENT_WINDOW } else { KIN_WINDOW },
        ) {
            materialise_household(&mut st, or, &roster, i, now, &mut events)?;
        }
    }
    if d.map.is_some() && or.names.settings().enabled {
        let nameless: Vec<SiteId> = st
            .sites
            .iter()
            .filter(|(_, s)| s.name.is_none())
            .map(|(id, _)| id)
            .collect();
        for site in nameless {
            events.extend(st.gap("world.genesis.site_name", format!("{site:?}")));
        }
    }
    let ids: BTreeSet<PersonId> = st.people.keys().collect();
    name_people(&mut st, or, &ids, &mut events);
    for pid in &ids {
        we_sim::vital::start_maternity(&mut st, or, *pid, now);
    }
    events.extend(we_sim::homes::assign(&mut st));
    fill_larders(&mut st, or, &ids);
    events.extend(origins_and_gear(&mut st, &ids, radius_km(d, or)));
    we_sim::learning::years_before(&mut st, or, &ids, now);
    we_sim::customs::years_before(&mut st, or, &ids, now);
    let sites: Vec<SiteId> = st.sites.keys().collect();
    for s in sites {
        we_sim::langs::refresh(&mut st, or, s, now);
    }
    // Starting knowledge of every genesis person (w1 3.2 step 7 [NEW]: not only the head).
    starting_knowledge(&mut st, or, &ids, &mut events);
    let info = GenesisInfo {
        home_site: home_site(d),
        head: Some(head),
        year: d.year,
        attempts: d.attempts,
        persons: st.people.len() as u32,
    };
    Ok((st, events, info))
}

/// The settlements with people other than the home, nearest first by chord distance, ties by id.
fn nearest_settlements(map: &PoliticalMap, home: SiteId, at: (f64, f64)) -> Vec<SiteId> {
    let xyz = |lat: f64, lon: f64| {
        let (la, lo) = (lat.to_radians(), lon.to_radians());
        (
            we_core::math::cos(la) * we_core::math::cos(lo),
            we_core::math::cos(la) * we_core::math::sin(lo),
            we_core::math::sin(la),
        )
    };
    let h = xyz(at.0, at.1);
    let mut near: Vec<(f64, SiteId)> = map
        .settlements
        .iter()
        .filter(|s| s.settlement_id != home && s.population > 0)
        .map(|s| {
            let p = xyz(s.lat, s.lon);
            let (dx, dy, dz) = (p.0 - h.0, p.1 - h.1, p.2 - h.2);
            (dx * dx + dy * dy + dz * dz, s.settlement_id)
        })
        .collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    near.into_iter().map(|(_, id)| id).collect()
}

/// The head of the genesis household without home, trade and kin, with his age and sex: those his home was drawn for.
/// The span is that of his body when the life model made one of his age.
fn head_init(
    d: &Derived,
    spec: &GenesisSpec,
    site: SiteId,
    seed: WorldSeed,
    tech: TechTier,
) -> (PersonInit, f64, Sex) {
    let kind = d.kind();
    let pid = person_id(seed, HEAD_KEY);
    let sex = kind.body_sex(
        d.head_sex
            .unwrap_or_else(|| we_sim::life::drawn_sex(seed, pid)),
    );
    let age = d
        .head_age
        .or(spec.age_years)
        .unwrap_or_else(|| contact_years(&kind, seed, pid, Relation::Acquaintance, tech).0);
    let mut init = PersonInit::new(HEAD_KEY, site);
    init.relation = Some(Relation::Head);
    init.age = Some(age);
    init.span = d
        .head_body
        .as_ref()
        .filter(|b| b.age_years == age && b.span_years > age)
        .map(|b| b.span_years);
    init.sex = Some(sex);
    init.species = d.species;
    init.name = spec.name.clone();
    (init, age, sex)
}

/// What a relation to a child is to the parent who keeps his home.
fn seen_by_parent(key: &str) -> Relation {
    match key {
        "brother" => Relation::Son,
        "sister" => Relation::Daughter,
        "mother" => Relation::Wife,
        "father" => Relation::Husband,
        "grandmother" => Relation::Mother,
        "grandfather" => Relation::Father,
        _ => relation_of(key),
    }
}

/// A known person of the home record on his way into the world.
struct Kin<'a> {
    known: &'a we_contracts::world::KnownPerson,
    natural: String,
    pid: PersonId,
    /// His relation to the genesis head.
    rel: Relation,
    /// None = the relation says nothing about the age: he is drawn by it.
    age: Option<f64>,
    sex: Option<Sex>,
}

/// The people of the home record: the genesis head, the parent who keeps his home when he is a child
/// (`HomeSetup.holder`), his kin and those he knows. A kin whom nobody alive can be to him (`KinAge::Impossible`) is not
/// made. Returns the head.
fn home_people(
    st: &mut WorldState,
    or: &WorldOracles,
    spec: &GenesisSpec,
    d: &Derived,
    home: &HomeSetup,
    events: &mut Vec<SimEvent>,
) -> Result<PersonId, GenesisError> {
    let (seed, kind) = (st.seed, d.kind());
    let tech = st.sites.get(home.city_id).map_or(spec.tier(), |s| s.tech);
    let work_age = kind.years(we_sim::life::work_age_y(tech));
    let (mut head_init, head_age, head_sex) = head_init(d, spec, home.city_id, seed, tech);
    let head_id = person_id(seed, HEAD_KEY);

    let mut kin: Vec<Kin> = home
        .people
        .iter()
        .filter(|k| !matches!(k.relation.as_str(), "head" | "self" | "me"))
        .map(|known| {
            let natural = format!("{KIN_KEY}{}", known.person_id.0);
            let pid = person_id(seed, &natural);
            Kin {
                known,
                natural,
                pid,
                rel: kind.relation(relation_of(known.relation.as_str())),
                age: None,
                sex: known.sex,
            }
        })
        .collect();
    // Parents and the partner exist before the children; else the order of the record.
    kin.sort_by_key(|k| match k.rel {
        Relation::Mother | Relation::Father | Relation::Grandmother | Relation::Grandfather => 0,
        r if r.is_partner() => 1,
        _ => 2,
    });
    let holder = match home.holder {
        Some(id) => {
            let at = kin.iter().position(|k| k.known.person_id == id);
            Some(at.map(|i| kin[i].pid).ok_or_else(|| {
                GenesisError::Sim(format!(
                    "the holder {id:?} of the home is not among its people"
                ))
            })?)
        }
        None => None,
    };
    // Ages: the parents by the head, the partner by the head, everybody else by all of them.
    let mut family = Family {
        head_age,
        head_sex,
        mother_age: None,
        partner: None,
    };
    for k in kin.iter_mut().filter(|k| k.rel.is_partner()) {
        let other = if head_sex == Sex::Female {
            Sex::Male
        } else {
            Sex::Female
        };
        k.sex = Some(kind.body_sex(k.sex.or(k.rel.implied_sex()).unwrap_or(other)));
    }
    let at = |k: &Kin, f: &Family| match kin_age(&kind, seed, &k.natural, k.rel, f) {
        KinAge::At(a) => Some(a),
        KinAge::Impossible | KinAge::NotKin => None,
    };
    family.mother_age = kin
        .iter()
        .find(|k| k.rel == Relation::Mother)
        .and_then(|k| at(k, &family));
    family.partner = kin
        .iter()
        .find(|k| k.rel.is_partner())
        .and_then(|k| Some((at(k, &family)?, k.sex?)));
    let mut living: Vec<Kin> = Vec::new();
    for mut k in kin {
        if k.known.age_years.is_some() {
            // The lived generations tell how old he is.
            k.age = k.known.age_years;
            living.push(k);
            continue;
        }
        match kin_age(&kind, seed, &k.natural, k.rel, &family) {
            KinAge::At(a) => k.age = Some(a),
            // Whoever keeps the home of the head is alive, whatever the record calls him.
            _ if holder == Some(k.pid) => {
                let u = we_core::rng::Stream::root(seed)
                    .domain(DOMAIN_GENESIS)
                    .unit("genesis.holder_age");
                k.age =
                    Some(head_age + kind.years(MOTHER_FIRST + (MOTHER_LAST - MOTHER_FIRST) * u));
            }
            KinAge::NotKin => {}
            KinAge::Impossible => continue,
        }
        living.push(k);
    }

    // The parents of the head: the kin of those words, else ancestors who are not in the world.
    let mut parents = living
        .iter()
        .filter(|k| matches!(k.rel, Relation::Mother | Relation::Father));
    let (mother, father) = if kind.one_sex {
        (parents.next().map(|k| k.pid), parents.next().map(|k| k.pid))
    } else {
        let of = |rel: Relation| living.iter().find(|k| k.rel == rel).map(|k| k.pid);
        (of(Relation::Mother), of(Relation::Father))
    };
    head_init.mother =
        Some(mother.unwrap_or_else(|| person_id(seed, &format!("anc:{HEAD_KEY}:m"))));
    head_init.father =
        Some(father.unwrap_or_else(|| person_id(seed, &format!("anc:{HEAD_KEY}:f"))));
    if let Some(h) = holder.filter(|h| ![mother, father].contains(&Some(*h))) {
        // The holder has him as his child, by whatever word the record knows him.
        let sex = living.iter().find(|k| k.pid == h).and_then(|k| k.sex);
        if sex == Some(Sex::Male) {
            head_init.father = Some(h);
        } else {
            head_init.mother = Some(h);
        }
    }
    let partner = living
        .iter()
        .find(|k| k.rel.is_partner())
        .and_then(|k| Some((k.pid, k.sex?)));
    let children_of = child_parents(&kind, (head_id, head_sex), partner);

    // Who earns, rents and owns here has the means the home was drawn with.
    let landlord = living
        .iter()
        .find(|k| k.rel == Relation::Landlord)
        .map_or(Party::Place(st.yard(home.city_id)), |k| {
            Party::Person(k.pid)
        });
    let earner = |init: &mut PersonInit| {
        init.occupation = Some(home.occupation.as_str().to_string());
        init.belongings = home
            .belongings
            .iter()
            .map(|b| b.as_str().to_string())
            .collect();
        init.in_town = Some(home.in_town);
        init.means = Means::Home(GivenHome {
            income: home.monthly_income,
            rent: home.monthly_rent,
            landlord,
            savings: home.savings,
        });
    };
    let parents_of_head = (head_init.mother, head_init.father);
    let head_works = head_age >= work_age;
    let top = match holder.and_then(|h| living.iter().position(|k| k.pid == h)) {
        None => {
            earner(&mut head_init);
            add(st, or, head_init, events)?
        }
        Some(i) => {
            let k = living.remove(i);
            let mut init = PersonInit::new(k.natural, home.city_id);
            init.relation = Some(Relation::Head);
            init.age = k.age;
            init.sex = k.sex;
            init.species = d.species;
            earner(&mut init);
            let top = add(st, or, init, events)?;
            head_init.relation = Some(kind.relation(if head_sex == Sex::Female {
                Relation::Daughter
            } else {
                Relation::Son
            }));
            head_init.head = Some(top);
            head_init.in_town = Some(home.in_town);
            // A grown child works in the trade of the house.
            if head_works {
                head_init.occupation = Some(home.occupation.as_str().to_string());
                head_init.belongings = HouseholdPack::builtin()
                    .outfit(tech.index() as u8, head_init.occupation.as_deref());
            }
            add(st, or, head_init, events)?;
            top
        }
    };
    // The trade of this house was given: it did nothing else in the year before.
    for pid in [top, head_id] {
        let job = st.people.get_mut(pid).and_then(|p| p.econ.job.as_mut());
        job.into_iter().for_each(|j| j.always_did(365.25));
    }
    let trade = (home.occupation.as_str(), home.in_town);
    if let Some(land) = home.land {
        we_sim::holdings::enter(st, home.city_id, trade, top, land);
    }
    // Everybody of the record by his id in the world.
    let world_id = |id: PersonId| person_id(seed, &format!("{KIN_KEY}{}", id.0));
    let houses = home.houses.iter().flat_map(|h| &h.members);
    let housed: BTreeSet<PersonId> = houses.map(|m| m.person_id).collect();
    let (apart, living): (Vec<Kin>, Vec<Kin>) = living
        .into_iter()
        .partition(|k| housed.contains(&k.known.person_id));

    // The colleague and the boss work where the head does (DECISIONS 52), whatever their own trade:
    // the place graph has one workplace per occupation, so they get the head's here.
    let head_work = crate::places::place_id(
        seed,
        home.city_id,
        &crate::places::work_key(home.occupation.as_str()),
    );
    for k in living {
        let word = k.known.relation.as_str();
        let site = if st.sites.contains(k.known.settlement_id) {
            k.known.settlement_id
        } else {
            home.city_id
        };
        let mut init = PersonInit::new(k.natural, site);
        init.relation = Some(if holder.is_some() {
            kind.relation(seen_by_parent(word))
        } else {
            k.rel
        });
        init.head = Some(top);
        init.age = k.age;
        init.sex = k.sex;
        init.species = d.species;
        init.in_town = Some(k.known.in_town);
        // Kin are named with the head, so that the names of a family go together; the map has named the others.
        if k.age.is_none() {
            init.name = Some(k.known.name.clone()).filter(|n| !n.is_empty());
        }
        // A child below the working age has no trade.
        if k.age.is_none_or(|a| a >= work_age) {
            init.occupation = k.known.occupation.as_ref().map(|o| o.as_str().to_string());
        }
        if init.occupation.is_some() {
            init.belongings =
                HouseholdPack::builtin().outfit(tech.index() as u8, init.occupation.as_deref());
        }
        let same_town = site == home.city_id && k.known.settlement_id == home.city_id;
        match k.rel {
            Relation::Son | Relation::Daughter => (init.mother, init.father) = children_of,
            Relation::Brother | Relation::Sister => (init.mother, init.father) = parents_of_head,
            Relation::Mother | Relation::Father => {
                init.lives_in = same_town
                    && (holder.is_some() || kind.human_years(head_age) < LEAVES_PARENTS_Y);
                (init.mother, init.father) =
                    (k.known.mother.map(world_id), k.known.father.map(world_id));
            }
            _ => {}
        }
        if let Some(lives_in) = k.known.lives_in.filter(|_| same_town) {
            init.lives_in = lives_in;
            // A child whose house nobody counted keeps one of his own.
            let word = init.relation.unwrap_or(k.rel);
            if !lives_in && we_sim::homes::lives_with_head(word, false) {
                (init.relation, init.head) = (Some(Relation::Head), None);
            }
        }
        let landlord = k.rel == Relation::Landlord;
        let pid = add(st, or, init, events)?;
        let Some(p) = st.people.get_mut(pid) else {
            continue;
        };
        if works_with_head(word) && site == home.city_id {
            if let Some(job) = p.econ.job.as_mut() {
                job.place = Some(head_work);
            }
        }
        // The home of a landlord is his own.
        if landlord {
            if let Some(h) = p.econ.home.as_mut() {
                (h.rent, h.housing) = (Money::ZERO, Housing::Owned);
            }
        }
    }
    if let Some(store) = home.store {
        we_sim::larder::laid_by(st, or, top, store, st.now);
    }
    // Kin who live apart, each with his own house.
    for h in &home.houses {
        let mut head = None;
        for m in &h.members {
            let natural = format!("{KIN_KEY}{}", m.person_id.0);
            let mut init = PersonInit::new(natural, home.city_id);
            let word = relation_of(m.relation.as_str());
            init.relation = Some(kind.relation(word));
            init.head = head;
            init.lives_in = head.is_some() && !we_sim::homes::lives_with_head(word, false);
            init.age = Some(m.age_years);
            init.sex = Some(kind.body_sex(m.sex));
            init.species = d.species;
            init.in_town = Some(home.in_town);
            if m.works && m.age_years >= work_age {
                init.occupation = Some(home.occupation.as_str().to_string());
                init.belongings =
                    HouseholdPack::builtin().outfit(tech.index() as u8, init.occupation.as_deref());
            }
            if head.is_none() {
                init.means = lived_home(st, home.city_id, tech, h.land)?;
            }
            let of_head = apart.iter().find(|k| k.known.person_id == m.person_id);
            (init.mother, init.father) = match of_head.map(|k| k.rel) {
                Some(Relation::Son | Relation::Daughter) => children_of,
                Some(Relation::Brother | Relation::Sister) => parents_of_head,
                _ => (m.mother.map(world_id), m.father.map(world_id)),
            };
            let id = add(st, or, init, events)?;
            head = head.or(Some(id));
        }
        if let Some(top) = head {
            we_sim::holdings::enter(st, home.city_id, trade, top, h.land);
            we_sim::larder::laid_by(st, or, top, h.store, st.now);
        }
    }
    Ok(head_id)
}

pub(super) fn relation_of(key: &str) -> Relation {
    match key {
        "head" => Relation::Head,
        "mother" => Relation::Mother,
        "father" => Relation::Father,
        "brother" => Relation::Brother,
        "sister" => Relation::Sister,
        "grandmother" => Relation::Grandmother,
        "grandfather" => Relation::Grandfather,
        "husband" => Relation::Husband,
        "wife" => Relation::Wife,
        "spouse" => Relation::Spouse,
        "partner" => Relation::Partner,
        "son" => Relation::Son,
        "daughter" => Relation::Daughter,
        "grandson" => Relation::Grandson,
        "granddaughter" => Relation::Granddaughter,
        "cousin" => Relation::Cousin,
        "neighbor" | "neighbour" => Relation::Neighbor,
        "landlord" => Relation::Landlord,
        "colleague" | "coworker" => Relation::Colleague,
        _ => Relation::Acquaintance,
    }
}

pub(super) fn add(
    st: &mut WorldState,
    or: &WorldOracles,
    init: PersonInit,
    events: &mut Vec<SimEvent>,
) -> Result<PersonId, GenesisError> {
    let (id, ev) = st
        .add_person(or, init)
        .map_err(|e| GenesisError::Sim(e.to_string()))?;
    events.extend(ev);
    Ok(id)
}

/// A head age from `u` in [0, 1): the inverse of the linear-falling density on
/// [`HEAD_AGE_MIN`, `HEAD_AGE_MAX`].
pub fn head_age(u: f64) -> f64 {
    HEAD_AGE_MAX - (HEAD_AGE_MAX - HEAD_AGE_MIN) * (1.0 - u.clamp(0.0, 1.0)).sqrt()
}
