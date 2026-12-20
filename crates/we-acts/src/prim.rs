//! The closed primitive vocabulary (s11 2.1, 2.2, 3.1): 65 motor, cognitive and social primitives, their
//! preconditions, declared effects, sensory signatures, base times and risks. The table is embedded
//! (data/primitives.tsv) and checked at load time: the set of rows must equal the enum exactly.

use crate::error::CatalogError;
use serde::{Deserialize, Serialize};
use we_contracts::effect::TraceKind;
use we_contracts::keys::{PropKey, SpecKey, StateKey};
use we_contracts::scales::Role;
use we_core::scale::{Difficulty, SkillId};

/// A closed enum with stable snake_case keys (local twin of the contracts scale macro).
macro_rules! closed {
    ($(#[$m:meta])* $name:ident { $($v:ident => $k:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        pub enum $name {
            $(#[serde(rename = $k)] $v),+
        }
        impl $name {
            /// Every value in declaration order.
            pub const ALL: &'static [$name] = &[$($name::$v),+];
            /// Stable serialized key.
            pub const fn key(self) -> &'static str {
                match self { $($name::$v => $k),+ }
            }
            pub fn from_key(s: &str) -> Option<$name> {
                match s { $($k => Some($name::$v),)+ _ => None }
            }
            /// Position in the scale (0 = first).
            pub fn index(self) -> usize {
                self as usize
            }
        }
        impl ::core::fmt::Display for $name {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                f.write_str(self.key())
            }
        }
    };
}
pub(crate) use closed;

closed!(
    /// The 65 primitives, exact closed set (Python primitives.NAMES order).
    Prim {
        MoveSelf => "move_self", Posture => "posture", Grasp => "grasp", Release => "release", Carry => "carry",
        ExertForce => "exert_force", Throw => "throw", Strike => "strike",
        Place => "place", Attach => "attach", Detach => "detach", Open => "open", Close => "close", Wear => "wear",
        Doff => "doff", Operate => "operate",
        Cut => "cut", Break => "break", Deform => "deform", Mix => "mix", Pour => "pour",
        ApplySubstance => "apply_substance", RemoveSubstance => "remove_substance", Heat => "heat", Cool => "cool",
        Ignite => "ignite", Extinguish => "extinguish", Wet => "wet", Dry => "dry", Assemble => "assemble",
        Dismantle => "dismantle", Plant => "plant", Harvest => "harvest", Dig => "dig",
        Ingest => "ingest", Expel => "expel", BreatheHold => "breathe_hold", Rest => "rest", Sleep => "sleep",
        Groom => "groom", Treat => "treat", BodyContact => "body_contact",
        Perceive => "perceive", Search => "search", Measure => "measure", Recall => "recall", Practice => "practice",
        Say => "say", Gesture => "gesture", Show => "show", EmitSound => "emit_sound", WriteMark => "write_mark",
        ReadMark => "read_mark", Express => "express",
        TransferPossession => "transfer_possession", Exchange => "exchange", Bind => "bind", Command => "command",
        Permit => "permit", Declare => "declare", Rite => "rite",
        Wait => "wait", KeepDoing => "keep_doing", Stop => "stop",
        ControlCreature => "control_creature",
    });

/// Number of primitives (the closed set).
pub const PRIM_COUNT: usize = 65;

closed!(
    /// Group of a primitive (the "group" column is authoritative).
    PrimGroup { Body => "body", Thing => "thing", Matter => "matter", BodyEx => "body_ex", Mind => "mind", Sign => "sign", Society => "society", Time => "time" });
closed!(
    /// Sight signature of a primitive: the sight level an observer needs to notice it.
    SightSig { None => "", Motion => "motion", Figure => "figure", Detail => "detail" });
closed!(
    /// Sound signature. Needed hearing level: Quiet -> voice, Noise -> noise, Loud -> noise.
    SoundSig { None => "", Quiet => "quiet", Noise => "noise", Loud => "loud" });
closed!(
    /// Smell signature.
    SmellSig { None => "", Faint => "faint", Clear => "clear" });
closed!(
    /// Risk column of a primitive: what a mishap does.
    Risk { Cut => "cut", Burn => "burn", Strain => "strain", Hurt => "hurt", Fall => "fall", Choke => "choke", Spill => "spill" });
closed!(
    /// Energy-cost key of a primitive (s11 3.6).
    MetKey { Walk => "walk", Stand => "stand", Hands => "hands", Sit => "sit", Carry => "carry", Lift => "lift", Fight => "fight", Cook => "cook", Sleep => "sleep", Rest => "rest", Dig => "dig", Garden => "garden" });
closed!(
    /// Body need served by a primitive ("need:<n>" effect).
    BodyNeed { Food => "food", Relief => "relief", Breath => "breath", Rest => "rest", Sleep => "sleep" });
closed!(
    /// Kind of a signal a primitive sends ("signal:<kind>" effect).
    SignalKind { Touch => "touch", Say => "say", Gesture => "gesture", Show => "show", Sound => "sound", Express => "express", Command => "command", Permit => "permit", Declare => "declare", Rite => "rite" });

/// An ordered set of alternative props ("a|b"); the first is the proper one, the rest are makeshift
/// (s11 8.5 tool quality).
pub type PropAlts = Vec<PropKey>;

/// A precondition of a primitive, checked in table order by the judge.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Need {
    /// Conscious and not asleep (body gate).
    Awake,
    /// N free hands.
    Hands(u8),
    /// Species grip (species gate only).
    Grip,
    /// Fine motor control (species gate only).
    Fine,
    Speech,
    /// Enough light to discern a small object.
    Light,
    Reach(Role),
    Held(Role),
    Lift(Role),
    Prop(Role, PropAlts),
    Tool(Role, PropAlts),
    PlaceHas(PropAlts),
}

fn role_of(s: &str, ctx: &str) -> Result<Role, CatalogError> {
    Role::from_key(s).ok_or_else(|| CatalogError::bad(ctx, format!("unknown role '{s}'")))
}

fn alts_of(s: &str, ctx: &str) -> Result<PropAlts, CatalogError> {
    let v: Result<Vec<PropKey>, _> = s.split('|').map(PropKey::new).collect();
    match v {
        Ok(v) if !v.is_empty() => Ok(v),
        _ => Err(CatalogError::bad(ctx, format!("bad prop list '{s}'"))),
    }
}

impl Need {
    /// Parse one need key: awake | hands:N | grip | fine | speech | light | reach:R | held:R | lift:R |
    /// prop:R:a|b | tool:R:a|b | place:a|b.
    pub fn parse(s: &str) -> Result<Need, CatalogError> {
        let ctx = "need";
        let mut it = s.splitn(3, ':');
        let head = it.next().unwrap_or("");
        let a = it.next();
        let b = it.next();
        let need_a = || a.ok_or_else(|| CatalogError::bad(ctx, format!("'{s}' lacks an argument")));
        Ok(match head {
            "awake" => Need::Awake,
            "grip" => Need::Grip,
            "fine" => Need::Fine,
            "speech" => Need::Speech,
            "light" => Need::Light,
            "hands" => Need::Hands(need_a()?.parse().map_err(|_| CatalogError::bad(ctx, format!("bad hands count in '{s}'")))?),
            "reach" => Need::Reach(role_of(need_a()?, ctx)?),
            "held" => Need::Held(role_of(need_a()?, ctx)?),
            "lift" => Need::Lift(role_of(need_a()?, ctx)?),
            "prop" | "tool" => {
                let role = role_of(need_a()?, ctx)?;
                let alts = alts_of(b.ok_or_else(|| CatalogError::bad(ctx, format!("'{s}' lacks props")))?, ctx)?;
                if head == "prop" {
                    Need::Prop(role, alts)
                } else {
                    Need::Tool(role, alts)
                }
            }
            "place" => {
                // "place:a|b": everything after the first colon is the alternative list.
                let rest = &s[head.len() + 1..];
                Need::PlaceHas(alts_of(rest, ctx)?)
            }
            _ => return Err(CatalogError::bad(ctx, format!("unknown need '{s}'"))),
        })
    }
    /// The role a need refers to, if any.
    pub fn role(&self) -> Option<Role> {
        match self {
            Need::Reach(r) | Need::Held(r) | Need::Lift(r) | Need::Prop(r, _) | Need::Tool(r, _) => Some(*r),
            _ => None,
        }
    }
}

/// Target of an "at:R:<actor|role>" effect.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AtTarget {
    Actor,
    Role(Role),
}

/// A declared effect of a primitive. Python emitted only State, Made and Trace (PY-BUG-1); here every
/// spec maps to a typed effect in 'outcome'.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectSpec {
    State(Role, StateKey),
    Made(SpecKey),
    Trace(TraceKind),
    Hold(Role),
    Drop(Role),
    At(Role, AtTarget),
    PlaceActor,
    Posture,
    Need(BodyNeed),
    Signal(SignalKind),
    Known(Role),
    Skill(Role),
    Owner(Role, Role),
    Obligation,
    Found,
    Time,
    Process,
}

impl EffectSpec {
    pub fn parse(s: &str) -> Result<EffectSpec, CatalogError> {
        let ctx = "effect";
        let bad = || CatalogError::bad(ctx, format!("bad effect '{s}'"));
        let parts: Vec<&str> = s.split(':').collect();
        Ok(match parts.as_slice() {
            ["state", r, key] => EffectSpec::State(role_of(r, ctx)?, StateKey::new(*key).map_err(|_| bad())?),
            ["made", kind] => EffectSpec::Made(SpecKey::new(*kind).map_err(|_| bad())?),
            ["trace", kind] => EffectSpec::Trace(TraceKind::from_key(kind).ok_or_else(bad)?),
            ["hold", r] => EffectSpec::Hold(role_of(r, ctx)?),
            ["drop", r] => EffectSpec::Drop(role_of(r, ctx)?),
            ["at", r, "actor"] => EffectSpec::At(role_of(r, ctx)?, AtTarget::Actor),
            ["at", r, to] => EffectSpec::At(role_of(r, ctx)?, AtTarget::Role(role_of(to, ctx)?)),
            ["place", "actor"] => EffectSpec::PlaceActor,
            ["posture"] => EffectSpec::Posture,
            ["need", n] => EffectSpec::Need(BodyNeed::from_key(n).ok_or_else(bad)?),
            ["signal", k] => EffectSpec::Signal(SignalKind::from_key(k).ok_or_else(bad)?),
            ["known", r] => EffectSpec::Known(role_of(r, ctx)?),
            ["skill", r] => EffectSpec::Skill(role_of(r, ctx)?),
            ["owner", r, r2] => EffectSpec::Owner(role_of(r, ctx)?, role_of(r2, ctx)?),
            ["obligation"] => EffectSpec::Obligation,
            ["found"] => EffectSpec::Found,
            ["time"] => EffectSpec::Time,
            ["process"] => EffectSpec::Process,
            _ => return Err(bad()),
        })
    }
}

/// Provenance of a base time.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimeSource {
    /// Body timing table key.
    Timing(String),
    /// Methods-Time Measurement element codes.
    Mtm1(String),
    /// Order-of-magnitude estimate. \[unverified\]
    Estimate,
}

/// 1 TMU = 1/100000 h = 0.036 s (MTM-1).
pub const TMU_S: f64 = 0.036;
/// MTM-1 element values in TMU: reach 30 cm case B, grasp 1A, turn 90 degrees small, move 30 cm case B,
/// release 1.
pub const MTM_R30B: f64 = 12.9;
pub const MTM_G1A: f64 = 2.0;
pub const MTM_T90S: f64 = 5.4;
pub const MTM_M30B: f64 = 13.4;
pub const MTM_RL1: f64 = 2.0;
/// One fight round of the reference adult, seconds.
pub const ROUND_S: f64 = 3.0;

/// Body timing table of the reference adult (30 y), seconds (s11 3.1). Only 'open_door' and
/// 'close_door' feed a base time; the others are provenance of stored values.
pub fn timing_s(key: &str) -> Option<f64> {
    Some(match key {
        // 0.415 x height / walking speed, computed. [unverified]
        "step" => 0.4955,
        "stand_up" => ROUND_S / 2.0,
        "take" => 1.0,
        // TMU_S x (R30B + G1A + T90S + M30B + RL1) = 1.2852 s.
        "open_door" => TMU_S * (MTM_R30B + MTM_G1A + MTM_T90S + MTM_M30B + MTM_RL1),
        // TMU_S x (R30B + G1A + M30B + RL1) = 1.0908 s.
        "close_door" => TMU_S * (MTM_R30B + MTM_G1A + MTM_M30B + MTM_RL1),
        "strike" => ROUND_S,
        "bandage" => 60.0,
        // 1/5 syllable per second (Pellegrino et al. 2011).
        "syllable" => 0.2,
        "hand_over" => 1.5,
        _ => return None,
    })
}

/// One row of the primitive table.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrimDef {
    pub prim: Prim,
    pub group: PrimGroup,
    /// Roles the primitive understands.
    pub roles: Vec<Role>,
    /// Preconditions in judge order.
    pub needs: Vec<Need>,
    pub effects: Vec<EffectSpec>,
    pub sight: SightSig,
    pub sound: SoundSig,
    pub smell: SmellSig,
    /// Seconds of the reference adult per unit of work (> 0).
    pub base_s: f64,
    /// The base time came from the timing table (door primitives): multiplied by the manual factor.
    pub door: bool,
    pub src: TimeSource,
    pub met: Option<MetKey>,
    pub skill: Option<SkillId>,
    /// Base difficulty (empty in data = Average).
    pub diff: Difficulty,
    pub risk: Option<Risk>,
    /// Trace left on success.
    pub trace: Option<TraceKind>,
}

impl PrimDef {
    pub fn has_need(&self, f: impl Fn(&Need) -> bool) -> bool {
        self.needs.iter().any(f)
    }
    pub fn has_state_effect(&self) -> bool {
        self.effects.iter().any(|e| matches!(e, EffectSpec::State(..)))
    }
}

/// Difficulty by its data key.
pub fn difficulty_of(s: &str) -> Option<Difficulty> {
    Some(match s {
        "routine" => Difficulty::Routine,
        "easy" => Difficulty::Easy,
        "" | "average" => Difficulty::Average,
        "hard" => Difficulty::Hard,
        "very_hard" => Difficulty::VeryHard,
        "extreme" => Difficulty::Extreme,
        _ => return None,
    })
}

/// Split a TSV text into rows of cells, skipping comments, blank lines and an optional header.
pub(crate) fn tsv_rows<'a>(text: &'a str, header_first: &str) -> Vec<(usize, Vec<&'a str>)> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let cells: Vec<&str> = line.split('\t').map(str::trim).collect();
        if !header_first.is_empty() && cells.first().copied() == Some(header_first) {
            continue;
        }
        out.push((i + 1, cells));
    }
    out
}

/// Parse and validate the primitive table (s11 3.1 load-time validation). The result is indexed by
/// 'Prim::index'.
pub fn parse_primitives(tsv: &str) -> Result<Vec<PrimDef>, CatalogError> {
    let ctx = "primitives";
    let mut by: Vec<Option<PrimDef>> = vec![None; Prim::ALL.len()];
    for (line, c) in tsv_rows(tsv, "prim") {
        if c.len() != 15 {
            return Err(CatalogError::bad(ctx, format!("line {line}: {} columns, 15 expected", c.len())));
        }
        let prim = Prim::from_key(c[0]).ok_or_else(|| CatalogError::bad(ctx, format!("line {line}: unknown primitive '{}'", c[0])))?;
        let at = |what: &str| CatalogError::bad(ctx, format!("{}: bad {what}", prim.key()));
        if by[prim.index()].is_some() {
            return Err(CatalogError::bad(ctx, format!("duplicate primitive '{}'", prim.key())));
        }
        let group = PrimGroup::from_key(c[1]).ok_or_else(|| at("group"))?;
        let mut roles = Vec::new();
        for r in c[2].split(',').filter(|s| !s.is_empty()) {
            roles.push(role_of(r.trim(), ctx)?);
        }
        let needs = c[3].split_whitespace().map(Need::parse).collect::<Result<Vec<_>, _>>()?;
        let effects = c[4].split_whitespace().map(EffectSpec::parse).collect::<Result<Vec<_>, _>>()?;
        let sight = SightSig::from_key(c[5]).ok_or_else(|| at("sight"))?;
        let sound = SoundSig::from_key(c[6]).ok_or_else(|| at("sound"))?;
        let smell = SmellSig::from_key(c[7]).ok_or_else(|| at("smell"))?;
        let src = if let Some(k) = c[9].strip_prefix("timing:") {
            TimeSource::Timing(k.to_string())
        } else if let Some(k) = c[9].strip_prefix("MTM-1:") {
            TimeSource::Mtm1(k.to_string())
        } else if c[9] == "est" {
            TimeSource::Estimate
        } else {
            return Err(at("src"));
        };
        let (base_s, door) = if c[8].is_empty() {
            match &src {
                TimeSource::Timing(k) => (timing_s(k).ok_or_else(|| at("timing key"))?, true),
                _ => return Err(at("base_s (empty without a timing source)")),
            }
        } else {
            (c[8].parse::<f64>().map_err(|_| at("base_s"))?, false)
        };
        if !(base_s.is_finite() && base_s > 0.0) {
            return Err(at("base_s (must be > 0)"));
        }
        let met = if c[10].is_empty() { None } else { Some(MetKey::from_key(c[10]).ok_or_else(|| at("met"))?) };
        let skill = if c[11].is_empty() { None } else { Some(SkillId::builtin_by_name(c[11]).ok_or_else(|| at("skill"))?) };
        let diff = difficulty_of(c[12]).ok_or_else(|| at("diff"))?;
        let risk = if c[13].is_empty() { None } else { Some(Risk::from_key(c[13]).ok_or_else(|| at("risk"))?) };
        let trace = if c[14].is_empty() { None } else { Some(TraceKind::from_key(c[14]).ok_or_else(|| at("trace"))?) };
        for n in &needs {
            if let Some(r) = n.role() {
                if !roles.contains(&r) {
                    return Err(CatalogError::bad(ctx, format!("{}: need refers to role '{}' the primitive does not take", prim.key(), r.key())));
                }
            }
        }
        by[prim.index()] = Some(PrimDef { prim, group, roles, needs, effects, sight, sound, smell, base_s, door, src, met, skill, diff, risk, trace });
    }
    let mut out = Vec::with_capacity(by.len());
    for (i, d) in by.into_iter().enumerate() {
        match d {
            Some(d) => out.push(d),
            None => return Err(CatalogError::bad(ctx, format!("primitive '{}' has no row", Prim::ALL[i].key()))),
        }
    }
    Ok(out)
}
