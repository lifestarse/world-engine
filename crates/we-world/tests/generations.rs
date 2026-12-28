//! The families of a settlement over a long skip: the children born in it grow up, take a trade, marry and have
//! children of their own where their parents lived.
#![allow(clippy::unwrap_used)]
mod common;
use common::*;
use we_contracts::keys::FactId;
use we_core::id::{ActorId, PersonId};
use we_core::time::Span;
use we_sim::vital::partner_of;

/// Sixty years after genesis the settlement is that of the grandchildren: grown people who were born there have a
/// trade, a spouse and children, some have a mother who was born there too, and they know where they live and what
/// they work as. The new generation of the roster fills only the places they leave open.
#[test]
fn grandchildren_live_where_the_family_lived() {
    const PERSONS: u32 = 60;
    // Adults born there; those of them with a job, a spouse, children, and a mother who was born there.
    let (mut adults, mut working, mut wed, mut parents, mut grandchildren) = (0, 0, 0, 0, 0);
    for seed in 1..=3 {
        let mut e = bare(seed, PERSONS);
        let home = e.info().home_site;
        e.advance(Span::years(60).unwrap()).unwrap();
        let (now, st) = (e.now(), e.god().state());
        let residents = st.residents(home);
        let born = |pid: PersonId| {
            st.people
                .get(pid)
                .is_some_and(|p| p.core.natural.starts_with("born."))
        };

        let roster = e.roster();
        assert_eq!(roster.epoch.generation, 1, "seed {seed}");
        let came = residents
            .iter()
            .filter(|p| roster.position(&st.people.get(**p).unwrap().core.natural) > 0)
            .count();
        assert_eq!(
            roster.epoch.base as usize,
            residents.len() - came,
            "seed {seed}: planned around who lives there"
        );
        assert_eq!(
            roster.persons(),
            PERSONS.saturating_sub(roster.epoch.base),
            "seed {seed}: only the free places"
        );

        let work_age = we_sim::life::work_age_y(st.sites.get(home).unwrap().tech);
        for pid in residents.iter().copied().filter(|p| born(*p)) {
            let p = st.people.get(pid).unwrap();
            grandchildren += usize::from(p.core.mother.is_some_and(born));
            // One year more: he takes up his trade at the local midnight of the birthday.
            if p.core.age_years(now) < work_age.max(18.0) + 1.0 {
                continue;
            }
            adults += 1;
            wed += usize::from(partner_of(st, pid).is_some());
            parents += usize::from(
                st.people
                    .values()
                    .any(|c| c.core.mother == Some(pid) || c.core.father == Some(pid)),
            );
            let knows = |key: &str| {
                st.knowledge
                    .belief(ActorId::Person(pid), &FactId::new(key).unwrap(), now)
                    .is_some()
            };
            assert!(
                knows("home.address"),
                "seed {seed}: {pid:?} does not know where he lives"
            );
            if p.econ.job.is_some() {
                working += 1;
                assert!(
                    knows("work.occupation"),
                    "seed {seed}: {pid:?} does not know his trade"
                );
            }
        }
    }
    println!("{adults} adults born there: {working} work, {wed} are married, {parents} have children; {grandchildren} grandchildren");
    assert!(adults > 0 && working > 0 && wed > 0 && parents > 0 && grandchildren > 0);
}
