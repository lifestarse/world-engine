//! Speech lines, replies, budget and urge, ambient changes and noise, the calendar a person knows, and the kind, reaction and order of acts.

use super::*;

/// \[NEW\] The line voiced for a speech act that came without words (an NPC policy decision, or an
/// external controller that gave only the act). The engine has no language model; like
/// [`npc_reply`], the line only fills the text slot and the listener's copy carries the act.
pub fn act_line(act: SpeechAct) -> &'static str {
    match act {
        SpeechAct::Statement => "I see.",
        SpeechAct::Question => "What is it?",
        SpeechAct::Request => "Please help me.",
        SpeechAct::Order => "Do it now.",
        SpeechAct::Answer => "Yes.",
        SpeechAct::Greeting => "Good day.",
        SpeechAct::Farewell => "Farewell.",
        SpeechAct::Threat => "Stay back!",
        SpeechAct::Plea => "Please, no.",
        SpeechAct::Promise => "I promise.",
        SpeechAct::Refusal => "No.",
        SpeechAct::Agreement => "Very well.",
        SpeechAct::Call => "Hey!",
        SpeechAct::Insult => "Coward!",
    }
}

/// Lower-case word stems of a line (\[NEW\] simplified `repeats.stems`: letters and digits, no
/// ending table, since the engine's lines are not Russian).
pub(super) fn words_of(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric() && c != '-')
        .filter(|w| !w.is_empty())
        .map(|w| w.to_lowercase())
        .collect()
}

/// Similarity of two strings, 2 * LCS / (|a| + |b|) over characters (stands in for
/// `difflib.SequenceMatcher.ratio`; equal for equal strings, 0 for disjoint ones).
pub(super) fn char_ratio(a: &str, b: &str) -> f64 {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let mut prev = vec![0usize; b.len() + 1];
    for x in &a {
        let mut cur = vec![0usize; b.len() + 1];
        for (j, y) in b.iter().enumerate() {
            cur[j + 1] = if x == y {
                prev[j] + 1
            } else {
                cur[j].max(prev[j + 1])
            };
        }
        prev = cur;
    }
    2.0 * prev[b.len()] as f64 / (a.len() + b.len()) as f64
}

/// Near-duplicate lines (w3 3.11 `say_dedupe` via `repeats.repeat_word`), symmetric: the word
/// strings are at least [`REPEAT_RATIO`] similar; or both have [`REPEAT_MIN_WORDS`] words and
/// the first [`REPEAT_HEAD`] agree; or both have that many words and differ by one word edit.
pub fn near_duplicate(a: &str, b: &str) -> bool {
    let (wa, wb) = (words_of(a), words_of(b));
    if wa.is_empty() || wb.is_empty() {
        return false;
    }
    if char_ratio(&wa.join(" "), &wb.join(" ")) >= REPEAT_RATIO {
        return true;
    }
    if wa.len() < REPEAT_MIN_WORDS || wb.len() < REPEAT_MIN_WORDS {
        return false;
    }
    if wa[..REPEAT_HEAD] == wb[..REPEAT_HEAD] {
        return true;
    }
    let one_edit = if wa.len() == wb.len() {
        wa.iter().zip(&wb).filter(|(x, y)| x != y).count() <= 1
    } else if wa.len().abs_diff(wb.len()) == 1 {
        let (s, l) = if wa.len() < wb.len() {
            (&wa, &wb)
        } else {
            (&wb, &wa)
        };
        let i = s.iter().zip(l.iter()).take_while(|(x, y)| x == y).count();
        s[i..] == l[i + 1..]
    } else {
        false
    };
    one_edit
}

/// A heard speech act that the hearer must answer (w3 3.11 "must speak": asked a question,
/// greeted, called, given an order or a request, threatened or insulted) when it was addressed to him.
pub fn must_answer(act: SpeechAct) -> bool {
    matches!(
        act,
        SpeechAct::Question
            | SpeechAct::Greeting
            | SpeechAct::Call
            | SpeechAct::Request
            | SpeechAct::Order
            | SpeechAct::Plea
            | SpeechAct::Threat
            | SpeechAct::Insult
    )
}

/// The pending kind of an addressed speech act (Observation.pending, w3 3.4).
pub fn pending_kind(act: SpeechAct) -> Option<we_contracts::scales::PendingKind> {
    use we_contracts::scales::PendingKind as P;
    Some(match act {
        SpeechAct::Question | SpeechAct::Call => P::Question,
        SpeechAct::Request | SpeechAct::Plea => P::Request,
        SpeechAct::Order => P::Order,
        SpeechAct::Promise => P::Proposal,
        SpeechAct::Threat | SpeechAct::Insult => P::Challenge,
        _ => return None,
    })
}

/// Chance that n awake neighbours make a noise heard in a moment of `step_s` seconds: a Poisson
/// process of rate n / NOISE_MEAN_S.
pub fn neighbour_noise_p(n: u32, step_s: f64) -> f64 {
    if n == 0 || !(step_s > 0.0) {
        return 0.0;
    }
    1.0 - we_core::math::exp(-f64::from(n) * step_s / NOISE_MEAN_S)
}

/// An ambient change between two readings (w3 8.8 (a)): (key, sound heard by all present).
pub fn ambient_change(
    rain0: Option<bool>,
    rain1: Option<bool>,
    day0: Option<bool>,
    day1: Option<bool>,
) -> Vec<(&'static str, Option<SoundKind>)> {
    let mut out = Vec::new();
    match (rain0, rain1) {
        (Some(false), Some(true)) => out.push(("weather.rain_start", Some(SoundKind::Rain))),
        (Some(true), Some(false)) => out.push(("weather.rain_stop", None)),
        _ => {}
    }
    match (day0, day1) {
        (Some(true), Some(false)) => out.push(("light.dusk", None)),
        (Some(false), Some(true)) => out.push(("light.dawn", None)),
        _ => {}
    }
    out
}

// ---- speech (w3 3.11) -------------------------------------------------------------------------

/// Syllables of a text: vowel groups per word, at least one per word (Latin and Cyrillic vowels).
pub fn syllables(text: &str) -> u32 {
    text.split_whitespace().map(word_syllables).sum()
}

pub(super) fn is_vowel(c: char) -> bool {
    matches!(
        c.to_lowercase().next().unwrap_or(c),
        'a' | 'e'
            | 'i'
            | 'o'
            | 'u'
            | 'y'
            | 'а'
            | 'е'
            | 'ё'
            | 'и'
            | 'о'
            | 'у'
            | 'ы'
            | 'э'
            | 'ю'
            | 'я'
    )
}

pub(super) fn word_syllables(w: &str) -> u32 {
    let mut n = 0;
    let mut prev = false;
    let cyr = w.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c));
    for c in w.chars() {
        let v = is_vowel(c);
        // Cyrillic: every vowel letter is a syllable; Latin: a vowel group is.
        if v && (cyr || !prev) {
            n += 1;
        }
        prev = v;
    }
    if w.chars().any(|c| c.is_alphanumeric()) {
        n.max(1)
    } else {
        0
    }
}

/// Speech band of a syllable budget (w3 3.11): 0, up to 4, up to 9, up to 20, more.
pub fn speech_band(budget: u32) -> SpeechBand {
    match budget {
        0 => SpeechBand::NoWord,
        1..=4 => SpeechBand::OneWord,
        5..=9 => SpeechBand::TwoThreeWords,
        10..=20 => SpeechBand::ShortPhrase,
        _ => SpeechBand::Free,
    }
}

/// Fits a text into a syllable budget (w3 3.11). Returns the kept text and whether it was cut;
/// None = nothing can be said.
pub fn fit_speech(text: &str, budget: u32, mode: SayOverMode) -> Option<(String, bool)> {
    let text = text.trim();
    if text.is_empty() || budget == 0 {
        return None;
    }
    if syllables(text) <= budget {
        return Some((text.to_string(), false));
    }
    match mode {
        SayOverMode::Reject => None,
        SayOverMode::World => {
            let mut kept: Vec<&str> = Vec::new();
            let mut used = 0;
            for w in text.split_whitespace() {
                let s = word_syllables(w);
                if used + s > budget {
                    break;
                }
                used += s;
                kept.push(w);
            }
            if kept.is_empty() {
                None
            } else {
                Some((kept.join(" "), true))
            }
        }
        SayOverMode::Phrase => {
            let mut best: Option<usize> = None;
            for (i, c) in text.char_indices() {
                if matches!(c, ',' | ';' | '.' | '!' | '?') && syllables(&text[..i]) <= budget {
                    best = Some(i);
                }
            }
            match best {
                Some(i) if i > 0 => Some((text[..i].trim().to_string(), true)),
                _ => fit_speech(text, budget, SayOverMode::World),
            }
        }
    }
}

/// \[NEW\] Urge to speak 0..1 (w3 8.3): weighted sum, clamped.
pub fn speech_urge(i: &UrgeIn, w: &UrgeWeights) -> f64 {
    let c = |x: f64| {
        if x.is_finite() {
            x.clamp(0.0, 1.0)
        } else {
            0.0
        }
    };
    let u = w.threat * c(i.threat)
        + w.goal * c(i.goal)
        + w.rank * c(i.rank)
        + w.relation * c(i.relation)
        + w.talkative * c(i.talkative)
        + w.breath_pain * c(i.breath_pain)
        + w.exposure * c(i.exposure)
        + w.ping_pong * f64::from(i.ping_pong);
    u.clamp(0.0, 1.0)
}

// ---- calendar view (w3 8.9) -------------------------------------------------------------------

/// \[NEW\] The date of a place by the year of its own world (DECISIONS.md 79).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct LocalDate {
    /// Day of the year, from 1.
    pub day_of_year: u32,
    pub year: i64,
    /// Share of the seasons gone since the northern spring equinox, 0..1: on a planet the solar longitude
    /// over the full circle.
    pub spring_frac: f64,
    /// The year has seasons: the axis is tilted and the sun rises and sets.
    pub seasons: bool,
}

impl LocalDate {
    /// The date on a planet by its own calendar and orbit (`we_sky`). No seasons where the tilt is within
    /// 3 degrees of none (`we_sky::sky::season_at`) or one side always faces the star.
    pub fn of_planet(
        model: &we_cosmos::PlanetModel,
        epoch: we_core::time::Epoch,
        lon_deg: f64,
        now: we_core::time::Instant,
    ) -> we_sky::SkyResult<LocalDate> {
        let t_s = epoch.seconds(now);
        let date = model.calendar.date_at(t_s, lon_deg)?;
        let sun = we_sky::sky::season_at(&model.sky, 0.0, t_s)?;
        Ok(LocalDate {
            day_of_year: date.day_of_year + 1,
            year: epoch.origin.year() + date.year,
            spring_frac: sun.year_fraction_of_seasons,
            seasons: sun.season != we_sky::sky::Season::None && !model.sky.spin.star_locked,
        })
    }

    /// The date of a bare world by the day, year and equinox of its place, counted from minute 0.
    pub fn of_bare(
        place: &we_contracts::config::BarePlace,
        now: we_core::time::Instant,
    ) -> LocalDate {
        let (year, into_s) = bare_year(place, now);
        let day_s = f64::from(place.day_min) * 60.0;
        let days = place.year_s / day_s;
        let day = (into_s / day_s).floor();
        LocalDate {
            day_of_year: day as u32 + 1,
            year,
            spring_frac: (day - place.spring_equinox_day).rem_euclid(days) / days,
            seasons: true,
        }
    }
}

/// The year of a bare world and the seconds gone in it.
fn bare_year(place: &we_contracts::config::BarePlace, now: we_core::time::Instant) -> (i64, f64) {
    let t_s = now.minute().0 as f64 * 60.0;
    (
        (t_s / place.year_s).floor() as i64,
        t_s.rem_euclid(place.year_s),
    )
}

/// \[NEW\] The year of a place: its length in local days and the share of it gone since its first day. None
/// when the calendar of the planet cannot tell it.
pub fn year_at(
    or: &we_sim::WorldOracles,
    epoch: we_core::time::Epoch,
    lon_deg: f64,
    now: we_core::time::Instant,
) -> Option<(f64, f64)> {
    let Some(m) = or.model.as_ref() else {
        let place = &or.bare;
        return Some((
            place.year_s / (f64::from(place.day_min) * 60.0),
            bare_year(place, now).1 / place.year_s,
        ));
    };
    let d = m.calendar.date_at(epoch.seconds(now), lon_deg).ok()?;
    Some((
        m.calendar.days_per_year,
        (f64::from(d.day_of_year) + d.day_fraction) / f64::from(d.days_in_year.max(1)),
    ))
}

/// What a person can tell of the calendar (w3 8.9 "fill the declared perception gaps"; \[NEW\]):
/// everybody feels the season, by quarters of the year of his world from the northern spring equinox
/// ([`LocalDate::spring_frac`]), flipped south of the equator, unknown at the equator band (|lat| < 10 deg:
/// no seasons to feel) and on a world without seasons; someone who reads (literacy > 0) keeps a calendar
/// and knows the day of the year (from 1) and the year. Without a date nobody knows any of them.
pub fn calendar_view(
    date: Option<&LocalDate>,
    lat_deg: f64,
    keeps_calendar: bool,
) -> (
    Option<we_contracts::scales::Season>,
    Option<u32>,
    Option<i64>,
) {
    use we_contracts::scales::Season;
    let Some(date) = date else {
        return (None, None, None);
    };
    let season = Some(lat_deg)
        .filter(|l| date.seasons && l.is_finite() && l.abs() >= 10.0)
        .map(|lat| {
            let north = match (4.0 * date.spring_frac).floor() as u8 {
                0 => Season::Spring,
                1 => Season::Summer,
                2 => Season::Autumn,
                _ => Season::Winter,
            };
            if lat >= 0.0 {
                north
            } else {
                match north {
                    Season::Spring => Season::Autumn,
                    Season::Summer => Season::Winter,
                    Season::Autumn => Season::Spring,
                    Season::Winter => Season::Summer,
                }
            }
        });
    if keeps_calendar {
        (season, Some(date.day_of_year), Some(date.year))
    } else {
        (season, None, None)
    }
}

// ---- resolve order (w3 3.12) ------------------------------------------------------------------

/// Reaction time, ms: 240 ms (simple visual reaction, Welford 1980) over the reaction capacity.
pub fn reaction_ms(reaction_cap: f64) -> f64 {
    let c = if reaction_cap.is_finite() {
        reaction_cap.max(0.01)
    } else {
        0.01
    };
    240.0 / c
}

/// Orders the actors of a moment (w3 3.12): by reaction time, then action seconds, then id.
pub fn resolve_order(rows: &[(ActorId, f64, f64)]) -> Vec<ActorId> {
    let mut v: Vec<&(ActorId, f64, f64)> = rows.iter().collect();
    v.sort_by(|a, b| {
        a.1.total_cmp(&b.1)
            .then(a.2.total_cmp(&b.2))
            .then(a.0.cmp(&b.0))
    });
    v.into_iter().map(|r| r.0).collect()
}

/// The timed body action of a verb or fight key (w3 3.12 step 1 `action_seconds(verb)`, s06 3.23
/// timing table) \[NEW\]: None = not a timed action (0 s in the resolve order).
pub fn action_kind(verb: &str) -> Option<we_body::timing::ActionKind> {
    use we_body::timing::ActionKind as K;
    Some(match verb {
        "strike" | "hit" | "punch" | "kick" => K::Strike,
        "thrust" | "stab" => K::Thrust,
        "defend" | "parry" | "dodge" | "cover" | "block" => K::Defend,
        "step" | "approach" | "retreat" | "go" | "leave" | "walk" | "withdraw" => K::Step { n: 1 },
        "rise" | "stand" | "stand_up" | "get_up" => K::Rise,
        "flee" | "run" | "rush" | "chase" => K::Dash { m: 0.0 },
        "drag" | "pull_out" => K::Drag1m,
        "draw" => K::Draw {
            slot: "belt".into(),
        },
        "stow" | "sheathe" => K::Stow {
            slot: "belt".into(),
        },
        "take" | "pick_up" | "grab_item" => K::Take,
        "give" | "hand_over" | "hand" => K::HandOver,
        "dive" => K::Dive,
        "bandage" | "aid" => K::Bandage,
        "tourniquet" => K::Tourniquet,
        "open_door" | "open" => K::DoorOpen,
        "close_door" | "close" => K::DoorClose,
        "bolt" | "lock" | "unlock" => K::Bolt,
        "ring" | "knock" => K::Ring,
        "break_door" | "break" => K::BreakDoor,
        _ => return None,
    })
}

/// \[NEW\] The words of an NPC reply by speech act. The engine has no language model: an NPC says
/// a fixed short line of the act; the listener's copy carries the act, so the line only fills
/// the text slot. `agreed`: how he decided what was asked of him; None = the words named nothing he
/// could do. Nothing is granted to an enemy.
pub fn npc_reply(
    heard: SpeechAct,
    hostile: bool,
    agreed: Option<bool>,
) -> Option<(SpeechAct, &'static str)> {
    Some(match heard {
        SpeechAct::Question | SpeechAct::Call => (SpeechAct::Answer, "I do not know."),
        SpeechAct::Greeting => (SpeechAct::Greeting, "Good day."),
        SpeechAct::Farewell => (SpeechAct::Farewell, "Farewell."),
        SpeechAct::Request | SpeechAct::Order | SpeechAct::Plea => match agreed {
            _ if hostile => (SpeechAct::Refusal, "No."),
            Some(true) => (SpeechAct::Agreement, "Very well."),
            Some(false) => (SpeechAct::Refusal, "No."),
            None => (SpeechAct::Question, "What is it?"),
        },
        SpeechAct::Threat | SpeechAct::Insult => (SpeechAct::Refusal, "Leave me be."),
        SpeechAct::Promise => (SpeechAct::Agreement, "Good."),
        SpeechAct::Statement | SpeechAct::Answer | SpeechAct::Refusal | SpeechAct::Agreement => {
            return None
        }
    })
}
