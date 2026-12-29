//! Perception glue, second part (w2 3.8): door width, who hears a speaker, language understanding
//! of heard speech, recognition by familiarity, attention selection with a carried queue, and the
//! \[NEW\] utility policy for actors without a controller (w2 8 "NPC autonomy hooks").

use crate::geom;
use crate::ids::{ActionId, LinkId, Target};
use crate::registry::LinkRegistry;
use crate::scene::{Intent, Percepts, Scene, SceneActor};
use crate::social::{self, AskedAct};
use crate::touch::APPROACH_STOP_M;
use std::collections::{BTreeMap, BTreeSet};
use we_checks::dice::{DiceScope, DiceSource};
use we_contracts::keys::LangId;
use we_contracts::perception::{Percept, PerceptSource};
use we_contracts::scales::{
    FearState, HearLevel, LangLevel, Medium, PerceptFlag, PerceptLevel, Sense, SightLevel,
    SmellLevel, Understand, VibrationLevel, Volume,
};
use we_core::id::ActorId;
use we_core::rng::Stream;
use we_fight::kernel::head_under_at;
use we_perception::senses::attention::{select_attention, Focus};
use we_perception::senses::channels;
use we_perception::senses::light::{self, GestureSize};
use we_perception::senses::recognize::{recognize, Acquaintance, Familiarity};
use we_perception::senses::sound;
use we_perception::senses::understand::{heard_text, tokens, FamilyDistance, Repertoire};
use we_perception::PerceptionConfig;

/// Door width of the scene, m (w2 3.8 scene_start): the configured opening, else the shoulder
/// width of the tallest body (0.259 h, Drillis & Contini 1966) with a gap unless outdoors.
pub fn measure_door(s: &mut Scene) -> f64 {
    if let Some(w) = s.perception.door_width_m.filter(|w| *w > 0.0) {
        return w;
    }
    // the tallest body present (a scene of children has a child-sized opening); nobody: the median adult
    let tallest = s
        .actors
        .values()
        .map(|a| a.height_m())
        .fold(None, |m: Option<f64>, h| Some(m.map_or(h, |m| m.max(h))))
        .unwrap_or(geom::DEFAULT_HEIGHT_M);
    if s.indoors {
        s.gap(LinkId::Perception, "perception.no_door_width", s.place);
    }
    let w = geom::shoulder_m(tallest);
    s.perception.door_width_m = Some(w);
    w
}

/// Door width of the scene, m (w2 4 perception::door_width_m).
pub fn door_width_m(s: &Scene) -> f64 {
    s.perception
        .door_width_m
        .filter(|w| *w > 0.0)
        .unwrap_or_else(|| geom::shoulder_m(geom::DEFAULT_HEIGHT_M))
}

/// Background level at the arena, dB: the quiet floor plus the battle noise of the moment.
pub fn background_db(s: &Scene) -> f64 {
    sound::energy_sum(&[
        crate::perception::AMBIENT_DB,
        s.perception.battle_db.unwrap_or(f64::NEG_INFINITY),
    ])
}

/// Water depth at a point of the arena, m; 0 = dry ground. The water is that of the scene's fight
/// (`fight::SceneWater`: the water zones and the env water over the whole arena, the deepest wins),
/// so hearing and the fight agree on whose head is under.
pub fn water_depth_at(s: &Scene, p: we_core::geo::Xy) -> f64 {
    crate::fight::SceneWater::of(s)
        .at(p)
        .map_or(0.0, |w| w.depth_m)
}

/// Medium of an actor's head (s08 3.11 `medium_loss`): water when the water at his position
/// covers the head by the fight kernel's rule (`we_fight::kernel::head_under_at`), or when the
/// fight has him Under (held or sunk under); else air. An actor off the arena is in air.
pub fn head_medium(s: &Scene, a: ActorId) -> Medium {
    let Some(x) = s.actor(a) else {
        return Medium::Air;
    };
    let Some(p) = x.pos else { return Medium::Air };
    let depth = water_depth_at(s, p);
    if depth <= 0.0 {
        return Medium::Air;
    }
    let covered = head_under_at(&x.sheet, depth, x.posture);
    let held = s
        .fight
        .as_ref()
        .is_some_and(|f| f.has_status(a, we_contracts::scales::FightStatus::Under));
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

/// The way of a voice to one ear.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct VoicePath {
    pub dist_m: f64,
    /// Walls and water surfaces, dB.
    pub losses_db: f64,
    pub background_db: f64,
    pub absorption_db_m: f64,
    pub hearing_loss_db: f64,
}

/// The one hearing rule of speech, in a scene and outside: the level at the ear, dB, and what it is heard as.
pub fn voice_at_ear(volume: Volume, p: &VoicePath) -> (f64, HearLevel) {
    let sig = sound::level_at(
        sound::voice_db(volume),
        p.dist_m,
        p.losses_db,
        p.absorption_db_m,
    );
    (
        sig,
        sound::hear_level(sig, p.background_db, p.hearing_loss_db, true),
    )
}

/// The listener catches nothing of the speaker's tongue. Unknown languages are not foreign (`understood`
/// notes the gap).
pub fn foreign(spk: &Repertoire, lis: &Repertoire, key: Stream) -> bool {
    !spk.is_empty()
        && !lis.is_empty()
        && heard_text(
            "",
            spk,
            lis,
            &FamilyDistance::default(),
            HearLevel::Words,
            None,
            key,
        )
        .mode
            == Understand::Foreign
}

/// How words reached a listener.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct WordsReach {
    /// How well he took them in.
    pub level: HearLevel,
    /// The percept they are to him.
    pub percept: PerceptLevel,
    pub strength: f64,
    /// Level at his ear above his own loss, dB, for the wake roll; None = no sound.
    pub at_ear_db: Option<f64>,
}

fn life_medium(m: Medium) -> we_cosmos::life::tables::Medium {
    match m {
        Medium::Water => we_cosmos::life::tables::Medium::Water,
        Medium::Air | Medium::Ground => we_cosmos::life::tables::Medium::Air,
    }
}

/// Reach of a sense of `me` to `other`, m, in the media their heads are in (s03 3.35).
pub fn sense_reach_m(s: &Scene, me: &SceneActor, other: &SceneActor, sense: Sense) -> f64 {
    reach_between(
        sense,
        me.reach_m(sense),
        head_medium(s, me.id),
        head_medium(s, other.id),
    )
}

/// \[NEW\] `sense_reach_m` without a scene: `base_m` is the reach of the sense in its own medium.
pub fn reach_between(sense: Sense, base_m: f64, me_in: Medium, other_in: Medium) -> f64 {
    we_cosmos::life::perception::reach(
        sense,
        base_m,
        life_medium(me_in),
        true,
        Some(life_medium(other_in)),
    )
}

/// Do the words of `speaker` reach `listener`, and how: by the sense that receives the speaker's primary
/// signal. The one rule for the words of a scene (`hears`) and for its percepts (`perception::pass`).
/// `bg_db` = background at the listener (sound only). None = nothing reaches him. A sleeper takes in
/// sound alone (it may wake him).
pub fn words_reach(
    s: &Scene,
    speaker: &SceneActor,
    listener: &SceneActor,
    volume: Volume,
    bg_db: f64,
) -> Option<WordsReach> {
    let (p, q) = (speaker.pos?, listener.pos?);
    let sense = speaker.signal().sense();
    let best = speaker
        .signal()
        .best_level(listener.reach_m(sense) > 0.0, listener.signals());
    if best == HearLevel::None || (listener.asleep && sense != Sense::Hearing) {
        return None;
    }
    let d = p.dist(q);
    let wall = crate::perception::barrier(s, q, p);
    let (sight_blocked, smell_blocked) = wall
        .as_ref()
        .map_or((false, false), |b| (b.sight_blocked, b.smell_blocked));
    let felt = |level, percept| {
        Some(WordsReach {
            level,
            percept,
            strength: 1.0,
            at_ear_db: None,
        })
    };
    match sense {
        Sense::Hearing => {
            let loss = listener.ear_loss_db()?;
            let losses = wall.as_ref().map_or(0.0, |b| b.sound_loss_db)
                + medium_loss_db(s, speaker.id, listener.id);
            let path = VoicePath {
                dist_m: d,
                losses_db: losses,
                background_db: bg_db,
                absorption_db_m: crate::perception::absorption_db_m(s),
                hearing_loss_db: loss,
            };
            let (sig, heard) = voice_at_ear(volume, &path);
            let level = heard.min(best);
            (level != HearLevel::None).then(|| WordsReach {
                level,
                percept: PerceptLevel::Hearing(level),
                strength: sound::snr(sig, bg_db, loss),
                at_ear_db: Some(sig - loss.max(0.0)),
            })
        }
        Sense::Sight | Sense::Light => {
            // the louder it is meant, the larger the sign
            let size = match volume {
                Volume::Loud | Volume::Shout => GestureSize::Big,
                Volume::Normal => GestureSize::Hand,
                Volume::Whisper | Volume::Undertone => GestureSize::Finger,
            };
            // the light that falls on the one who signs
            let lux = listener.eye_lux(crate::fire::lux_at(s, p).unwrap_or(0.0));
            let contrast = crate::perception::smoke_contrast(s, d)?;
            if light::gesture_seen_in(
                d.max(0.1),
                size,
                lux,
                contrast,
                listener.sight,
                sight_blocked,
                true,
            ) {
                felt(best, PerceptLevel::Sight(SightLevel::Figure))
            } else {
                None
            }
        }
        Sense::Smell => {
            let r = sense_reach_m(s, listener, speaker, sense);
            if smell_blocked || !(r > 0.0) || d > r * channels::FAINT_SHARE {
                None
            } else if d <= r * channels::CLEAR_SHARE {
                felt(best, PerceptLevel::Smell(SmellLevel::Clear))
            } else {
                felt(
                    best.min(HearLevel::Voice),
                    PerceptLevel::Smell(SmellLevel::Faint),
                )
            }
        }
        Sense::Vibration | Sense::Echolocation | Sense::Electroreception | Sense::Heat => {
            let r = sense_reach_m(s, listener, speaker, sense);
            let blocked = sight_blocked && sense != Sense::Vibration;
            if blocked || !(r > 0.0) || d > r {
                None
            } else {
                felt(best, PerceptLevel::Vibration(VibrationLevel::Felt))
            }
        }
    }
}

/// How well the words of a speaker at a volume are taken in, by whatever sense receives them (w2 2.2
/// 'hears'): every other living, conscious and waking actor on the arena; 'maskers' are other
/// simultaneous speakers (their voices raise the floor). Each path carries the barrier loss plus the
/// water-surface medium loss of its two heads (s08 3.11: once per path, the utterance in its own medium).
pub fn hears(
    s: &Scene,
    speaker: ActorId,
    volume: Volume,
    maskers: &[(ActorId, Volume)],
) -> BTreeMap<ActorId, HearLevel> {
    ears(s, speaker, volume, maskers, false)
}

/// What reaches the ears of the sleepers. Whether it wakes them is the wake roll of the perception pass.
pub fn sleepers_hear(s: &Scene, speaker: ActorId, volume: Volume) -> BTreeMap<ActorId, HearLevel> {
    ears(s, speaker, volume, &[], true)
}

fn ears(
    s: &Scene,
    speaker: ActorId,
    volume: Volume,
    maskers: &[(ActorId, Volume)],
    asleep: bool,
) -> BTreeMap<ActorId, HearLevel> {
    let mut out = BTreeMap::new();
    let Some(me) = s.actor(speaker).filter(|x| x.pos.is_some()) else {
        return out;
    };
    let absorption = crate::perception::absorption_db_m(s);
    for o in s
        .actors
        .values()
        .filter(|o| o.id != speaker && o.alive && !o.unconscious && o.asleep == asleep)
    {
        let Some(q) = o.pos else { continue };
        let mut levels = vec![crate::perception::background_at(s, q)];
        // only a voice covers a voice
        for (m, v) in maskers.iter().filter(|(m, _)| {
            *m != speaker
                && *m != o.id
                && s.actor(*m)
                    .is_some_and(|x| x.signal().sense() == Sense::Hearing)
        }) {
            if let Some(mp) = s.pos(*m) {
                levels.push(sound::level_at(
                    sound::voice_db(*v),
                    mp.dist(q),
                    medium_loss_db(s, *m, o.id),
                    absorption,
                ));
            }
        }
        let bg = sound::energy_sum(&levels);
        out.insert(
            o.id,
            words_reach(s, me, o, volume, bg).map_or(HearLevel::None, |t| t.level),
        );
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
pub fn understood(
    s: &mut Scene,
    speaker: ActorId,
    listener: ActorId,
    level: HearLevel,
) -> Understanding {
    let (Some(a), Some(b)) = (s.actor(speaker), s.actor(listener)) else {
        return Understanding {
            mode: Understand::None,
            accent: false,
            lang: None,
        };
    };
    if level != HearLevel::Words {
        return Understanding {
            mode: Understand::None,
            accent: false,
            lang: None,
        };
    }
    if a.langs.is_empty() || b.langs.is_empty() {
        s.gap(
            LinkId::Perception,
            "perception.no_languages",
            format!("{speaker}>{listener}"),
        );
        return Understanding {
            mode: Understand::Full,
            accent: false,
            lang: None,
        };
    }
    let h = heard_text(
        "",
        &a.langs,
        &b.langs,
        &FamilyDistance::default(),
        level,
        None,
        s.key_stream(("understood", speaker, listener, u64::from(s.moment))),
    );
    let own = a.home_lang.is_some_and(|hl| {
        b.langs
            .iter()
            .any(|(l, lv)| *l == hl && *lv == LangLevel::Native)
    });
    let foreign_home = a.home_lang.is_some() && !own;
    Understanding {
        mode: h.mode,
        accent: (h.accent || foreign_home) && !own,
        lang: h.lang,
    }
}

/// Does the listener follow orders spoken by the speaker: words heard and the language understood in full.
pub fn follows(s: &mut Scene, speaker: ActorId, listener: ActorId, level: HearLevel) -> bool {
    level == HearLevel::Words
        && matches!(
            understood(s, speaker, listener, level).mode,
            Understand::Full
        )
}

/// What a listener keeps of a line: all of it when he understands it in full, its words without the
/// wording for the gist, the caught words for a few words, nothing of a foreign tongue. The one rule for
/// scenes and daily speech.
pub fn take_text(
    text: &str,
    spk: &Repertoire,
    lis: &Repertoire,
    level: HearLevel,
    key: Stream,
) -> (Understand, Option<String>) {
    let h = heard_text(text, spk, lis, &FamilyDistance::default(), level, None, key);
    let kept = match h.mode {
        Understand::Full => text.to_string(),
        Understand::Gist => tokens(text).join(" "),
        Understand::Words => h.words.join(" "),
        Understand::Foreign | Understand::None => String::new(),
    };
    (h.mode, Some(kept).filter(|t| !t.is_empty()))
}

/// Words said in the scene as one listener took them in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Taken {
    pub how: Understanding,
    pub text: Option<String>,
}

/// `understood` with the text. Who is dead, unconscious or asleep takes in nothing.
pub fn take_in(
    s: &mut Scene,
    speaker: ActorId,
    listener: ActorId,
    level: HearLevel,
    text: &str,
) -> Taken {
    if !s
        .actor(listener)
        .is_some_and(|x| x.alive && !x.asleep && !x.unconscious)
    {
        return Taken {
            how: Understanding {
                mode: Understand::None,
                accent: false,
                lang: None,
            },
            text: None,
        };
    }
    let how = understood(s, speaker, listener, level);
    let (Some(a), Some(b)) = (s.actor(speaker), s.actor(listener)) else {
        return Taken { how, text: None };
    };
    let text = if a.langs.is_empty() || b.langs.is_empty() {
        // `understood` has noted the missing languages and lets the words through as heard.
        (how.mode == Understand::Full).then(|| text.to_string())
    } else {
        take_text(
            text,
            &a.langs,
            &b.langs,
            level,
            s.key_stream(("understood", speaker, listener, u64::from(s.moment))),
        )
        .1
    };
    Taken { how, text }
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
        let Some(me) = s.actors.get(obs) else {
            continue;
        };
        let mut fam = Familiarity::default();
        for (who, last) in &me.known {
            let close = me.ties.get(who).map_or(0, |t| i32::from(t.0));
            fam.people.insert(
                *who,
                Acquaintance {
                    meets: s.config.meets_by_relation.max(0.0).round() as u32,
                    last: Some(*last),
                    close,
                },
            );
        }
        let mut decided: BTreeMap<ActorId, bool> = BTreeMap::new();
        for x in list.iter() {
            let PerceptSource::Actor(src) = x.src else {
                continue;
            };
            // smell and touch of the ground tell an acquaintance close by (s03 3.35 `recognizes`), without a face
            let near = me
                .pos
                .zip(s.pos(src))
                .map_or(f64::INFINITY, |(a, b)| a.dist(b));
            if me.species.is_some()
                && fam.people.contains_key(&src)
                && near <= we_cosmos::life::perception::FAMILIAR_RANGE_M
                && matches!(x.level, PerceptLevel::Smell(_) | PerceptLevel::Vibration(_))
            {
                decided.insert(src, true);
                continue;
            }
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
            let PerceptSource::Actor(src) = x.src else {
                continue;
            };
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
/// else step away from heat; bleeding -> press the wound; else the act he agreed to; else nothing
/// (wait). An order or request was decided first (`decide_ask`); what he agreed to is done when nothing
/// nearer to his skin is on: his fire, a threat, his bleeding.
pub fn utility_policy(reg: &LinkRegistry, s: &mut Scene, a: ActorId) -> Option<Intent> {
    if !s.actor(a)?.able() {
        return None;
    }
    decide_ask(reg, s, a);
    let x = s.actor(a)?;
    let offers = reg.offers(s, a);
    let has = |act: ActionId| offers.iter().find(|o| o.action == act).cloned();
    if s.fire.aflame.contains_key(&a) {
        if let Some(o) = offers.iter().find(|o| {
            o.action == ActionId::FireQuench && matches!(o.target, Target::Myself)
                || o.target == Target::Actor(a) && o.action == ActionId::FireQuench
        }) {
            return Some(Intent::new(o.action, o.target.clone()));
        }
    }
    let threat = s
        .perception
        .last
        .get(&a)
        .is_some_and(|l| l.iter().any(|q| q.flags.contains(&PerceptFlag::Threat)));
    if threat || x.fear == FearState::Panic {
        if let Some(o) = has(ActionId::FireFlee).or_else(|| has(ActionId::FireStepAway)) {
            return Some(Intent::new(o.action, o.target));
        }
    }
    if let Some(o) = has(ActionId::PressWound) {
        return Some(Intent::new(o.action, o.target));
    }
    agreed_act(reg, s, a)
}

/// Himself is one target, however the asker named him.
fn same_target(a: ActorId, x: &Target, y: &Target) -> bool {
    let own = |t: &Target| {
        if *t == Target::Actor(a) || *t == Target::None {
            Target::Myself
        } else {
            t.clone()
        }
    };
    own(x) == own(y)
}

/// He stands already where "come here" wants him.
fn near_already(s: &Scene, a: ActorId, action: ActionId, target: &Target) -> bool {
    action == ActionId::Approach
        && target
            .actor()
            .and_then(|b| s.dist(a, b))
            .is_some_and(|d| d <= APPROACH_STOP_M)
}

/// An actor without a controller decides what was asked of him last, once. An act he cannot do now is a
/// no. An order passes the keyed roll p = 0.5 + cohesion / 4 + trust / 400 \[unverified\]; a request is
/// granted when it is a plain favour and the asker is not of another side.
pub fn decide_ask(reg: &LinkRegistry, s: &mut Scene, a: ActorId) {
    let Some((by, order, what)) = social::orders_for(s, a)
        .last()
        .map(|o| (o.by, o.order, o.what.clone()))
    else {
        return;
    };
    let Some(what) = what else {
        social::mark_order(s, a, false);
        return;
    };
    let possible = match &what {
        AskedAct::Leave { .. } => true,
        AskedAct::Link { action, target } => {
            near_already(s, a, *action, target)
                || reg
                    .offers(s, a)
                    .iter()
                    .any(|o| o.action == *action && same_target(a, &o.target, target))
        }
    };
    let favour = match &what {
        AskedAct::Leave { .. } => true,
        AskedAct::Link { action, .. } => social::plain_favour(*action),
    };
    let yes = possible
        && if order {
            let trust = s
                .actor(a)
                .and_then(|x| x.ties.get(&by))
                .map_or(0.0, |t| f64::from(t.1));
            let coh = s
                .actor(a)
                .and_then(|x| x.group)
                .map_or(0.5, |g| social::cohesion_of(s, g));
            let p = (0.5 + coh / 4.0 + trust / 400.0).clamp(0.0, 1.0);
            s.unit(("policy", "obey", a, by, u64::from(s.moment))) < p
        } else {
            favour && !social::hostile(s, a, by)
        };
    social::mark_order(s, a, yes);
    if yes {
        s.society.agreed.insert(a, what);
    }
}

/// The act he agreed to, while his own offers still have it. A walk goes on until he is there; any other
/// act is done once. What is not offered any more is forgotten.
pub fn agreed_act(reg: &LinkRegistry, s: &mut Scene, a: ActorId) -> Option<Intent> {
    let Some(AskedAct::Link { action, target }) = s.society.agreed.get(&a).cloned() else {
        return None;
    };
    let offer = reg
        .offers(s, a)
        .into_iter()
        .find(|o| o.action == action && same_target(a, &o.target, &target));
    if offer.is_none() || action != ActionId::Approach {
        s.society.agreed.remove(&a);
    }
    offer.map(|o| Intent::new(o.action, o.target))
}

/// Crowd policy without a model (w2 3.8, kept as the plain NPC policy): a crowd member who noticed
/// a percept flagged 'threat' takes the first offered flee action, else waits.
pub fn crowd_flee(
    reg: &LinkRegistry,
    s: &Scene,
    a: ActorId,
    noticed: &[Percept],
) -> Option<Intent> {
    if !noticed
        .iter()
        .any(|q| q.flags.contains(&PerceptFlag::Threat))
    {
        return None;
    }
    reg.offers(s, a)
        .into_iter()
        .find(|o| matches!(o.action, ActionId::FireFlee | ActionId::FireStepAway))
        .map(|o| Intent::new(o.action, o.target))
}

/// Best sight step and hearing level of an observer's percepts of a source.
pub fn best_levels(
    list: &[Percept],
    src: ActorId,
) -> (we_contracts::scales::SightLevel, Option<HearLevel>) {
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
