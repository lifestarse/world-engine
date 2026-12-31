//! Who learns from whom in a settlement that lives: the young at home from the best of their house, a hand at its trade
//! from the best of the same trade. Lessons are hours, taken from what the work and the household leave to the teacher
//! (`we_mind::mind::lore`); what nobody can teach any more is not learned any more. How often a craft dies out in a place
//! of so many heads is the same law over years (`we_mind::mind::lore::Craft`).

use crate::life;
use crate::oracles::WorldOracles;
use crate::state::WorldState;
use std::collections::{BTreeMap, BTreeSet};
use we_core::id::{PersonId, SiteId};
use we_core::scale::SkillId;
use we_core::time::Instant;
use we_mind::mind::lore::{gets_across, split_lessons};
use we_mind::mind::occupations::OccupationTable;
use we_mind::mind::skills::{after_years, taught};
use we_mind::person::literacy::Literacy;
use we_mind::Traits;

/// The part of a day one is awake.
const AWAKE: f64 = 2.0 / 3.0;
/// \[A\] The part of his waking hours that food, washing and the household take.
const CHORES: f64 = 0.4;
/// \[A\] Who is less than so many levels below another has nothing to learn from him.
const LESS_THAN: u8 = 10;
/// Days of a standard year.
const YEAR_D: f64 = 365.25;

/// What a lesson is in.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Subject {
    Letters,
    Skill(SkillId, u8),
}

/// So many hours a day of one who learns.
struct Lesson {
    pupil: PersonId,
    subject: Subject,
    /// The trade the skill is that of.
    trade: Option<String>,
    hours: f64,
}

/// One inhabitant as a teacher and a pupil.
struct Head {
    home: PersonId,
    young: bool,
    /// The first skill of his trade and his level in it.
    trade: Option<(SkillId, u8)>,
    occupation: Option<String>,
    writes: bool,
    work_h: f64,
    free_h: f64,
    words: f64,
}

impl WorldState {
    /// \[NEW\] The traits of a person as he is now; of nobody, those of the mean.
    pub fn traits(&self, pid: PersonId) -> Traits {
        self.people
            .get(pid)
            .map_or_else(Traits::default, |p| p.mind.nature.traits(self.seed, pid))
    }
}

fn head_of(st: &WorldState, or: &WorldOracles, pid: PersonId, at: Instant) -> Option<Head> {
    let p = st.people.get(pid).filter(|p| p.core.alive)?;
    let site = st.sites.get(p.core.site)?;
    let now = at.minute().0;
    let day_min = site.day_min();
    let working = p.econ.job.as_ref().filter(|j| j.employed());
    let work_h = working
        .and_then(|j| j.shift)
        .map_or(0.0, |s| f64::from(s.len(day_min)) / 60.0);
    let trade = working.and_then(|j| {
        let s = *OccupationTable::builtin()
            .get(&j.occupation)?
            .skills
            .first()?;
        Some((s, p.mind.level(s, now).ok()?))
    });
    let waking = f64::from(day_min) / 60.0 * AWAKE;
    let nature = &p.mind.nature;
    Some(Head {
        home: p.core.head.unwrap_or(pid),
        young: working.is_none()
            && nature.age_y(now) < nature.grown_y
            && !life::tended(or, &p.core, at),
        occupation: working.map(|j| j.occupation.clone()),
        trade,
        writes: p.mind.literacy(now) == Literacy::Writes,
        work_h,
        free_h: (waking * (1.0 - CHORES) - work_h).max(0.0),
        words: nature.card.words,
    })
}

/// The lessons of a day among these people.
fn lessons(st: &WorldState, or: &WorldOracles, who: &[PersonId], at: Instant) -> Vec<Lesson> {
    let now = at.minute().0;
    let heads: BTreeMap<PersonId, Head> = who
        .iter()
        .filter_map(|pid| Some((*pid, head_of(st, or, *pid, at)?)))
        .collect();
    // The best of a house and the best of a trade; of equals the first by id.
    let mut crafts: BTreeMap<PersonId, (PersonId, SkillId, u8)> = BTreeMap::new();
    let mut writers: BTreeMap<PersonId, PersonId> = BTreeMap::new();
    let mut masters: BTreeMap<&str, (PersonId, SkillId, u8)> = BTreeMap::new();
    for (pid, h) in &heads {
        if h.writes {
            writers.entry(h.home).or_insert(*pid);
        }
        if let (Some((s, level)), Some(o)) = (h.trade, h.occupation.as_deref()) {
            let best = |e: &mut (PersonId, SkillId, u8)| {
                if level > e.2 {
                    *e = (*pid, s, level);
                }
            };
            best(crafts.entry(h.home).or_insert((*pid, s, level)));
            best(masters.entry(o).or_insert((*pid, s, level)));
        }
    }
    let above = |pupil: PersonId, s: SkillId, level: u8| {
        st.people
            .get(pupil)
            .and_then(|p| p.mind.level(s, now).ok())
            .is_some_and(|mine| mine.saturating_add(LESS_THAN) <= level)
    };
    // By teacher, at home and at work apart: the hours differ.
    let mut at_home: BTreeMap<PersonId, Vec<(PersonId, Subject)>> = BTreeMap::new();
    let mut at_work: BTreeMap<PersonId, Vec<(PersonId, Subject)>> = BTreeMap::new();
    for (pid, h) in &heads {
        if h.young {
            if let Some((t, s, level)) = crafts.get(&h.home).filter(|(_, s, l)| above(*pid, *s, *l))
            {
                let subject = Subject::Skill(*s, *level);
                at_home.entry(*t).or_default().push((*pid, subject));
            }
            if let Some(t) = writers.get(&h.home).filter(|_| !h.writes) {
                at_home
                    .entry(*t)
                    .or_default()
                    .push((*pid, Subject::Letters));
            }
        } else if let Some((t, s, level)) = h.occupation.as_deref().and_then(|o| masters.get(o)) {
            if t != pid && above(*pid, *s, *level) {
                let subject = Subject::Skill(*s, *level);
                at_work.entry(*t).or_default().push((*pid, subject));
            }
        }
    }
    let mut out = Vec::new();
    for (book, working) in [(at_home, false), (at_work, true)] {
        for (t, pupils) in book {
            let h = &heads[&t];
            let own = if working { h.work_h } else { h.free_h };
            let hours = split_lessons(own, pupils.len(), h.words);
            for (pupil, subject) in pupils.into_iter().filter(|_| hours > 0.0) {
                out.push(Lesson {
                    pupil,
                    subject,
                    trade: h.occupation.clone(),
                    hours,
                });
            }
        }
    }
    out
}

/// The lessons of the day that ended at `at`.
pub(crate) fn day(st: &mut WorldState, or: &WorldOracles, site: SiteId, at: Instant) {
    let now = at.minute().0;
    let who = st.residents(site);
    for l in lessons(st, or, &who, at) {
        let Some(p) = st.people.get_mut(l.pupil) else {
            continue;
        };
        match l.subject {
            Subject::Letters => p.mind.letters_lesson(l.hours, now),
            // The skill of a trade is a built-in one: the table is checked.
            Subject::Skill(s, level) => {
                let trade = l.trade.as_deref().unwrap_or_default();
                let _ = p.mind.trade_lesson(trade, s, l.hours, level, now);
            }
        }
    }
}

/// What the young of `new` have learned at home before anybody looked: the lessons of today since the age at which one
/// begins to learn.
pub fn years_before(st: &mut WorldState, or: &WorldOracles, new: &BTreeSet<PersonId>, at: Instant) {
    let now = at.minute().0;
    let who: Vec<PersonId> = new.iter().copied().collect();
    for l in lessons(st, or, &who, at) {
        let Some(core) = st.people.get(l.pupil).map(|p| &p.core) else {
            continue;
        };
        let kind = life::kind_or_human(or, core.species);
        let day_h = st
            .sites
            .get(core.site)
            .map_or(24.0, |s| f64::from(s.day_min()) / 60.0);
        let years = core.age_years(at) - kind.years(life::TENDED_Y);
        let hours_y = l.hours * YEAR_D * 24.0 / day_h;
        let Some(p) = st
            .people
            .get_mut(l.pupil)
            .filter(|p| p.mind.nature.age_y(now) < p.mind.nature.grown_y)
        else {
            continue;
        };
        let nature = p.mind.nature;
        match l.subject {
            Subject::Letters => p
                .mind
                .letters_lesson(after_years(&nature, hours_y, years), now),
            Subject::Skill(s, level) => {
                // On the way he stood half as high as his teacher.
                let worth = taught(hours_y, level, level / 2, &nature);
                let left = after_years(&nature, worth, years);
                p.mind.hours.entry(s).or_default().add(&nature, now, left);
                if let Some(trade) = l.trade {
                    let got = hours_y * gets_across(nature.card.words) * nature.learns();
                    let left = after_years(&nature, got, years);
                    p.mind.trades.entry(trade).or_default().add(&nature, now, left);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::time::Span;

    /// A child of a house where nobody writes does not learn to; beside a writer it does, and it takes years.
    #[test]
    fn letters_pass_from_a_writer_to_the_children_of_his_house() {
        let or = WorldOracles::bare();
        let (mut st, ids) = crate::tests::world(9, &or);
        let (teacher, child) = (ids[0], ids[1]);
        let site = st.people.get(teacher).expect("he").core.site;
        let at = st.now;
        {
            let p = st.people.get_mut(child).expect("a child");
            (p.core.site, p.core.head) = (site, Some(teacher));
            p.core.born = at.saturating_add(Span::minutes(-10 * we_core::time::STD_YEAR_MIN));
            p.mind.nature.born_m = p.core.born.minute().0;
            p.econ.job = None;
        }
        {
            let p = st.people.get_mut(teacher).expect("a teacher");
            p.core.head = None;
            p.econ.job = None;
            p.mind.letters = Default::default();
        }
        let year = |st: &mut WorldState| {
            for _ in 0..365 {
                day(st, &or, site, at);
            }
            st.people.get(child).expect("a child").mind.letters.h
        };
        assert_eq!(year(&mut st), 0.0, "nobody here writes");
        let p = st.people.get_mut(teacher).expect("a teacher");
        p.mind.letters_lesson(1.0e5, at.minute().0);
        let h = year(&mut st);
        assert!((100.0..2000.0).contains(&h), "{h}");
    }
}
