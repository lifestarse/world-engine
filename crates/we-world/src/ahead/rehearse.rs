//! The end of a local day played beforehand on a copy of the state. At midnight a settlement sits down, cooks, and goes through its
//! larders, all at one instant, and what the laws of matter are asked then hangs on what was eaten before it. So nobody
//! guesses it: the simulation itself plays it, the laws answer what they know already and what they do not is asked on other
//! threads; then it is played again, until nothing new is asked. The copy is thrown away.
use super::{send, Busy, Errand, MEAL_HANDS};
use crate::engine::Engine;
use crate::matter::port::has_curve;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use we_contracts::env::PlacePhysics;
use we_contracts::larder::Lot;
use we_core::record::EventStore;
use we_core::time::{Instant, Span};
use we_sim::oracles::{Fate, MatterOracle, RoomAir};

/// So long before the end of the day it is played first: the more is played the longer it takes, and the nearer the end is the
/// less comes between. // [unverified]
const BEFORE: Span = Span(12 * 60_000);

/// What the laws are asked about a lot and takes them long.
#[derive(Clone, Debug, PartialEq)]
enum Question {
    Keep(Lot, Vec<(RoomAir, Span)>),
    Heat(Lot, String, RoomAir, f64),
    Hot(Lot, String, RoomAir, f64),
}

#[derive(Clone, Debug)]
enum Answer {
    Fate(Result<Fate, String>),
    Seconds(Option<f64>),
}

impl Question {
    fn ask(&self, laws: &dyn MatterOracle) -> Answer {
        match self {
            Question::Keep(lot, cells) => Answer::Fate(laws.keep_exactly(lot, cells)),
            Question::Heat(lot, way, air, s) => Answer::Fate(laws.heat(lot, way, air, *s)),
            Question::Hot(lot, way, air, k) => Answer::Seconds(laws.seconds_to(lot, way, air, *k)),
        }
    }
}

type Row = Arc<(Question, OnceLock<Answer>)>;

/// The laws as far as they answer at once. What they would be long about is noted, and for now has no answer.
struct AtOnce {
    laws: Arc<dyn MatterOracle>,
    rows: Mutex<Vec<Row>>,
}

impl AtOnce {
    fn answer(&self, q: Question) -> Option<Answer> {
        let mut rows = self.rows.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(row) = rows.iter().find(|r| r.0 == q) {
            return row.1.get().cloned();
        }
        rows.push(Arc::new((q, OnceLock::new())));
        None
    }

    fn fate(&self, q: Question) -> Result<Fate, String> {
        match self.answer(q) {
            Some(Answer::Fate(fate)) => fate,
            _ => Err("not known yet".to_string()),
        }
    }

    /// What was asked and has no answer.
    fn open(&self) -> Vec<Row> {
        let rows = self.rows.lock().unwrap_or_else(PoisonError::into_inner);
        let open = rows.iter().filter(|r| r.1.get().is_none());
        open.cloned().collect()
    }
}

impl MatterOracle for AtOnce {
    fn keep(&self, lot: &Lot, air: &RoomAir, long: Span) -> Result<Fate, String> {
        if has_curve(lot) {
            self.laws.keep(lot, air, long)
        } else {
            self.keep_exactly(lot, &[(*air, long)])
        }
    }
    fn keep_exactly(&self, lot: &Lot, cells: &[(RoomAir, Span)]) -> Result<Fate, String> {
        self.fate(Question::Keep(lot.clone(), cells.to_vec()))
    }
    fn heat(&self, lot: &Lot, way: &str, air: &RoomAir, seconds: f64) -> Result<Fate, String> {
        self.fate(Question::Heat(lot.clone(), way.into(), *air, seconds))
    }
    fn seconds_to(&self, lot: &Lot, way: &str, air: &RoomAir, kelvin: f64) -> Option<f64> {
        match self.answer(Question::Hot(lot.clone(), way.into(), *air, kelvin)) {
            Some(Answer::Seconds(s)) => s,
            _ => None,
        }
    }
    fn burnt(&self, lot: &Lot, place: &PlacePhysics, long: Span) -> Result<Fate, String> {
        self.laws.burnt(lot, place, long)
    }
    fn stands_for(&self) -> Option<&Arc<dyn MatterOracle>> {
        Some(&self.laws)
    }
}

/// The end of a day that is played beforehand.
pub(super) struct Rehearsal {
    end: Instant,
    laws: Arc<AtOnce>,
    /// Its questions still run.
    busy: Arc<AtomicBool>,
    /// The last time nothing new was asked.
    known: bool,
}

impl<S: EventStore> Engine<S> {
    /// The next end of a local day of a settlement that is lived in, when it is near.
    pub(super) fn day_ends(&self) -> Option<Instant> {
        let (now, epoch) = (self.st.now, self.st.epoch);
        let sites = self.lived_in().into_iter();
        let sites = sites.filter_map(|id| self.st.sites.get(id));
        sites
            .filter_map(|s| s.clock(epoch).days_between(now, now + BEFORE).next())
            .map(|(_, end)| end)
            .filter(|end| *end > now)
            .min()
    }

    /// Plays the end of the day that is near once more, when the last questions are answered. At the turn of a year nothing is
    /// played: the countries go only forward (`ask_countries`).
    pub(super) fn rehearse(&mut self, last: &mut Option<Rehearsal>) {
        let now = self.st.now;
        let end = self.day_ends().filter(|end| end.year() == now.year());
        let (Some(end), Some(laws)) = (end, self.or.matter.clone()) else {
            *last = None;
            return;
        };
        let new = || Rehearsal {
            end,
            laws: Arc::new(AtOnce {
                laws: laws.clone(),
                rows: Mutex::default(),
            }),
            busy: Arc::default(),
            known: false,
        };
        let same = |r: &Rehearsal| r.end == end && Arc::ptr_eq(&r.laws.laws, &laws);
        let it = match last.take().filter(same) {
            Some(r) => last.insert(r),
            None => last.insert(new()),
        };
        if it.known || it.busy.load(Ordering::Acquire) {
            return;
        }
        self.play(end, &it.laws);
        let open = it.laws.open();
        it.known = open.is_empty();
        if it.known {
            return;
        }
        it.busy.store(true, Ordering::Release);
        let busy = Busy(it.busy.clone());
        let one = |row: Row| -> Errand {
            let laws = laws.clone();
            Box::new(move || {
                row.1.get_or_init(|| row.0.ask(laws.as_ref()));
            })
        };
        let errands = open.into_iter().map(one).collect();
        send(errands, MEAL_HANDS, move || drop(busy));
    }

    /// Plays the world up to an instant on a copy. Nothing of it stays but what the laws were asked.
    fn play(&mut self, to: Instant, laws: &Arc<AtOnce>) {
        let mut st = self.st.clone();
        let real = self.or.matter.replace(laws.clone());
        let mut exec = we_sim::ports::LocalExecutor;
        // What goes wrong goes wrong again in the world itself, and is told there.
        drop(we_sim::daily::advance_timed(
            &mut st, &self.or, &mut exec, to,
        ));
        self.or.matter = real;
    }
}
