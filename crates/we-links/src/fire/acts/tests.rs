use super::*;
use crate::attend::utility_policy;
use crate::fixtures::{add, begin, room, scene, world};
use we_contracts::effect::WoundSpec;
use we_contracts::scales::{FearState, WoundKind};
use we_core::id::{CellId, SiteId};
use we_core::scale::BodyPart;
use we_core::time::{Epoch, Instant};
use we_hazards::local::{self as hz, HazardEvent, HazardKind, PlaceInfo};
use we_sim::state::SiteState;

/// The ledger after the daily step of local day 10, when the place caught fire at 23:00 for
/// `dur_min` minutes.
fn burnt_at_night(place: PlaceId, indoor: bool, dur_min: i64) -> hz::HazardLedger {
    let site = hz::Site::flat(we_planet::Biome::Grassland);
    let tables = hz::tables_for(&site, 1440.0);
    let weather = crate::hazards::SceneWeather {
        day: 10,
        hours: vec![],
        month: hz::MonthClimate::default(),
    };
    let dice = we_sim::hazards::site_dice(
        crate::fixtures::SEED,
        SiteId {
            cell: CellId(0),
            nth: 0,
        },
    );
    let params = hz::HazardParams::default();
    let places = [PlaceInfo {
        id: place,
        indoor,
        home: None,
        ground_burns: false,
        class: hz::BuildingClass::Timber,
        roof: we_hazards::physics::volcano::RoofClass::Timber,
    }];
    let ctx = hz::SettlementCtx {
        site: &site,
        tables: &tables,
        weather: &weather,
        day_min: 1440,
        settle_km: 1.0,
        tech: we_contracts::genesis::TechTier::DEFAULT,
        places: &places,
        people: &[],
        hearths: &[],
        dice: &dice,
        params: &params,
    };
    let mut l = hz::HazardLedger::new();
    // dry enough for the cells of an outdoor place to burn
    l.state.fuel.insert(Fuel::Timber, 10.0);
    l.events.push(HazardEvent {
        id: "house_fire.d10.0".into(),
        day: 10,
        minute: 1380,
        dur_min,
        near: true,
        start: 10 * 1440 + 1380,
        data: HazardKind::HouseFire { place },
    });
    hz::daily(&mut l, &ctx, 10);
    assert_eq!(
        l.burning.get(&place).map(|b| b.until),
        Some(10 * 1440 + 1380 + dur_min),
        "the daily step wrote the row"
    );
    l
}

/// Starts the scene at 00:10 local time of local day 11, at longitude 120 E of a world whose
/// epoch is year 1400, after its place caught fire at 23:00 for `dur_min` minutes. Returns
/// (lit cells, burning room).
fn started(mut s: Scene, dur_min: i64) -> (bool, bool) {
    const EPOCH_MIN: i64 = 1400 * 525_600;
    // 120 E is 8 h ahead: local day 11 00:10 is 16:10 of day 10 at longitude 0
    let start = Instant::at_minute(EPOCH_MIN + 10 * 1440 + 16 * 60 + 10);
    let site = SiteId {
        cell: CellId(0),
        nth: 0,
    };
    let (mut st, mut data) = world();
    st.epoch = Epoch::new(Instant::at_minute(EPOCH_MIN));
    let mut ss = SiteState::new(site, 45.0, 120.0, start);
    ss.hazards = burnt_at_night(s.place, s.indoors, dur_min);
    st.sites.insert(site, ss);
    s.site = Some(site);
    s.start = start;
    s.minute = start.minute().0;
    begin(&mut s, &mut st, &mut data);
    let cells = s
        .fire
        .fires
        .values()
        .any(|f| f.lit() && matches!(f.body, FireBody::Cell(_)));
    (cells, s.fire.room.as_ref().is_some_and(|r| r.any_burning()))
}

/// Review fix (spec-body-env:SPEC5-02): the row's end is a ledger minute (local solar time since
/// the epoch). Read with the world minute no fire ever burns; read without the longitude the
/// fire that went out at midnight is lit again.
#[test]
fn hazard_fires_are_read_on_the_ledger_clock_of_the_site() {
    assert_eq!(
        started(scene("ledger_clock"), 90),
        (true, false),
        "burns until 00:30"
    );
    assert_eq!(
        started(scene("ledger_clock"), 60),
        (false, false),
        "out at 00:00"
    );
    assert_eq!(
        started(room("ledger_clock_room"), 90),
        (false, true),
        "the room burns until 00:30"
    );
    assert_eq!(
        started(room("ledger_clock_room"), 60),
        (false, false),
        "the room is out at 00:00"
    );
}

/// The leg carries nobody (run and walk speed 0): in panic near a burning cell he has no flight to
/// take, so he presses his wound. With a leg that runs he flees first.
#[test]
fn who_cannot_run_is_offered_no_flight_and_presses_his_wound() {
    let mut s = scene("flee-lame");
    let a = add(&mut s, 1, 15.0, 15.0);
    add_cells(&mut s, Fuel::Grass, 5.0, 1.0, Some(Xy::new(0.5, 0.5)));
    assert!(danger(&s, a), "a cell burns");
    assert!(
        crate::fire::flux_at(&s, a).0 < CONTINUOUS_SAFE_KW_M2,
        "too far for the step away from heat"
    );
    let leg = WoundSpec {
        id: None,
        part: Some(BodyPart::LeftLeg),
        kind: WoundKind::Blunt,
        severity: 5,
        bleed_ml_min: 40.0,
        dirty_water: false,
    };
    assert!(crate::hazards::put_wound(&mut s, a, "test.leg", 0, &leg));
    let reg = crate::registry::standard();
    let x = s.actor_mut(a).unwrap();
    x.fear = FearState::Panic;
    x.run_ms = Some(4.0);
    assert_eq!(
        utility_policy(reg, &mut s, a).map(|i| i.action),
        Some(ActionId::FireFlee)
    );
    let x = s.actor_mut(a).unwrap();
    (x.walk_ms, x.run_ms) = (Some(0.0), Some(0.0));
    assert_eq!(offer_flee(&s, a), vec![]);
    assert_eq!(
        utility_policy(reg, &mut s, a).map(|i| (i.action, i.target)),
        Some((ActionId::PressWound, Target::Myself))
    );
}
