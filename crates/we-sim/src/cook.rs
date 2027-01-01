//! \[NEW\] The one who cooks. He stands at the fire and looks: what is raw he leaves on it, what is done he takes off, so
//! the food stays there until it is hot through. His look goes wrong the less the more he has cooked (`MindState::cooks`),
//! and the more when his eyes or his head are bad or he is in pain (the check of the judge). One rule for the cook of an act and of the table.
use crate::error::{SimError, SimResult};
use crate::oracles::WorldOracles;
use crate::state::WorldState;
use we_checks::actor::Actor;
use we_checks::dice::{DiceScope, DiceSource, RollKey};
use we_checks::resolve::{CheckCtx, CheckResult};
use we_core::id::PersonId;
use we_core::scale::{Degree, SkillId};
use we_core::time::Instant;
use we_mind::person::verbs::verb;

/// Faces of the die of a check: one is a hundredth of what there is to see.
const FACES: f64 = 100.0;

/// The sheet of somebody at the fire: he knows what to look for there as far as he has cooked.
pub(crate) fn at_the_fire(
    st: &WorldState,
    who: PersonId,
    sheet: Actor,
    at: Instant,
) -> SimResult<Actor> {
    let Some(p) = st.people.get(who) else {
        return Ok(sheet);
    };
    sheet
        .with_skill(SkillId::ATTENTION, p.mind.cooks(at.minute().0))
        .map_err(|e| SimError::Lower(e.to_string()))
}

/// How long he leaves the food over the fire, as a share of the time that gets it hot through. Who sees it as it is takes
/// it off when it is done. Who misses by so many hundredths is wrong by as much: a small miss is one of the eye, he takes
/// raw for done; a gross one is that he was not there when it was done.
pub(crate) fn over_the_fire(look: &CheckResult) -> f64 {
    let off = look
        .margin()
        .map_or(0.0, |m| f64::from((-m).max(0)) / FACES);
    match look.degree() {
        Degree::Failure => 1.0 - off,
        Degree::BadFailure | Degree::Fumble => 1.0 + off,
        _ => 1.0,
    }
}

/// The same for the pot of a household nobody watches: `who` cooks at `at`.
pub(crate) fn at_the_table(st: &WorldState, or: &WorldOracles, who: PersonId, at: Instant) -> f64 {
    let Some(entry) = crate::action::entry(verb::COOK) else {
        return 1.0;
    };
    let sheet = crate::action::sheet_of(st, or, who, at)
        .ok()
        .flatten()
        .and_then(|s| at_the_fire(st, who, s, at).ok());
    let dice = DiceSource::new(st.seed, DiceScope::Daily);
    let key = RollKey::new((verb::COOK, who.0, at.minute().0));
    // Who is not able to is helped by who is.
    sheet
        .and_then(|s| {
            let ctx = CheckCtx::at(entry.difficulty).with_dice(entry.looks, 0);
            or.judge
                .check(&s, SkillId::ATTENTION, &dice, &key, &ctx)
                .ok()
        })
        .map_or(1.0, |look| over_the_fire(&look))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::{run, NoExecutor};
    use crate::home_goods::{fuel_kg, give_fuel, grown_wood};
    use crate::larder::{stock, DONE_K};
    use crate::oracles::{Fate, MatterOracle, RoomAir};
    use crate::tests::{housed, oracles, req, site_a, world};
    use std::sync::Arc;
    use we_contracts::effect::{Effect, FoodAt, Party};
    use we_contracts::env::PlacePhysics;
    use we_contracts::genesis::TechTier;
    use we_contracts::larder::Lot;
    use we_core::id::PlaceId;
    use we_core::time::Span;

    /// Ten minutes over any fire get everything hot through; less leaves it as much colder.
    struct TenMinutes;
    const TEN: f64 = 600.0;
    const COLD_K: f64 = 283.0;

    fn as_it_is(lot: &Lot) -> Fate {
        Fate {
            lump: lot.lump.clone(),
            along_h: None,
            gained: Default::default(),
        }
    }

    impl MatterOracle for TenMinutes {
        fn keep(&self, lot: &Lot, _: &RoomAir, long: Span) -> Result<Fate, String> {
            let mut fate = as_it_is(lot);
            fate.lump.aged_to = fate.lump.aged_to + long;
            Ok(fate)
        }
        fn keep_exactly(&self, lot: &Lot, cells: &[(RoomAir, Span)]) -> Result<Fate, String> {
            let long = cells.iter().fold(Span::ZERO, |sum, c| sum + c.1);
            self.keep(lot, &cells[0].0, long)
        }
        fn heat(&self, lot: &Lot, _: &str, _: &RoomAir, s: f64) -> Result<Fate, String> {
            let mut fate = as_it_is(lot);
            fate.lump.kelvin = Some(COLD_K + (DONE_K - COLD_K) * s / TEN);
            Ok(fate)
        }
        fn seconds_to(&self, _: &Lot, _: &str, _: &RoomAir, _: f64) -> Option<f64> {
            Some(TEN)
        }
        fn burnt(&self, lot: &Lot, _: &PlacePhysics, _: Span) -> Result<Fate, String> {
            Ok(as_it_is(lot))
        }
    }

    /// Two at their hearths with wood enough: one is grown and lives plainly, the other is a child of eight.
    fn kitchen() -> (WorldState, WorldOracles, [(PersonId, PlaceId); 2]) {
        let mut or = oracles(true);
        or.matter = Some(Arc::new(TenMinutes));
        let (mut st, ids) = world(5, &or);
        housed(&mut st, site_a());
        st.sites.get_mut(site_a()).expect("site").tech = TechTier::Medieval;
        let now = st.now;
        let both = [ids[1], ids[4]].map(|who| {
            let home = st.people.get(who).and_then(|p| p.ext.home).expect("home");
            let wood = grown_wood(&mut st, 5000.0, now).expect("wood");
            give_fuel(&mut st, home, None, wood, now);
            (who, home)
        });
        (st, or, both)
    }

    /// One dish of raw grain: how the look went, the seconds over the fire, the minutes of the act, the wood.
    fn dish(
        st: &mut WorldState,
        or: &WorldOracles,
        (who, home): (PersonId, PlaceId),
    ) -> (Degree, u32, u32, f64) {
        stock(st, FoodAt::Of(Party::Person(who)), &[("grain", 0.2)]);
        let (now, had) = (st.now, fuel_kg(st, home));
        let (o, _) = run(st, or, &mut NoExecutor, &req(who, verb::COOK), Some(now));
        assert!(o.done, "{:?}", o.verdict);
        let seconds = o.effects.iter().find_map(|e| match e {
            Effect::Cook { seconds, .. } => Some(*seconds),
            _ => None,
        });
        (
            o.degree.expect("he looks"),
            seconds.expect("cooked"),
            o.cost.minutes,
            had - fuel_kg(st, home),
        )
    }

    /// A cook was judged by the hand of a tradesman, which nobody has who only cooks: more than half of all dishes came
    /// off the fire raw or burnt.
    #[test]
    fn who_cooks_all_his_life_seldom_errs() {
        let (mut st, or, both) = kitchen();
        let done = |d: &(Degree, u32, u32, f64)| f64::from(d.1) == TEN;
        let wrong = both.map(|cook| {
            let dishes: Vec<_> = (0..200).map(|_| dish(&mut st, &or, cook)).collect();
            let usual = dishes.iter().find(|d| done(d)).expect("one is done").3;
            for d @ (degree, seconds, minutes, wood) in &dishes {
                assert_eq!(degree.is_success(), done(d), "{degree:?}");
                // The fire takes its time whatever the hand, and burns as long as the food is over it.
                assert!(*minutes >= seconds.div_ceil(60) + 15, "{minutes} {seconds}");
                let share = f64::from(*seconds) / TEN;
                assert!((wood / usual / share - 1.0).abs() < 0.01, "{wood} {share}");
            }
            dishes.iter().filter(|d| !done(d)).count()
        });
        assert!(wrong[0] <= 20 && wrong[1] > wrong[0], "{wrong:?} of 200");
    }

    /// The food is over the fire as long as he is there, and the wood burns no longer: he lights it after the handwork.
    #[test]
    fn a_pot_left_early_is_taken_off_the_fire() {
        use crate::action::{doing, run_after_road};
        let (mut st, or, [(who, home), _]) = kitchen();
        stock(&mut st, FoodAt::Of(Party::Person(who)), &[("grain", 0.2)]);
        let (now, had) = (st.now, fuel_kg(&st, home));
        let left_after = |min: i64| {
            let mut st = st.clone();
            let cook = req(who, verb::COOK);
            let (o, _) = run_after_road(&mut st, &or, &mut NoExecutor, &cook, Some(now), 0, true);
            assert!(o.done, "{:?}", o.verdict);
            let whole = i64::from(o.cost.minutes);
            let at = now.saturating_add(Span::minutes(whole - min));
            st.break_off(who, at);
            doing::settle(&mut st, &or, now.saturating_add(Span::minutes(whole)));
            let lots = &st.people.get(who).expect("he").econ.larder.0;
            assert!((lots.iter().map(|l| l.lump.kg()).sum::<f64>() - 0.2).abs() < 1e-9);
            (lots[0].lump.kelvin, had - fuel_kg(&st, home))
        };
        let (whole, half, before) = (left_after(0), left_after(5), left_after(15));
        let hot = |k: Option<f64>| k.expect("it was over the fire") - COLD_K;
        assert!(hot(half.0) < 0.6 * hot(whole.0) && hot(half.0) > 0.4 * hot(whole.0));
        assert!(half.1 < 0.6 * whole.1 && half.1 > 0.4 * whole.1);
        assert_eq!(before.1, 0.0, "no fire yet");
    }

    /// The pot of a household nobody watches is looked after by the same eye.
    #[test]
    fn the_table_errs_as_the_act_does() {
        let (st, or, both) = kitchen();
        let wrong = both.map(|(who, _)| {
            (0..400)
                .map(|m| st.now.saturating_add(Span::minutes(m)))
                .filter(|at| at_the_table(&st, &or, who, *at) != 1.0)
                .count()
        });
        assert!(wrong[0] <= 40 && wrong[1] > wrong[0], "{wrong:?} of 400");
    }
}
