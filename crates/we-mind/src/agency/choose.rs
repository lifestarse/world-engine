//! Need urgency and the deterministic utility choice (s07 3.10; Py agency/choose.py). Utility AI pattern
//! (Dave Mark 2009, quadratic urgency curves); ties are broken by a keyed draw, never by iteration order.
//!
//! [NEW] terms, switched by `AgencyConfig` (on by default, DECISIONS.md 11): personality multipliers (8.4),
//! hygiene and social needs (8.3), rent urgency (8.2), a Flee role from fear (8.5). With the needs of 8.3
//! comes the rule of the night's sleep: who has slept it off is not sent back to bed by the night window,
//! and nobody goes to bed outside it before a normal waking day is over (DECISIONS.md 36). The state of the body
//! (cold, heat, pain, illness, wounds) and who lies hurt beside him count too, and nobody seeks the company of
//! somebody he cannot stand.

use crate::agency::schedule::{
    rested_min, schedule_day, schedule_window, waking_day, Role, RoleScores, SCORE_REST, SLEEP_MIN,
};
use crate::config::MindConfig;
use crate::det::{det_u64, D_CHOOSE};
use crate::mind::traits::{Trait, Traits};
use crate::person::work::to_std;
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use we_body::signs::WoundNeed;
use we_contracts::actions::{ActionRequest, TargetRef};
use we_contracts::keys::VerbKey;
use we_core::id::{ActorId, PersonId, PlaceId, WorldSeed};

/// NEED_LIMIT sleep 1200 min awake \[own\].
pub const LIMIT_SLEEP: u32 = 1200;
/// NEED_LIMIT eat 360 min since food \[own\].
pub const LIMIT_EAT: u32 = 360;
/// NEED_LIMIT drink 240 min since drink \[own\].
pub const LIMIT_DRINK: u32 = 240;
/// FED_MIN = 120: a meal window is skipped this soon after food.
pub const FED_MIN: u32 = 120;
/// [NEW] The night window is skipped below this sleep pressure (minutes awake that build it): its own
/// length, so who wakes rested inside the window is up for the rest of it, whenever he went to bed. Of a
/// 1440 min day; `rested_min` for any.
pub const RESTED_MIN: u32 = SLEEP_MIN as u32;
/// [NEW] The need for sleep sends nobody to bed outside the night window below this sleep pressure: the
/// normal waking day of the body (s06 3.2, 16 h). Of a 1440 min day; `waking_day` for any.
pub const WAKING_DAY: u32 = we_body::needs::NORM_WAKE as u32;
/// BASE_REST = 100.
pub const BASE_REST: i32 = 100;
/// SAD = -300 (below: rest and talk + 300).
pub const SAD: i16 = -300;
/// SAD_BONUS = 300.
pub const SAD_BONUS: i32 = 300;
/// REPEAT_PENALTY = 400.
pub const REPEAT_PENALTY: i32 = 400;
/// [NEW] 8.3 hygiene: minutes since washing, limit ~24 h (a need of the human body, not the day of the planet).
pub const LIMIT_HYGIENE: u32 = 1440;
/// [NEW] 8.3 social: minutes since talking, limit ~720 (scaled by the talk trait).
pub const LIMIT_SOCIAL: u32 = 720;
/// [NEW] 8.2 rent urgency reaches 1000 seven days after the due day.
pub const RENT_RAMP_DAYS: u32 = 7;

/// \[NEW\] \[unverified\] Most an unwell body raises Rest to: under the night window (800), so he still goes to bed.
pub const UNWELL_REST_MAX: i32 = 790;
/// \[NEW\] \[unverified\] Somebody beside him has an open wound.
pub const SCORE_HELP: i32 = 920;
/// \[NEW\] \[unverified\] He has an open wound himself.
pub const SCORE_CARE: i32 = 930;
/// \[NEW\] \[unverified\] Somebody beside him lies unconscious.
pub const SCORE_HELP_DOWN: i32 = 950;
/// \[NEW\] \[unverified\] Somebody beside him bleeds.
pub const SCORE_HELP_BLEEDING: i32 = 1800;
/// \[NEW\] \[unverified\] He bleeds himself.
pub const SCORE_CARE_BLEEDING: i32 = 1900;
/// \[NEW\] \[unverified\] He owes his body the food of a day: above every window and what a dark mood makes of Rest (at
/// most (500 + 300) x 2).
pub const SCORE_STARVED: i32 = 1650;
/// \[NEW\] \[unverified\] He lacks 2 % of his body in water: above hunger.
pub const SCORE_PARCHED: i32 = 1700;

/// urgency(min, limit) = 0 for None or <= 0, else min(1000, min^2 * 1000 // limit^2).
pub fn urgency(min: Option<u32>, limit: u32) -> i32 {
    match min {
        None | Some(0) => 0,
        Some(m) => {
            // Saturate first: at or past the limit the urgency is full; below it m < limit <= u32::MAX,
            // and u128 keeps m*m*1000 exact for every u32.
            let l = limit.max(1);
            if m >= l {
                return 1000;
            }
            let l = u128::from(l);
            (u128::from(m) * u128::from(m) * 1000 / (l * l)).min(1000) as i32
        }
    }
}

/// [NEW] 8.3 The social limit of a person in minutes since its last talk: `LIMIT_SOCIAL` over
/// (0.5 + share of the talk trait); without traits the average person's.
pub fn social_limit(traits: Option<Traits>) -> u32 {
    let talk_share = traits.map_or(0.5, |t| t.share(Trait::Talk));
    (f64::from(LIMIT_SOCIAL) / (0.5 + talk_share)).round() as u32
}

/// \[NEW\] What his body tells him: permille 0..=1000, and the state of his wounds.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BodyNeeds {
    pub cold: u16,
    pub hot: u16,
    pub pain: u16,
    pub ill: u16,
    /// The water and the food he lacks, less what is on its way in the gut. A long hot shift takes more than the hours
    /// since the last cup tell.
    #[serde(default)]
    pub thirst: u16,
    #[serde(default)]
    pub hunger: u16,
    pub wound: WoundNeed,
    /// He bleeds, dressed or not: hands on the wound still slow it.
    #[serde(default)]
    pub bleeds: bool,
}

impl BodyNeeds {
    /// The largest of cold, heat, pain and illness.
    pub fn worst(self) -> u16 {
        self.cold.max(self.hot).max(self.pain).max(self.ill)
    }
}

/// \[NEW\] What somebody beside him needs, the more urgent the greater.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HelpNeed {
    /// An open wound.
    Open,
    /// Unconscious.
    Down,
    /// Bleeding.
    Bleeding,
}

/// What the world shows the brain at one decision (Py "view" dict).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AgentView {
    pub id: PersonId,
    pub seed: WorldSeed,
    /// Personal minute of this action.
    pub pm: i64,
    pub day_minutes: u32,
    pub workday: bool,
    /// Shift in standard minutes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shift_std: Option<(u16, u16)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub awake_min: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub food_min: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drink_min: Option<u32>,
    pub mood_p: i16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<Role>,
    #[serde(default)]
    pub partners: Vec<PersonId>,
    #[serde(default)]
    pub refused: BTreeSet<VerbKey>,
    // ---- [NEW] inputs of the improved terms (ignored in Python parity).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub traits: Option<Traits>,
    #[serde(default)]
    pub stress: i16,
    /// Sleep pressure as the minutes awake that build it (we-body `awake_equiv_min`). A sleep that was
    /// broken off leaves much of it, which `awake_min` cannot tell. None: `awake_min` stands for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sleep_pressure_min: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wash_min: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub talk_min: Option<u32>,
    /// Minutes since the rent fell due (None: nothing owed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rent_overdue_min: Option<u32>,
    #[serde(default)]
    pub fear: f64,
    /// What each partner is worth to him: closeness, less the grudge, plus what he feels when he thinks of him.
    /// Below `AgencyConfig.partner_floor` he does not seek him out.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub partner_value: BTreeMap<PersonId, i16>,
    /// The state of his body.
    #[serde(default)]
    pub body: BodyNeeds,
    /// How exhausted he is, 0..=5 (we-body `exhausted_level`): at 5 he does not choose what he cannot do
    /// (`person::verbs::too_tired`).
    #[serde(default)]
    pub exhausted: u8,
    /// Who beside him needs help.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub beside: BTreeMap<PersonId, HelpNeed>,
    /// A healer of the settlement he can go to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub healer: Option<PersonId>,
    /// Who cried for help within his hearing, and where: he has not got there yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub called: Option<(PersonId, PlaceId)>,
    /// Where the healer is whom he can fetch for the one who bleeds beside him.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetch: Option<PlaceId>,
}

impl AgentView {
    /// A view with no needs, no mood and no [NEW] inputs.
    pub fn new(id: PersonId, seed: WorldSeed, pm: i64, day_minutes: u32) -> AgentView {
        AgentView {
            id,
            seed,
            pm,
            day_minutes,
            workday: false,
            shift_std: None,
            awake_min: None,
            food_min: None,
            drink_min: None,
            mood_p: 0,
            last: None,
            partners: vec![],
            refused: BTreeSet::new(),
            traits: None,
            stress: 0,
            sleep_pressure_min: None,
            wash_min: None,
            talk_min: None,
            rent_overdue_min: None,
            fear: 0.0,
            partner_value: BTreeMap::new(),
            body: BodyNeeds::default(),
            exhausted: 0,
            beside: BTreeMap::new(),
            healer: None,
            called: None,
            fetch: None,
        }
    }

    /// Fill the sleep and food needs from a body needs read-out (we-body s06 3.2). [NEW] bridge: the body
    /// keeps reserves, not "minutes since food", so the hunger and thirst permille are mapped to the
    /// equivalent minutes (1000 permille = the need limit, urgency 1000).
    pub fn with_body(mut self, nv: &we_body::needs::NeedsView) -> AgentView {
        self.awake_min = if nv.asleep {
            Some(0)
        } else {
            Some(nv.awake_min.max(0.0) as u32)
        };
        let eq =
            |pm: f64, limit: u32| Some((pm.clamp(0.0, 2000.0) / 1000.0 * f64::from(limit)) as u32);
        self.food_min = eq(nv.hunger_pm, LIMIT_EAT);
        self.drink_min = eq(nv.thirst_pm, LIMIT_DRINK);
        self
    }
}

fn raise(out: &mut RoleScores, role: Role, u: i32) {
    if u > 0 && u > out.get(&role).copied().unwrap_or(0) {
        out.insert(role, u);
    }
}

/// Role scores at a local minute.
pub fn scores(view: &AgentView, local_minute: u32, cfg: &MindConfig) -> RoleScores {
    let ag = &cfg.agency;
    let std = to_std(local_minute, view.day_minutes);
    let mut out = if ag.extra_needs {
        schedule_day(
            local_minute,
            std,
            view.day_minutes,
            view.shift_std,
            view.workday,
        )
    } else {
        schedule_window(std, view.shift_std, view.workday)
    };
    if out.contains_key(&Role::Eat) && view.food_min.is_some_and(|f| f < FED_MIN) {
        out.remove(&Role::Eat);
    }
    let mut sleepy = true;
    if ag.extra_needs {
        let pressure = view.sleep_pressure_min.or(view.awake_min);
        if out.contains_key(&Role::Sleep) {
            if pressure.is_some_and(|p| p < rested_min(view.day_minutes)) {
                // He has slept: what is left of the night is quiet free time.
                out.remove(&Role::Sleep);
                out.insert(Role::Rest, SCORE_REST);
                sleepy = false;
            }
        } else {
            // The urgency alone passes the free time after 14 h, and bedtime would creep back day by day.
            sleepy = pressure.is_some_and(|p| p >= waking_day(view.day_minutes));
        }
    }
    if sleepy {
        raise(&mut out, Role::Sleep, urgency(view.awake_min, LIMIT_SLEEP));
    }
    raise(&mut out, Role::Eat, urgency(view.food_min, LIMIT_EAT));
    raise(&mut out, Role::Drink, urgency(view.drink_min, LIMIT_DRINK));
    if ag.body_needs {
        raise(&mut out, Role::Eat, i32::from(view.body.hunger));
        raise(&mut out, Role::Drink, i32::from(view.body.thirst));
    }
    if ag.extra_needs {
        raise(&mut out, Role::Wash, urgency(view.wash_min, LIMIT_HYGIENE));
        if !view.partners.is_empty() {
            raise(
                &mut out,
                Role::Talk,
                urgency(view.talk_min, social_limit(view.traits)),
            );
        }
        let rent = view.rent_overdue_min.map(|m| m.max(1));
        raise(
            &mut out,
            Role::Housing,
            urgency(rent, RENT_RAMP_DAYS * view.day_minutes.max(1)).max(if rent.is_some() {
                1
            } else {
                0
            }),
        );
    }
    let rest = out.get(&Role::Rest).copied().unwrap_or(0).max(BASE_REST);
    out.insert(Role::Rest, rest);
    if view.mood_p < SAD {
        *out.entry(Role::Rest).or_insert(0) += SAD_BONUS;
        let t = out.get(&Role::Talk).copied().unwrap_or(BASE_REST);
        out.insert(Role::Talk, t + SAD_BONUS);
    }
    if let Some(last) = view.last.filter(|l| l.once()) {
        if let Some(v) = out.get_mut(&last) {
            *v = (*v - REPEAT_PENALTY).max(0);
        }
    }
    if view.shift_std.is_none() {
        out.remove(&Role::Work);
    }
    if ag.personality {
        let tr = view.traits.unwrap_or_default();
        let mul = |out: &mut RoleScores, r: Role, k: f64| {
            if let Some(v) = out.get_mut(&r) {
                *v = (f64::from(*v) * k).round() as i32;
            }
        };
        mul(&mut out, Role::Talk, 0.5 + tr.share(Trait::Talk));
        mul(
            &mut out,
            Role::Rest,
            1.0 + f64::from(view.stress.clamp(0, 1000)) / 1000.0,
        );
        mul(
            &mut out,
            Role::Work,
            0.75 + 0.5 * tr.share(Trait::Obedience),
        );
    }
    // [NEW] An unwell body wants rest and works the less; wounds, his own or those of somebody beside him, come first.
    if ag.body_needs {
        let worst = i32::from(view.body.worst()).min(1000);
        if worst > 0 {
            raise(&mut out, Role::Rest, worst.min(UNWELL_REST_MAX));
            if let Some(w) = out.get_mut(&Role::Work) {
                *w = *w * (1000 - worst) / 1000;
            }
            if out.get(&Role::Work) == Some(&0) {
                out.remove(&Role::Work);
            }
        }
        // Whole needs of the body come before moods and habits, also when he has just drunk and still lacks water.
        if view.body.thirst >= 1000 {
            raise(&mut out, Role::Drink, SCORE_PARCHED);
        }
        if view.body.hunger >= 1000 && view.food_min.is_none_or(|f| f >= FED_MIN) {
            raise(&mut out, Role::Eat, SCORE_STARVED);
        }
        match view.body.wound {
            WoundNeed::None => {}
            WoundNeed::Open => raise(&mut out, Role::Care, SCORE_CARE),
            WoundNeed::Bleeding => raise(&mut out, Role::Care, SCORE_CARE_BLEEDING),
        }
        if view.body.bleeds {
            raise(&mut out, Role::Care, SCORE_CARE_BLEEDING);
        }
        if view.called.is_some() {
            raise(&mut out, Role::Help, SCORE_HELP_BLEEDING);
        }
        if let Some((_, need)) = help_target(view) {
            let score = match need {
                HelpNeed::Open => SCORE_HELP,
                HelpNeed::Down => SCORE_HELP_DOWN,
                HelpNeed::Bleeding => SCORE_HELP_BLEEDING,
            };
            raise(&mut out, Role::Help, score);
        }
    }
    // [NEW] 8.5: fear at the threshold comes before every need, window and mood. It halves in 10
    // minutes, so a flight put off is a flight lost.
    if ag.fear_role && view.fear >= cfg.morale.flee_threshold {
        let top = out.values().copied().max().unwrap_or(0);
        out.insert(Role::Flee, top + (10.0 * view.fear).round() as i32);
    }
    out
}

/// A chosen action.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Chosen {
    pub verb: VerbKey,
    pub role: Role,
    pub score: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<PersonId>,
}

impl Chosen {
    /// As a world action request.
    pub fn request(&self, actor: PersonId) -> ActionRequest {
        let mut r = ActionRequest::new(ActorId::Person(actor), self.verb.clone());
        r.target = self.target.map(|t| TargetRef::Actor(ActorId::Person(t)));
        r
    }
}

/// Keyed tie-break draw of a verb at one decision.
pub fn tie_hash(view: &AgentView, verb: &VerbKey) -> u64 {
    det_u64(view.seed, D_CHOOSE, (view.id, view.pm, verb.clone()))
}

/// Talk target: argmin over sorted partners of hash(seed, id, pm, "talk", other); with personality on,
/// the partner worth most to him wins first, and nobody under `partner_floor` is sought out [NEW].
pub fn talk_target(view: &AgentView, cfg: &MindConfig) -> Option<PersonId> {
    let mut ps = view.partners.clone();
    ps.sort();
    ps.dedup();
    ps.retain(|p| *p != view.id);
    let personal = cfg.agency.personality;
    if personal {
        ps.retain(|p| {
            view.partner_value
                .get(p)
                .is_none_or(|v| *v >= cfg.agency.partner_floor)
        });
    }
    ps.into_iter().min_by_key(|o| {
        let worth = if personal {
            -i32::from(view.partner_value.get(o).copied().unwrap_or(0))
        } else {
            0
        };
        (
            worth,
            det_u64(view.seed, D_CHOOSE, (view.id, view.pm, "talk", *o)),
        )
    })
}

/// \[NEW\] Whom he helps: the most urgent need, then who is worth most to him, then the smaller id.
pub fn help_target(view: &AgentView) -> Option<(PersonId, HelpNeed)> {
    view.beside
        .iter()
        .filter(|(p, _)| **p != view.id)
        .map(|(p, need)| (*p, *need))
        .max_by_key(|(p, need)| {
            (
                *need,
                view.partner_value.get(p).copied().unwrap_or(0),
                Reverse(*p),
            )
        })
}

/// choose(view, local minute, verbs): for each (verb, role) in verb order, skip refused verbs, roles
/// without a score, talk without partners and help without anybody who needs it; rank by (-score, hash); the minimum wins.
pub fn choose(
    view: &AgentView,
    local_minute: u32,
    verbs: &BTreeMap<VerbKey, Role>,
    cfg: &MindConfig,
) -> Option<Chosen> {
    let sc = scores(view, local_minute, cfg);
    let partner = talk_target(view, cfg);
    let hurt = help_target(view).map(|(p, _)| p);
    let mut best: Option<((i32, u64), Chosen)> = None;
    for (verb, role) in verbs {
        if view.refused.contains(verb) {
            continue;
        }
        let Some(&s) = sc.get(role) else { continue };
        if (*role == Role::Talk && partner.is_none()) || (*role == Role::Help && hurt.is_none()) {
            continue;
        }
        let rank = (-s, tie_hash(view, verb));
        if best.as_ref().is_none_or(|(r, _)| rank < *r) {
            best = Some((
                rank,
                Chosen {
                    verb: verb.clone(),
                    role: *role,
                    score: s,
                    target: None,
                },
            ));
        }
    }
    best.map(|(_, mut c)| {
        c.target = match c.role {
            Role::Talk => partner,
            Role::Help => hurt,
            _ => None,
        };
        c
    })
}

/// Best role only (the planner then picks the verb): roles in score order, keyed tie-break by role.
pub fn best_roles(view: &AgentView, local_minute: u32, cfg: &MindConfig) -> Vec<(Role, i32)> {
    let sc = scores(view, local_minute, cfg);
    let mut v: Vec<(Role, i32)> = sc.into_iter().collect();
    v.sort_by_cached_key(|(r, s)| {
        (
            -*s,
            det_u64(view.seed, D_CHOOSE, (view.id, view.pm, "role", r.key())),
        )
    });
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agency::schedule::Role as Rl;

    fn p() -> MindConfig {
        MindConfig::python_parity()
    }

    fn vk(s: &str) -> VerbKey {
        VerbKey::new(s).expect("static key")
    }

    /// Default view: seed 7, pm 1000, day 1440, workday, shift (540,1026), needs 60, mood 0, 2 partners.
    fn dv() -> AgentView {
        AgentView {
            workday: true,
            shift_std: Some((540, 1026)),
            awake_min: Some(60),
            food_min: Some(60),
            drink_min: Some(60),
            partners: vec![PersonId(2), PersonId(3)],
            ..AgentView::new(PersonId(1), WorldSeed(7), 1000, 1440)
        }
    }

    fn verbs() -> BTreeMap<VerbKey, Rl> {
        [
            ("sleep", Rl::Sleep),
            ("eat", Rl::Eat),
            ("drink", Rl::Drink),
            ("work", Rl::Work),
            ("rest", Rl::Rest),
            ("talk", Rl::Talk),
            ("wash", Rl::Wash),
        ]
        .into_iter()
        .map(|(k, r)| (vk(k), r))
        .collect()
    }

    fn pick(v: &AgentView, m: u32) -> Option<Rl> {
        choose(v, m, &verbs(), &p()).map(|c| c.role)
    }

    #[test]
    fn urgency_spec() {
        assert_eq!(urgency(None, 360), 0);
        assert_eq!(urgency(Some(180), 360), 250);
        assert_eq!(urgency(Some(360), 360), 1000);
        assert_eq!(urgency(Some(9999), 360), 1000);
        assert_eq!(urgency(Some(200_000_000), 360), 1000);
        assert_eq!(urgency(Some(u32::MAX), u32::MAX), 1000);
        assert_eq!(urgency(Some(u32::MAX - 1), u32::MAX), 999);
    }

    #[test]
    fn choose_spec() {
        let v = dv();
        let first = choose(&v, 600, &verbs(), &p());
        for _ in 0..20 {
            assert_eq!(choose(&v, 600, &verbs(), &p()), first);
        }
        assert_eq!(v, dv());
        assert_eq!(pick(&v, 600), Some(Rl::Work));
        assert_eq!(pick(&v, 100), Some(Rl::Sleep));
        assert_eq!(
            pick(
                &AgentView {
                    food_min: Some(400),
                    ..dv()
                },
                600
            ),
            Some(Rl::Eat)
        );
        assert_eq!(
            pick(
                &AgentView {
                    drink_min: Some(300),
                    ..dv()
                },
                100
            ),
            Some(Rl::Drink)
        );
        assert_eq!(
            pick(
                &AgentView {
                    awake_min: Some(1300),
                    ..dv()
                },
                600
            ),
            Some(Rl::Sleep)
        );
        assert_eq!(
            pick(
                &AgentView {
                    food_min: Some(30),
                    ..dv()
                },
                783
            ),
            Some(Rl::Rest)
        );
        assert_eq!(
            pick(
                &AgentView {
                    food_min: Some(300),
                    ..dv()
                },
                783
            ),
            Some(Rl::Eat)
        );
    }

    #[test]
    fn leisure_and_mood() {
        let mut seen = BTreeSet::new();
        for pm in 0..40 {
            let v = AgentView {
                workday: false,
                pm,
                ..dv()
            };
            let c = choose(&v, 600, &verbs(), &p()).unwrap();
            seen.insert(c.role);
            if c.role == Rl::Talk {
                assert!(v.partners.contains(&c.target.unwrap()));
            }
            let alone = AgentView {
                partners: vec![],
                ..v
            };
            assert_eq!(choose(&alone, 600, &verbs(), &p()).unwrap().role, Rl::Rest);
        }
        assert!(seen.contains(&Rl::Rest) && seen.contains(&Rl::Talk));
        let sad = scores(
            &AgentView {
                mood_p: -301,
                ..dv()
            },
            600,
            &p(),
        );
        assert_eq!(sad[&Rl::Rest], 400);
        let sad_off = scores(
            &AgentView {
                mood_p: -301,
                workday: false,
                ..dv()
            },
            600,
            &p(),
        );
        assert_eq!(sad_off[&Rl::Talk], 800);
        assert_eq!(
            scores(
                &AgentView {
                    mood_p: -300,
                    ..dv()
                },
                600,
                &p()
            )[&Rl::Rest],
            100
        );
    }

    #[test]
    fn repeats_refusals() {
        let v = AgentView {
            food_min: Some(300),
            ..dv()
        };
        assert_eq!(pick(&v, 450), Some(Rl::Eat));
        assert_eq!(
            pick(
                &AgentView {
                    last: Some(Rl::Eat),
                    ..v.clone()
                },
                450
            ),
            Some(Rl::Wash)
        );
        assert_eq!(
            pick(
                &AgentView {
                    last: Some(Rl::Wash),
                    ..v.clone()
                },
                450
            ),
            Some(Rl::Eat)
        );
        let mut r = dv();
        r.refused.insert(vk("work"));
        assert_eq!(pick(&r, 600), Some(Rl::Rest));
        assert!(choose(&dv(), 600, &BTreeMap::new(), &p()).is_none());
        let only_rest: BTreeMap<VerbKey, Rl> = [(vk("rest"), Rl::Rest)].into_iter().collect();
        let mut rr = dv();
        rr.refused.insert(vk("rest"));
        assert!(choose(&rr, 600, &only_rest, &p()).is_none());
        for m in (0..1440).step_by(7) {
            assert_ne!(
                pick(
                    &AgentView {
                        shift_std: None,
                        ..dv()
                    },
                    m
                ),
                Some(Rl::Work)
            );
        }
    }

    #[test]
    fn body_bridge() {
        let nv = we_body::needs::NeedsView {
            asleep: false,
            awake_min: 600.0,
            sleepy_pm: 0.0,
            hunger_pm: 500.0,
            thirst_pm: 1000.0,
            food_kcal: 0.0,
            water_ml: 0.0,
            dehydration_pct: 0.0,
            sleep_level: 0,
            food_level: 0,
            water_level: 0,
            exhausted: 0,
            felt_water_level: 0,
        };
        let v = AgentView::new(PersonId(1), WorldSeed(1), 0, 1440).with_body(&nv);
        assert_eq!(v.awake_min, Some(600));
        assert_eq!(v.food_min, Some(180));
        assert_eq!(urgency(v.drink_min, LIMIT_DRINK), 1000);
    }

    #[test]
    fn improved_terms() {
        let c = MindConfig::default();
        let v = AgentView { fear: 80.0, ..dv() };
        assert_eq!(best_roles(&v, 600, &c)[0].0, Rl::Flee);
        let rent = AgentView {
            rent_overdue_min: Some(7 * 1440),
            ..dv()
        };
        assert_eq!(scores(&rent, 600, &c)[&Rl::Housing], 1000);
        let dirty = AgentView {
            wash_min: Some(2000),
            ..dv()
        };
        assert_eq!(scores(&dirty, 600, &c)[&Rl::Wash], 1000);
        let chatty = AgentView {
            traits: Some(Traits::default().with(Trait::Talk, 80)),
            workday: false,
            ..dv()
        };
        let quiet = AgentView {
            traits: Some(Traits::default().with(Trait::Talk, 20)),
            workday: false,
            ..dv()
        };
        assert!(scores(&chatty, 600, &c)[&Rl::Talk] > scores(&quiet, 600, &c)[&Rl::Talk]);
        let mut close = dv();
        close.partner_value.insert(PersonId(3), 90);
        assert_eq!(talk_target(&close, &c), Some(PersonId(3)));
    }

    #[test]
    fn the_unwell_rest_and_do_not_work() {
        let c = MindConfig::default();
        let with = |body: BodyNeeds| AgentView {
            traits: Some(Traits::default()),
            body,
            ..dv()
        };
        let ill = |ill: u16| BodyNeeds {
            ill,
            ..BodyNeeds::default()
        };
        assert_eq!(scores(&with(ill(0)), 600, &c)[&Rl::Work], 700);
        let s = scores(&with(ill(400)), 600, &c);
        assert_eq!((s[&Rl::Work], s[&Rl::Rest]), (420, 400));
        let pain = with(BodyNeeds {
            pain: 700,
            ..BodyNeeds::default()
        });
        let s = scores(&pain, 600, &c);
        assert_eq!((s[&Rl::Work], s[&Rl::Rest]), (210, 700));
        assert_eq!(best_roles(&pain, 600, &c)[0].0, Rl::Rest);
        let s = scores(&with(ill(1000)), 600, &c);
        assert_eq!((s.get(&Rl::Work), s[&Rl::Rest]), (None, UNWELL_REST_MAX));
        assert_eq!(
            scores(&with(ill(1000)), 600, &p())[&Rl::Work],
            700,
            "the parity brain does not feel its body"
        );
    }

    #[test]
    fn nobody_leaves_an_unconscious_person_for_his_shift() {
        let c = MindConfig::default();
        let beside = |need: HelpNeed| AgentView {
            beside: [(PersonId(3), need)].into_iter().collect(),
            ..dv()
        };
        let down = beside(HelpNeed::Down);
        assert_eq!(best_roles(&down, 600, &c)[0], (Rl::Help, SCORE_HELP_DOWN));
        assert_eq!(help_target(&down), Some((PersonId(3), HelpNeed::Down)));
        // A thirst of 235 minutes (958) is a little stronger.
        let thirsty = AgentView {
            drink_min: Some(235),
            ..down
        };
        assert_eq!(best_roles(&thirsty, 600, &c)[0], (Rl::Drink, 958));
        let bleeding = AgentView {
            drink_min: Some(999),
            ..beside(HelpNeed::Bleeding)
        };
        assert_eq!(best_roles(&bleeding, 600, &c)[0].0, Rl::Help);
        // His own bleeding comes before that of another; the choice names whom he helps.
        let both = AgentView {
            body: BodyNeeds {
                wound: WoundNeed::Bleeding,
                ..BodyNeeds::default()
            },
            ..bleeding.clone()
        };
        assert_eq!(best_roles(&both, 600, &c)[0].0, Rl::Care);
        let mut vs = verbs();
        vs.insert(vk("bandage"), Rl::Help);
        assert_eq!(
            choose(&bleeding, 600, &vs, &c).unwrap().target,
            Some(PersonId(3))
        );
        assert_ne!(choose(&dv(), 600, &vs, &c).unwrap().role, Rl::Help);
    }

    #[test]
    fn a_grudge_outweighs_closeness() {
        let c = MindConfig::default();
        let with = |rows: &[(u64, i16)]| AgentView {
            partner_value: rows.iter().map(|(p, v)| (PersonId(*p), *v)).collect(),
            ..dv()
        };
        assert_eq!(
            talk_target(&with(&[(2, 28), (3, 5)]), &c),
            Some(PersonId(2))
        );
        assert_eq!(
            talk_target(&with(&[(2, -16), (3, -10)]), &c),
            Some(PersonId(3))
        );
        let alone = AgentView {
            partners: vec![PersonId(2)],
            ..with(&[(2, -16)])
        };
        assert_eq!(talk_target(&alone, &c), None);
        assert_eq!(
            talk_target(&alone, &p()),
            Some(PersonId(2)),
            "the parity brain knows no worth"
        );
    }

    /// s07 8.3: the social limit shrinks with the talk trait, and the talk score is full at it.
    #[test]
    fn the_social_limit_follows_the_talk_trait() {
        let of = |talk: u8| social_limit(Some(Traits::default().with(Trait::Talk, talk)));
        assert_eq!((social_limit(None), of(50)), (LIMIT_SOCIAL, LIMIT_SOCIAL));
        // shares 0.99865 and 0.00135 (z of +3 and -3)
        assert_eq!((of(80), of(20)), (480, 1436));
        let c = MindConfig {
            agency: crate::config::AgencyConfig {
                personality: false,
                ..Default::default()
            },
            ..MindConfig::default()
        };
        for talk in [20, 50, 80] {
            let talked = |ago: u32| AgentView {
                traits: Some(Traits::default().with(Trait::Talk, talk)),
                talk_min: Some(ago),
                ..dv()
            };
            assert_eq!(
                scores(&talked(of(talk)), 600, &c)[&Rl::Talk],
                1000,
                "{talk}"
            );
            assert!(
                scores(&talked(of(talk) - 1), 600, &c)[&Rl::Talk] < 1000,
                "{talk}"
            );
        }
    }

    /// Who wakes rested inside the night window stays up; who was woken early in his sleep goes back to bed.
    #[test]
    fn the_night_window_sends_no_rested_person_back_to_bed() {
        let c = MindConfig::default();
        let at_four = |awake: u32, pressure: Option<u32>, cfg: &MindConfig| {
            let v = AgentView {
                awake_min: Some(awake),
                sleep_pressure_min: pressure,
                ..dv()
            };
            best_roles(&v, 240, cfg)[0].0
        };
        for (awake, pressure) in [
            (10, Some(0)),
            (400, Some(RESTED_MIN - 1)),
            (RESTED_MIN - 1, None),
        ] {
            assert_eq!(
                at_four(awake, pressure, &c),
                Rl::Rest,
                "awake {awake}, pressure {pressure:?}"
            );
        }
        // an hour of sleep after a long day, broken off ten minutes ago
        for (awake, pressure) in [(10, Some(632)), (RESTED_MIN, None)] {
            assert_eq!(
                at_four(awake, pressure, &c),
                Rl::Sleep,
                "awake {awake}, pressure {pressure:?}"
            );
        }
        assert_eq!(
            at_four(10, Some(0), &p()),
            Rl::Sleep,
            "the parity brain knows only the window"
        );
    }

    /// Outside the night window the need for sleep speaks only after a normal waking day.
    #[test]
    fn nobody_goes_to_bed_before_the_night_unless_his_day_was_long() {
        let c = MindConfig::default();
        let evening = |awake: u32, cfg: &MindConfig| {
            scores(
                &AgentView {
                    workday: false,
                    awake_min: Some(awake),
                    ..dv()
                },
                1230,
                cfg,
            )
            .get(&Rl::Sleep)
            .copied()
        };
        assert_eq!(evening(WAKING_DAY - 1, &c), None);
        assert_eq!(evening(WAKING_DAY, &c), Some(640));
        assert_eq!(evening(LIMIT_SLEEP, &c), Some(1000));
        assert_eq!(
            evening(900, &p()),
            Some(562),
            "the parity brain has the bare urgency"
        );
    }

    /// spec-mind-perc:F4 (s07 8.5): fear at the threshold wins over every need at its cap, the sad
    /// and stressed mood, the shift and the night's sleep; just under it there is no flight.
    #[test]
    fn fear_at_the_threshold_beats_every_other_role() {
        let c = MindConfig::default();
        let limit = c.morale.flee_threshold;
        let worst = AgentView {
            awake_min: Some(9999),
            food_min: Some(9999),
            drink_min: Some(9999),
            wash_min: Some(9999),
            talk_min: Some(9999),
            rent_overdue_min: Some(99_999),
            mood_p: -301,
            stress: 1000,
            traits: Some(Traits::default().with(Trait::Talk, 100)),
            fear: limit,
            ..dv()
        };
        for minute in [100, 600, 783, 1200] {
            let best = best_roles(&worst, minute, &c);
            assert_eq!(best[0].0, Rl::Flee, "minute {minute}: {best:?}");
            assert!(
                best[1].1 > (10.0 * limit) as i32,
                "minute {minute}: ten times the fear alone would lose: {best:?}"
            );
            assert!(
                !scores(
                    &AgentView {
                        fear: limit - 1.0,
                        ..worst.clone()
                    },
                    minute,
                    &c
                )
                .contains_key(&Rl::Flee),
                "minute {minute}"
            );
        }
    }
}
