//! The laws of matter for the food of larders and stalls (`MatterOracle`). It is the same thing `lump` under the same book as
//! every single thing in the world; a lot lies as so many pieces apart.
//!
//! Far from the character food is kept by curves: one piece of the size of the make-up table runs once in still air of a few
//! temperatures and dampnesses, and lots are read off between them. **A curve is a function of the book, the make-up table and
//! its key and of nothing else**, and its points stand at fixed hours. So it is no state, is not saved, and gives the same
//! numbers whoever asks first.
use super::air::{air_around, full_kpa, medium, water_boils_k, Cell};
use super::{above_traces, add_all, fire, glows, run_through, Laid, COOKED, HOT_K};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use we_contracts::env::PlacePhysics;
use we_contracts::larder::Lot;
use we_contracts::lump::{Grain, Lump, Shape, Stuff};
use we_contracts::makeup;
use we_core::math;
use we_core::time::{Instant, Span};
use we_core::units::ZERO_CELSIUS_K;
use we_laws::thing::Thing;
use we_laws::{Around, Book, LawsError};
use we_sim::oracles::{Fate, MatterOracle, RoomAir};
use we_sim::sky::INDOOR_WIND_M_S;

const WATER: &str = "water";
const FROZEN: &str = "frozen_water";
const STEAM: &str = "steam";
const GERMS: &str = "germs";
const GERM_REMAINS: &str = "germ_remains";

/// No more than this is run at once, kg: of a larger lot a share of the pieces runs, and the rest goes as they do.
const MOST_RUN_KG: f64 = 50.0;

/// Steps of temperature between curves, K.
const STEP_K: f64 = 5.0;
/// The dampnesses that have curves, as shares of full vapour.
const DAMPS: [f64; 4] = [0.1, 0.4, 0.7, 1.0];
/// Steps of pressure: each a tenth more than the one before.
const STEP_PRESS: f64 = 1.1;
/// Steps of the heat capacity of air, J/(kg K).
const STEP_CP: f64 = 10.0;
/// Steps of gravity in a m/s2.
const G_STEPS: f64 = 100.0;
/// A curve has a point every 6 h for 7 days, then every 30 days.
const FINE_H: i64 = 6;
const FINE_POINTS: usize = 28;
const COARSE_H: i64 = 720;
/// Points of a curve, about 20 years. What is older stands as at the last of them \[unverified\].
const MOST_POINTS: usize = FINE_POINTS + 244;
/// A lot is where it was on its curve while its germs are those of the curve but for this share \[unverified\].
const GERMS_FIT: f64 = 0.1;

/// Over the asked temperature, K, so that the inside is that hot for sure.
const OVER_K: f64 = 2.0;
/// The first guess for a time of cooking, how exactly it is found, and beyond what nobody cooks, s.
const FIRST_S: f64 = 60.0;
const FIND_S: f64 = 10.0;
const MOST_COOKED_S: f64 = 86_400.0;

/// A lot whose moisture is below this share of that of fresh food burns as dry \[unverified\].
const DRY_PART: f64 = 0.5;

/// Air as the curves know it, in whole steps.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct AirKey {
    /// Hundredths of a m/s2.
    g: i32,
    press: i32,
    /// Thousandths, by volume.
    o2: i32,
    /// J/(kg K).
    r_dry: i32,
    cp: i32,
}

impl AirKey {
    /// None without air.
    fn of(place: &PlacePhysics) -> Option<AirKey> {
        if !(place.pressure_bar > 0.0) {
            return None;
        }
        let whole = |x: f64| math::round_half_even(x) as i32;
        Some(AirKey {
            g: whole(place.gravity_ms2 * G_STEPS),
            press: whole(math::ln(place.pressure_bar) / math::ln(STEP_PRESS)),
            o2: whole(1000.0 * place.o2_bar / place.pressure_bar),
            r_dry: whole(place.r_dry),
            cp: whole(place.cp_j_kg_k / STEP_CP),
        })
    }

    fn place(&self) -> PlacePhysics {
        let pressure_bar = math::powf(STEP_PRESS, f64::from(self.press));
        PlacePhysics {
            gravity_ms2: f64::from(self.g) / G_STEPS,
            pressure_bar,
            o2_bar: pressure_bar * f64::from(self.o2) / 1000.0,
            r_dry: f64::from(self.r_dry),
            cp_j_kg_k: f64::from(self.cp) * STEP_CP,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct CurveKey {
    spec: String,
    /// Heated through: it starts without living germs, and those of the air settle on it.
    clean: bool,
    /// Whether there is life in the air.
    life: bool,
    /// Temperature in steps of `STEP_K`.
    k5: i32,
    /// Index into `DAMPS`.
    damp: usize,
    air: AirKey,
}

/// A curve at one hour: everything in kg per kg of fresh food.
struct Point {
    kg: BTreeMap<String, f64>,
    /// What the air gained up to then.
    gained: BTreeMap<String, f64>,
    /// Living germs as a share of the mass.
    germs: f64,
}

/// What a piece of food becomes in air that stays the same.
struct Curve {
    /// The piece as it was laid down.
    fresh: Lump,
    /// The piece at the last point: who has it works the next ones out, and nobody reads a known point through it.
    laid: Mutex<Laid>,
    /// As far as the curve was asked for.
    points: Mutex<Vec<Arc<Point>>>,
}

fn hour_of(point: usize) -> f64 {
    let fine = point.min(FINE_POINTS) as i64 * FINE_H;
    let coarse = point.saturating_sub(FINE_POINTS) as i64 * COARSE_H;
    (fine + coarse) as f64
}

/// The last point at or before an hour, and the way from there to the next, 0..1.
fn point_at(h: f64) -> (usize, f64) {
    let fine_end = hour_of(FINE_POINTS);
    let x = if h < fine_end {
        h.max(0.0) / FINE_H as f64
    } else {
        FINE_POINTS as f64 + (h - fine_end) / COARSE_H as f64
    };
    let x = x.min(MOST_POINTS as f64);
    let i = math::floor(x);
    (i as usize, x - i)
}

impl Curve {
    fn new(book: &Arc<Book>, thing: &Thing, key: &CurveKey) -> Result<Curve, LawsError> {
        let kelvin = f64::from(key.k5) * STEP_K;
        let mut fresh = fresh_piece(&key.spec, kelvin)
            .ok_or_else(|| LawsError::why(format!("nobody knows a piece of {}", key.spec)))?;
        if key.clean {
            if let Some(dead) = fresh.stuff.remove(GERMS) {
                *fresh.stuff.entry(GERM_REMAINS.into()).or_default() += dead;
            }
        }
        let damp = DAMPS.get(key.damp).copied().unwrap_or(1.0);
        let vapour = damp * full_kpa(kelvin);
        let around = air_around(kelvin, vapour, INDOOR_WIND_M_S, &key.air.place(), key.life);
        let laid = Laid::new(book, thing, &fresh, &around, false)?;
        Ok(Curve {
            laid: Mutex::new(laid),
            points: Mutex::default(),
            fresh,
        })
    }

    fn points(&self) -> MutexGuard<'_, Vec<Arc<Point>>> {
        self.points.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn point(&self, book: &Book, i: usize) -> Result<Arc<Point>, LawsError> {
        let i = i.min(MOST_POINTS);
        if let Some(known) = self.points().get(i) {
            return Ok(known.clone());
        }
        let mut laid = self.laid.lock().unwrap_or_else(PoisonError::into_inner);
        // Only who has the piece adds points.
        let known = self.points().len();
        for n in known..=i {
            laid.world.run_to(Span::hours(hour_of(n) as i64).as_ms())?;
            let (lump, gained) = laid.clone().take_out(book, &self.fresh)?;
            let per = self.fresh.kg();
            let shares = |s: &Stuff| -> BTreeMap<String, f64> {
                s.iter().map(|(k, x)| (k.clone(), x.kg() / per)).collect()
            };
            let point = Point {
                kg: shares(&lump.stuff),
                gained: shares(&gained),
                germs: germ_share(&lump),
            };
            self.points().push(Arc::new(point));
        }
        self.points()
            .get(i)
            .cloned()
            .ok_or_else(|| LawsError::why("a curve has no such point"))
    }
}

/// One fresh piece of a food, as people sell it.
fn fresh_piece(spec: &str, kelvin: f64) -> Option<Lump> {
    let kg = makeup::of(spec)?.unit_kg?.min(MOST_RUN_KG);
    Lump::of_spec(spec, kg, Some(kelvin), Instant::at_minute(0))
}

/// Whether a curve can tell a lot; else the laws tell this one lot, which takes them long (`KernelMatter::keep`).
pub(crate) fn has_curve(lot: &Lot) -> bool {
    let known = makeup::of(lot.spec.as_str()).is_some_and(|m| m.unit_kg.is_some());
    known && lot.lump.marks.iter().all(|m| m == COOKED)
}

fn germ_share(lump: &Lump) -> f64 {
    let kg = lump.kg();
    if kg > 0.0 {
        lump.of(GERMS) / kg
    } else {
        0.0
    }
}

/// The mean by weights: that of the logarithms when all are above 0, for what grows and dries does so by ratios.
fn mean(rows: &[(f64, f64)]) -> f64 {
    if rows.iter().all(|(_, x)| *x > 0.0) {
        math::exp(rows.iter().map(|(w, x)| w * math::ln(*x)).sum())
    } else {
        rows.iter().map(|(w, x)| w * x).sum()
    }
}

/// The curves around the air of a lot, each with its weight.
struct Between<'a> {
    book: &'a Book,
    curves: Vec<(f64, Arc<Curve>)>,
}

/// What the curves say of an hour.
struct Told {
    kg: BTreeMap<String, f64>,
    gained: BTreeMap<String, f64>,
}

impl Between<'_> {
    /// Brings the curves up to a point, side by side: each is a function of its key alone, so nothing but the time it takes
    /// hangs on who runs. A fault is told by who reads the point.
    fn grow(&self, i: usize) {
        let i = i.min(MOST_POINTS);
        let lacks = |c: &&Arc<Curve>| c.points().len() <= i;
        let short: Vec<&Arc<Curve>> = self.curves.iter().map(|(_, c)| c).filter(lacks).collect();
        if let Some((_, others)) = short.split_first().filter(|(_, o)| !o.is_empty()) {
            std::thread::scope(|scope| {
                for c in others {
                    scope.spawn(|| drop(c.point(self.book, i)));
                }
                drop(short[0].point(self.book, i));
            });
        }
    }

    fn germs(&self, i: usize) -> Result<f64, LawsError> {
        self.grow(i);
        let rows = self.curves.iter();
        let rows = rows.map(|(w, c)| Ok((*w, c.point(self.book, i)?.germs)));
        Ok(mean(&rows.collect::<Result<Vec<_>, LawsError>>()?))
    }

    fn germs_at(&self, h: f64) -> Result<f64, LawsError> {
        let (i, way) = point_at(h);
        let from = self.germs(i)?;
        if way > 0.0 {
            Ok(mean(&[(1.0 - way, from), (way, self.germs(i + 1)?)]))
        } else {
            Ok(from)
        }
    }

    /// The points around an hour, each with its weight.
    fn points_at(&self, h: f64) -> Result<Vec<(f64, Arc<Point>)>, LawsError> {
        let (i, way) = point_at(h);
        self.grow(if way > 0.0 { i + 1 } else { i });
        let mut rows = Vec::with_capacity(2 * self.curves.len());
        for (w, c) in &self.curves {
            rows.push((w * (1.0 - way), c.point(self.book, i)?));
            if way > 0.0 {
                rows.push((w * way, c.point(self.book, i + 1)?));
            }
        }
        Ok(rows)
    }

    fn at(&self, h: f64) -> Result<Told, LawsError> {
        let rows = self.points_at(h)?;
        let kinds = |of: fn(&Point) -> &BTreeMap<String, f64>| -> BTreeSet<&String> {
            rows.iter().flat_map(|(_, p)| of(p).keys()).collect()
        };
        let mut told = Told {
            kg: BTreeMap::new(),
            gained: BTreeMap::new(),
        };
        for kind in kinds(|p| &p.kg) {
            let row = rows
                .iter()
                .map(|(w, p)| (*w, p.kg.get(kind).copied().unwrap_or(0.0)));
            told.kg.insert(kind.clone(), mean(&row.collect::<Vec<_>>()));
        }
        for kind in kinds(|p| &p.gained) {
            let row = rows
                .iter()
                .map(|(w, p)| w * p.gained.get(kind).copied().unwrap_or(0.0));
            told.gained.insert(kind.clone(), row.sum());
        }
        Ok(told)
    }

    /// The hour of the curves at which a lot stands: where it was, while its germs say the same; else where the germs of the
    /// curves have grown to its own; and where they do not grow, its age.
    fn entry(&self, lot: &Lot) -> Result<f64, LawsError> {
        let share = germ_share(&lot.lump);
        let fits = |x: f64| (x - share).abs() <= GERMS_FIT * share;
        if let Some(h) = lot.along_h {
            if fits(self.germs_at(h)?) {
                return Ok(h);
            }
        }
        let age_h = lot.lump.aged_to.since(lot.lump.born).as_seconds_f64() / 3600.0;
        let mut before = self.germs(0)?;
        let mut next = self.germs(1)?;
        if next <= before {
            return Ok(age_h);
        }
        if share <= before {
            return Ok(0.0);
        }
        for i in 1..=MOST_POINTS {
            let (from, to) = (hour_of(i - 1), hour_of(i));
            if next >= share {
                let way = if before > 0.0 {
                    math::ln(share / before) / math::ln(next / before)
                } else {
                    share / next
                };
                return Ok(from + (to - from) * way.clamp(0.0, 1.0));
            }
            let after = self.germs(i + 1)?;
            if after <= next {
                return Ok(to);
            }
            before = next;
            next = after;
        }
        Ok(hour_of(MOST_POINTS))
    }
}

/// kg as grains; a number that is none is a fault of the laws.
fn grains(kg: f64) -> Result<Grain, LawsError> {
    Grain::from_kg(kg).ok_or_else(|| LawsError::why(format!("{kg} kg of a lot")))
}

/// Puts a mass in; nothing, or less than nothing, is no row.
fn put(to: &mut Stuff, kind: &str, x: Grain) {
    if x > Grain::ZERO {
        to.insert(kind.to_string(), x);
    }
}

/// What is missing to the grain between what was, what is and what the air gained is steam.
fn close(was: &Stuff, is: &Stuff, gained: &mut Stuff) {
    let all = |s: &Stuff| s.values().copied().sum::<Grain>();
    let missing = all(was) - all(is) - all(gained);
    if missing != Grain::ZERO {
        add_all(gained, &Stuff::from([(STEAM.to_string(), missing)]));
    }
}

/// So many pieces of a lot as one lump that lies apart.
fn pieces_of(lot: &Lot, share: f64) -> Lump {
    let mut lump = lot.lump.clone();
    if share < 1.0 {
        for x in lump.stuff.values_mut() {
            *x = x.part(share);
        }
        lump.stuff.retain(|_, x| *x > Grain::ZERO);
    }
    lump.shape = lump.shape.many(lot.pieces * share);
    lump
}

/// Is a lump water and nothing else but the life in it? Such a one gets no hotter than water boils: then it goes off as
/// steam, and nothing stays that could get hotter.
fn boils_away(lump: &Lump) -> bool {
    let mut kinds = lump.stuff.keys().map(|kind| kind.as_str());
    kinds.all(|kind| [WATER, FROZEN, GERMS, GERM_REMAINS].contains(&kind))
}

/// Runs all pieces of a lot from `from` through these rows. The lump keeps its stamp and the form of one piece.
pub(super) fn run_lot(
    book: &Arc<Book>,
    thing: &Thing,
    lot: &Lot,
    from: Instant,
    cells: &[Cell],
) -> Result<(Lump, Stuff), LawsError> {
    let (share, part) = part_of(lot);
    let (next, gained) = run_through(book, thing, &part, from, cells)?;
    whole_of(lot, share, &part, next, gained)
}

/// The part of a lot that is run for the whole, and its share.
fn part_of(lot: &Lot) -> (f64, Lump) {
    let kg = lot.lump.kg();
    let share = if kg > MOST_RUN_KG {
        MOST_RUN_KG / kg
    } else {
        1.0
    };
    (share, pieces_of(lot, share))
}

/// What becomes of a lot when this becomes of a part of it.
fn whole_of(
    lot: &Lot,
    share: f64,
    part: &Lump,
    next: Lump,
    mut gained: Stuff,
) -> Result<(Lump, Stuff), LawsError> {
    let skin_m2 = part.shape.skin_m2;
    // What burnt has less skin, and each of its pieces too.
    let burnt = if skin_m2 > 0.0 {
        next.shape.skin_m2 / skin_m2
    } else {
        1.0
    };
    let one = lot.lump.shape;
    let mut out = Lump {
        shape: Shape {
            skin_m2: one.skin_m2 * burnt,
            ..one
        },
        ..next
    };
    if share < 1.0 {
        let mut all = Stuff::new();
        let kinds: BTreeSet<&String> = lot.lump.stuff.keys().chain(out.stuff.keys()).collect();
        for kind in kinds {
            let of = |s: &Stuff| s.get(kind).copied().unwrap_or_default();
            let more = grains((of(&out.stuff) - of(&part.stuff)).kg() / share)?;
            put(&mut all, kind, of(&lot.lump.stuff) + more);
        }
        for x in gained.values_mut() {
            *x = grains(x.kg() / share)?;
        }
        out.stuff = all;
        close(&lot.lump.stuff, &out.stuff, &mut gained);
    }
    Ok((out, gained))
}

/// All pieces of a lot over a fire that does not set them alight, run on bit by bit: cutting a run changes no bit of it.
struct Along {
    laid: Option<Laid>,
    ms: i64,
}

impl Along {
    fn new(of: &KernelMatter, lot: &Lot, around: &Around) -> Along {
        let (_, part) = part_of(lot);
        let calm = !(glows(&part) || part.dry_kg() > 0.0 && around.kelvin > HOT_K)
            && !above_traces(&part.stuff).0.is_empty();
        let laid = calm.then(|| Laid::new(&of.book, &of.lump, &part, around, false).ok());
        Along {
            laid: laid.flatten(),
            ms: 0,
        }
    }

    /// On to so many seconds from the beginning. What goes wrong here goes wrong again for who runs it all at once.
    fn run_to(&mut self, seconds: f64) {
        let Ok(to) = Span::from_seconds_f64(seconds).map(Span::as_ms) else {
            return;
        };
        if self
            .laid
            .as_mut()
            .is_some_and(|l| l.world.run_to(to).is_err())
        {
            self.laid = None;
        }
        self.ms = to;
    }
}

/// A lot that was run in one surrounding up to `ms`, for who runs it on: who asks how long it cooks cooks it next, and who looks
/// at a dish that cools looks again.
struct Begun {
    lot: Lot,
    around: Around,
    ms: i64,
    laid: Laid,
}

/// So many of them are kept. What ran for less than `SHORT` is soon run anew (so long he sniffs at a food), and what ran on for
/// less than `BIT` soon runs on again.
const MOST_BEGUN: usize = 64;
const SHORT: Span = Span(660_000);
const BIT: Span = Span(300_000);

/// Runs both at once.
fn beside<A, B: Send>(one: impl FnOnce() -> A, other: impl FnOnce() -> B + Send) -> (A, B) {
    std::thread::scope(|scope| {
        let other = scope.spawn(other);
        let one = one();
        let other = other.join();
        (one, other.unwrap_or_else(|e| std::panic::resume_unwind(e)))
    })
}

/// The key of a burning: what of a kg is left after so many minutes.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct BurntKey {
    spec: String,
    dry: bool,
    air: AirKey,
    minutes: i64,
}

/// What a burning room leaves of a food.
struct Left {
    /// Of each kind that a fresh piece has, the share that is left.
    share: BTreeMap<String, f64>,
    /// Of the other kinds, kg for a kg of food.
    made: BTreeMap<String, f64>,
    /// What the air gained, kg for a kg of food.
    gained: BTreeMap<String, f64>,
    /// The share that is left of all that can burn.
    burnable: f64,
    /// The form of a piece: its skin for that of a fresh one.
    skin: f64,
}

/// What is worked out once, by whoever asks first; the others wait for him.
type Once<T> = Arc<OnceLock<Result<T, LawsError>>>;

/// A question and its answer, once there is one.
pub(super) type Asked<Q, A> = Arc<(Q, OnceLock<A>)>;

/// The last questions, the newest behind, each answered by a function of itself alone. Who asks while another works it out
/// waits for him.
#[derive(Debug)]
pub(super) struct Memo<Q, A>(Mutex<VecDeque<Asked<Q, A>>>);

impl<Q, A> Default for Memo<Q, A> {
    fn default() -> Self {
        Memo(Mutex::default())
    }
}

impl<Q: PartialEq, A: Clone> Memo<Q, A> {
    /// The place of a question that was asked before.
    pub(super) fn asked(&self, is_it: impl Fn(&Q) -> bool) -> Option<Asked<Q, A>> {
        let all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let known = all.iter().find(|e| is_it(&e.0)).cloned();
        known
    }

    pub(super) fn of(
        &self,
        is_it: impl Fn(&Q) -> bool,
        new: impl Fn() -> Q,
        work: impl FnOnce() -> A,
    ) -> A {
        let row = {
            let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            let known = all.iter().find(|e| is_it(&e.0)).cloned();
            known.unwrap_or_else(|| {
                let row = Arc::new((new(), OnceLock::new()));
                all.push_back(row.clone());
                if all.len() > MOST_EXACT {
                    all.pop_front();
                }
                row
            })
        };
        row.1.get_or_init(work).clone()
    }
}

/// So many exact answers are kept: those of the lots that one household deals with and looks at in an hour.
const MOST_EXACT: usize = 512;

/// The kernel behind the trait that the simulation asks. It has the book and the thing `lump` of the described world.
pub(crate) struct KernelMatter {
    book: Arc<Book>,
    lump: Thing,
    curves: Mutex<BTreeMap<CurveKey, Once<Arc<Curve>>>>,
    burnt: Mutex<BTreeMap<BurntKey, Arc<Left>>>,
    /// What became of a lot in these cells.
    exact: Memo<(Lot, Vec<(RoomAir, Span)>), Result<Fate, String>>,
    /// How long a lot takes over this fire until it is so hot.
    hot: Memo<(Lot, String, RoomAir, f64), Option<f64>>,
    /// What became of a lot that was so long over this fire, s.
    heated: Memo<(Lot, String, RoomAir, f64), Result<Fate, String>>,
    /// The last runs that somebody may go on with, the newest behind.
    begun: Mutex<VecDeque<Arc<Begun>>>,
}

impl KernelMatter {
    pub(crate) fn new(book: Arc<Book>, lump: Thing) -> KernelMatter {
        KernelMatter {
            book,
            lump,
            curves: Mutex::default(),
            burnt: Mutex::default(),
            exact: Memo::default(),
            hot: Memo::default(),
            heated: Memo::default(),
            begun: Mutex::default(),
        }
    }

    /// A lot over a fire for so long (`heat`).
    fn over_for(&self, lot: &Lot, way: &str, air: &RoomAir, seconds: f64) -> Result<Fate, String> {
        let around = self.over(way, air)?;
        let long = Span::from_seconds_f64(seconds).map_err(|e| e.to_string())?;
        if long.is_negative() {
            return Err(format!("{seconds} s cannot be heated"));
        }
        let run = self.run_on(lot, around, long);
        let (lump, gained) = run.map_err(|e| e.to_string())?;
        Ok(Fate {
            lump,
            along_h: None,
            gained,
        })
    }

    fn curve(&self, key: CurveKey) -> Result<Arc<Curve>, LawsError> {
        let place = {
            let mut all = self.curves.lock().unwrap_or_else(PoisonError::into_inner);
            match all.get(&key) {
                Some(known) => known.clone(),
                None => all.entry(key.clone()).or_default().clone(),
            }
        };
        // Laid down with the table open to others.
        let new = || Curve::new(&self.book, &self.lump, &key).map(Arc::new);
        place.get_or_init(new).clone()
    }

    /// The curves around an air. None: no curve tells this lot.
    fn curves_for(&self, lot: &Lot, air: &RoomAir) -> Result<Option<Between<'_>>, LawsError> {
        let spec = lot.spec.as_str();
        let Some(air_key) = AirKey::of(&air.place).filter(|_| has_curve(lot)) else {
            return Ok(None);
        };
        let x = air.kelvin / STEP_K;
        let k5 = math::floor(x);
        let full = full_kpa(air.kelvin);
        let damp = (air.vapour_kpa / full).clamp(DAMPS[0], DAMPS[DAMPS.len() - 1]);
        if !(x.is_finite() && k5 >= 1.0 && damp.is_finite()) {
            return Ok(None);
        }
        let upper = DAMPS.iter().position(|d| *d >= damp).unwrap_or(1).max(1);
        let wet = (damp - DAMPS[upper - 1]) / (DAMPS[upper] - DAMPS[upper - 1]);
        let warm = x - k5;
        let mut curves = Vec::with_capacity(4);
        for (k5, w) in [(k5 as i32, 1.0 - warm), (k5 as i32 + 1, warm)] {
            for (damp, v) in [(upper - 1, 1.0 - wet), (upper, wet)] {
                // A curve without weight is not worked out.
                if w * v > 0.0 {
                    let key = CurveKey {
                        spec: spec.to_string(),
                        clean: lot.lump.has(COOKED),
                        life: air.life,
                        k5,
                        damp,
                        air: air_key,
                    };
                    curves.push((w * v, self.curve(key)?));
                }
            }
        }
        Ok(Some(Between {
            book: &self.book,
            curves,
        }))
    }

    fn keep_by(
        &self,
        curves: &Between<'_>,
        lot: &Lot,
        air: &RoomAir,
        long: Span,
    ) -> Result<Fate, LawsError> {
        let from_h = curves.entry(lot)?;
        let to_h = from_h + long.as_seconds_f64() / 3600.0;
        let (a, b) = (curves.at(from_h)?, curves.at(to_h)?);
        let of = |m: &BTreeMap<String, f64>, kind: &str| m.get(kind).copied().unwrap_or(0.0);
        // kg of fresh food of which the lot is the rest.
        let left: f64 = a.kg.values().sum();
        let fresh_kg = if left > 0.0 {
            lot.lump.kg() / left
        } else {
            0.0
        };
        // What dries, rots or is eaten goes by its share; what is made comes by the mass of the food.
        let next = |old: Grain, a: f64, b: f64| -> Result<Grain, LawsError> {
            Ok(if b <= a {
                if a > 0.0 {
                    old.part(b / a)
                } else {
                    old
                }
            } else {
                old + grains((b - a) * fresh_kg)?
            })
        };
        let mut stuff = Stuff::new();
        let kinds: BTreeSet<&String> = lot.lump.stuff.keys().chain(b.kg.keys()).collect();
        for kind in kinds {
            if kind != WATER && kind != FROZEN {
                let old = lot.lump.stuff.get(kind).copied().unwrap_or_default();
                put(
                    &mut stuff,
                    kind,
                    next(old, of(&a.kg, kind), of(&b.kg, kind))?,
                );
            }
        }
        // Water and ice are one; how much of it is ice the air says.
        let water = |m: &BTreeMap<String, f64>| of(m, WATER) + of(m, FROZEN);
        let old = |kind: &str| lot.lump.stuff.get(kind).copied().unwrap_or_default();
        let wet = next(old(WATER) + old(FROZEN), water(&a.kg), water(&b.kg))?;
        let ice = if water(&b.kg) > 0.0 {
            wet.part(of(&b.kg, FROZEN) / water(&b.kg))
        } else {
            Grain::ZERO
        };
        put(&mut stuff, FROZEN, ice);
        put(&mut stuff, WATER, wet - ice);

        let mut gained = Stuff::new();
        let gases: BTreeSet<&String> = a.gained.keys().chain(b.gained.keys()).collect();
        for kind in gases {
            let x = grains((of(&b.gained, kind) - of(&a.gained, kind)) * fresh_kg)?;
            if x != Grain::ZERO {
                gained.insert(kind.clone(), x);
            }
        }
        close(&lot.lump.stuff, &stuff, &mut gained);
        Ok(Fate {
            lump: Lump {
                stuff,
                kelvin: Some(air.kelvin),
                aged_to: lot.lump.aged_to + long,
                ..lot.lump.clone()
            },
            along_h: Some(to_h),
            gained,
        })
    }

    fn begin(&self, run: Begun) {
        let mut all = self.begun.lock().unwrap_or_else(PoisonError::into_inner);
        all.push_back(Arc::new(run));
        if all.len() > MOST_BEGUN {
            all.pop_front();
        }
    }

    /// What becomes of a lot in one surrounding, as `run_lot` gives it: on from where it was run to before, for cutting a run
    /// changes no bit of it.
    fn run_on(&self, lot: &Lot, around: Around, long: Span) -> Result<(Lump, Stuff), LawsError> {
        let ms = long.as_ms();
        let before = {
            let all = self.begun.lock().unwrap_or_else(PoisonError::into_inner);
            let is_it = |b: &&Arc<Begun>| b.ms <= ms && b.lot == *lot && b.around == around;
            all.iter().filter(is_it).max_by_key(|b| b.ms).cloned()
        };
        let (done, laid) = match &before {
            Some(b) => (b.ms, Some(b.laid.clone())),
            None => (0, Along::new(self, lot, &around).laid),
        };
        let Some(mut laid) = laid.filter(|_| ms > 0) else {
            let from = lot.lump.aged_to;
            let until = from + long;
            return run_lot(&self.book, &self.lump, lot, from, &[Cell { until, around }]);
        };
        laid.world.run_to(ms)?;
        if ms >= SHORT.as_ms() && ms - done >= BIT.as_ms() {
            self.begin(Begun {
                lot: lot.clone(),
                around,
                ms,
                laid: laid.clone(),
            });
        }
        let (share, part) = part_of(lot);
        let (next, more) = laid.take_out(&self.book, &part)?;
        let mut gained = Stuff::new();
        add_all(&mut gained, &more);
        whole_of(lot, share, &part, next, gained)
    }

    /// Runs a lot through its cells by the kernel (`keep_exactly`).
    fn run_cells(&self, lot: &Lot, cells: &[(RoomAir, Span)]) -> Result<Fate, String> {
        let from = lot.lump.aged_to;
        let mut until = from;
        let mut rows = Vec::with_capacity(cells.len());
        for (air, long) in cells {
            if !(*long > Span::ZERO) {
                continue;
            }
            until = until + *long;
            rows.push(Cell {
                until,
                around: air_around(air.kelvin, air.vapour_kpa, air.wind, &air.place, air.life),
            });
        }
        let run = match rows.as_slice() {
            [one] => self.run_on(lot, one.around.clone(), one.until.since(from)),
            _ => run_lot(&self.book, &self.lump, lot, from, &rows),
        };
        let (lump, gained) = run.map_err(|e| e.to_string())?;
        Ok(Fate {
            lump: Lump {
                aged_to: until,
                ..lump
            },
            along_h: None,
            gained,
        })
    }

    /// How long a lot takes over a fire until each piece is so hot (`seconds_to`).
    fn time_to(&self, lot: &Lot, way: &str, air: &RoomAir, kelvin: f64) -> Option<f64> {
        let around = self.over(way, air).ok()?;
        let hottest = match boils_away(&lot.lump) {
            true => around.kelvin.min(water_boils_k(&air.place)),
            false => around.kelvin,
        };
        if !(hottest > kelvin && lot.pieces > 0.0) {
            return None;
        }
        // Where it gets hardly hotter than asked, it does not get much over that.
        let aim = (kelvin + OVER_K).min(0.5 * (kelvin + hottest));
        if lot.lump.kelvin.is_some_and(|k| k >= aim) {
            return Some(0.0);
        }
        let most = MOST_RUN_KG / lot.lump.kg();
        let one = pieces_of(lot, (1.0 / lot.pieces).min(most).min(1.0));
        if one.stuff.is_empty() {
            return None;
        }
        let laid = Laid::new(&self.book, &self.lump, &one, &around, false).ok()?;
        // The world of the last guess that was too short: from there on nothing is worked out twice.
        let mut near = laid;
        let hot_after = |from: &Laid, s: f64| -> Option<(Laid, bool)> {
            let mut to = from.clone();
            let ms = Span::from_seconds_f64(s).ok()?.as_ms();
            to.world.run_to(ms).ok()?;
            let (seen, _) = to.clone().take_out(&self.book, &one).ok()?;
            Some((to, seen.kelvin.is_some_and(|k| k >= aim)))
        };
        // Who asks how long it takes cooks it so long next (`heat`). All pieces go along behind the guesses, as far as is sure.
        let mut along = Along::new(self, lot, &around);
        let (mut low, mut high) = (0.0, FIRST_S);
        loop {
            let (made, _) = beside(|| hot_after(&near, high), || along.run_to(low));
            let (to, hot) = made?;
            if hot {
                break;
            }
            if high >= MOST_COOKED_S {
                return None;
            }
            near = to;
            low = high;
            high = (2.0 * high).min(MOST_COOKED_S);
        }
        while high - low > FIND_S {
            // All guesses that begin at `near`, each half way below the one before: side by side, and read as if one after the
            // other were made, up to the first that is too short.
            let mut guesses = Vec::new();
            let mut last = high;
            while last - low > FIND_S {
                last = 0.5 * (low + last);
                guesses.push(last);
            }
            let run = || {
                std::thread::scope(|scope| {
                    let guess = |s: f64| {
                        scope.spawn({
                            let (near, hot_after) = (&near, &hot_after);
                            move || hot_after(near, s)
                        })
                    };
                    let runs: Vec<_> = guesses.iter().map(|s| guess(*s)).collect();
                    let all = runs.into_iter().map(|run| run.join().ok().flatten());
                    all.collect::<Vec<_>>()
                })
            };
            let (made, _) = beside(run, || along.run_to(low));
            for (middle, made) in guesses.into_iter().zip(made) {
                let (to, hot) = made?;
                if hot {
                    high = middle;
                } else {
                    near = to;
                    low = middle;
                    break;
                }
            }
        }
        if let Some(laid) = along.laid {
            self.begin(Begun {
                lot: lot.clone(),
                around,
                ms: along.ms,
                laid,
            });
        }
        Some(high)
    }

    /// What lies around in a way of cooking.
    fn over(&self, way: &str, air: &RoomAir) -> Result<Around, String> {
        let row = makeup::data().media.get(way);
        let row = row.ok_or_else(|| format!("no medium {way} is known"))?;
        let around = medium(&air.place, row, air.vapour_kpa);
        if around.kelvin.is_finite() && around.kelvin > 0.0 {
            Ok(around)
        } else {
            Err(format!("{way}: no temperature is known here"))
        }
    }

    fn left(&self, key: BurntKey) -> Result<Arc<Left>, LawsError> {
        let known = |all: &BTreeMap<BurntKey, Arc<Left>>| all.get(&key).cloned();
        let all = || self.burnt.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(left) = known(&all()) {
            return Ok(left);
        }
        let mut fresh = fresh_piece(&key.spec, ZERO_CELSIUS_K + ROOM_C)
            .ok_or_else(|| LawsError::why(format!("nobody knows a piece of {}", key.spec)))?;
        if key.dry {
            fresh.stuff.remove(WATER);
        }
        let (from, place) = (fresh.aged_to, key.air.place());
        let to = from + Span::minutes(key.minutes);
        let (next, gained) = fire::room_through(&self.book, &self.lump, &fresh, &place, from, to)?;
        let kg = fresh.kg();
        let mut left = Left {
            share: BTreeMap::new(),
            made: BTreeMap::new(),
            gained: gained
                .iter()
                .map(|(kind, x)| (kind.clone(), x.kg() / kg))
                .collect(),
            burnable: 1.0,
            skin: next.shape.skin_m2 / fresh.shape.skin_m2,
        };
        for (kind, x) in &fresh.stuff {
            left.share
                .insert(kind.clone(), (next.of(kind) / x.kg()).min(1.0));
        }
        for (kind, x) in &next.stuff {
            let was = fresh.of(kind);
            if x.kg() > was {
                left.made.insert(kind.clone(), (x.kg() - was) / kg);
            }
        }
        let burnable = |l: &Lump| -> f64 {
            let kinds = makeup::fire().burnable.iter();
            kinds.map(|kind| l.of(kind)).sum()
        };
        let was = burnable(&fresh);
        if was > 0.0 {
            left.burnable = (burnable(&next) / was).min(1.0);
        }
        let left = Arc::new(left);
        all().insert(key, left.clone());
        Ok(left)
    }
}

/// Food in a house is about so warm before it burns, C \[unverified\]. The room is hundreds of K hotter.
const ROOM_C: f64 = 15.0;

impl MatterOracle for KernelMatter {
    fn keep(&self, lot: &Lot, air: &RoomAir, long: Span) -> Result<Fate, String> {
        let said = self.curves_for(lot, air).and_then(|curves| {
            let by = curves.map(|c| self.keep_by(&c, lot, air, long));
            by.transpose()
        });
        match said {
            Ok(Some(fate)) => Ok(fate),
            // No curve tells it: the laws tell this one lot.
            Ok(None) | Err(_) => self.keep_exactly(lot, &[(*air, long)]),
        }
    }

    /// The curves as far as `keep` will read them.
    fn get_ready(&self, lot: &Lot, air: &RoomAir, long: Span) {
        let ready = self.curves_for(lot, air).and_then(|curves| {
            let Some(curves) = curves else {
                return Ok(false);
            };
            let to_h = curves.entry(lot)? + long.as_seconds_f64() / 3600.0;
            curves.points_at(to_h).map(|_| true)
        });
        if !matches!(ready, Ok(true)) {
            drop(self.keep(lot, air, long));
        }
    }

    fn keep_exactly(&self, lot: &Lot, cells: &[(RoomAir, Span)]) -> Result<Fate, String> {
        self.exact.of(
            |(l, c)| c == cells && l == lot,
            || (lot.clone(), cells.to_vec()),
            || self.run_cells(lot, cells),
        )
    }

    /// The lot keeps its stamp: it is cooked at the instant to which it is worked out, and who cooks counts the time. What
    /// people call it then (`Lump::marks`) is theirs too.
    fn heat(&self, lot: &Lot, way: &str, air: &RoomAir, seconds: f64) -> Result<Fate, String> {
        self.heated.of(
            |(l, w, a, s)| *s == seconds && a == air && w == way && l == lot,
            || (lot.clone(), way.to_string(), *air, seconds),
            || self.over_for(lot, way, air, seconds),
        )
    }

    fn seconds_to(&self, lot: &Lot, way: &str, air: &RoomAir, kelvin: f64) -> Option<f64> {
        self.hot.of(
            |(l, w, a, k)| *k == kelvin && a == air && w == way && l == lot,
            || (lot.clone(), way.to_string(), *air, kelvin),
            || self.time_to(lot, way, air, kelvin),
        )
    }

    fn burnt(&self, lot: &Lot, place: &PlacePhysics, long: Span) -> Result<Fate, String> {
        let air = AirKey::of(place).ok_or("without air no room burns")?;
        let spec = lot.spec.as_str();
        let fresh = fresh_piece(spec, ZERO_CELSIUS_K + ROOM_C)
            .ok_or_else(|| format!("nobody knows a piece of {spec}"))?;
        let minutes = math::round_half_even(long.as_seconds_f64() / 60.0) as i64;
        let key = BurntKey {
            spec: spec.to_string(),
            dry: lot.lump.moisture() < DRY_PART * fresh.moisture(),
            air,
            minutes: minutes.max(1),
        };
        let left = self.left(key).map_err(|e| e.to_string())?;
        let burnable = &makeup::fire().burnable;
        let water = left.share.get(WATER).copied().unwrap_or(0.0);
        let mut stuff = Stuff::new();
        for (kind, x) in &lot.lump.stuff {
            let share = match left.share.get(kind) {
                Some(share) => *share,
                None if kind == WATER || kind == FROZEN => water,
                None if burnable.contains(kind) => left.burnable,
                None => 1.0,
            };
            put(&mut stuff, kind, x.part(share));
        }
        let kg = lot.lump.kg();
        let by_kg = |x: f64| grains(x * kg).map_err(|e| e.to_string());
        for (kind, x) in &left.made {
            let sum = stuff.get(kind).copied().unwrap_or_default() + by_kg(*x)?;
            put(&mut stuff, kind, sum);
        }
        let mut gained = Stuff::new();
        for (kind, x) in &left.gained {
            let x = by_kg(*x)?;
            if x != Grain::ZERO {
                gained.insert(kind.clone(), x);
            }
        }
        close(&lot.lump.stuff, &stuff, &mut gained);
        let one = lot.lump.shape;
        Ok(Fate {
            lump: Lump {
                stuff,
                kelvin: Some(makeup::fire().room_k),
                shape: Shape {
                    skin_m2: one.skin_m2 * left.skin,
                    ..one
                },
                // Who comes in when the fire is out finds it out.
                alight: 0.0,
                aged_to: lot.lump.aged_to + long,
                ..lot.lump.clone()
            },
            along_h: None,
            gained,
        })
    }
}

#[cfg(test)]
mod tests;
