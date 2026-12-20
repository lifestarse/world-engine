//! \[NEW\] (we-sim request 7; s10 4.7) Plain-position entry point to the senses core: an observer,
//! sources and wall segments in metres, one ambient light level. It builds a `SenseCtx` over a
//! segment geometry and a uniform field and calls `perceive_one`, so callers with a simple grid
//! (the patch) get the real channels instead of a local rule.

use crate::config::PerceptionConfig;
use crate::error::PResult;
use crate::senses::core::{perceive_one, SenseCtx};
use crate::senses::observer::WakeRule;
use crate::senses::rooms::seg_hit;
use serde::{Deserialize, Serialize};
use we_contracts::perception::{Barrier, Geometry, Observer, Percept, PerceptionEnv, PerceptionField, Pos3, Source};
use we_contracts::scales::BarrierWhere;
use we_core::geo::Xy;

/// One wall from `a` to `b`: blocks sight and smell, takes `sound_loss_db` off a sound crossing it.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    pub a: Xy,
    pub b: Xy,
    pub sound_loss_db: f64,
}

impl Segment {
    pub fn new(a: Xy, b: Xy, sound_loss_db: f64) -> Segment {
        Segment { a, b, sound_loss_db }
    }
}

/// A scene of wall segments. The path between two points is blocked when it crosses any segment;
/// the sound losses of every crossed segment add (each crossing is one wall).
#[derive(Copy, Clone, Debug)]
pub struct Walls<'a> {
    pub segments: &'a [Segment],
}

impl Walls<'_> {
    /// Barrier between two points: None when no segment is crossed.
    pub fn between(&self, a: Xy, b: Xy) -> Option<Barrier> {
        let crossed: Vec<&Segment> = self.segments.iter().filter(|s| seg_hit(a, b, s.a, s.b).is_some()).collect();
        if crossed.is_empty() {
            return None;
        }
        let loss = crossed.iter().map(|s| s.sound_loss_db.max(0.0)).sum();
        Some(Barrier { sight_blocked: true, sound_loss_db: loss, smell_blocked: true, through: Some(BarrierWhere::BehindWall) })
    }
}

impl Geometry for Walls<'_> {
    fn barrier(&self, a: Pos3, b: Pos3) -> Option<Barrier> {
        self.between(a.xy(), b.xy())
    }
}

impl PerceptionField for Walls<'_> {}

/// What `obs` perceives of `srcs` among `walls` under ambient light `lux` (None = no ambient
/// light, 0 lx; lamps among the sources still light). Air, no weather, no background sources beyond
/// the ambient floor. An asleep observer needs a wake rule: use `perceive_in`.
pub fn perceive(obs: &Observer, srcs: &[Source], walls: &[Segment], lux: Option<f64>, cfg: &PerceptionConfig) -> PResult<Vec<Percept>> {
    let env = PerceptionEnv { lux: lux.filter(|x| x.is_finite()).unwrap_or(0.0).max(0.0), medium: obs.medium, ..Default::default() };
    perceive_in(obs, srcs, walls, &env, cfg, None)
}

/// `perceive` with a full scene environment (weather, backgrounds, fog) and the observer's wake rule.
pub fn perceive_in(obs: &Observer, srcs: &[Source], walls: &[Segment], env: &PerceptionEnv, cfg: &PerceptionConfig, wake: Option<&dyn WakeRule>) -> PResult<Vec<Percept>> {
    let geo = Walls { segments: walls };
    let ctx = SenseCtx::new(env, &geo, &geo, cfg);
    perceive_one(obs, srcs, &ctx, None, wake)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::senses::rooms::{room_barriers, Room};
    use we_contracts::perception::{OpenField, PerceptSource, Senses, SoundEmission};
    use we_contracts::scales::*;
    use we_core::id::{ActorId, PersonId};
    use we_core::units::Compass;

    fn a(n: u64) -> ActorId {
        ActorId::Person(PersonId(n))
    }
    fn obs(x: f64, y: f64) -> Observer {
        Observer { id: a(1), pos: Pos3::new(x, y, 0.0), facing: Compass::new(0.0), senses: Senses::default(), medium: Medium::Air }
    }
    fn talker(n: u64, x: f64, y: f64) -> Source {
        let mut s = Source::person(a(n), Pos3::new(x, y, 0.0));
        s.sound = Some(SoundEmission { kind: SoundKind::Other, db_1m: 60.0, speech: true });
        s
    }
    fn on(ps: &[Percept], n: u64, ch: Channel) -> Option<PerceptLevel> {
        ps.iter().find(|p| p.src == PerceptSource::Actor(a(n)) && p.channel() == ch).map(|p| p.level)
    }

    #[test]
    fn open_ground_matches_the_core() {
        let cfg = PerceptionConfig::default();
        let srcs = vec![talker(2, 0.0, 10.0), talker(3, 3.0, 200.0)];
        let got = perceive(&obs(0.0, 0.0), &srcs, &[], Some(10_000.0), &cfg).unwrap();
        let env = PerceptionEnv { lux: 10_000.0, ..Default::default() };
        let want = perceive_one(&obs(0.0, 0.0), &srcs, &SenseCtx::new(&env, &OpenField, &OpenField, &cfg), None, None).unwrap();
        assert_eq!(got, want);
        assert_eq!(on(&got, 2, Channel::Sight), Some(PerceptLevel::Sight(SightLevel::Face)));
        assert_eq!(on(&got, 2, Channel::Hearing), Some(PerceptLevel::Hearing(HearLevel::Words)));
    }

    #[test]
    fn a_wall_blocks_sight_and_muffles_speech() {
        let cfg = PerceptionConfig::default();
        let mut srcs = vec![talker(2, 0.0, 10.0)];
        srcs[0].sound = Some(SoundEmission { kind: SoundKind::Other, db_1m: 85.0, speech: true });
        let wall = [Segment::new(Xy::new(-5.0, 5.0), Xy::new(5.0, 5.0), 30.0)];
        let ps = perceive(&obs(0.0, 0.0), &srcs, &wall, Some(10_000.0), &cfg).unwrap();
        assert_eq!(on(&ps, 2, Channel::Sight), None, "behind the wall");
        let snr = |ps: &[Percept]| ps.iter().find(|p| p.channel() == Channel::Hearing).map(|p| p.strength);
        let open = perceive(&obs(0.0, 0.0), &srcs, &[], Some(10_000.0), &cfg).unwrap();
        let (muffled, clear) = (snr(&ps).expect("a shout is heard through the wall"), snr(&open).unwrap());
        assert!((clear - muffled - 30.0).abs() < 0.02, "{clear} {muffled}");
        // same answer as the room barrier with the same wall loss
        let room = room_barriers(Room { x0: -5.0, y0: 5.0, x1: 5.0, y1: 15.0 }, None, 30.0).unwrap();
        let env = PerceptionEnv { lux: 10_000.0, ..Default::default() };
        let want = perceive_one(&obs(0.0, 0.0), &srcs, &SenseCtx::new(&env, &room, &room, &cfg), None, None).unwrap();
        assert_eq!(ps, want);
        // a wall off the line of sight changes nothing
        let aside = [Segment::new(Xy::new(20.0, 5.0), Xy::new(30.0, 5.0), 30.0)];
        assert_eq!(on(&perceive(&obs(0.0, 0.0), &srcs, &aside, Some(10_000.0), &cfg).unwrap(), 2, Channel::Sight), Some(PerceptLevel::Sight(SightLevel::Face)));
    }

    #[test]
    fn crossed_walls_add_their_losses() {
        let w = [Segment::new(Xy::new(-1.0, 1.0), Xy::new(1.0, 1.0), 20.0), Segment::new(Xy::new(-1.0, 2.0), Xy::new(1.0, 2.0), 25.0)];
        let b = Walls { segments: &w }.between(Xy::new(0.0, 0.0), Xy::new(0.0, 3.0)).unwrap();
        assert_eq!((b.sight_blocked, b.sound_loss_db, b.through), (true, 45.0, Some(BarrierWhere::BehindWall)));
        assert!(Walls { segments: &w }.between(Xy::new(0.0, 0.0), Xy::new(0.0, 0.5)).is_none());
    }

    #[test]
    fn no_light_no_sight_but_lamps_still_light() {
        let cfg = PerceptionConfig::default();
        let srcs = vec![talker(2, 0.0, 10.0)];
        let dark = perceive(&obs(0.0, 0.0), &srcs, &[], None, &cfg).unwrap();
        assert_eq!(on(&dark, 2, Channel::Sight), None);
        assert!(on(&dark, 2, Channel::Hearing).is_some());
        let mut lit = srcs.clone();
        lit[0].light_cd = Some(100.0);
        let seen = perceive(&obs(0.0, 0.0), &lit, &[], None, &cfg).unwrap();
        assert!(on(&seen, 2, Channel::Sight).is_some(), "a torch-bearer is seen in the dark");
    }

    #[test]
    fn asleep_needs_a_wake_rule() {
        let cfg = PerceptionConfig::default();
        let mut o = obs(0.0, 0.0);
        o.senses.asleep = true;
        assert!(perceive(&o, &[talker(2, 0.0, 2.0)], &[], Some(10.0), &cfg).is_err());
    }
}
