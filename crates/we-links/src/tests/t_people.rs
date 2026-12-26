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
use we_contracts::scales::{Breath, FearState, Feel, HearLevel, ItemKind, LangLevel, PerceptFlag, PersonSlot, Understand, Volume, WoundKind};
use we_core::id::ActorId;
use we_core::scale::{BodyPart, SkillId};

fn reg() -> &'static crate::registry::LinkRegistry {
    crate::registry::standard()
}

fn offered(s: &Scene, a: ActorId, action: ActionId) -> Vec<Target> {
    reg().offers(s, a).into_iter().filter(|r| r.action == action).map(|r| r.target).collect()
}

fn wound(s: &mut Scene, a: ActorId, id: u64, sev: u8, bleed: f64) {
    let mut w = we_contracts::body::Wound::new(WoundId(id), Some(BodyPart::Chest), WoundKind::Cut, sev, start());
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
    assert_eq!(offered(&s, a, ActionId::Approach), vec![Target::Actor(far)], "only the far person, not {near}");
    // one moment (8.4 m of 17) is short: still going
    let r = reg().apply(&mut s, a, &Intent::new(ActionId::Approach, Target::Actor(far))).unwrap();
    assert_eq!((r.done, r.feel), (false, Some(Feel::Going)));
    assert!((s.pos(a).unwrap().x - (1.0 + 1.4 * 6.0)).abs() < 1e-9);
    let r = reg().apply(&mut s, a, &Intent::new(ActionId::Approach, Target::Actor(far))).unwrap();
    assert!(r.done);
    // stops at body contact, inside the social distance
    let d = s.dist(a, far).unwrap();
    assert!(d <= touch::APPROACH_STOP_M && d >= 2.0 * crate::geom::body_radius_m(1.71) - 1e-9, "d = {d}");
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
    assert!(!reg().apply(&mut s, a, &Intent::new(ActionId::Touch, Target::Actor(c))).unwrap().done, "out of reach");
    assert!(reg().apply(&mut s, a, &Intent::new(ActionId::Touch, Target::Actor(b))).unwrap().done);
    // the touched one gets a touch percept at resolve; a sleeper wakes
    s.actors.get_mut(&b).unwrap().asleep = true;
    reg().apply(&mut s, a, &Intent::new(ActionId::Touch, Target::Actor(b))).unwrap();
    let ev = reg().resolve(&mut s, &Moves::new()).unwrap();
    assert!(ev.iter().any(|e| e.kind == SceneEventKind::Woke && e.actor == Some(b)));
    assert!(!s.actors[&b].asleep);
    // breathing
    assert_eq!(touch::breath_sign(&s, b), BreathSign::Normal);
    {
        let x = s.actors.get_mut(&b).unwrap();
        x.unconscious = true;
        x.hoarse = true;
    }
    assert!(reg().apply(&mut s, a, &Intent::new(ActionId::CheckBreath, Target::Actor(b))).unwrap().done);
    assert_eq!(s.touch.breath[&a], (b, BreathSign::Hoarse));
    s.actors.get_mut(&b).unwrap().breath = Breath::None;
    let r = reg().apply(&mut s, a, &Intent::new(ActionId::CheckBreath, Target::Actor(b))).unwrap();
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
    assert!(reg().apply(&mut s, a, &Intent::new(ActionId::PressWound, Target::Myself)).unwrap().done);
    let p = touch::press_of(&s, a);
    assert_eq!(p, [(WoundId(8), touch::PRESS_FACTOR)].into_iter().collect::<BTreeMap<_, _>>(), "the strongest bleeding wound");
    assert_eq!(touch::PRESS_FACTOR, 0.2);
    // one-moment action: cleared at the start of the next moment
    reg().before_inputs(&mut s).unwrap();
    assert!(touch::press_of(&s, a).is_empty());
    // no free hand: no press
    give(&mut s, 1, "stick", ItemKind::Misc, 1.0, a);
    give(&mut s, 2, "stick", ItemKind::Misc, 1.0, a);
    assert!(offered(&s, a, ActionId::PressWound).is_empty());
}

fn belted(s: &mut Scene, n: u64, spec: &str, kind: ItemKind, slot: PersonSlot, who: ActorId) -> we_contracts::keys::ItemId {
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
    let d2 = r.apply(&mut s, a, &by_hand(ActionId::Draw, shield)).unwrap();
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
    assert!(r.apply(&mut s, a, &by_hand(ActionId::Stow, sword)).unwrap().done);
    assert_eq!(s.items[&sword].slot, Some(PersonSlot::Sheath));
    assert!(!s.actors[&a].holds(sword));
    // a stow in progress at scene end is completed and 'ready' is dropped
    let d3 = r.apply(&mut s, a, &by_hand(ActionId::Stow, shield)).unwrap();
    assert!(!d3.done);
    let mut w = LinkWorld::new(&mut st, &mut data);
    r.scene_end(&mut s, &mut w, None).unwrap();
    assert_eq!(s.items[&shield].slot, Some(PersonSlot::Back));
    assert!(w.data.hand_moves.values().all(|m| m.ready_s.is_none()));
    // drop puts the item at the feet
    let stick = give(&mut s, 3, "stick", ItemKind::Misc, 1.0, a);
    let d4 = r.apply(&mut s, a, &Intent::new(ActionId::Drop, Target::Item(stick))).unwrap();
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
    let poor = we_body::timing::TimingView { fine_hands: 0.5, ..sound.clone() };
    for (view, draw, stow, moments) in [(sound, 3.0, 4.5, 1), (poor, 6.0, 9.0, 2)] {
        let mut s = scene("poor-hands");
        s.step_s = 3.0;
        let a = add(&mut s, 1, 5.0, 5.0);
        let shield = belted(&mut s, 2, "shield", ItemKind::Shield, PersonSlot::Back, a);
        let act = |action| Intent { hands: Some(HandSeconds::of(&view, &p)), ..Intent::new(action, Target::Item(shield)) };
        let d = reg().apply(&mut s, a, &act(ActionId::Draw)).unwrap();
        assert_eq!((d.seconds, d.done), (Some(draw), moments == 1));
        let mut passed = 1;
        while !s.actors[&a].holds(shield) && passed < 10 {
            s.advance_clock();
            reg().before_inputs(&mut s).unwrap();
            passed += 1;
        }
        assert_eq!(passed, moments);
        assert_eq!(reg().apply(&mut s, a, &act(ActionId::Stow)).unwrap().seconds, Some(stow));
    }
}

/// Whose hands nobody knows draws and stows nothing: a gap, no stand-in time.
#[test]
fn a_draw_without_the_seconds_of_the_hands_is_refused_with_a_gap() {
    for (action, slot, gap) in [(ActionId::Draw, PersonSlot::Back, "hands.draw_s"), (ActionId::Stow, PersonSlot::Hand, "hands.stow_s")] {
        let mut s = scene("no-hands-known");
        let a = add(&mut s, 1, 5.0, 5.0);
        let thing = if slot == PersonSlot::Hand { give(&mut s, 2, "shield", ItemKind::Shield, 1.5, a) } else { belted(&mut s, 2, "shield", ItemKind::Shield, slot, a) };
        let r = reg().apply(&mut s, a, &Intent::new(action, Target::Item(thing))).unwrap();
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
    assert_eq!(attend::understood(&mut s, a, b, HearLevel::Voice).mode, Understand::None);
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
    speak(&mut s, a, &[(40, LangLevel::Fluent), (1, LangLevel::Native)], 1);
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
    let of = |p: &Percepts, who: ActorId, ch: Channel| -> Vec<Percept> { p[&a].iter().filter(|x| x.src == PerceptSource::Actor(who) && x.channel() == ch).cloned().collect() };
    let mut p = crate::perception::pass(&mut s);
    let close = s.dist(a, b);
    assert!(close.is_some_and(|d| d < 0.1), "{close:?}");
    let seen: Vec<_> = of(&p, b, Channel::Sight).iter().map(|x| (x.dist_m, x.place)).collect();
    assert_eq!(seen, vec![(close, here)]);
    // the far one is seen, and seen making the gesture
    let far: Vec<_> = of(&p, c, Channel::Sight).iter().map(|x| (x.what.len(), x.dist_m, x.place)).collect();
    assert_eq!(far, vec![(0, Some(4.0), here), (1, Some(4.0), here)]);
    // signatures on both channels of the same actor
    s.processes.signatures.push((b, PerceptLevel::Sight(SightLevel::Figure), WhatKey::new("dig").unwrap()));
    s.processes.signatures.push((b, PerceptLevel::Hearing(HearLevel::Noise), WhatKey::new("dig_noise").unwrap()));
    crate::process::witness(&mut s, &mut p);
    let signed = |ch: Channel| -> Vec<_> { of(&p, b, ch).iter().filter(|x| !x.what.is_empty()).map(|x| (x.dist_m, x.place)).collect() };
    assert_eq!(signed(Channel::Sight), vec![(close, here)]);
    assert_eq!(signed(Channel::Hearing), vec![(None, None)]);
    // in full darkness the same speaker is only heard
    s.env.as_mut().unwrap().lux = 0.0;
    let dark = crate::perception::pass(&mut s);
    assert!(of(&dark, b, Channel::Sight).is_empty());
    let heard: Vec<_> = of(&dark, b, Channel::Hearing).iter().map(|x| (x.dist_m, x.place)).collect();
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
    assert_eq!(s.society.prof[&a].signs.len(), 1, "a weapon in the hand is a sign");
    assert!(s.society.prof[&c].signs.is_empty());
    let mut p = Percepts::new();
    r.before_inputs(&mut s).unwrap();
    r.perceive(&mut s, &mut p).unwrap();
    assert!(p[&a].iter().any(|x| x.src == we_contracts::perception::PerceptSource::Actor(b)));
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
    assert_eq!(offered(&s, boss, ActionId::Order), vec![Target::Actor(man), Target::All]);
    assert!(offered(&s, man, ActionId::Order).is_empty(), "no command power, no order");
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
    assert!(reg().apply(&mut s, boss, &Intent::new(ActionId::Order, Target::All)).unwrap().done);
    let o = social::orders_for(&s, man);
    assert_eq!(o.len(), 1);
    assert_eq!(o[0].from.get(&man), Some(&social::CommandWord::Commander));
    s.moment = 6;
    let mut moves = Moves::new();
    moves.insert(man, MoveRec { verb: Some("go".into()), ..Default::default() });
    social::fade_orders(&mut s, &moves);
    assert!(social::orders_for(&s, man).is_empty());
}

#[test]
fn an_order_nobody_hears_fails_and_is_no_gap() {
    let (mut s, boss, man, foe) = squad("order_unheard");
    for a in [man, foe] {
        s.actors.get_mut(&a).unwrap().unconscious = true;
    }
    let r = reg().apply(&mut s, boss, &Intent::new(ActionId::Order, Target::Actor(man))).unwrap();
    assert!(!r.done);
    assert!(s.diag.is_empty(), "{:?}", s.diag);
}

#[test]
fn an_order_in_a_foreign_tongue_does_not_reach() {
    let (mut s, boss, man, _) = squad("order_lang");
    speak(&mut s, boss, &[(1, LangLevel::Native)], 1);
    speak(&mut s, man, &[(40, LangLevel::Native)], 40);
    let r = reg().apply(&mut s, boss, &Intent::new(ActionId::Order, Target::Actor(man))).unwrap();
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
    assert_eq!(offered(&s, boss, ActionId::Intimidate), vec![Target::Actor(foe), Target::Actor(foe2)]);
    assert_eq!(offered(&s, boss, ActionId::Hearten), vec![Target::All]);
    // only the target hears an intimidation as addressed: the others get no fear shift
    let r = reg().apply(&mut s, boss, &Intent::new(ActionId::Intimidate, Target::Actor(foe))).unwrap();
    assert_eq!(r.public, Some(SceneEventKind::Addressed { kind: "intimidate".into() }));
    assert_eq!(social::fear_shift(&s, foe2), 0.0);
    assert_eq!(social::fear_shift(&s, man), 0.0);
    assert!(social::fear_shift(&s, foe) >= 0.0);
    // an ally cannot be intimidated
    assert!(!reg().apply(&mut s, boss, &Intent::new(ActionId::Intimidate, Target::Actor(man))).unwrap().done);
    // heartening never raises fear, and the same key gives the same result
    let mut s2 = s.clone();
    let a1 = reg().apply(&mut s, boss, &Intent::new(ActionId::Hearten, Target::All)).unwrap();
    let a2 = reg().apply(&mut s2, boss, &Intent::new(ActionId::Hearten, Target::All)).unwrap();
    assert_eq!(a1, a2);
    assert!(social::fear_shift(&s, man) <= 0.0);
    assert_eq!(s.society.fear, s2.society.fear);
}

/// 200 average listeners (persons 10..210) with the same trust in the speaker.
fn listeners(trust: i32) -> Vec<we_society::address::Hearer> {
    (10..210u64).map(|i| we_society::address::Hearer { id: pid(i), trust, conformity_t: 50.0, heard: true, understood: true, refusals: 0 }).collect()
}

/// Person 1 with this persuasion skill before the 'listeners', always on the same dice and key.
fn persuader_before_listeners(skill: u8) -> social::ChecksPersuader {
    social::ChecksPersuader {
        judge: crate::fear::judge(we_checks::Rules::default()),
        dice: we_checks::DiceSource::new(we_core::id::WorldSeed(5), we_checks::DiceScope::Scene),
        speaker: we_checks::actor::sheet(pid(1), 30.0, &[(we_core::scale::SkillId::PERSUASION, skill)], &[]).unwrap(),
        hearers: listeners(0).iter().map(|h| (h.id, we_checks::actor::sheet(h.id, 30.0, &[], &[]).unwrap())).collect(),
        key: we_checks::RollKey::new("address-test"),
    }
}

#[test]
fn the_persuader_is_the_we_checks_persuasion_check() {
    use we_society::address::{address_group, AddressKind, Hearer, PersuadeError};
    let hearers = listeners(0);
    let persuader = persuader_before_listeners;
    let agreed = |skill: u8, hs: &[Hearer]| address_group(0.8, hs, AddressKind::Hearten, &persuader(skill)).unwrap().values().filter(|r| r.agreed).count();
    // The speaker's persuasion skill decides through the check (a keyed draw ignores it).
    let (good, poor) = (agreed(90, &hearers), agreed(5, &hearers));
    assert!(good > poor + 40, "skill 90: {good}, skill 5: {poor} of {}", hearers.len());
    // Earlier refusals of the same exhortation make it harder (the repeat penalty).
    let tired: Vec<Hearer> = hearers.iter().cloned().map(|mut h| {
        h.refusals = 4;
        h
    }).collect();
    assert!(agreed(90, &tired) < good);
    // The same key gives the same verdicts.
    assert_eq!(address_group(0.8, &hearers, AddressKind::Hearten, &persuader(90)), address_group(0.8, &hearers, AddressKind::Hearten, &persuader(90)));
    // A listener without a check sheet is an error, never a made-up verdict.
    let mut p = persuader(90);
    p.hearers.remove(&pid(10));
    assert_eq!(address_group(0.8, &hearers, AddressKind::Hearten, &p), Err(PersuadeError::NoSheet(pid(10))));
}

#[test]
fn trust_cost_and_degree_of_an_address_go_through_the_check() {
    use we_society::address::{address_group, AddressKind};
    let p = persuader_before_listeners(50);
    let say = |trust: i32, kind: AddressKind| address_group(0.8, &listeners(trust), kind, &p).unwrap();
    let agreed = |trust: i32, kind: AddressKind| say(trust, kind).values().filter(|r| r.agreed).count();
    // p6 3.16 + 3.10: 25 + 0.6 * 50 + 0.3 * trust + 30 * 0.8 - 0.6 * cost
    // hearten (cost 20): 91 with trust 80, 67 with trust 0, 43 with trust -80; charge (cost 60): 43
    let (loyal, hostile) = (agreed(80, AddressKind::Hearten), agreed(-80, AddressKind::Hearten));
    assert!(loyal > hostile + 40, "trust 80: {loyal}, trust -80: {hostile} of 200");
    let (cheap, dear) = (agreed(0, AddressKind::Hearten), agreed(0, AddressKind::Charge));
    assert!(cheap > dear + 10, "hearten: {cheap}, charge: {dear} of 200");
    // -10 of fear per degree of success of the roll: a plain, a great and a critical success all occur
    let fear: std::collections::BTreeSet<i32> = say(0, AddressKind::Hearten).values().map(|r| r.fear as i32).collect();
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
            for (kind, p6_kind, cost) in [(GroundKind::Argument, p6::GroundKind::Argument, 20), (GroundKind::Argument, p6::GroundKind::Argument, 60), (GroundKind::Pressure, p6::GroundKind::Pressure, 50)] {
                let got = p.persuade(&h, &[Ground { kind, source: "status", strength: 0.8 }], topic, cost).unwrap();
                let ask = p6::Ask { topic: we_checks::TopicId::named(topic), cost: f64::from(cost) };
                let ground = p6::Ground { kind: p6_kind, id: we_checks::GroundId::named("status"), weight: 0.8 };
                let (r, _) = p.judge.persuade(&p.speaker, &p.hearers[&h.id], &p6::Attitude::new(trust), &ask, &[ground], &p.dice, &p.key.sub(h.id)).unwrap();
                let c = r.check.as_ref().expect("no case here is hopeless: a roll decides");
                let degree = if c.success() { i32::from(c.degree().value()) } else { 0 };
                assert_eq!(got, PersuadeVerdict { agreed: c.success(), refused: !c.success(), degree }, "{:?}, trust {trust}, {kind:?}, cost {cost}", h.id);
            }
        }
    }
    // Without a ground only goodwill agrees, without a roll (degree 0): up to a cost of trust / 2.
    let friend = &listeners(80)[0];
    assert_eq!(p.persuade(friend, &[], topic, 40), Ok(PersuadeVerdict { agreed: true, refused: false, degree: 0 }));
    assert_eq!(p.persuade(friend, &[], topic, 41), Ok(PersuadeVerdict { agreed: false, refused: true, degree: 0 }));
}

#[test]
fn heartening_in_a_scene_uses_the_listeners_trust_in_the_speaker() {
    let calmed = |trust: i8| {
        let mut n = 0;
        for k in 0..40 {
            let (mut s, boss, man, _) = squad("hearten_trust");
            assert!(crate::fight::open_fight(&mut s));
            s.actors.get_mut(&boss).unwrap().sheet.skills.insert(we_core::scale::SkillId::PERSUASION, 20);
            // the man's trust in the boss counts, not the boss's in the man
            s.actors.get_mut(&man).unwrap().ties.insert(boss, (0, trust));
            s.actors.get_mut(&boss).unwrap().ties.insert(man, (0, -trust));
            s.seconds = f64::from(k) * 7.0;
            reg().apply(&mut s, boss, &Intent::new(ActionId::Hearten, Target::All)).unwrap();
            if social::fear_shift(&s, man) < 0.0 {
                n += 1;
            }
        }
        n
    };
    // p6 3.16 + 3.10, status weight 1: 25 + 0.6 * 20 + 30 - 0.6 * 20 = 55, and 30 more or less by trust
    let (loyal, hostile) = (calmed(100), calmed(-100));
    assert!(loyal > hostile + 10, "trust 100: {loyal}, trust -100: {hostile} of 40");
}

#[test]
fn heartening_in_a_scene_uses_the_speakers_persuasion_skill() {
    let calmed = |skill: u8| {
        let mut n = 0;
        for k in 0..40 {
            let (mut s, boss, man, _) = squad("hearten_skill");
            assert!(crate::fight::open_fight(&mut s));
            s.actors.get_mut(&boss).unwrap().sheet.skills.insert(we_core::scale::SkillId::PERSUASION, skill);
            s.seconds = f64::from(k) * 7.0;
            assert!(reg().apply(&mut s, boss, &Intent::new(ActionId::Hearten, Target::All)).is_ok());
            if social::fear_shift(&s, man) < 0.0 {
                n += 1;
            }
        }
        n
    };
    let (good, poor) = (calmed(95), calmed(0));
    assert!(good > poor + 10, "skill 95: {good}, skill 0: {poor} of 40");
}

#[test]
fn refusals_are_counted_per_speaker_hearer_and_kind() {
    use we_society::address::AddressKind;
    let (mut s, boss, man, foe) = squad("refusal_key");
    s.set_pos(foe, we_core::geo::Xy::new(6.0, 5.0));
    let foe2 = add_side(&mut s, 4, 5.0, 6.0, 2);
    assert!(crate::fight::open_fight(&mut s));
    // Every speaker here ranks below the boss and speaks to him alone: status weight 0 and no crowd,
    // so there is no ground and (trust 0) no goodwill. p6 3.16 refuses without a roll, every time.
    let say = |s: &mut Scene, who: ActorId, action: ActionId, to: Target| {
        assert!(!reg().apply(s, who, &Intent::new(action, to)).unwrap().done, "{action:?} by {who:?} is refused");
    };
    say(&mut s, foe, ActionId::Intimidate, Target::Actor(boss));
    say(&mut s, foe, ActionId::Intimidate, Target::Actor(boss));
    assert_eq!(s.society.refusals, BTreeMap::from([((foe, boss, AddressKind::Intimidate), 2)]), "the same speaker and kind count up");
    // another speaker with the same kind, and other kinds, start from 0
    say(&mut s, foe2, ActionId::Intimidate, Target::Actor(boss));
    say(&mut s, man, ActionId::Charge, Target::All);
    say(&mut s, man, ActionId::Hearten, Target::All);
    say(&mut s, man, ActionId::Charge, Target::All);
    assert_eq!(
        s.society.refusals,
        BTreeMap::from([
            ((foe, boss, AddressKind::Intimidate), 2),
            ((foe2, boss, AddressKind::Intimidate), 1),
            ((man, boss, AddressKind::Charge), 2),
            ((man, boss, AddressKind::Hearten), 1),
        ])
    );
}

#[test]
fn only_refusals_of_the_same_address_make_it_harder() {
    use we_society::address::AddressKind;
    // The fear shift of the man after the boss heartens him, given the refusals that stand before.
    let hearten = |k: u32, before: &[(u64, AddressKind, u32)]| {
        let (mut s, boss, man, _) = squad("refusal_scope");
        assert!(crate::fight::open_fight(&mut s));
        s.actors.get_mut(&boss).unwrap().sheet.skills.insert(we_core::scale::SkillId::PERSUASION, 95);
        s.seconds = f64::from(k) * 7.0;
        for (speaker, kind, n) in before {
            s.society.refusals.insert((pid(*speaker), man, *kind), *n);
        }
        reg().apply(&mut s, boss, &Intent::new(ActionId::Hearten, Target::All)).unwrap();
        let shift = social::fear_shift(&s, man);
        // an agreement adds no count, a refusal adds one to this speaker, hearer and kind
        let had = before.iter().find(|b| (b.0, b.1) == (1, AddressKind::Hearten)).map_or(0, |b| b.2);
        let want = if shift < 0.0 { had } else { had + 1 };
        assert_eq!(s.society.refusals.get(&(boss, man, AddressKind::Hearten)).copied(), (want > 0).then_some(want), "no zero counts");
        shift
    };
    let (mut fresh, mut tired) = (0, 0);
    for k in 0..100 {
        let clean = hearten(k, &[]);
        // the boss's refused charge and the enemy's failed intimidation leave his heartening as it was
        assert_eq!(hearten(k, &[(1, AddressKind::Charge, 4), (3, AddressKind::Intimidate, 4)]), clean, "k = {k}");
        fresh += i32::from(clean < 0.0);
        tired += i32::from(hearten(k, &[(1, AddressKind::Hearten, 4)]) < 0.0);
    }
    // p6 3.16 + 3.10, status weight 1: 25 + 0.6 * 95 + (30 - 0.6 * 20) = 100, clamped to 99; four
    // refusals cost 4 * 8, so 68
    assert!(fresh > tired + 10, "fresh {fresh}, after four refusals {tired} of 100");
}

#[test]
fn a_speech_barrier_is_not_a_refusal() {
    use we_society::address::{address_group, AddressKind, AddressOutcome, Hearer};
    let (speaker, man) = (pid(1), pid(2));
    let answer_to = |speaker_age: f64| {
        let p = social::ChecksPersuader {
            judge: crate::fear::judge(we_checks::Rules::default()),
            dice: we_checks::DiceSource::new(we_core::id::WorldSeed(5), we_checks::DiceScope::Scene),
            speaker: we_checks::actor::sheet(speaker, speaker_age, &[], &[]).unwrap(),
            hearers: BTreeMap::from([(man, we_checks::actor::sheet(man, 30.0, &[], &[]).unwrap())]),
            key: we_checks::RollKey::new("barrier-test"),
        };
        let hearer = Hearer { id: man, trust: 0, conformity_t: 50.0, heard: true, understood: true, refusals: 2 };
        // status weight 0 and one hearer: no ground, so an adult is refused without a roll
        let r = address_group(0.0, &[hearer], AddressKind::Hearten, &p).unwrap();
        assert!(!r[&man].agreed);
        (r[&man].outcome, r[&man].refusals)
    };
    assert_eq!(answer_to(30.0), (AddressOutcome::Refused, 3), "a refusal counts");
    assert_eq!(answer_to(1.0), (AddressOutcome::NoWords, 2), "a baby cannot put its case, so nobody refused it");
}

#[test]
fn an_address_without_a_usable_sheet_is_refused_with_a_gap() {
    let (mut s, boss, man, _) = squad("address_sheet");
    let other = add_side(&mut s, 4, 6.0, 5.0, 1);
    assert!(crate::fight::open_fight(&mut s));
    // no body weighs nothing: the check sheet of one of the two hearers cannot be built
    s.actors.get_mut(&man).unwrap().sheet.mass_kg = 0.0;
    let effects = s.effects.len();
    let r = reg().apply(&mut s, boss, &Intent::new(ActionId::Hearten, Target::All)).unwrap();
    assert!(!r.done);
    assert_eq!(r.reason, Some(crate::ids::PortFail::NoBody));
    assert!(s.has_gap("society.address.sheet"));
    // nobody gets a made-up verdict, the hearer with a good sheet included
    assert_eq!((social::fear_shift(&s, man), social::fear_shift(&s, other)), (0.0, 0.0));
    assert!(s.society.refusals.is_empty());
    assert_eq!(s.effects.len(), effects);
}

#[test]
fn the_fight_of_a_scene_uses_the_check_rules_of_its_world() {
    use we_checks::Rules;
    let (mut s, ..) = squad("fight_rules");
    for rules in [Rules::default(), Rules::python_parity()] {
        s.config.rules = rules;
        assert_eq!(crate::fight::ScenePorts::of(&s).kernel.judge.rules, rules);
    }
}

#[test]
fn society_scene_with_refusals_round_trips() {
    use we_society::address::AddressKind;
    let c = crate::society::SocietyScene {
        refusals: BTreeMap::from([
            ((pid(1), pid(2), AddressKind::Hearten), 1),
            ((pid(1), pid(2), AddressKind::Charge), 3),
            ((pid(3), pid(2), AddressKind::Intimidate), 2),
        ]),
        ..Default::default()
    };
    let j = serde_json::to_string(&c).unwrap();
    let back: crate::society::SocietyScene = serde_json::from_str(&j).unwrap();
    assert_eq!(back, c);
}

#[test]
fn captives_from_surrender_to_release() {
    let (mut st, mut data) = world();
    let (mut s, boss, _man, foe) = squad("captive");
    s.set_pos(foe, we_core::geo::Xy::new(5.6, 5.0));
    assert!(crate::fight::open_fight(&mut s));
    let r = begin_keep_fight(&mut s, &mut st, &mut data);
    assert!(offered(&s, boss, ActionId::CaptiveAccept).is_empty());
    s.fight.as_mut().unwrap().status.entry(foe).or_default().insert(we_contracts::scales::FightStatus::Surrendered);
    assert_eq!(offered(&s, boss, ActionId::CaptiveAccept), vec![Target::Actor(foe)]);
    assert!(r.apply(&mut s, boss, &Intent::new(ActionId::CaptiveAccept, Target::Actor(foe))).unwrap().done);
    assert!(!social::can_fight(&s, foe));
    assert!(social::can_fight(&s, boss));
    assert!(r.apply(&mut s, boss, &Intent::new(ActionId::CaptiveBind, Target::Actor(foe))).unwrap().done);
    assert!(s.actors[&foe].bound);
    // persisted to the world at scene end, with the engagement tally and the war score
    let mut w = LinkWorld::new(&mut st, &mut data);
    r.scene_end(&mut s, &mut w, None).unwrap();
    assert!(w.data.captives.contains_key(&foe));
    let e = w.data.engagements.last().unwrap();
    assert_eq!(e.sides[&we_contracts::keys::SideId(2)][3], 1, "one captured on side 2");
    assert!(w.data.war_score[&we_contracts::keys::SideId(1)] > 0.0);
    assert!(w.data.war_score[&we_contracts::keys::SideId(2)] < 0.0);
}

fn begin_keep_fight(s: &mut Scene, st: &mut we_sim::WorldState, data: &mut crate::registry::LinkWorldData) -> &'static crate::registry::LinkRegistry {
    let f = s.fight.take();
    let r = begin(s, st, data);
    s.fight = f;
    crate::social::start(s);
    r
}

#[test]
fn address_goes_up_the_ranks_only() {
    let (mut s, boss, man, _) = squad("address");
    social::start(&mut s);
    let up = social::address_form(&mut s, man, boss);
    let down = social::address_form(&mut s, boss, man);
    assert!(up.title.is_some(), "a private titles the thousand-man");
    assert_eq!(down.title, None);
    assert!(!down.polite);
    assert_eq!(social::address_form(&mut s, man, man).title, None);
    assert_eq!(social::post_of(0), None);
}

#[test]
fn cohesion_from_ties() {
    let mut s = scene("cohesion");
    let a = add(&mut s, 1, 1.0, 1.0);
    let b = add(&mut s, 2, 2.0, 1.0);
    let g = we_contracts::keys::GroupId(7);
    s.actors.get_mut(&a).unwrap().group = Some(g);
    assert_eq!(social::cohesion_of(&s, g), 0.5);
    s.actors.get_mut(&b).unwrap().group = Some(g);
    assert_eq!(social::cohesion_of(&s, g), 0.5);
    s.actors.get_mut(&a).unwrap().ties.insert(b, (100, 50));
    s.actors.get_mut(&b).unwrap().ties.insert(a, (100, 50));
    assert_eq!(social::cohesion_of(&s, g), 1.0);
}

// ---------------------------------------------------------------- body

#[test]
fn needs_are_noted_or_reported_missing() {
    let (mut st, mut data) = world();
    let mut s = scene("needs");
    let a = add(&mut s, 1, 1.0, 1.0);
    let b = add(&mut s, 2, 2.0, 1.0);
    s.actors.get_mut(&a).unwrap().needs = Some(crate::scene::NeedsSnap { hunger: 1.0, thirst: 0.2, sleep_debt_h: 17.0 });
    begin(&mut s, &mut st, &mut data);
    assert!((s.actors[&a].pain - 0.3).abs() < 1e-12);
    assert_eq!(s.actors[&b].pain, 0.0);
    assert!(s.has_gap_for("body.no_needs", b));
    assert!(!s.has_gap_for("body.no_needs", a));
    assert_eq!(crate::body::sleep_level(s.actors[&a].needs.as_ref()), 2);
    assert_eq!(s.body.clock_min, 600);
}

#[test]
fn a_woke_percept_wakes_and_loud_noise_wakes_by_roll() {
    let mut s = scene("wake");
    let a = add(&mut s, 1, 1.0, 1.0);
    s.actors.get_mut(&a).unwrap().asleep = true;
    // a whisper under the ambient noise never wakes
    assert!(!crate::body::wake_roll(&mut s, a, 30.0, Some(35.0), false));
    assert!(s.actors[&a].asleep);
    // a thunderclap does (chance ~ 1)
    assert!(crate::body::wake_roll(&mut s, a, 120.0, Some(35.0), false));
    assert!(!s.actors[&a].asleep);
    assert_eq!(s.body.wake_n, 2);
    // the perceive hook
    s.actors.get_mut(&a).unwrap().asleep = true;
    let mut p = Percepts::new();
    p.insert(a, vec![we_contracts::perception::Percept { src: we_contracts::perception::PerceptSource::Transient(1), level: we_contracts::scales::PerceptLevel::Hearing(HearLevel::Noise), bearing: we_contracts::scales::BearingKey::Near, what: vec![], traits: vec![], flags: vec![PerceptFlag::Woke], strength: 1.0, dist_m: None, place: None }]);
    let ev = crate::body::wake(&mut s, &p);
    assert_eq!(ev.len(), 1);
    assert!(!s.actors[&a].asleep);
}

#[test]
fn new_wounds_and_near_misses_are_feared_once() {
    let (mut st, mut data) = world();
    let mut s = scene("fear");
    let mut ids = vec![];
    for i in 0..30u64 {
        let a = add(&mut s, i + 1, 1.0 + (i % 10) as f64, 1.0 + (i / 10) as f64);
        // trained nerves: the save of an untrained man is at its floor from intensity 50 up, so it
        // could not tell a mortal wound from a grave one
        s.actors.get_mut(&a).unwrap().sheet.skills.insert(SkillId::COMPOSURE, 50);
        ids.push(a);
    }
    begin(&mut s, &mut st, &mut data);
    assert!(crate::body::fear_step(&mut s).is_empty(), "no new wound, no fear");
    for a in &ids {
        wound(&mut s, *a, 100, 4, 800.0);
    }
    let ev = crate::body::fear_step(&mut s);
    let afraid = ev.iter().filter(|e| matches!(e.kind, SceneEventKind::FearShaken | SceneEventKind::FearPanic)).count();
    assert!(afraid > 25, "a mortal wound frightens nearly all: {afraid}/30");
    // the strength of the fear: everybody made the save of intensity 100, keyed by actor and moment
    let saves = |s: &Scene, x: f64| -> Vec<FearState> { ids.iter().map(|a| crate::fear::save(s, &s.actors[a].sheet, x, ("fear", *a, u64::from(s.moment))).expect("a sound sheet")).collect() };
    let felt: Vec<FearState> = ids.iter().map(|a| s.actors[a].fear).collect();
    assert_eq!(felt, saves(&s, 100.0));
    assert_ne!(felt, saves(&s, 60.0), "these people tell a mortal wound from a grave one");
    assert_eq!(afraid, s.actors.values().filter(|a| a.fear != FearState::Steady).count());
    // the same wounds are not feared again
    assert!(crate::body::fear_step(&mut s).is_empty());
    // raw fight facts: an unaware target does not fear a miss; a wounded-this-moment one is not asked twice
    let t = ids[0];
    s.fight_facts.push(crate::scene::RawFightFact { code: "miss".into(), actor: Some(ids[1]), target: Some(t), weapon: None, p_hit: Some(0.9), depth_m: None, flow_ms: None, aware: false });
    assert!(crate::body::fear_step(&mut s).is_empty());
    assert!(s.fight_facts.is_empty(), "facts are consumed");
}

#[test]
fn drink_and_remedies_need_the_substance_table() {
    let mut s = scene("drink");
    let a = add(&mut s, 1, 1.0, 1.0);
    let wine = give(&mut s, 1, "wine", ItemKind::Food, 0.5, a);
    s.items.get_mut(&wine).unwrap().substance = Some("wine".into());
    assert!(offered(&s, a, ActionId::Drink).is_empty(), "unknown substance: nothing offered");
    let g = crate::config::ethanol_g(150.0, 0.12);
    assert!((g - 150.0 * 0.12 * 0.789).abs() < 1e-12);
    s.config.substances.insert("wine".into(), crate::config::Substance::Drink { ethanol_g: g, fed: false });
    s.config.substances.insert("bark".into(), crate::config::Substance::Drug { substance: "salicin".into(), dose_mg: 240.0 });
    assert_eq!(offered(&s, a, ActionId::Drink), vec![Target::Item(wine)]);
    assert!(offered(&s, a, ActionId::TakeSubstance).is_empty());
    assert!(reg().apply(&mut s, a, &Intent::new(ActionId::Drink, Target::Item(wine))).unwrap().done);
    assert!((s.actors[&a].bac_g_l - g / (0.68 * 70.0)).abs() < 1e-9);
    assert!(s.effects.iter().any(|e| matches!(e, we_contracts::effect::Effect::Intox { ethanol_g, .. } if (*ethanol_g - g).abs() < 1e-12)));
    let bark = give(&mut s, 2, "bark", ItemKind::Misc, 0.01, a);
    s.items.get_mut(&bark).unwrap().substance = Some("bark".into());
    assert_eq!(offered(&s, a, ActionId::TakeSubstance), vec![Target::Item(bark)]);
    assert!(reg().apply(&mut s, a, &Intent::new(ActionId::TakeSubstance, Target::Item(bark))).unwrap().done);
    assert_eq!(s.actors[&a].doses["salicin"], 240.0);
    assert!(!s.items.contains_key(&bark), "one unit consumed");
}

// ---------------------------------------------------------------- creatures

fn beast(s: &mut Scene, n: u64, x: f64, y: f64, f: impl FnOnce(&mut BeastInfo)) -> ActorId {
    let id = ActorId::Creature(we_core::id::CreatureId(n));
    let mut a = crate::scene::SceneActor::person(id, we_core::geo::Xy::new(x, y));
    let mut info = BeastInfo { flee_m: 5.0, speed_m_min: 300.0, full_min: i64::MAX, ..Default::default() };
    f(&mut info);
    a.beast = Some(info);
    a.hands = vec![];
    s.actors.insert(id, a);
    id
}

#[test]
fn creature_reactions_follow_the_rule_order() {
    let mut s = scene("beasts");
    let man = add(&mut s, 1, 10.0, 10.0);
    let deer = beast(&mut s, 1, 13.0, 10.0, |_| {});
    let far_deer = beast(&mut s, 2, 19.0, 19.0, |_| {});
    let dog = beast(&mut s, 3, 11.0, 10.0, |i| i.tame = true);
    let wolf = beast(&mut s, 4, 18.0, 10.0, |i| {
        i.carnivore = true;
        i.eats_humans = true;
        i.full_min = 0;
    });
    let fed_wolf = beast(&mut s, 5, 18.0, 12.0, |i| {
        i.carnivore = true;
        i.eats_humans = true;
    });
    assert_eq!(creatures::react(&s, deer, man, None), Some(Reaction::Flee), "inside the flight distance");
    assert_eq!(creatures::react(&s, far_deer, man, None), Some(Reaction::Stay));
    assert_eq!(creatures::react(&s, far_deer, man, Some("throw")), Some(Reaction::Flee), "touched");
    assert_eq!(creatures::react(&s, dog, man, None), Some(Reaction::Stay));
    assert_eq!(creatures::react(&s, dog, man, Some("ingest")), Some(Reaction::Eat), "a tame one eats what it is given");
    assert_eq!(creatures::react(&s, wolf, man, None), Some(Reaction::Attack));
    assert_eq!(creatures::react(&s, wolf, man, Some("place")), Some(Reaction::Eat), "a hungry one takes the food");
    assert_eq!(creatures::react(&s, fed_wolf, man, None), Some(Reaction::Stay));
    assert_eq!(creatures::react(&s, man, man, None), None);
    // the port moves a fleeing creature by speed x step and marks it
    let call = PortCall { patient: Target::Actor(deer), primitive: Primitive::Prim("grasp".into()), ..Default::default() };
    let r = reg().call_port(&mut s, man, PortId::CreatureReact, &call);
    assert!(r.ok);
    assert_eq!(r.data["reaction"], Reaction::Flee.code());
    let d = s.dist(deer, man).unwrap();
    assert!(d > 3.0 && s.pos(deer).unwrap().x <= s.side_m, "moved away and clamped: {d}");
    assert!(s.actors[&deer].beast.as_ref().unwrap().fled);
    assert_eq!(creatures::creatures_near(&s, man).first().map(|x| x.0), Some(dog));
    assert!(creatures::set_creature(&mut s, wolf, |i| i.full_min = i64::MAX));
    assert_eq!(creatures::react(&s, wolf, man, None), Some(Reaction::Stay));
    assert!(!creatures::set_creature(&mut s, man, |_| {}));
    // the hungry wolf is reported once to the host
    creatures::set_creature(&mut s, wolf, |i| i.full_min = 0);
    let e1 = reg().resolve(&mut s, &Moves::new()).unwrap();
    let e2 = reg().resolve(&mut s, &Moves::new()).unwrap();
    let n = |e: &[crate::scene::SceneEvent]| e.iter().filter(|x| matches!(&x.kind, SceneEventKind::Fight { code, .. } if code == "beast_attacks")).count();
    assert_eq!((n(&e1), n(&e2)), (1, 0));
    assert!(!s.diag.iter().any(|d| d.link == LinkId::Creatures), "an attack is an event, not a gap: {:?}", s.diag);
}

fn waist_water(s: &mut Scene, depth_m: f64) {
    s.env.as_mut().unwrap().water = Some(we_contracts::env::WaterAt { depth_m, flow_ms: 0.0, flow_to: None, temp_c: Some(15.0), temp_gap: None, temp_hours_needed: None, bottom: we_contracts::keys::PropKey::new("sand").unwrap(), kind: we_contracts::keys::PropKey::new("lake").unwrap(), wade: we_contracts::scales::WadeLevel::Waist, lake_depth_m: None, temp_window_full: true });
}

#[test]
fn a_head_under_water_is_heard_across_the_surface_loss() {
    // spec-mind-perc:F13: s08 3.11 medium_loss (30 dB) once on the path between a submerged and an
    // airborne head; both heads in air (or both under) carry none
    use we_contracts::scales::{Medium, Posture};
    let mut s = scene("under_water");
    let a = add(&mut s, 1, 5.0, 5.0);
    let b = add(&mut s, 2, 6.0, 5.0);
    waist_water(&mut s, 0.6);
    assert_eq!((attend::head_medium(&s, a), attend::head_medium(&s, b)), (Medium::Air, Medium::Air));
    let air = attend::hears(&s, a, Volume::Normal, &[]);
    assert_eq!(air[&b], HearLevel::Words, "a normal voice at 1 m over waist-deep water");
    s.actors.get_mut(&a).unwrap().posture = Posture::LieDown;
    assert_eq!(attend::head_medium(&s, a), Medium::Water);
    assert_eq!(attend::medium_loss_db(&s, a, b), we_perception::senses::sound::medium_loss(Medium::Water, Medium::Air));
    let under = attend::hears(&s, a, Volume::Normal, &[]);
    assert!(under[&b] < HearLevel::Words, "the surface takes 30 dB: {:?}", under[&b]);
    // both under: no surface on the path
    s.actors.get_mut(&b).unwrap().posture = Posture::LieUp;
    assert_eq!(attend::medium_loss_db(&s, a, b), 0.0);
    // the base hearing of the perception pass uses the same path loss
    s.actors.get_mut(&b).unwrap().posture = Posture::Stand;
    s.perception.spoke.insert(a, Volume::Normal);
    let heard_by_b = |s: &mut Scene| {
        let p = crate::perception::pass(s);
        p.get(&b).and_then(|l| l.iter().find_map(|x| match x.level {
            we_contracts::scales::PerceptLevel::Hearing(h) if x.src == we_contracts::perception::PerceptSource::Actor(a) => Some(h),
            _ => None,
        }))
    };
    let lying_under = heard_by_b(&mut s);
    s.actors.get_mut(&a).unwrap().posture = Posture::Stand;
    let standing = heard_by_b(&mut s);
    assert!(standing.is_some_and(|h| h >= HearLevel::Voice), "{standing:?}");
    assert!(lying_under.is_none_or(|h| Some(h) < standing), "{lying_under:?} vs {standing:?}");
}

/// Hearing and the fight ask one water: the zones and the env water over the whole arena, the deepest wins.
#[test]
fn the_deepest_water_wins_for_hearing_and_the_fight_alike() {
    use we_contracts::arena::{Rect, Zone};
    use we_core::geo::Xy;
    let pool = |id: u64, x0: f64, depth_m: f64| Zone { id: we_contracts::keys::ZoneId(id), kind: we_contracts::scales::ZoneKind::Ford, rect: Some(Rect { x0, y0: 0.0, x1: 12.0, y1: 20.0 }), polygon: vec![], crossing_m: 4.0, depth_m, beyond: None };
    let (deep, shallow, bank) = (Xy::new(11.0, 5.0), Xy::new(9.0, 5.0), Xy::new(2.0, 5.0));
    for (env_m, want) in [(None, [1.5, 0.4, 0.0]), (Some(0.9), [1.5, 0.9, 0.9]), (Some(2.0), [2.0, 2.0, 2.0])] {
        let mut s = scene("one_water");
        s.space.water = vec![pool(1, 8.0, 0.4), pool(2, 10.0, 1.5)];
        if let Some(m) = env_m {
            waist_water(&mut s, m);
        }
        let ports = crate::fight::ScenePorts::of(&s);
        for (p, m) in [deep, shallow, bank].into_iter().zip(want) {
            assert_eq!(attend::water_depth_at(&s, p), m, "hearing at {p:?}, env water {env_m:?}");
            assert_eq!(ports.water.at(p).map_or(0.0, |w| w.depth_m), m, "the fight at {p:?}, env water {env_m:?}");
        }
    }
}

#[test]
fn head_medium_follows_the_fight_kernel_head_under_rule() {
    use we_contracts::fight::{FightPorts, FightWater};
    use we_contracts::scales::{Medium, Posture};
    let k = we_fight::kernel::KernelPorts::new();
    for posture in [Posture::Stand, Posture::Kneel, Posture::Sit, Posture::LieDown, Posture::LieUp, Posture::Swim] {
        for depth in [0.1, 0.29, 0.31, 0.8, 1.2, 1.6, 2.5] {
            for h in [1.1, 1.75] {
                let mut s = scene("head_rule");
                let a = add(&mut s, 1, 5.0, 5.0);
                s.actors.get_mut(&a).unwrap().posture = posture;
                s.actors.get_mut(&a).unwrap().sheet.height_m = h;
                waist_water(&mut s, depth);
                let x = &s.actors[&a];
                let under = k.head_under(&x.sheet, &FightWater { depth_m: depth, flow_m_s: we_core::geo::Xy::new(0.0, 0.0), undirected_ms: None }, posture);
                let want = if matches!(under, we_core::gap::Known::Value(true)) { Medium::Water } else { Medium::Air };
                assert_eq!(attend::head_medium(&s, a), want, "{posture:?} {depth} m, {h} m tall");
            }
        }
    }
}

#[test]
fn a_fighter_held_under_hears_through_water() {
    // the fight's Under status puts the head in water even where the depth alone would not
    use we_contracts::scales::{FightStatus, Medium};
    let mut s = scene("held_under");
    let a = add(&mut s, 1, 5.0, 5.0);
    let b = add(&mut s, 2, 6.0, 5.0);
    s.actors.get_mut(&a).unwrap().side = Some(we_contracts::keys::SideId(1));
    s.actors.get_mut(&b).unwrap().side = Some(we_contracts::keys::SideId(2));
    waist_water(&mut s, 0.6);
    assert!(crate::fight::open_fight(&mut s));
    assert_eq!(attend::head_medium(&s, a), Medium::Air, "standing in waist-deep water");
    s.fight.as_mut().unwrap().status.entry(a).or_default().insert(FightStatus::Under);
    assert_eq!(attend::head_medium(&s, a), Medium::Water, "held under by the fight");
}
