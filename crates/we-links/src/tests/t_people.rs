use crate::attend;
use crate::creatures::{self, Reaction};
use crate::fixtures::*;
use crate::ids::{ActionId, LinkId, PortId, Target};
use crate::registry::{LinkWorld, PortCall, Primitive};
use crate::scene::{BeastInfo, Intent, MoveRec, Moves, Percepts, Scene, SceneEventKind};
use crate::social::{self, SideGuess};
use crate::touch::{self, BreathSign};
use std::collections::BTreeMap;
use we_contracts::keys::{LangId, WoundId};
use we_contracts::scales::{
    Breath, FearState, Feel, HearLevel, ItemKind, LangLevel, PerceptFlag, PersonSlot, Understand,
    Volume, WoundKind,
};
use we_core::id::ActorId;
use we_core::scale::{BodyPart, SkillId};

fn reg() -> &'static crate::registry::LinkRegistry {
    crate::registry::standard()
}

fn offered(s: &Scene, a: ActorId, action: ActionId) -> Vec<Target> {
    reg()
        .offers(s, a)
        .into_iter()
        .filter(|r| r.action == action)
        .map(|r| r.target)
        .collect()
}

fn wound(s: &mut Scene, a: ActorId, id: u64, sev: u8, bleed: f64) {
    let mut w = we_contracts::body::Wound::new(
        WoundId(id),
        Some(BodyPart::Chest),
        WoundKind::Cut,
        sev,
        start(),
    );
    w.bleed_ml_min = bleed;
    s.actors.get_mut(&a).unwrap().sheet.wounds.push(w);
}

// ---------------------------------------------------------------- approach, touch, hands

#[test]
fn approach_rows_and_walk() {
    let mut s = scene("approach");
    let a = add(&mut s, 1, 1.0, 5.0);
    let near = add(&mut s, 2, 3.0, 5.0);
    let far = add(&mut s, 3, 18.0, 5.0);
    assert_eq!(
        offered(&s, a, ActionId::Approach),
        vec![Target::Actor(far)],
        "only the far person, not {near}"
    );
    // one moment (8.4 m of 17) is short: still going
    let r = reg()
        .apply(
            &mut s,
            a,
            &Intent::new(ActionId::Approach, Target::Actor(far)),
        )
        .unwrap();
    assert_eq!((r.done, r.feel), (false, Some(Feel::Going)));
    assert!((s.pos(a).unwrap().x - (1.0 + 1.4 * 6.0)).abs() < 1e-9);
    let r = reg()
        .apply(
            &mut s,
            a,
            &Intent::new(ActionId::Approach, Target::Actor(far)),
        )
        .unwrap();
    assert!(r.done);
    // stops at body contact, inside the social distance
    let d = s.dist(a, far).unwrap();
    assert!(
        d <= touch::APPROACH_STOP_M && d >= 2.0 * crate::geom::body_radius_m(1.71) - 1e-9,
        "d = {d}"
    );
    assert!(!offered(&s, a, ActionId::Approach).contains(&Target::Actor(far)));
    // a lying actor is offered nothing
    s.actors.get_mut(&near).unwrap().posture = we_contracts::scales::Posture::LieDown;
    assert!(offered(&s, near, ActionId::Approach).is_empty());
}

#[test]
fn no_approach_in_a_fight() {
    let mut s = scene("approach_fight");
    let a = add_side(&mut s, 1, 1.0, 5.0, 1);
    add_side(&mut s, 2, 18.0, 5.0, 2);
    assert_eq!(offered(&s, a, ActionId::Approach).len(), 1);
    assert!(crate::fight::open_fight(&mut s));
    assert!(offered(&s, a, ActionId::Approach).is_empty());
}

#[test]
fn touch_needs_reach_and_breath_is_read() {
    let mut s = scene("touch");
    let a = add(&mut s, 1, 5.0, 5.0);
    let b = add(&mut s, 2, 5.8, 5.0);
    let c = add(&mut s, 3, 15.0, 5.0);
    assert_eq!(offered(&s, a, ActionId::Touch), vec![Target::Actor(b)]);
    assert!(
        !reg()
            .apply(&mut s, a, &Intent::new(ActionId::Touch, Target::Actor(c)))
            .unwrap()
            .done,
        "out of reach"
    );
    assert!(
        reg()
            .apply(&mut s, a, &Intent::new(ActionId::Touch, Target::Actor(b)))
            .unwrap()
            .done
    );
    // the touched one gets a touch percept at resolve; a sleeper wakes
    s.actors.get_mut(&b).unwrap().asleep = true;
    reg()
        .apply(&mut s, a, &Intent::new(ActionId::Touch, Target::Actor(b)))
        .unwrap();
    let ev = reg().resolve(&mut s, &Moves::new()).unwrap();
    assert!(ev
        .iter()
        .any(|e| e.kind == SceneEventKind::Woke && e.actor == Some(b)));
    assert!(!s.actors[&b].asleep);
    // breathing
    assert_eq!(touch::breath_sign(&s, b), BreathSign::Normal);
    {
        let x = s.actors.get_mut(&b).unwrap();
        x.unconscious = true;
        x.hoarse = true;
    }
    assert!(
        reg()
            .apply(
                &mut s,
                a,
                &Intent::new(ActionId::CheckBreath, Target::Actor(b))
            )
            .unwrap()
            .done
    );
    assert_eq!(s.touch.breath[&a], (b, BreathSign::Hoarse));
    s.actors.get_mut(&b).unwrap().breath = Breath::None;
    let r = reg()
        .apply(
            &mut s,
            a,
            &Intent::new(ActionId::CheckBreath, Target::Actor(b)),
        )
        .unwrap();
    assert_eq!(r.feel, Some(Feel::Partial));
    assert_eq!(s.touch.breath[&a].1, BreathSign::NotBreathing);
    {
        let x = s.actors.get_mut(&b).unwrap();
        x.breath = Breath::Even;
        x.unconscious = false;
        x.hoarse = false;
        x.breath_held = true;
    }
    assert_eq!(touch::breath_sign(&s, b), BreathSign::Holding);
}

#[test]
fn press_lowers_bleeding_for_one_moment() {
    let mut s = scene("press");
    let a = add(&mut s, 1, 5.0, 5.0);
    assert!(offered(&s, a, ActionId::PressWound).is_empty());
    wound(&mut s, a, 7, 2, 20.0);
    wound(&mut s, a, 8, 3, 60.0);
    wound(&mut s, a, 9, 3, f64::NAN); // not a valid bleeding number: skipped
    assert_eq!(offered(&s, a, ActionId::PressWound), vec![Target::Myself]);
    assert!(
        reg()
            .apply(
                &mut s,
                a,
                &Intent::new(ActionId::PressWound, Target::Myself)
            )
            .unwrap()
            .done
    );
    let p = touch::press_of(&s, a);
    assert_eq!(
        p,
        [(WoundId(8), touch::PRESS_FACTOR)]
            .into_iter()
            .collect::<BTreeMap<_, _>>(),
        "the strongest bleeding wound"
    );
    assert_eq!(touch::PRESS_FACTOR, 0.2);
    // one-moment action: cleared at the start of the next moment
    reg().before_inputs(&mut s).unwrap();
    assert!(touch::press_of(&s, a).is_empty());
    // no free hand: no press
    give(&mut s, 1, "stick", ItemKind::Misc, 1.0, a);
    give(&mut s, 2, "stick", ItemKind::Misc, 1.0, a);
    assert!(offered(&s, a, ActionId::PressWound).is_empty());
}

fn belted(
    s: &mut Scene,
    n: u64,
    spec: &str,
    kind: ItemKind,
    slot: PersonSlot,
    who: ActorId,
) -> we_contracts::keys::ItemId {
    let id = we_contracts::keys::ItemId(n);
    let mut it = crate::scene::SceneItem::new(id, spec, kind, 1.5);
    it.holder = Some(who);
    it.slot = Some(slot);
    s.items.insert(id, it);
    id
}

#[test]
fn draw_waits_until_ready_and_stow_returns_to_the_slot() {
    let (mut st, mut data) = world();
    let mut s = scene("hands");
    s.step_s = 1.5;
    let a = add(&mut s, 1, 5.0, 5.0);
    let sword = belted(&mut s, 1, "sword", ItemKind::Weapon, PersonSlot::Sheath, a);
    let shield = belted(&mut s, 2, "shield", ItemKind::Shield, PersonSlot::Back, a);
    let r = begin(&mut s, &mut st, &mut data);
    assert_eq!(offered(&s, a, ActionId::Draw).len(), 2);
    // a sword from the sheath is in the hand within the moment
    let d = r.apply(&mut s, a, &by_hand(ActionId::Draw, sword)).unwrap();
    assert!(d.done && s.actors[&a].holds(sword));
    // a shield from the back takes longer: not in the hand until ready
    s.step_s = 1.0;
    let d2 = r
        .apply(&mut s, a, &by_hand(ActionId::Draw, shield))
        .unwrap();
    assert!(!d2.done && d2.seconds.unwrap() > d.seconds.unwrap());
    assert!(!s.actors[&a].holds(shield));
    let mut waited = 0;
    while !s.actors[&a].holds(shield) && waited < 10 {
        r.before_inputs(&mut s).unwrap();
        s.advance_clock();
        waited += 1;
    }
    assert_eq!(waited, 2, "3 s draw: ready after two more 1 s moments");
    // stow: back to where it came from (2.25 s into the sheath, 4.5 s onto the back)
    s.step_s = 3.0;
    assert!(
        r.apply(&mut s, a, &by_hand(ActionId::Stow, sword))
            .unwrap()
            .done
    );
    assert_eq!(s.items[&sword].slot, Some(PersonSlot::Sheath));
    assert!(!s.actors[&a].holds(sword));
    // a stow in progress at scene end is completed and 'ready' is dropped
    let d3 = r
        .apply(&mut s, a, &by_hand(ActionId::Stow, shield))
        .unwrap();
    assert!(!d3.done);
    let mut w = LinkWorld::new(&mut st, &mut data);
    r.scene_end(&mut s, &mut w, None).unwrap();
    assert_eq!(s.items[&shield].slot, Some(PersonSlot::Back));
    assert!(w.data.hand_moves.values().all(|m| m.ready_s.is_none()));
    // drop puts the item at the feet
    let stick = give(&mut s, 3, "stick", ItemKind::Misc, 1.0, a);
    let d4 = r
        .apply(&mut s, a, &Intent::new(ActionId::Drop, Target::Item(stick)))
        .unwrap();
    assert!(d4.done && d4.seconds == Some(s.config.drop_s));
    assert_eq!(s.items[&stick].at, s.pos(a));
}

/// s06 3.23: the hands of the actor decide how long a draw and a stow last: a moment of 3 s is enough
/// for sound hands to take a shield from the back, poor hands need two. A stow has its own, longer time.
#[test]
fn poor_hands_draw_and_stow_slower() {
    use crate::timing::HandSeconds;
    let p = we_body::params::BodyParams::default();
    let sound = we_body::timing::TimingView::reference(&p);
    let poor = we_body::timing::TimingView {
        fine_hands: 0.5,
        ..sound.clone()
    };
    for (view, draw, stow, moments) in [(sound, 3.0, 4.5, 1), (poor, 6.0, 9.0, 2)] {
        let mut s = scene("poor-hands");
        s.step_s = 3.0;
        let a = add(&mut s, 1, 5.0, 5.0);
        let shield = belted(&mut s, 2, "shield", ItemKind::Shield, PersonSlot::Back, a);
        let act = |action| Intent {
            hands: Some(HandSeconds::of(&view, &p)),
            ..Intent::new(action, Target::Item(shield))
        };
        let d = reg().apply(&mut s, a, &act(ActionId::Draw)).unwrap();
        assert_eq!((d.seconds, d.done), (Some(draw), moments == 1));
        let mut passed = 1;
        while !s.actors[&a].holds(shield) && passed < 10 {
            s.advance_clock();
            reg().before_inputs(&mut s).unwrap();
            passed += 1;
        }
        assert_eq!(passed, moments);
        assert_eq!(
            reg()
                .apply(&mut s, a, &act(ActionId::Stow))
                .unwrap()
                .seconds,
            Some(stow)
        );
    }
}

/// Whose hands nobody knows draws and stows nothing: a gap, no stand-in time.
#[test]
fn a_draw_without_the_seconds_of_the_hands_is_refused_with_a_gap() {
    for (action, slot, gap) in [
        (ActionId::Draw, PersonSlot::Back, "hands.draw_s"),
        (ActionId::Stow, PersonSlot::Hand, "hands.stow_s"),
    ] {
        let mut s = scene("no-hands-known");
        let a = add(&mut s, 1, 5.0, 5.0);
        let thing = if slot == PersonSlot::Hand {
            give(&mut s, 2, "shield", ItemKind::Shield, 1.5, a)
        } else {
            belted(&mut s, 2, "shield", ItemKind::Shield, slot, a)
        };
        let r = reg()
            .apply(&mut s, a, &Intent::new(action, Target::Item(thing)))
            .unwrap();
        assert!(!r.done && r.reason.is_some(), "{r:?}");
        assert!(s.has_gap(gap) && s.touch.hand.is_empty());
        assert_eq!(s.items[&thing].slot, Some(slot));
    }
}

// ---------------------------------------------------------------- language and hearing

fn speak(s: &mut Scene, a: ActorId, langs: &[(u64, LangLevel)], home: u64) {
    let x = s.actors.get_mut(&a).unwrap();
    x.langs = langs.iter().map(|(l, v)| (LangId(*l), *v)).collect();
    x.home_lang = Some(LangId(home));
    x.native = Some(LangId(home));
}

#[test]
fn understanding_by_language() {
    let mut s = scene("lang");
    let a = add(&mut s, 1, 5.0, 5.0);
    let b = add(&mut s, 2, 6.0, 5.0);
    // no languages in the world: the recorded level is kept (full) with a gap
    let u = attend::understood(&mut s, a, b, HearLevel::Words);
    assert_eq!((u.mode, u.accent), (Understand::Full, false));
    assert!(s.has_gap("perception.no_languages"));
    assert_eq!(
        attend::understood(&mut s, a, b, HearLevel::Voice).mode,
        Understand::None
    );
    // the same native language: full, own accent is plain
    speak(&mut s, a, &[(1, LangLevel::Native)], 1);
    speak(&mut s, b, &[(1, LangLevel::Native)], 1);
    let u = attend::understood(&mut s, a, b, HearLevel::Words);
    assert_eq!((u.mode, u.accent), (Understand::Full, false));
    assert!(attend::follows(&mut s, a, b, HearLevel::Words));
    // an unrelated language: foreign
    speak(&mut s, b, &[(40, LangLevel::Native)], 40);
    let u = attend::understood(&mut s, a, b, HearLevel::Words);
    assert_eq!(u.mode, Understand::Foreign);
    assert!(!attend::follows(&mut s, a, b, HearLevel::Words));
    // a speaker from elsewhere using the listener's language: understood, with a foreign accent
    speak(
        &mut s,
        a,
        &[(40, LangLevel::Fluent), (1, LangLevel::Native)],
        1,
    );
    let u = attend::understood(&mut s, a, b, HearLevel::Words);
    assert_eq!(u.mode, Understand::Full);
    assert!(u.accent, "a foreign accent is marked");
}

#[test]
fn hearing_falls_with_distance_and_maskers() {
    let mut s = scene("hear");
    let a = add(&mut s, 1, 1.0, 1.0);
    let near = add(&mut s, 2, 2.0, 1.0);
    let far = add(&mut s, 3, 19.0, 19.0);
    let h = attend::hears(&s, a, Volume::Undertone, &[]);
    assert_eq!(h[&near], HearLevel::Words);
    assert!(h[&far] < HearLevel::Words);
    assert!(!h.contains_key(&a));
    // somebody shouting next to the listener masks an undertone
    let m = add(&mut s, 4, 2.2, 1.0);
    let h2 = attend::hears(&s, a, Volume::Undertone, &[(m, Volume::Shout)]);
    assert!(h2[&near] < HearLevel::Words);
}

#[test]
fn a_percept_has_the_true_distance_when_seen_and_none_when_only_heard() {
    // REQ-SPACE-4: the metres of the arena, not the 0.1 m floor of the optics; a voice in the dark
    // tells neither metres nor place; a witnessed signature knows what the percept under it knew
    use we_contracts::perception::{Percept, PerceptSource, WhatKey};
    use we_contracts::scales::{Channel, PerceptLevel, SightLevel};
    let mut s = scene("percept_distance");
    let a = add(&mut s, 1, 5.0, 5.0);
    let b = add(&mut s, 2, 5.0, 5.05);
    let c = add(&mut s, 3, 5.0, 9.0);
    s.perception.spoke.insert(b, Volume::Normal);
    s.perception.gestures.push((c, "open_palm".into(), 0));
    let here = Some(s.place);
    let of = |p: &Percepts, who: ActorId, ch: Channel| -> Vec<Percept> {
        p[&a]
            .iter()
            .filter(|x| x.src == PerceptSource::Actor(who) && x.channel() == ch)
            .cloned()
            .collect()
    };
    let mut p = crate::perception::pass(&mut s);
    let close = s.dist(a, b);
    assert!(close.is_some_and(|d| d < 0.1), "{close:?}");
    let seen: Vec<_> = of(&p, b, Channel::Sight)
        .iter()
        .map(|x| (x.dist_m, x.place))
        .collect();
    assert_eq!(seen, vec![(close, here)]);
    // the far one is seen, and seen making the gesture
    let far: Vec<_> = of(&p, c, Channel::Sight)
        .iter()
        .map(|x| (x.what.len(), x.dist_m, x.place))
        .collect();
    assert_eq!(far, vec![(0, Some(4.0), here), (1, Some(4.0), here)]);
    // signatures on both channels of the same actor
    s.processes.signatures.push((
        b,
        PerceptLevel::Sight(SightLevel::Figure),
        WhatKey::new("dig").unwrap(),
    ));
    s.processes.signatures.push((
        b,
        PerceptLevel::Hearing(HearLevel::Noise),
        WhatKey::new("dig_noise").unwrap(),
    ));
    crate::process::witness(&mut s, &mut p);
    let signed = |ch: Channel| -> Vec<_> {
        of(&p, b, ch)
            .iter()
            .filter(|x| !x.what.is_empty())
            .map(|x| (x.dist_m, x.place))
            .collect()
    };
    assert_eq!(signed(Channel::Sight), vec![(close, here)]);
    assert_eq!(signed(Channel::Hearing), vec![(None, None)]);
    // in full darkness the same speaker is only heard
    s.env.as_mut().unwrap().lux = 0.0;
    let dark = crate::perception::pass(&mut s);
    assert!(of(&dark, b, Channel::Sight).is_empty());
    let heard: Vec<_> = of(&dark, b, Channel::Hearing)
        .iter()
        .map(|x| (x.dist_m, x.place))
        .collect();
    assert_eq!(heard, vec![(None, None)]);
}

#[test]
fn door_width_from_config_or_shoulders() {
    let mut s = room("door");
    add(&mut s, 1, 1.0, 1.0);
    s.actors.get_mut(&pid(1)).unwrap().sheet.height_m = 2.0;
    assert!((attend::measure_door(&mut s) - 0.259 * 2.0).abs() < 1e-9);
    assert!(s.has_gap("perception.no_door_width"));
    let mut s2 = room("door2");
    s2.perception.door_width_m = Some(0.9);
    assert_eq!(attend::measure_door(&mut s2), 0.9);
    assert!(s2.diag.is_empty());
    assert_eq!(attend::door_width_m(&s2), 0.9);
}

#[test]
fn perceive_chain_notices_and_guesses() {
    let (mut st, mut data) = world();
    let mut s = scene("perceive");
    let a = add_side(&mut s, 1, 5.0, 5.0, 1);
    let b = add_side(&mut s, 2, 7.0, 5.0, 1);
    let c = add_side(&mut s, 3, 9.0, 5.0, 2);
    give(&mut s, 1, "sword", ItemKind::Weapon, 1.5, a);
    give(&mut s, 2, "sword", ItemKind::Weapon, 1.5, b);
    let r = begin(&mut s, &mut st, &mut data);
    assert_eq!(
        s.society.prof[&a].signs.len(),
        1,
        "a weapon in the hand is a sign"
    );
    assert!(s.society.prof[&c].signs.is_empty());
    let mut p = Percepts::new();
    r.before_inputs(&mut s).unwrap();
    r.perceive(&mut s, &mut p).unwrap();
    assert!(p[&a]
        .iter()
        .any(|x| x.src == we_contracts::perception::PerceptSource::Actor(b)));
    // the armed comrade is taken for an own one at this distance; the guess never invents an enemy
    assert_eq!(social::side_guess(&s, a, b), SideGuess::Own);
    assert_ne!(social::side_guess(&s, a, c), SideGuess::Own);
    assert_eq!(social::side_guess(&s, a, pid(99)), SideGuess::Unknown);
    // deterministic
    let mut s2 = s.clone();
    let mut p1 = Percepts::new();
    let mut p2 = Percepts::new();
    r.perceive(&mut s, &mut p1).unwrap();
    r.perceive(&mut s2, &mut p2).unwrap();
    assert_eq!(p1, p2);
}

// ---------------------------------------------------------------- society

fn squad(key: &str) -> (Scene, ActorId, ActorId, ActorId) {
    let mut s = scene(key);
    let boss = add_side(&mut s, 1, 5.0, 5.0, 1);
    let man = add_side(&mut s, 2, 7.0, 5.0, 1);
    let foe = add_side(&mut s, 3, 12.0, 5.0, 2);
    {
        let x = s.actors.get_mut(&boss).unwrap();
        x.rank = 3;
        x.command_power = 1.0;
    }
    (s, boss, man, foe)
}

#[test]
fn orders_reach_stand_and_fade() {
    let (mut s, boss, man, foe) = squad("order");
    assert_eq!(
        offered(&s, boss, ActionId::Order),
        vec![Target::Actor(man), Target::All]
    );
    assert!(
        offered(&s, man, ActionId::Order).is_empty(),
        "no command power, no order"
    );
    assert!(offered(&s, foe, ActionId::Order).is_empty());
    let mut i = Intent::new(ActionId::Order, Target::Actor(man));
    i.amount = Some(30.0);
    assert!(reg().apply(&mut s, boss, &i).unwrap().done);
    assert_eq!(social::orders_for(&s, man).len(), 1);
    assert!(social::orders_for(&s, foe).is_empty());
    // the relation word only when the recipient identified the issuer
    assert!(social::orders_for(&s, man)[0].from.is_empty());
    // stands until 'until'
    s.seconds = 29.0;
    assert_eq!(social::orders_for(&s, man).len(), 1);
    s.seconds = 31.0;
    assert!(social::orders_for(&s, man).is_empty());
    // a second order, by a known commander, fades after the recipient's answering move
    s.seconds = 40.0;
    s.moment = 5;
    s.actors.get_mut(&man).unwrap().known.insert(boss, start());
    assert!(
        reg()
            .apply(&mut s, boss, &Intent::new(ActionId::Order, Target::All))
            .unwrap()
            .done
    );
    let o = social::orders_for(&s, man);
    assert_eq!(o.len(), 1);
    assert_eq!(o[0].from.get(&man), Some(&social::CommandWord::Commander));
    s.moment = 6;
    let mut moves = Moves::new();
    moves.insert(
        man,
        MoveRec {
            verb: Some("go".into()),
            ..Default::default()
        },
    );
    social::fade_orders(&mut s, &moves);
    assert!(social::orders_for(&s, man).is_empty());
}

#[test]
fn an_order_nobody_hears_fails_and_is_no_gap() {
    let (mut s, boss, man, foe) = squad("order_unheard");
    for a in [man, foe] {
        s.actors.get_mut(&a).unwrap().unconscious = true;
    }
    let r = reg()
        .apply(
            &mut s,
            boss,
            &Intent::new(ActionId::Order, Target::Actor(man)),
        )
        .unwrap();
    assert!(!r.done);
    assert!(s.diag.is_empty(), "{:?}", s.diag);
}

#[test]
fn an_order_in_a_foreign_tongue_does_not_reach() {
    let (mut s, boss, man, _) = squad("order_lang");
    speak(&mut s, boss, &[(1, LangLevel::Native)], 1);
    speak(&mut s, man, &[(40, LangLevel::Native)], 40);
    let r = reg()
        .apply(
            &mut s,
            boss,
            &Intent::new(ActionId::Order, Target::Actor(man)),
        )
        .unwrap();
    assert!(!r.done);
    assert!(social::orders_for(&s, man).is_empty());
}

#[test]
fn intimidate_has_one_row_per_enemy_and_only_in_a_fight() {
    let (mut s, boss, man, foe) = squad("intimidate");
    let foe2 = add_side(&mut s, 4, 13.0, 6.0, 2);
    assert!(offered(&s, boss, ActionId::Intimidate).is_empty());
    assert!(offered(&s, boss, ActionId::Hearten).is_empty());
    assert!(crate::fight::open_fight(&mut s));
    assert_eq!(
        offered(&s, boss, ActionId::Intimidate),
        vec![Target::Actor(foe), Target::Actor(foe2)]
    );
    assert_eq!(offered(&s, boss, ActionId::Hearten), vec![Target::All]);
    // only the target hears an intimidation as addressed: the others get no fear shift
    let r = reg()
        .apply(
            &mut s,
            boss,
            &Intent::new(ActionId::Intimidate, Target::Actor(foe)),
        )
        .unwrap();
    assert_eq!(
        r.public,
        Some(SceneEventKind::Addressed {
            kind: "intimidate".into()
        })
    );
    assert_eq!(social::fear_shift(&s, foe2), 0.0);
    assert_eq!(social::fear_shift(&s, man), 0.0);
    assert!(social::fear_shift(&s, foe) >= 0.0);
    // an ally cannot be intimidated
    assert!(
        !reg()
            .apply(
                &mut s,
                boss,
                &Intent::new(ActionId::Intimidate, Target::Actor(man))
            )
            .unwrap()
            .done
    );
    // heartening never raises fear, and the same key gives the same result
    let mut s2 = s.clone();
    let a1 = reg()
        .apply(&mut s, boss, &Intent::new(ActionId::Hearten, Target::All))
        .unwrap();
    let a2 = reg()
        .apply(&mut s2, boss, &Intent::new(ActionId::Hearten, Target::All))
        .unwrap();
    assert_eq!(a1, a2);
    assert!(social::fear_shift(&s, man) <= 0.0);
    assert_eq!(s.society.fear, s2.society.fear);
}

/// 200 average listeners (persons 10..210) with the same trust in the speaker.
fn listeners(trust: i32) -> Vec<we_society::address::Hearer> {
    (10..210u64)
        .map(|i| we_society::address::Hearer {
            id: pid(i),
            trust,
            conformity_t: 50.0,
            heard: true,
            understood: true,
            refusals: 0,
        })
        .collect()
}

/// Person 1 with this persuasion skill before the 'listeners', always on the same dice and key.
fn persuader_before_listeners(skill: u8) -> social::ChecksPersuader {
    social::ChecksPersuader {
        judge: crate::fear::judge(we_checks::Rules::default()),
        dice: we_checks::DiceSource::new(we_core::id::WorldSeed(5), we_checks::DiceScope::Scene),
        speaker: we_checks::actor::sheet(
            pid(1),
            30.0,
            &[(we_core::scale::SkillId::PERSUASION, skill)],
            &[],
        )
        .unwrap(),
        hearers: listeners(0)
            .iter()
            .map(|h| (h.id, we_checks::actor::sheet(h.id, 30.0, &[], &[]).unwrap()))
            .collect(),
        key: we_checks::RollKey::new("address-test"),
    }
}

#[test]
fn the_persuader_is_the_we_checks_persuasion_check() {
    use we_society::address::{address_group, AddressKind, Hearer, PersuadeError};
    let hearers = listeners(0);
    let persuader = persuader_before_listeners;
    let agreed = |skill: u8, hs: &[Hearer]| {
        address_group(0.8, hs, AddressKind::Hearten, &persuader(skill))
            .unwrap()
            .values()
            .filter(|r| r.agreed)
            .count()
    };
    // The speaker's persuasion skill decides through the check (a keyed draw ignores it).
    let (good, poor) = (agreed(90, &hearers), agreed(5, &hearers));
    assert!(
        good > poor + 40,
        "skill 90: {good}, skill 5: {poor} of {}",
        hearers.len()
    );
    // Earlier refusals of the same exhortation make it harder (the repeat penalty).
    let tired: Vec<Hearer> = hearers
        .iter()
        .cloned()
        .map(|mut h| {
            h.refusals = 4;
            h
        })
        .collect();
    assert!(agreed(90, &tired) < good);
    // The same key gives the same verdicts.
    assert_eq!(
        address_group(0.8, &hearers, AddressKind::Hearten, &persuader(90)),
        address_group(0.8, &hearers, AddressKind::Hearten, &persuader(90))
    );
    // A listener without a check sheet is an error, never a made-up verdict.
    let mut p = persuader(90);
    p.hearers.remove(&pid(10));
    assert_eq!(
        address_group(0.8, &hearers, AddressKind::Hearten, &p),
        Err(PersuadeError::NoSheet(pid(10)))
    );
}

#[test]
fn trust_cost_and_degree_of_an_address_go_through_the_check() {
    use we_society::address::{address_group, AddressKind};
    let p = persuader_before_listeners(50);
    let say =
        |trust: i32, kind: AddressKind| address_group(0.8, &listeners(trust), kind, &p).unwrap();
    let agreed =
        |trust: i32, kind: AddressKind| say(trust, kind).values().filter(|r| r.agreed).count();
    // p6 3.16 + 3.10: 25 + 0.6 * 50 + 0.3 * trust + 30 * 0.8 - 0.6 * cost
    // hearten (cost 20): 91 with trust 80, 67 with trust 0, 43 with trust -80; charge (cost 60): 43
    let (loyal, hostile) = (
        agreed(80, AddressKind::Hearten),
        agreed(-80, AddressKind::Hearten),
    );
    assert!(
        loyal > hostile + 40,
        "trust 80: {loyal}, trust -80: {hostile} of 200"
    );
    let (cheap, dear) = (
        agreed(0, AddressKind::Hearten),
        agreed(0, AddressKind::Charge),
    );
    assert!(cheap > dear + 10, "hearten: {cheap}, charge: {dear} of 200");
    // -10 of fear per degree of success of the roll: a plain, a great and a critical success all occur
    let fear: std::collections::BTreeSet<i32> = say(0, AddressKind::Hearten)
        .values()
        .map(|r| r.fear as i32)
        .collect();
    assert_eq!(fear, [-30, -20, -10, 0].into_iter().collect());
}

#[test]
fn the_persuader_gives_the_verdict_of_a_direct_persuasion_check() {
    use we_checks::social as p6;
    use we_society::address::{Ground, GroundKind, PersuadeVerdict, Persuader};
    let p = persuader_before_listeners(50);
    let topic = "address:test";
    for trust in [-80, 0, 80] {
        for h in listeners(trust) {
            for (kind, p6_kind, cost) in [
                (GroundKind::Argument, p6::GroundKind::Argument, 20),
                (GroundKind::Argument, p6::GroundKind::Argument, 60),
                (GroundKind::Pressure, p6::GroundKind::Pressure, 50),
            ] {
                let got = p
                    .persuade(
                        &h,
                        &[Ground {
                            kind,
                            source: "status",
                            strength: 0.8,
                        }],
                        topic,
                        cost,
                    )
                    .unwrap();
                let ask = p6::Ask {
                    topic: we_checks::TopicId::named(topic),
                    cost: f64::from(cost),
                };
                let ground = p6::Ground {
                    kind: p6_kind,
                    id: we_checks::GroundId::named("status"),
                    weight: 0.8,
                };
                let (r, _) = p
                    .judge
                    .persuade(
                        &p.speaker,
                        &p.hearers[&h.id],
                        &p6::Attitude::new(trust),
                        &ask,
                        &[ground],
                        &p.dice,
                        &p.key.sub(h.id),
                    )
                    .unwrap();
                let c = r
                    .check
                    .as_ref()
                    .expect("no case here is hopeless: a roll decides");
                let degree = if c.success() {
                    i32::from(c.degree().value())
                } else {
                    0
                };
                assert_eq!(
                    got,
                    PersuadeVerdict {
                        agreed: c.success(),
                        refused: !c.success(),
                        degree
                    },
                    "{:?}, trust {trust}, {kind:?}, cost {cost}",
                    h.id
                );
            }
        }
    }
    // Without a ground only goodwill agrees, without a roll (degree 0): up to a cost of trust / 2.
    let friend = &listeners(80)[0];
    assert_eq!(
        p.persuade(friend, &[], topic, 40),
        Ok(PersuadeVerdict {
            agreed: true,
            refused: false,
            degree: 0
        })
    );
    assert_eq!(
        p.persuade(friend, &[], topic, 41),
        Ok(PersuadeVerdict {
            agreed: false,
            refused: true,
            degree: 0
        })
    );
}

// ---------------------------------------------------------------- one voice, one rule

/// The one hearing rule of speech by its figures: the level at the ear is 60 dB (normal) or 35 dB (whisper) at
/// a metre, less the distance and the air, against the background and the loss of the ear.
#[test]
fn a_voice_is_heard_by_its_level_at_the_ear() {
    use attend::{voice_at_ear, VoicePath};
    let path = |dist_m: f64, hearing_loss_db: f64| VoicePath {
        dist_m,
        losses_db: 0.0,
        background_db: 35.0,
        absorption_db_m: 0.005,
        hearing_loss_db,
    };
    let (n, w) = (Volume::Normal, Volume::Whisper);
    for (d, v, db, want) in [
        (15.64, n, 36.04, HearLevel::Words),
        (15.64, w, 11.04, HearLevel::None),
        (52.14, n, 25.40, HearLevel::Noise),
        (1.806, n, 54.86, HearLevel::Words),
        (1.806, w, 29.86, HearLevel::Voice),
        (2.086, n, 53.61, HearLevel::Words),
        (2.086, w, 28.61, HearLevel::Noise),
        (1.22, n, 58.27, HearLevel::Words),
        (1.22, w, 33.27, HearLevel::Words),
    ] {
        let (level, heard) = voice_at_ear(v, &path(d, 0.0));
        assert!((level - db).abs() < 0.02, "{v:?} at {d} m: {level} dB");
        assert_eq!(heard, want, "{v:?} at {d} m");
    }
    // 30 dB of hearing loss: the normal voice across the table is still heard, the whisper is not
    assert_eq!(voice_at_ear(n, &path(1.22, 30.0)).1, HearLevel::Words);
    assert_eq!(voice_at_ear(w, &path(1.22, 30.0)).1, HearLevel::None);
}

/// Who hears a speaker and what the percepts of the moment say of it are one rule.
#[test]
fn the_hearing_of_words_is_that_of_the_percepts() {
    use we_contracts::perception::PerceptSource;
    use we_contracts::scales::PerceptLevel;
    for v in [
        Volume::Whisper,
        Volume::Undertone,
        Volume::Normal,
        Volume::Shout,
    ] {
        let mut s = scene("one_rule");
        let a = add(&mut s, 1, 1.0, 1.0);
        let others: Vec<ActorId> = [2.0, 3.0, 5.0, 9.0, 18.0]
            .iter()
            .enumerate()
            .map(|(i, x)| add(&mut s, i as u64 + 2, *x, 1.0))
            .collect();
        s.actors.get_mut(&others[1]).unwrap().hearing_loss_db = 30.0;
        s.actors.get_mut(&others[2]).unwrap().hearing_loss_db = f64::INFINITY;
        let heard = attend::hears(&s, a, v, &[]);
        s.perception.spoke.insert(a, v);
        let p = crate::perception::pass(&mut s);
        for o in others {
            let told = p[&o].iter().find_map(|x| match x.level {
                PerceptLevel::Hearing(l) if x.src == PerceptSource::Actor(a) => Some(l),
                _ => None,
            });
            assert_eq!(told.unwrap_or(HearLevel::None), heard[&o], "{v:?}, {o:?}");
        }
    }
}

/// Words go by the signal of the speaker's kind: a scent by the nose, a sign by the eye, a voice by the ear.
#[test]
fn words_go_by_the_signal_of_the_speaker() {
    use we_contracts::perception::PerceptSource;
    use we_contracts::scales::{PerceptLevel, Signal, SmellLevel};
    let level = |x: f64, kind: Option<&str>, v: Volume| {
        let mut s = scene("scent");
        let a = add(&mut s, 1, 1.0, 1.0);
        make_native(&mut s, a, 84, "many_legged");
        let b = add(&mut s, 2, 1.0 + x, 1.0);
        if let Some(k) = kind {
            make_native(&mut s, b, 84, k);
        }
        attend::hears(&s, a, v, &[])[&b]
    };
    for v in [Volume::Whisper, Volume::Normal, Volume::Shout] {
        let own = |x: f64| level(x, Some("many_legged"), v);
        assert_eq!(
            (own(2.0), own(3.0), own(9.0)),
            (HearLevel::Words, HearLevel::Voice, HearLevel::None),
            "{v:?}: no scent is louder"
        );
        // a human nose is short, and the scent is no speech to him
        assert_eq!(
            (level(0.5, None, v), level(3.0, None, v)),
            (HearLevel::Voice, HearLevel::None)
        );
    }
    // who has no ears hears no shout
    let mut s = scene("scent-shout");
    let man = add(&mut s, 1, 1.0, 1.0);
    let a = add(&mut s, 2, 2.0, 1.0);
    let b = add(&mut s, 3, 3.0, 1.0);
    make_native(&mut s, a, 84, "many_legged");
    make_native(&mut s, b, 84, "many_legged");
    assert_eq!(
        attend::hears(&s, man, Volume::Shout, &[])[&a],
        HearLevel::None
    );
    // a shout covers no scent, and the percept is a smell that counts as heard words
    assert_eq!(
        attend::hears(&s, a, Volume::Normal, &[(man, Volume::Shout)])[&b],
        HearLevel::Words
    );
    s.perception.spoke.insert(a, Volume::Normal);
    let p = crate::perception::pass(&mut s);
    let from_a: Vec<_> = p[&b]
        .iter()
        .filter(|x| x.src == PerceptSource::Actor(a))
        .map(|x| x.level)
        .collect();
    assert!(
        from_a.contains(&PerceptLevel::Smell(SmellLevel::Clear)),
        "{from_a:?}"
    );
    assert!(!from_a.iter().any(|l| matches!(l, PerceptLevel::Hearing(_))));
    assert!(s.perception.heard[&b].contains(&a));

    // a people that talks with its hands: seen in the light, not in the dark and not through a wall
    let signs = |lux: f64, wall: bool| {
        let mut s = room("signs");
        s.side_m = 20.0;
        s.env.as_mut().unwrap().lux = lux;
        if wall {
            s.perception.room = Some(we_perception::senses::rooms::Room {
                x0: 0.0,
                y0: 0.0,
                x1: 4.0,
                y1: 4.0,
            });
            s.door_xy = Some(we_core::geo::Xy::new(2.0, 4.0));
            s.door_open = false;
        }
        let a = add(&mut s, 1, 2.0, 2.0);
        let b = add(&mut s, 2, 7.0, 2.0);
        for x in [a, b] {
            make_native(&mut s, x, 85, "flyer");
            let k = s.actors.get_mut(&x).unwrap().species.as_mut().unwrap();
            k.profile.signals = vec![Signal::Gesture];
            k.profile.senses = [(we_contracts::scales::Sense::Sight, 12.0)]
                .into_iter()
                .collect();
        }
        attend::hears(&s, a, Volume::Shout, &[])[&b]
    };
    assert_eq!(signs(10_000.0, false), HearLevel::Words);
    assert_eq!(signs(0.0, false), HearLevel::None);
    assert_eq!(signs(10_000.0, true), HearLevel::None);
}

/// What a listener keeps of a line follows how he took it in.
#[test]
fn a_line_is_kept_as_it_was_understood() {
    let mut s = scene("taken");
    let a = add(&mut s, 1, 5.0, 5.0);
    let b = add(&mut s, 2, 6.0, 5.0);
    speak(&mut s, a, &[(1, LangLevel::Native)], 1);
    speak(&mut s, b, &[(1, LangLevel::Native)], 1);
    let line = "The bridge is closed.";
    let t = attend::take_in(&mut s, a, b, HearLevel::Words, line);
    assert_eq!(
        (t.how.mode, t.text.as_deref()),
        (Understand::Full, Some(line))
    );
    assert_eq!(
        attend::take_in(&mut s, a, b, HearLevel::Voice, line).text,
        None,
        "a voice without words"
    );
    s.actors.get_mut(&b).unwrap().asleep = true;
    let t = attend::take_in(&mut s, a, b, HearLevel::Words, line);
    assert_eq!(
        (t.how.mode, t.text),
        (Understand::None, None),
        "a sleeper takes in nothing"
    );
    s.actors.get_mut(&b).unwrap().asleep = false;
    speak(&mut s, b, &[(40, LangLevel::Native)], 40);
    let t = attend::take_in(&mut s, a, b, HearLevel::Words, line);
    assert_eq!((t.how.mode, t.text), (Understand::Foreign, None));
}

// ---------------------------------------------------------------- what was asked is done

/// A man `far` metres from his commander who is asked to come, in a moment in which his roll says `yes`.
fn called(key: &str, far: f64, yes: bool) -> (Scene, ActorId, ActorId) {
    let (mut s, boss, man, _) = squad(key);
    s.set_pos(boss, we_core::geo::Xy::new(0.3, 5.0));
    s.set_pos(man, we_core::geo::Xy::new(0.3 + far, 5.0));
    s.step_s = 6.0;
    s.actors.get_mut(&man).unwrap().walk_ms = Some(1.3);
    // without a group and a tie: 0.5 + 0.5 / 4 = 0.625
    s.moment = (0u32..200)
        .find(|m| (s.unit(("policy", "obey", man, boss, u64::from(*m))) < 0.625) == yes)
        .expect("both answers come up");
    let come = social::AskedAct::Link {
        action: ActionId::Approach,
        target: Target::Actor(boss),
    };
    social::ask(&mut s, boss, man, true, come);
    assert_eq!(social::orders_for(&s, man).len(), 1);
    (s, boss, man)
}

#[test]
fn an_order_is_carried_out() {
    for (far, steps) in [(10.0, 1), (19.6, 3)] {
        let (mut s, boss, man) = called("carried_out", far, true);
        let mut walked = 0;
        while let Some(i) = attend::utility_policy(reg(), &mut s, man) {
            assert_eq!(
                (i.action, &i.target),
                (ActionId::Approach, &Target::Actor(boss))
            );
            assert_eq!(social::answer_to(&s, man, boss), Some(true));
            let before = s.dist(man, boss).unwrap();
            reg().apply(&mut s, man, &i).unwrap();
            walked += 1;
            if walked == 1 {
                assert!(
                    (before - s.dist(man, boss).unwrap() - 7.8).abs() < 1e-9,
                    "1.3 m/s for 6 s"
                );
            }
            assert!(walked <= steps, "{far} m");
            s.moment += 1;
        }
        assert_eq!(walked, steps, "{far} m");
        assert!(s.dist(man, boss).unwrap() <= touch::APPROACH_STOP_M);
        assert!(s.society.agreed.is_empty() && social::orders_for(&s, man).is_empty());
        assert_eq!(s.society.order_log.len(), 1);
    }
}

#[test]
fn who_balks_does_nothing_and_is_not_asked_twice() {
    let (mut s, boss, man) = called("balks", 10.0, false);
    let at = s.pos(man);
    for _ in 0..20 {
        assert_eq!(attend::utility_policy(reg(), &mut s, man), None);
        assert_eq!(social::answer_to(&s, man, boss), Some(false));
        s.moment += 1;
    }
    assert!(s.society.agreed.is_empty() && social::orders_for(&s, man).is_empty());
    assert_eq!(s.pos(man), at);
}

/// Words that name no act are decided and done with: nothing follows, and nobody is told a yes.
#[test]
fn an_order_without_an_act_leads_to_nothing() {
    let (mut s, boss, man, _) = squad("no_act");
    assert!(
        reg()
            .apply(
                &mut s,
                boss,
                &Intent::new(ActionId::Order, Target::Actor(man))
            )
            .unwrap()
            .done
    );
    assert_eq!(social::orders_for(&s, man).len(), 1);
    assert_eq!(attend::utility_policy(reg(), &mut s, man), None);
    assert!(social::orders_for(&s, man).is_empty() && s.society.agreed.is_empty());
    assert_eq!(social::answer_to(&s, man, boss), None);
}

/// A request binds nobody: a plain favour is done for one's own, not for the other side.
#[test]
fn a_request_is_a_favour() {
    let (mut s, boss, man, foe) = squad("favour");
    s.set_pos(foe, we_core::geo::Xy::new(18.0, 5.0));
    let come = |to: ActorId| social::AskedAct::Link {
        action: ActionId::Approach,
        target: Target::Actor(to),
    };
    social::ask(&mut s, man, boss, false, come(foe));
    assert!(
        attend::utility_policy(reg(), &mut s, boss).is_some_and(|i| i.action == ActionId::Approach)
    );
    social::ask(&mut s, boss, foe, false, come(boss));
    assert_eq!(attend::utility_policy(reg(), &mut s, foe), None);
    assert_eq!(social::answer_to(&s, foe, boss), Some(false));
}

// ---------------------------------------------------------------- families and countries

fn a_site(st: &mut we_sim::WorldState, n: u32, polity: Option<u32>) -> we_core::id::SiteId {
    let id = we_core::id::SiteId {
        cell: we_core::id::CellId(n),
        nth: 0,
    };
    let mut s = we_sim::SiteState::new(id, 50.0, 10.0, st.now, 1440);
    s.polity = polity.map(we_contracts::keys::PolityId);
    st.add_site(s);
    id
}

fn a_person(st: &mut we_sim::WorldState, init: we_sim::PersonInit) -> we_core::id::PersonId {
    st.add_person(&we_sim::WorldOracles::bare(), init)
        .unwrap()
        .0
}

#[test]
fn wife_and_husband_are_told_apart() {
    use crate::society::kin_term;
    use we_contracts::scales::Sex;
    use we_sim::{PersonInit, Relation};
    use we_society::kin::KinTerm;
    for (word, head_sex, sex) in [
        (Relation::Wife, Sex::Male, Sex::Female),
        (Relation::Husband, Sex::Female, Sex::Male),
        (Relation::Spouse, Sex::Male, Sex::Female),
        (Relation::Spouse, Sex::Female, Sex::Male),
    ] {
        let (mut st, mut data) = world();
        let sid = a_site(&mut st, 1, None);
        let head = a_person(
            &mut st,
            PersonInit {
                age: Some(42.0),
                sex: Some(head_sex),
                ..PersonInit::new("pair.head", sid)
            },
        );
        let other = a_person(
            &mut st,
            PersonInit {
                age: Some(40.0),
                sex: Some(sex),
                relation: Some(word),
                head: Some(head),
                ..PersonInit::new("pair.other", sid)
            },
        );
        let (mother, father) = if sex == Sex::Female {
            (other, head)
        } else {
            (head, other)
        };
        let son = a_person(
            &mut st,
            PersonInit {
                age: Some(12.0),
                sex: Some(Sex::Male),
                relation: Some(Relation::Son),
                head: Some(head),
                mother: Some(mother),
                father: Some(father),
                ..PersonInit::new("pair.son", sid)
            },
        );
        assert_eq!(
            kin_term(&st, father, mother),
            Some(KinTerm::Wife),
            "{word:?}"
        );
        assert_eq!(
            kin_term(&st, mother, father),
            Some(KinTerm::Husband),
            "{word:?}"
        );
        assert_eq!(kin_term(&st, son, mother), Some(KinTerm::Mother));
        assert_eq!(kin_term(&st, son, father), Some(KinTerm::Father));
        assert_eq!(
            (kin_term(&st, mother, son), kin_term(&st, father, son)),
            (Some(KinTerm::Son), Some(KinTerm::Son))
        );
        // they speak plainly to each other, whatever the rank
        let mut s = scene("pair");
        s.site = Some(sid);
        let (m, f) = (ActorId::Person(mother), ActorId::Person(father));
        for (a, x) in [(m, 4.0), (f, 5.0)] {
            s.actors.insert(
                a,
                crate::scene::SceneActor::person(a, we_core::geo::Xy::new(x, 5.0)),
            );
        }
        s.actors.get_mut(&f).unwrap().rank = 4;
        begin(&mut s, &mut st, &mut data);
        let form = social::address_form(&mut s, m, f);
        assert!(!form.polite && form.title.is_none(), "{form:?}");
    }
}

/// Persons of two countries on sides 1 and 2 of a daily scene; side 2 is armed.
fn two_countries(wars: &[u32], allies: &[u32], enemies: [&[u32]; 2]) -> (Scene, Vec<ActorId>) {
    use we_contracts::keys::PolityId;
    let (mut st, mut data) = world();
    let mut s = scene("countries");
    let mut ids = vec![];
    for (n, soldiers) in enemies.iter().enumerate() {
        let sid = a_site(&mut st, n as u32 + 1, Some(n as u32 + 1));
        if n == 0 {
            let mut now = polity_now(&st, 1, 10, wars);
            now.allies = allies.iter().map(|a| PolityId(*a)).collect();
            st.sites.get_mut(sid).unwrap().polity_now = Some(now);
        }
        for k in 0..2 {
            let p = a_person(
                &mut st,
                we_sim::PersonInit {
                    age: Some(25.0),
                    ..we_sim::PersonInit::new(format!("country.{n}.{k}"), sid)
                },
            );
            if let Some(enemy) = soldiers.get(k) {
                st.people.get_mut(p).unwrap().ext.squad = Some(we_sim::polity::SquadMembership {
                    unit: format!("{n}:0"),
                    rank: we_sim::polity::Rank::Private,
                    leader: p,
                    enemy: PolityId(*enemy),
                    kit: false,
                });
            }
            let a = ActorId::Person(p);
            let mut x = crate::scene::SceneActor::person(
                a,
                we_core::geo::Xy::new(5.0 + k as f64, 5.0 + 2.0 * n as f64),
            );
            x.side = Some(we_contracts::keys::SideId(n as u64 + 1));
            s.actors.insert(a, x);
            if n == 1 {
                give(&mut s, 10 + k as u64, "sword", ItemKind::Weapon, 1.5, a);
            }
            ids.push(a);
        }
    }
    let r = begin(&mut s, &mut st, &mut data);
    r.before_inputs(&mut s).unwrap();
    let mut p = Percepts::new();
    r.perceive(&mut s, &mut p).unwrap();
    (s, ids)
}

#[test]
fn sides_of_countries_at_war_are_enemies_without_a_fight() {
    use we_contracts::scales::SideRelationKind as K;
    let kinds = |s: &Scene| {
        s.society
            .relations
            .iter()
            .map(|r| r.kind)
            .collect::<Vec<_>>()
    };
    let (s, ids) = two_countries(&[2], &[], [&[], &[]]);
    assert!(s.fight.is_none());
    assert_eq!(kinds(&s), vec![K::Enemy]);
    assert_eq!(
        social::side_guess(&s, ids[0], ids[2]),
        SideGuess::Enemy,
        "the armed one is of the other country"
    );
    let (s, _) = two_countries(&[], &[2], [&[], &[]]);
    assert_eq!(kinds(&s), vec![K::Ally]);
    let (s, _) = two_countries(&[], &[], [&[], &[]]);
    assert!(kinds(&s).is_empty());
}

#[test]
fn a_side_of_soldiers_has_the_task_of_its_war() {
    let (s, _) = two_countries(&[], &[], [&[2, 2], &[2, 3]]);
    let task = |n: u64| {
        s.society
            .specs
            .iter()
            .find(|x| x.id == we_contracts::keys::SideId(n))
            .unwrap()
            .task
            .as_str()
            .to_string()
    };
    assert_eq!(task(1), "war:2");
    assert_eq!(task(2), "none", "called to two wars");
}

mod address_needs_and_senses;
