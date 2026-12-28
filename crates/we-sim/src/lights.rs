//! The one table of lights \[NEW\]: how long a portable light burns, how bright it is, and when it goes out. The
//! burnt time lives in the item (`Item.burnt_s`, `Item.lit_since`), so a torch lit in a scene, by a free act or by
//! the world burns down by one clock, on screen, off screen and in a skip.
use crate::events::SimEvent;
use crate::state::WorldState;
use we_contracts::actions::EntityId;
use we_contracts::effect::Effect;
use we_contracts::items::Item;
use we_contracts::scales::ItemState;
use we_core::id::ItemId;
use we_core::time::{Instant, Span};
use we_environ::fire::{fuel, radiant, sources};

/// What a portable light is while it burns.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct LightRow {
    /// Seconds from new (or filled) to burnt out.
    pub burn_s: f64,
    /// Power of the flame, W: the light follows from it. The heat it gives in a scene stays with `fire::held_power_w`.
    pub power_w: f64,
    pub length_m: Option<f64>,
    /// The flame stands behind glass or horn: light, no plume, no open flame.
    pub closed: bool,
    /// State it is left in when burnt out: Broken (used up) or Whole (a lamp).
    pub spent: ItemState,
}

impl LightRow {
    /// Light of the flame, lm.
    pub fn lumen(&self) -> f64 {
        radiant::FLAME_LM_PER_W * self.power_w
    }
    /// Luminous intensity of the flame, the same to all sides, cd.
    pub fn candela(&self) -> f64 {
        self.lumen() / (4.0 * we_core::math::PI)
    }
}

/// Minutes a torch of the catalogue burns \[unverified\].
pub const TORCH_BURN_MIN: f64 = 45.0;
/// Length of a torch, m \[unverified\].
pub const TORCH_LENGTH_M: f64 = 0.6;
/// Minutes an oil lamp burns on one filling \[unverified\].
pub const LAMP_BURN_MIN: f64 = 600.0;

/// The light of a thing by its catalogue key and mass; None: it gives no light, or its mass is not known.
pub fn light_row(spec: &str, mass_kg: f64) -> Option<LightRow> {
    if !(mass_kg.is_finite() && mass_kg > 0.0) {
        return None;
    }
    let oil = |closed: bool| LightRow {
        burn_s: LAMP_BURN_MIN * 60.0,
        power_w: sources::OIL_LAMP_BURN_G_H / 1000.0 / 3600.0 * sources::heat_oil_j_kg(),
        length_m: None,
        closed,
        spent: ItemState::Whole,
    };
    match crate::gear::alias(spec) {
        "torch" => {
            let (burn_s, heat) = (TORCH_BURN_MIN * 60.0, fuel::mat_heat_j_kg("timber")?);
            Some(LightRow {
                burn_s,
                power_w: mass_kg / burn_s * heat,
                length_m: Some(TORCH_LENGTH_M),
                closed: false,
                spent: ItemState::Broken,
            })
        }
        "candle" => Some(LightRow {
            burn_s: mass_kg * 1000.0 / sources::CANDLE_BURN_G_MIN * 60.0,
            power_w: radiant::CANDLE_W,
            length_m: None,
            closed: false,
            spent: ItemState::Broken,
        }),
        "oil_lamp" => Some(oil(false)),
        "lantern" => Some(oil(true)),
        _ => None,
    }
}

/// The instant a lit thing burns out; None: not lit, no row, or lit since nobody knows when.
pub fn out_at(it: &Item) -> Option<Instant> {
    if it.state != ItemState::Lit {
        return None;
    }
    let since = it.lit_since?;
    let row = light_row(it.spec.as_str(), it.mass_kg)?;
    let left = (row.burn_s - it.burnt_s).max(0.0);
    Some(since.saturating_add(Span::ms(we_core::math::ceil(left * 1000.0) as i64)))
}

/// The first burn-out in (after, until].
pub fn next_out(st: &WorldState, after: Instant, until: Instant) -> Option<Instant> {
    st.items
        .iter()
        .filter_map(out_at)
        .filter(|t| *t > after && *t <= until)
        .min()
}

/// Puts out everything that has burnt out by `at`, each at its own instant. A used-up torch or candle stays as a
/// broken thing. A lamp counts as filled again when it has burnt empty: there is no lamp oil and no act of filling
/// it, and the gap `sim.light.refilled` says so.
pub fn burn_lights(st: &mut WorldState, at: Instant) -> Vec<(Instant, SimEvent)> {
    let lit: Vec<ItemId> = st
        .items
        .iter()
        .filter(|it| it.state == ItemState::Lit)
        .map(|it| it.id)
        .collect();
    let mut out = Vec::new();
    for item in lit {
        let Some(it) = st.items.get(item) else {
            continue;
        };
        let (spec, since, ends) = (it.spec.clone(), it.lit_since, out_at(it));
        let Some(row) = light_row(spec.as_str(), it.mass_kg) else {
            // Its burning is not modelled: it stays lit.
            out.extend(st.gap("sim.light.no_row", spec.as_str()).map(|e| (at, e)));
            continue;
        };
        if since.is_none() {
            out.extend(
                st.gap("sim.light.lit_since_unknown", spec.as_str())
                    .map(|e| (at, e)),
            );
            if let Some(it) = st.items.get_mut(item) {
                it.lit_since = Some(at);
            }
            continue;
        }
        let Some(ends) = ends.filter(|t| *t <= at) else {
            continue;
        };
        if let Some(it) = st.items.get_mut(item) {
            crate::effects::set_state(it, row.spent, ends);
        }
        st.entity_states.remove(&EntityId::Item(item));
        out.push((
            ends,
            SimEvent::Applied {
                owner: "space".to_string(),
                effect: Box::new(Effect::ItemState {
                    item,
                    from: Some(ItemState::Lit),
                    to: row.spent,
                }),
            },
        ));
        if row.spent == ItemState::Whole {
            out.extend(st.gap("sim.light.refilled", spec.as_str()).map(|e| (at, e)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action::NoExecutor;
    use crate::daily::{advance_timed, fold_timed};
    use crate::effects::apply_effects;
    use crate::oracles::WorldOracles;
    use crate::tests::{oracles, world};
    use we_contracts::keys::GoodId;
    use we_core::id::{ActorId, PersonId};

    /// A person who carries one thing of the catalogue, and the thing.
    fn holder(or: &WorldOracles, key: &str) -> (WorldState, PersonId, ItemId) {
        let (mut st, ids) = world(91, or);
        let me = ids[3];
        for (_, p) in st.people.iter_mut() {
            p.core.dies = Instant::MAX;
        }
        st.people
            .get_mut(me)
            .expect("me")
            .econ
            .stock
            .0
            .insert(GoodId::new(key).expect("good"), 1);
        crate::gear::materialize_items(&mut st, me);
        let id = st
            .items
            .on(ActorId::Person(me))
            .into_iter()
            .find(|i| i.spec.as_str() == key)
            .map(|i| i.id)
            .expect("the thing");
        (st, me, id)
    }

    fn put(
        st: &mut WorldState,
        or: &WorldOracles,
        item: ItemId,
        to: ItemState,
        at: Instant,
    ) -> crate::SimResult<Vec<SimEvent>> {
        apply_effects(
            st,
            or,
            &[Effect::ItemState {
                item,
                from: None,
                to,
            }],
            None,
            at,
        )
    }

    fn spent_rows(rows: &[(Instant, SimEvent)], item: ItemId) -> Vec<(Instant, ItemState)> {
        rows.iter()
            .filter_map(|(t, e)| match e {
                SimEvent::Applied { effect, .. } => match effect.as_ref() {
                    Effect::ItemState {
                        item: i,
                        from: Some(ItemState::Lit),
                        to,
                    } if *i == item => Some((*t, *to)),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_rows_follow_from_the_fuel() {
        let torch = light_row("torch", 0.8).expect("torch");
        assert!((torch.power_w - 5121.5).abs() < 5.0, "{}", torch.power_w);
        assert!((torch.candela() - 66.82).abs() < 0.1, "{}", torch.candela());
        assert!((torch.lumen() - 839.6).abs() < 1.0, "{}", torch.lumen());
        let candle = light_row("candle", 0.05).expect("candle");
        assert!(
            (candle.candela() - 1.0).abs() < 1e-9 && (candle.burn_s / 60.0 - 476.19).abs() < 0.01
        );
        let lamp = light_row("lamp", 0.4).expect("the lamp is an oil lamp");
        assert!((lamp.power_w - 57.3).abs() < 0.2 && (lamp.candela() - 0.747).abs() < 0.005);
        let lantern = light_row("lantern", 0.9).expect("lantern");
        assert!(lantern.closed && !lamp.closed && lantern.power_w == lamp.power_w);
        assert_eq!(
            (
                light_row("sword", 1.3),
                light_row("torch", 0.0),
                light_row("torch", f64::NAN)
            ),
            (None, None, None)
        );
    }

    /// The torch goes out at its own minute, however the clock is moved there.
    #[test]
    fn a_torch_burns_out_wherever_the_clock_is_moved() {
        let or = oracles(false);
        let (mut lit, me, torch) = holder(&or, "torch");
        let t = lit.now;
        put(&mut lit, &or, torch, ItemState::Lit, t).expect("lit");
        let end = t.saturating_add(Span::minutes(45));

        let mut st = lit.clone();
        advance_timed(
            &mut st,
            &or,
            &mut NoExecutor,
            t.saturating_add(Span::minutes(44)),
        )
        .expect("advance");
        let it = st.items.get(torch).expect("torch");
        assert_eq!((it.state, it.burnt_s_at(st.now)), (ItemState::Lit, 2640.0));
        let rows = advance_timed(&mut st, &or, &mut NoExecutor, end).expect("advance");
        assert_eq!(spent_rows(&rows, torch), [(end, ItemState::Broken)]);
        let it = st.items.get(torch).expect("torch");
        assert_eq!(
            (it.state, it.lit_since, it.burnt_s),
            (ItemState::Broken, None, 2700.0)
        );

        let day = t.saturating_add(Span::minutes(1440));
        let mut one = lit.clone();
        let rows = advance_timed(&mut one, &or, &mut NoExecutor, day).expect("advance");
        assert_eq!(spent_rows(&rows, torch), [(end, ItemState::Broken)]);
        let mut hours = lit.clone();
        for h in 1..=24 {
            advance_timed(
                &mut hours,
                &or,
                &mut NoExecutor,
                t.saturating_add(Span::hours(h)),
            )
            .expect("advance");
        }
        let mut fold = lit.clone();
        // Without days to live one by one the fold reaches the whole way.
        let mut or = oracles(false);
        or.cfg.max_catchup_days = 0;
        fold_timed(&mut fold, &or, day);
        // A fold ends at the last boundary of its block; the rest of the span is lived.
        advance_timed(&mut fold, &or, &mut NoExecutor, day).expect("advance");
        for st in [&mut one, &mut hours, &mut fold] {
            assert_eq!(
                st.items
                    .get(torch)
                    .map(|i| (i.state, i.burnt_s, i.lit_since)),
                Some((ItemState::Broken, 2700.0, None))
            );
            crate::gear::sync(st);
            let torches: Vec<ItemId> = st
                .items
                .carried(ActorId::Person(me))
                .into_iter()
                .filter(|i| i.spec.as_str() == "torch")
                .map(|i| i.id)
                .collect();
            assert_eq!(torches, [torch], "no new torch in place of the stub");
        }
    }

    #[test]
    fn the_burnt_time_stays_with_the_thing() {
        let or = oracles(false);
        let (mut st, _, torch) = holder(&or, "torch");
        let t = st.now;
        let after = |m: i64| t.saturating_add(Span::minutes(m));
        put(&mut st, &or, torch, ItemState::Lit, t).expect("lit");
        // Lighting what burns does not start its burning anew.
        put(&mut st, &or, torch, ItemState::Lit, after(10)).expect("lit again");
        assert_eq!(st.items.get(torch).and_then(|i| i.lit_since), Some(t));
        put(&mut st, &or, torch, ItemState::Whole, after(20)).expect("put out");
        assert_eq!(
            st.items.get(torch).map(|i| (i.burnt_s, i.lit_since)),
            Some((1200.0, None))
        );
        assert_eq!(st.items.get(torch).and_then(out_at), None);
        put(&mut st, &or, torch, ItemState::Lit, after(80)).expect("lit once more");
        assert_eq!(st.items.get(torch).and_then(out_at), Some(after(105)));
        assert_eq!(
            (
                next_out(&st, t, after(104)),
                next_out(&st, t, after(105)),
                next_out(&st, after(105), after(200))
            ),
            (None, Some(after(105)), None)
        );
        assert_eq!(burn_lights(&mut st, after(104)), Vec::new());
        assert_eq!(
            spent_rows(&burn_lights(&mut st, after(300)), torch),
            [(after(105), ItemState::Broken)]
        );
        // A mended stub does not burn for nothing.
        put(&mut st, &or, torch, ItemState::Whole, after(310)).expect("mended");
        assert!(put(&mut st, &or, torch, ItemState::Lit, after(311)).is_err());

        let (mut st, _, lamp) = holder(&or, "oil_lamp");
        let t = st.now;
        put(&mut st, &or, lamp, ItemState::Lit, t).expect("lit");
        let end = t.saturating_add(Span::minutes(600));
        let rows = burn_lights(&mut st, end);
        assert_eq!(spent_rows(&rows, lamp), [(end, ItemState::Whole)]);
        assert!(rows.iter().any(|(_, e)| matches!(e, SimEvent::Gap { code } if code == "sim.light.refilled:oil_lamp")), "{rows:?}");
        assert_eq!(
            st.items.get(lamp).map(|i| (i.burnt_s, i.lit_since)),
            Some((0.0, None))
        );
    }

    /// Nobody noted when it was lit: it burns from now on, and the gap says so.
    #[test]
    fn an_unknown_time_of_lighting_is_told() {
        let or = oracles(false);
        let (mut st, _, torch) = holder(&or, "torch");
        let t = st.now;
        st.items.get_mut(torch).expect("torch").state = ItemState::Lit;
        let rows = burn_lights(&mut st, t);
        assert!(
            matches!(&rows[..], [(at, SimEvent::Gap { code })] if *at == t && code == "sim.light.lit_since_unknown:torch"),
            "{rows:?}"
        );
        assert_eq!(
            st.items.get(torch).and_then(out_at),
            Some(t.saturating_add(Span::minutes(45)))
        );
    }
}
