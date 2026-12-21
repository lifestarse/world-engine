//! Perception glue, second part (w2 3.8): door width, who hears a speaker, language understanding
//! of heard speech, recognition by familiarity, attention selection with a carried queue, and the
//! \[NEW\] utility policy for actors without a controller (w2 8 "NPC autonomy hooks").

use crate::geom;
use crate::ids::{ActionId, LinkId, Target};
use crate::registry::LinkRegistry;
use crate::scene::{Intent, Percepts, Scene};
use std::collections::{BTreeMap, BTreeSet};
use we_checks::dice::{DiceScope, DiceSource};
use we_contracts::keys::LangId;
use we_contracts::perception::{Percept, PerceptSource};
use we_contracts::scales::{FearState, HearLevel, LangLevel, Medium, PerceptFlag, PerceptLevel, Posture, Volume};
use we_core::id::ActorId;
use we_perception::senses::attention::{select_attention, Focus};
use we_perception::senses::recognize::{recognize, Acquaintance, Familiarity};
use we_perception::senses::sound;
use we_contracts::scales::Understand;
use we_perception::senses::understand::{heard_text, FamilyDistance};
use we_perception::PerceptionConfig;

/// Door width of the scene, m (w2 3.8 scene_start): the configured opening, else the shoulder
/// width of the tallest body (0.259 h, Drillis & Contini 1966) with a gap unless outdoors.
pub fn measure_door(s: &mut Scene) -> f64 {
    if let Some(w) = s.perception.door_width_m.filter(|w| *w > 0.0) {
        return w;
    }
    // the tallest body present (a scene of children has a child-sized opening); nobody: the median adult
    let tallest = s.actors.values().map(|a| a.height_m()).fold(None, |m: Option<f64>, h| Some(m.map_or(h, |m| m.max(h)))).unwrap_or(geom::DEFAULT_HEIGHT_M);
    if s.indoors {
        s.gap(LinkId::Perception, "perception.no_door_width", s.place);
    }
    let w = geom::shoulder_m(tallest);
    s.perception.door_width_m = Some(w);
    w
}

/// Door width of the scene, m (w2 4 perception::door_width_m).
pub fn door_width_m(s: &Scene) -> f64 {
    s.perception.door_width_m.filter(|w| *w > 0.0).unwrap_or_else(|| geom::shoulder_m(geom::DEFAULT_HEIGHT_M))
}

/// Background level at the arena, dB: the quiet floor plus the battle noise of the moment.
pub fn background_db(s: &Scene) -> f64 {
    sound::energy_sum(&[crate::perception::AMBIENT_DB, s.perception.battle_db.unwrap_or(f64::NEG_INFINITY)])
}

/// Lying head under water from this depth, m (the fight kernel's `head_under`, we-fight kernel.rs).
pub const HEAD_UNDER_LYING_M: f64 = 0.3;
/// Upright head under water when the depth exceeds this share of the height (same rule).
pub const HEAD_UNDER_SHARE: f64 = 0.9;

/// Water depth at a point of the arena, m: the deepest water zone holding it, or the env water
/// that covers the whole arena (the same water the fight kernel is given).
pub fn water_depth_at(s: &Scene, p: we_core::geo::Xy) -> f64 {
    let zone = crate::space::water_at(s, p).map_or(0.0, |z| z.depth_m);
    let env = s.env.as_ref().and_then(|e| e.water.as_ref()).map_or(0.0, |w| w.depth_m);
    zone.max(env).max(0.0)
}

/// Medium of an actor's head (s08 3.11 `medium_loss`): water when the water at his position
/// covers the head by the fight kernel's `head_under` rule (lying: deeper than 0.3 m; else deeper
/// than 0.9 x height), or when a fight holds his head under (the kernel's 'head_under' marker);
/// else air. An actor off the arena is in air.
pub fn head_medium(s: &Scene, a: ActorId) -> Medium {
    let Some(x) = s.actor(a) else { return Medium::Air };
    let Some(p) = x.pos else { return Medium::Air };
    let depth = water_depth_at(s, p);
    if depth <= 0.0 {
        return Medium::Air;
    }
    let lying = matches!(x.posture, Posture::LieDown | Posture::LieUp);
    let covered = if lying { depth > HEAD_UNDER_LYING_M } else { depth > HEAD_UNDER_SHARE * x.height_m() };
    let held = we_contracts::keys::ConditionKey::new(we_fight::kernel::HEAD_UNDER).is_ok_and(|k| x.sheet.conditions.contains_key(&k));
    if covered || held {
        Medium::Water
    } else {
        Medium::Air
    }
}

/// Path loss of sound between two actors' heads: 30 dB across the water surface, once per path.
pub fn medium_loss_db(s: &Scene, from: ActorId, to: ActorId) -> f64 {
    sound::medium_loss(head_medium(s, from), head_medium(s, to))
}

/// Who hears a speaker at a volume and how well (w2 2.2 'hears'): every other living, conscious
/// actor on the arena; 'maskers' are other simultaneous speakers (their voices raise the floor).
/// Each path carries the barrier loss plus the water-surface medium loss of its two heads (s08
/// 3.11: once per path, the utterance in its own medium).
pub fn hears(s: &Scene, speaker: ActorId, volume: Volume, maskers: &[(ActorId, Volume)]) -> BTreeMap<ActorId, HearLevel> {
    let mut out = BTreeMap::new();
    let Some(p) = s.pos(speaker) else { return out };
    for o in s.actors.values().filter(|o| o.id != speaker && o.alive && !o.unconscious) {
        let Some(q) = o.pos else { continue };
        let mut levels = vec![crate::perception::background_at(s, q)];
        for (m, v) in maskers.iter().filter(|(m, _)| *m != speaker && *m != o.id) {
            if let Some(mp) = s.pos(*m) {
                levels.push(sound::level_at(sound::voice_db(*v), mp.dist(q), medium_loss_db(s, *m, o.id)));
            }
        }
        let bg = sound::energy_sum(&levels);
        let wall = crate::perception::barrier(s, p, q).map_or(0.0, |b| b.sound_loss_db);
        let sig = sound::level_at(sound::voice_db(volume), p.dist(q), wall + medium_loss_db(s, speaker, o.id));
        out.insert(o.id, sound::hear_level(sig, bg, o.hearing_loss_db, true));
    }
    out
}

/// How a listener understood heard speech (w2 3.8 understood_for).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Understanding {
    pub mode: Understand,
    /// A foreign accent was heard (false for the listener's own accent).
    pub accent: bool,
    /// The language spoken, when known.
    pub lang: Option<LangId>,
}

/// Language understanding of speech heard at 'level' (w2 3.8): languages of both are needed, else
/// the recorded level is kept ("words heard" = full) with a gap; the language is the common one or
/// the speaker's first; the accent flag is dropped when the listener is native in the speaker's
/// home language (the listener's own accent).
pub fn understood(s: &mut Scene, speaker: ActorId, listener: ActorId, level: HearLevel) -> Understanding {
    let (Some(a), Some(b)) = (s.actor(speaker), s.actor(listener)) else { return Understanding { mode: Understand::None, accent: false, lang: None } };
    if level != HearLevel::Words {
        return Understanding { mode: Understand::None, accent: false, lang: None };
    }
    if a.langs.is_empty() || b.langs.is_empty() {
        s.gap(LinkId::Perception, "perception.no_languages", format!("{speaker}>{listener}"));
        return Understanding { mode: Understand::Full, accent: false, lang: None };
    }
    let h = heard_text("", &a.langs, &b.langs, &FamilyDistance::default(), level, None, s.key_stream(("understood", speaker, listener, u64::from(s.moment))));
    let own = a.home_lang.is_some_and(|hl| b.langs.iter().any(|(l, lv)| *l == hl && *lv == LangLevel::Native));
    let foreign_home = a.home_lang.is_some() && !own;
    Understanding { mode: h.mode, accent: (h.accent || foreign_home) && !own, lang: h.lang }
}

/// Does the listener follow orders spoken by the speaker: words heard and the language understood in full.
pub fn follows(s: &mut Scene, speaker: ActorId, listener: ActorId, level: HearLevel) -> bool {
    level == HearLevel::Words && matches!(understood(s, speaker, listener, level).mode, Understand::Full)
}

/// Recognition and attention (w2 3.8 perceive 2-3). For every observer: the first percept of each
/// known source is put to the recognition roll (familiarity from 'meets_by_relation' meets and the
/// tie closeness); a recognised source gets the Familiar flag on all its percepts, a missed one
/// loses it. Then attention selects what is noticed; the missed are carried to the next moment.
/// The output holds the noticed percepts only.
pub fn attend(s: &mut Scene, p: &mut Percepts) {
    let root = s.rng;
    let cfg: PerceptionConfig = s.config.perception.clone();
    let now = s.start + we_core::time::Span::seconds(s.seconds.floor() as i64);
    let moment = u64::from(s.moment);
    let mut carry_next: BTreeMap<ActorId, Vec<(Percept, u8)>> = BTreeMap::new();
    for (obs, list) in p.iter_mut() {
        let Some(me) = s.actors.get(obs) else { continue };
        let mut fam = Familiarity::default();
        for (who, last) in &me.known {
            let close = me.ties.get(who).map_or(0, |t| i32::from(t.0));
            fam.people.insert(*who, Acquaintance { meets: s.config.meets_by_relation.max(0.0).round() as u32, last: Some(*last), close });
        }
        let mut decided: BTreeMap<ActorId, bool> = BTreeMap::new();
        for x in list.iter() {
            let PerceptSource::Actor(src) = x.src else { continue };
            if !fam.people.contains_key(&src) || decided.contains_key(&src) {
                continue;
            }
            let d = me.pos.zip(s.pos(src)).map_or(1.0, |(a, b)| a.dist(b));
            let dice = DiceSource::from_root(root.sub(("recognize", *obs)), DiceScope::Scene);
            let r = recognize(x, d, &fam, now, Some(&dice), moment);
            decided.insert(src, r.known == Some(src));
        }
        let mut familiar: BTreeSet<PerceptSource> = BTreeSet::new();
        for x in list.iter_mut() {
            let PerceptSource::Actor(src) = x.src else { continue };
            x.flags.retain(|f| *f != PerceptFlag::Familiar);
            if decided.get(&src) == Some(&true) {
                x.flags.push(PerceptFlag::Familiar);
                familiar.insert(x.src);
            }
        }
        let mut focus = Focus::default();
        if let Some(t) = s.perception.focus.get(obs) {
            focus.sources.insert(PerceptSource::Actor(*t));
        }
        let carry = s.perception.carry.get(obs).cloned().unwrap_or_default();
        let sel = select_attention(list, &focus, &carry, &familiar, None, &cfg);
        *list = sel.noticed.into_iter().map(|n| n.percept).collect();
        if !sel.missed.is_empty() {
            carry_next.insert(*obs, sel.missed);
        }
    }
    s.perception.carry = carry_next;
}

/// \[NEW\] Utility policy of an actor without a controller (w2 8). Inputs: the noticed percepts with
/// their flags, the fear state, orders received, the offers of the registry. In priority order:
/// burning clothes -> quench self; a noticed threat or panic -> flee the fire if that is offered,
/// else step away from heat; bleeding -> press the wound; an active order from an identified
/// superior -> obeyed when a keyed roll passes p = 0.5 + cohesion / 4 + trust / 400 \[unverified\]
/// (the order itself is carried out by the controller layer: the intent returned is None and the
/// order is marked obeyed in the society store); else nothing (wait).
pub fn utility_policy(reg: &LinkRegistry, s: &mut Scene, a: ActorId) -> Option<Intent> {
    let x = s.actor(a)?;
    if !x.able() {
        return None;
    }
    let offers = reg.offers(s, a);
    let has = |act: ActionId| offers.iter().find(|o| o.action == act).cloned();
    if s.fire.aflame.contains_key(&a) {
        if let Some(o) = offers.iter().find(|o| o.action == ActionId::FireQuench && matches!(o.target, Target::Myself) || o.target == Target::Actor(a) && o.action == ActionId::FireQuench) {
            return Some(Intent::new(o.action, o.target.clone()));
        }
    }
    let threat = s.perception.last.get(&a).is_some_and(|l| l.iter().any(|q| q.flags.contains(&PerceptFlag::Threat)));
    if threat || x.fear == FearState::Panic {
        if let Some(o) = has(ActionId::FireFlee).or_else(|| has(ActionId::FireStepAway)) {
            return Some(Intent::new(o.action, o.target));
        }
    }
    if let Some(o) = has(ActionId::PressWound) {
        return Some(Intent::new(o.action, o.target));
    }
    let orders = crate::social::orders_for(s, a);
    if let Some(o) = orders.first() {
        let by = o.by;
        let trust = s.actor(a).and_then(|x| x.ties.get(&by)).map_or(0.0, |t| f64::from(t.1));
        let coh = s.actor(a).and_then(|x| x.group).map_or(0.5, |g| crate::social::cohesion_of(s, g));
        let p = (0.5 + coh / 4.0 + trust / 400.0).clamp(0.0, 1.0);
        let obey = s.unit(("policy", "obey", a, by, u64::from(s.moment))) < p;
        crate::social::mark_order(s, a, obey);
    }
    None
}

/// Crowd policy without a model (w2 3.8, kept as the plain NPC policy): a crowd member who noticed
/// a percept flagged 'threat' takes the first offered flee action, else waits.
pub fn crowd_flee(reg: &LinkRegistry, s: &Scene, a: ActorId, noticed: &[Percept]) -> Option<Intent> {
    if !noticed.iter().any(|q| q.flags.contains(&PerceptFlag::Threat)) {
        return None;
    }
    reg.offers(s, a).into_iter().find(|o| matches!(o.action, ActionId::FireFlee | ActionId::FireStepAway)).map(|o| Intent::new(o.action, o.target))
}

/// Best sight step and hearing level of an observer's percepts of a source.
pub fn best_levels(list: &[Percept], src: ActorId) -> (we_contracts::scales::SightLevel, Option<HearLevel>) {
    let mut sight = we_contracts::scales::SightLevel::None;
    let mut heard: Option<HearLevel> = None;
    for x in list.iter().filter(|x| x.src == PerceptSource::Actor(src)) {
        match x.level {
            PerceptLevel::Sight(l) if l > sight => sight = l,
            PerceptLevel::Hearing(h) if heard.is_none_or(|o| h > o) => heard = Some(h),
            _ => {}
        }
    }
    (sight, heard)
}
