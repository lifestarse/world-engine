//! Scheduler vocabulary (ARCHITECTURE.md 5.9, 7). Core owns only the vocabulary; the policy (who gets
//! which tier, the pipeline order) is in we-world.

use crate::time::{Epoch, Instant, Span, MINUTES_PER_YEAR};
use serde::de::{SeqAccess, Visitor};
use serde::ser::SerializeSeq;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;
use std::marker::PhantomData;

/// Level of detail of an entity (person, creature, settlement).
///
/// Ordering is by **detail**: `Statistical < Background < Active < Scene`, so "Lod >= Background"
/// means "simulated at least by daily summaries".
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lod {
    /// In an open scene: moments of seconds.
    Scene,
    /// Materialised in an active settlement: minute-resolution scheduler.
    Active,
    /// Materialised elsewhere: closed-form daily summaries.
    Background,
    /// Not in memory: re-derived from seed + ledger when needed.
    Statistical,
}

impl Lod {
    /// 0 = Statistical .. 3 = Scene.
    pub fn detail(self) -> u8 {
        match self {
            Lod::Statistical => 0,
            Lod::Background => 1,
            Lod::Active => 2,
            Lod::Scene => 3,
        }
    }
    pub fn is_materialised(self) -> bool {
        self.detail() >= Lod::Background.detail()
    }
}

impl PartialOrd for Lod {
    fn partial_cmp(&self, o: &Lod) -> Option<core::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Lod {
    fn cmp(&self, o: &Lod) -> core::cmp::Ordering {
        self.detail().cmp(&o.detail())
    }
}

/// Step size tier of a system. Year-scale tiers follow the RESOLUTION table of s02 8.6
/// (minute, hour, day, month, year, decade, millennium, 1e5, 1e7, 1e9 years).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cadence {
    Moment,
    Minute,
    Hour,
    Day,
    Month,
    Year,
    Decade,
    Millennium,
    Age5,
    Age7,
    Age9,
}

impl Cadence {
    pub const ALL: [Cadence; 11] = [
        Cadence::Moment,
        Cadence::Minute,
        Cadence::Hour,
        Cadence::Day,
        Cadence::Month,
        Cadence::Year,
        Cadence::Decade,
        Cadence::Millennium,
        Cadence::Age5,
        Cadence::Age7,
        Cadence::Age9,
    ];
    /// Nominal step; None for Moment (scene step), Day (local day of a site) and Age9 (beyond the
    /// Span range of about 2.9e8 years). Month = 1/12 standard year = 43 800 minutes.
    pub fn nominal(self) -> Option<Span> {
        match self {
            Cadence::Moment | Cadence::Day | Cadence::Age9 => None,
            Cadence::Minute => Some(Span::minutes(1)),
            Cadence::Hour => Some(Span::hours(1)),
            Cadence::Month => Some(Span::minutes(MINUTES_PER_YEAR / 12)),
            Cadence::Year => Span::checked_years(1),
            Cadence::Decade => Span::checked_years(10),
            Cadence::Millennium => Span::checked_years(1_000),
            Cadence::Age5 => Span::checked_years(100_000),
            Cadence::Age7 => Span::checked_years(10_000_000),
        }
    }
    /// Standard years per step (s02 8.6 RESOLUTION): 1/525600, 1/8760, 1/365, 1/12, 1, 10, 1e3, 1e5,
    /// 1e7, 1e9. Moment has no fixed step and gives 0.
    pub fn years(self) -> f64 {
        match self {
            Cadence::Moment => 0.0,
            Cadence::Minute => 1.0 / 525_600.0,
            Cadence::Hour => 1.0 / 8_760.0,
            Cadence::Day => 1.0 / 365.0,
            Cadence::Month => 1.0 / 12.0,
            Cadence::Year => 1.0,
            Cadence::Decade => 10.0,
            Cadence::Millennium => 1e3,
            Cadence::Age5 => 1e5,
            Cadence::Age7 => 1e7,
            Cadence::Age9 => 1e9,
        }
    }
    /// The RESOLUTION tier index of s02 8.6 (0 = minute .. 9 = 1e9 years); None for Moment.
    pub fn tier(self) -> Option<u8> {
        match self {
            Cadence::Moment => None,
            c => Some(c as u8 - 1),
        }
    }
}

/// Phase inside one instant: lower runs first. The world pipeline assigns the numbers.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Phase(pub u8);

/// Deterministic agenda: items ordered by `(when, phase, tie)`. `tie` is an id, never an insertion counter.
/// Serialized as a sequence of `[when, phase, tie, item]`.
#[derive(Clone, Debug, PartialEq)]
pub struct Agenda<T> {
    items: BTreeMap<(Instant, Phase, u64), T>,
}

impl<T> Default for Agenda<T> {
    fn default() -> Self {
        Agenda { items: BTreeMap::new() }
    }
}

impl<T> Agenda<T> {
    pub fn new() -> Self {
        Self::default()
    }
    /// Schedule; replaces (and returns) an item with the same key.
    pub fn push(&mut self, when: Instant, phase: Phase, tie: u64, item: T) -> Option<T> {
        self.items.insert((when, phase, tie), item)
    }
    pub fn cancel(&mut self, when: Instant, phase: Phase, tie: u64) -> Option<T> {
        self.items.remove(&(when, phase, tie))
    }
    pub fn next_time(&self) -> Option<Instant> {
        self.items.keys().next().map(|k| k.0)
    }
    /// The first item due at or before `now`.
    pub fn pop_due(&mut self, now: Instant) -> Option<(Instant, Phase, u64, T)> {
        let key = *self.items.keys().next()?;
        if key.0 > now {
            return None;
        }
        self.items.remove(&key).map(|t| (key.0, key.1, key.2, t))
    }
    pub fn len(&self) -> usize {
        self.items.len()
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
    pub fn iter(&self) -> impl Iterator<Item = (Instant, Phase, u64, &T)> {
        self.items.iter().map(|(k, v)| (k.0, k.1, k.2, v))
    }
    /// Remove every item for which `f` returns false.
    pub fn retain(&mut self, mut f: impl FnMut(Instant, Phase, u64, &T) -> bool) {
        self.items.retain(|k, v| f(k.0, k.1, k.2, v))
    }
}

impl<T: Serialize> Serialize for Agenda<T> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut seq = s.serialize_seq(Some(self.items.len()))?;
        for ((w, p, t), v) in &self.items {
            seq.serialize_element(&(w, p, t, v))?;
        }
        seq.end()
    }
}

struct AgendaVisitor<T>(PhantomData<T>);

impl<'de, T: Deserialize<'de>> Visitor<'de> for AgendaVisitor<T> {
    type Value = Agenda<T>;
    fn expecting(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        f.write_str("a sequence of [when, phase, tie, item]")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Agenda<T>, A::Error> {
        let mut items = BTreeMap::new();
        while let Some((w, p, t, v)) = a.next_element::<(Instant, Phase, u64, T)>()? {
            if items.insert((w, p, t), v).is_some() {
                return Err(serde::de::Error::custom("duplicate agenda key"));
            }
        }
        Ok(Agenda { items })
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Agenda<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        d.deserialize_seq(AgendaVisitor(PhantomData))
    }
}

/// Fixed integration boundaries: the instants `origin + k * step` (k integer) that lie in (from, to].
/// Systems integrate boundary to boundary, so results do not depend on how a time span is split.
/// A non-positive step yields nothing.
pub fn boundaries(origin: Instant, step: Span, from: Instant, to: Instant) -> impl Iterator<Item = Instant> {
    let st = i128::from(step.0);
    let o = origin.total_ms();
    let (k0, k1) = if st <= 0 || to <= from {
        (1, 0)
    } else {
        ((from.total_ms() - o).div_euclid(st) + 1, (to.total_ms() - o).div_euclid(st))
    };
    (k0..=k1).map_while(move |k| Instant::from_total_ms(o + k * st))
}

/// What a system gets for one run.
pub struct TickCtx<'a> {
    /// Previous boundary.
    pub from: Instant,
    /// This boundary.
    pub now: Instant,
    pub epoch: Epoch,
    /// World root stream; systems add their domain and keys.
    pub rng: crate::rng::Stream,
    pub events: &'a mut crate::event::EventBuf,
    pub gaps: &'a mut crate::gap::GapLog,
}

impl TickCtx<'_> {
    /// Length of this step.
    pub fn dt(&self) -> Span {
        self.now.since(self.from)
    }
}

/// A step of the world pipeline over some state type S. Implemented in we-sim / we-links / we-world
/// as zero-sized structs. No dynamic registration.
///
/// The trait has associated consts, so it is not object safe (`&dyn System<S>` is E0038). The
/// pipeline is written as one static, ordered array of [`SystemEntry`] values built with
/// [`entry`] (keeps the system's own error type) or [`shared_entry`] (maps every error to
/// [`SystemError`], so systems with different error types share one array type):
///
/// ```
/// use we_core::sched::*;
/// #[derive(Default)]
/// struct Grow;
/// impl System<u32> for Grow {
///     const NAME: &'static str = "doc.grow";
///     const CADENCE: Cadence = Cadence::Day;
///     const PHASE: Phase = Phase(1);
///     type Error = core::convert::Infallible;
///     fn run(&self, s: &mut u32, _: &mut TickCtx<'_>) -> Result<(), Self::Error> { *s += 1; Ok(()) }
/// }
/// const PIPELINE: &[SystemEntry<u32, SystemError>] = &[shared_entry::<u32, Grow>()];
/// assert_eq!(PIPELINE[0].name, "doc.grow");
/// assert!(check_pipeline(PIPELINE).is_ok());
/// ```
pub trait System<S> {
    const NAME: &'static str;
    const CADENCE: Cadence;
    const PHASE: Phase;
    type Error;
    fn run(&self, state: &mut S, ctx: &mut TickCtx<'_>) -> Result<(), Self::Error>;
}

/// Object-safe, `const`-constructible form of a [`System`]: its name, cadence, phase and a plain
/// function pointer that runs it. Arrays of these are the pipeline (ARCHITECTURE.md 5.9, 7.2).
pub struct SystemEntry<S, E> {
    pub name: &'static str,
    pub cadence: Cadence,
    pub phase: Phase,
    pub run: fn(&mut S, &mut TickCtx<'_>) -> Result<(), E>,
}

impl<S, E> Clone for SystemEntry<S, E> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<S, E> Copy for SystemEntry<S, E> {}

impl<S, E> core::fmt::Debug for SystemEntry<S, E> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SystemEntry")
            .field("name", &self.name)
            .field("cadence", &self.cadence)
            .field("phase", &self.phase)
            .finish_non_exhaustive()
    }
}

impl<S, E> SystemEntry<S, E> {
    /// Run the system once.
    pub fn call(&self, state: &mut S, ctx: &mut TickCtx<'_>) -> Result<(), E> {
        (self.run)(state, ctx)
    }
}

/// The error of a [`shared_entry`]: which system failed and its error text.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[error("system {system} failed: {message}")]
pub struct SystemError {
    pub system: String,
    pub message: String,
}

fn run_typed<S, T: System<S> + Default>(state: &mut S, ctx: &mut TickCtx<'_>) -> Result<(), T::Error> {
    T::default().run(state, ctx)
}

fn run_shared<S, T>(state: &mut S, ctx: &mut TickCtx<'_>) -> Result<(), SystemError>
where
    T: System<S> + Default,
    T::Error: core::fmt::Display,
{
    T::default()
        .run(state, ctx)
        .map_err(|e| SystemError { system: T::NAME.to_string(), message: e.to_string() })
}

/// Entry of system `T` keeping its own error type. `T` is a zero-sized `Default` struct.
pub const fn entry<S, T: System<S> + Default>() -> SystemEntry<S, T::Error> {
    SystemEntry { name: T::NAME, cadence: T::CADENCE, phase: T::PHASE, run: run_typed::<S, T> }
}

/// Entry of system `T` with its error mapped to [`SystemError`]: every system of a pipeline gets
/// the same entry type whatever its own error type.
pub const fn shared_entry<S, T>() -> SystemEntry<S, SystemError>
where
    T: System<S> + Default,
    T::Error: core::fmt::Display,
{
    SystemEntry { name: T::NAME, cadence: T::CADENCE, phase: T::PHASE, run: run_shared::<S, T> }
}

/// Why a pipeline array is malformed.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PipelineError {
    #[error("system name {0:?} appears twice")]
    DuplicateName(&'static str),
    #[error("system name {0:?} is empty")]
    EmptyName(&'static str),
    #[error("{later:?} (phase {later_phase}) is listed after {earlier:?} (phase {earlier_phase}) of the same cadence")]
    PhaseOrder { earlier: &'static str, earlier_phase: u8, later: &'static str, later_phase: u8 },
}

/// \[NEW\] Check a pipeline array: names non-empty and unique, and within one cadence the entries
/// are listed in non-decreasing phase (the array order is the run order).
pub fn check_pipeline<S, E>(entries: &[SystemEntry<S, E>]) -> Result<(), PipelineError> {
    let mut names = std::collections::BTreeSet::new();
    let mut last: BTreeMap<Cadence, (&'static str, Phase)> = BTreeMap::new();
    for e in entries {
        if e.name.is_empty() {
            return Err(PipelineError::EmptyName(e.name));
        }
        if !names.insert(e.name) {
            return Err(PipelineError::DuplicateName(e.name));
        }
        if let Some((n, p)) = last.get(&e.cadence) {
            if e.phase < *p {
                return Err(PipelineError::PhaseOrder { earlier: n, earlier_phase: p.0, later: e.name, later_phase: e.phase.0 });
            }
        }
        last.insert(e.cadence, (e.name, e.phase));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::EventBuf;
    use crate::gap::GapLog;

    #[test]
    fn lod_order_is_by_detail() {
        assert!(Lod::Scene > Lod::Active && Lod::Active > Lod::Background && Lod::Background > Lod::Statistical);
        assert!(Lod::Active >= Lod::Background && Lod::Background.is_materialised() && !Lod::Statistical.is_materialised());
    }

    #[test]
    fn cadence_table() {
        assert_eq!(Cadence::Minute.nominal(), Some(Span::minutes(1)));
        assert_eq!(Cadence::Day.nominal(), None);
        assert_eq!(Cadence::Year.nominal(), Some(Span::minutes(525_600)));
        assert_eq!(Cadence::Month.nominal(), Some(Span::minutes(43_800)));
        assert!(Cadence::Age7.nominal().is_some());
        assert_eq!(Cadence::Age9.nominal(), None);
        let ys: Vec<f64> = Cadence::ALL[1..].iter().map(|c| c.years()).collect();
        assert_eq!(ys, vec![1.0 / 525_600.0, 1.0 / 8_760.0, 1.0 / 365.0, 1.0 / 12.0, 1.0, 10.0, 1e3, 1e5, 1e7, 1e9]);
        assert_eq!(Cadence::Minute.tier(), Some(0));
        assert_eq!(Cadence::Age9.tier(), Some(9));
    }

    #[test]
    fn agenda_ordering() {
        let mut a: Agenda<&str> = Agenda::new();
        a.push(Instant::at_minute(5), Phase(1), 9, "c");
        a.push(Instant::at_minute(5), Phase(0), 10, "b");
        a.push(Instant::at_minute(3), Phase(7), 1, "a");
        a.push(Instant::at_minute(5), Phase(1), 2, "b2");
        assert_eq!(a.push(Instant::at_minute(9), Phase(0), 0, "x"), None);
        assert_eq!(a.push(Instant::at_minute(9), Phase(0), 0, "y"), Some("x"));
        assert_eq!(a.next_time(), Some(Instant::at_minute(3)));
        let mut order = Vec::new();
        while let Some((_, _, _, v)) = a.pop_due(Instant::at_minute(5)) {
            order.push(v);
        }
        assert_eq!(order, vec!["a", "b", "b2", "c"]);
        assert_eq!(a.len(), 1);
        assert_eq!(a.cancel(Instant::at_minute(9), Phase(0), 0), Some("y"));
        let mut b: Agenda<u8> = Agenda::new();
        b.push(Instant::at_minute(1), Phase(2), 3, 4);
        let j = serde_json::to_string(&b).unwrap();
        assert_eq!(j, "[[{\"minute\":1},2,3,4]]");
        assert_eq!(serde_json::from_str::<Agenda<u8>>(&j).unwrap(), b);
    }

    #[test]
    fn boundaries_split_invariance() {
        let origin = Instant::at_minute(7);
        let step = Span::minutes(60);
        let whole: Vec<_> = boundaries(origin, step, Instant::at_minute(0), Instant::at_minute(10_000)).collect();
        assert_eq!(whole.first(), Some(&Instant::at_minute(7)));
        assert!(whole.iter().all(|t| (t.minute().0 - 7) % 60 == 0));
        for cuts in [vec![0, 7, 8, 67, 10_000], vec![0, 1, 2, 3, 5000, 10_000], vec![0, 6, 9_999, 10_000]] {
            let mut parts = Vec::new();
            for w in cuts.windows(2) {
                parts.extend(boundaries(origin, step, Instant::at_minute(w[0]), Instant::at_minute(w[1])));
            }
            assert_eq!(parts, whole, "{cuts:?}");
        }
        assert_eq!(boundaries(origin, Span::ZERO, Instant::ZERO, Instant::at_minute(100)).count(), 0);
        assert_eq!(boundaries(origin, step, Instant::at_minute(100), Instant::at_minute(50)).count(), 0);
        // before the origin too
        let neg: Vec<_> = boundaries(origin, step, Instant::at_minute(-200), Instant::at_minute(0)).collect();
        assert_eq!(neg, vec![Instant::at_minute(-173), Instant::at_minute(-113), Instant::at_minute(-53)]);
    }

    #[derive(Default)]
    struct Count;
    impl System<u32> for Count {
        const NAME: &'static str = "test.count";
        const CADENCE: Cadence = Cadence::Hour;
        const PHASE: Phase = Phase(0);
        type Error = core::convert::Infallible;
        fn run(&self, state: &mut u32, ctx: &mut TickCtx<'_>) -> Result<(), Self::Error> {
            *state += (ctx.dt().as_minutes_floor() / 60) as u32;
            Ok(())
        }
    }

    #[derive(Default)]
    struct Fail;
    impl System<u32> for Fail {
        const NAME: &'static str = "test.fail";
        const CADENCE: Cadence = Cadence::Hour;
        const PHASE: Phase = Phase(3);
        type Error = String;
        fn run(&self, state: &mut u32, _: &mut TickCtx<'_>) -> Result<(), String> {
            if *state > 5 {
                Err(format!("too big: {state}"))
            } else {
                Ok(())
            }
        }
    }

    /// Systems with different error types in one const, ordered array.
    const PIPELINE: &[SystemEntry<u32, SystemError>] = &[shared_entry::<u32, Count>(), shared_entry::<u32, Fail>()];
    const TYPED: SystemEntry<u32, core::convert::Infallible> = entry::<u32, Count>();

    #[test]
    fn const_pipeline_of_entries() {
        assert_eq!(check_pipeline(PIPELINE), Ok(()));
        assert_eq!(PIPELINE.iter().map(|e| e.name).collect::<Vec<_>>(), vec!["test.count", "test.fail"]);
        assert_eq!(TYPED.phase, Phase(0));
        let mut ev = EventBuf::new();
        let mut gaps = GapLog::default();
        let mut s = 0u32;
        let mut ctx = TickCtx {
            from: Instant::ZERO,
            now: Instant::at_minute(600),
            epoch: Epoch::default(),
            rng: crate::rng::Stream::root(crate::id::WorldSeed(1)),
            events: &mut ev,
            gaps: &mut gaps,
        };
        let mut results = Vec::new();
        for e in PIPELINE {
            results.push(e.call(&mut s, &mut ctx));
        }
        assert_eq!(s, 10);
        assert_eq!(results[0], Ok(()));
        assert_eq!(results[1], Err(SystemError { system: "test.fail".into(), message: "too big: 10".into() }));
        assert_eq!(TYPED.call(&mut s, &mut ctx), Ok(()));
        assert_eq!(s, 20);
        // malformed pipelines
        let dup = [shared_entry::<u32, Count>(), shared_entry::<u32, Count>()];
        assert_eq!(check_pipeline(&dup), Err(PipelineError::DuplicateName("test.count")));
        let back = [shared_entry::<u32, Fail>(), shared_entry::<u32, Count>()];
        assert!(matches!(check_pipeline(&back), Err(PipelineError::PhaseOrder { .. })));
    }

    #[test]
    fn system_runs_over_boundaries() {
        let mut ev = EventBuf::new();
        let mut gaps = GapLog::default();
        let mut s = 0u32;
        let step = Count::CADENCE.nominal().unwrap();
        let mut prev = Instant::ZERO;
        for b in boundaries(Instant::ZERO, step, Instant::ZERO, Instant::at_minute(600)) {
            let mut ctx = TickCtx {
                from: prev,
                now: b,
                epoch: Epoch::default(),
                rng: crate::rng::Stream::root(crate::id::WorldSeed(1)),
                events: &mut ev,
                gaps: &mut gaps,
            };
            Count.run(&mut s, &mut ctx).unwrap();
            prev = b;
        }
        assert_eq!(s, 10);
        assert_eq!(Count::NAME, "test.count");
    }
}
