//! Tests that looks change nothing and decisions in unknown light record a gap, and of street exits and wounds outside the schema.

use super::*;
use crate::control::ControlMode;
use crate::scene::fixture::bare;
use we_body::types::Wound;
use we_contracts::body::OwnSign;
use we_contracts::control::Intent;
use we_contracts::items::ItemAt;
use we_contracts::scales::WoundKind;
use we_core::id::WoundId;
use we_core::record::MemStore;
use we_core::scale::BodyPart;
use we_core::time::Span;

fn light_gaps(e: &Engine<MemStore>) -> Vec<String> {
    e.st.gaps
        .seen()
        .filter(|(c, _)| c.as_str() == LUX_GAP)
        .map(|(_, about)| about.unwrap_or("").to_string())
        .collect()
}

/// Every gap of the world, in order.
fn all_gaps(e: &Engine<MemStore>) -> Vec<(String, Option<String>)> {
    e.st.gaps
        .seen()
        .map(|(c, about)| (c.as_str().to_string(), about.map(|a| a.to_string())))
        .collect()
}

/// Looks twice in an unknown light, decides, and reopens the log without a new snapshot:
/// looking leaves no gap, the decision leaves one, and the replayed world has the same gaps.
/// Returns the live fingerprint and the reopened world.
fn decide_in_unknown_light(
    decide: impl FnOnce(&mut Engine<MemStore>, ControllerId),
) -> (Engine<MemStore>, String) {
    let mut e = bare(43, 4, |c| c.bare_lux = None);
    let who = e.info().head.unwrap();
    let site = e.st.people.get(who).unwrap().core.site;
    let c = e.attach(who, ControlMode::External).unwrap();
    assert_eq!(e.waiting(), vec![c], "a decision point");
    let before = all_gaps(&e);
    for _ in 0..2 {
        assert_eq!(e.observe(c).unwrap().place.light, LightView::Dark);
        assert_eq!(all_gaps(&e), before, "looking is not an input of the log");
    }
    decide(&mut e, c);
    let want = format!("{site:?}: light unknown, shown as dark");
    assert_eq!(light_gaps(&e), vec![want]);
    e.commit_input().unwrap();
    let (fp, gaps) = (format!("{:?}", e.fingerprint().unwrap()), all_gaps(&e));
    let again = Engine::open(e.into_store(), None).unwrap();
    assert_eq!(all_gaps(&again), gaps);
    (again, fp)
}

#[test]
fn an_intent_in_unknown_light_records_the_gap_and_replays_it() {
    let (again, fp) = decide_in_unknown_light(|e, c| {
        e.submit(c, Intent::wait()).unwrap();
    });
    assert_eq!(format!("{:?}", again.fingerprint().unwrap()), fp);
}

#[test]
fn a_wait_in_unknown_light_records_the_gap_and_replays_it() {
    decide_in_unknown_light(|e, c| e.wait(c, Span::hours(1)).unwrap());
}

#[test]
fn a_deferral_in_unknown_light_records_the_gap_and_replays_it() {
    decide_in_unknown_light(|e, c| e.defer(c).unwrap());
}

/// The menu and the handles of a look go with the session, so after a detach the world is the
/// replayed one, and the one in which nobody looked.
#[test]
fn a_look_before_a_decision_leaves_nothing_in_the_world() {
    let decisions: [fn(&mut Engine<MemStore>, ControllerId); 3] = [
        |e, c| {
            e.submit(c, Intent::wait()).unwrap();
        },
        |e, c| e.wait(c, Span::hours(1)).unwrap(),
        |e, c| e.defer(c).unwrap(),
    ];
    for (i, decide) in decisions.into_iter().enumerate() {
        let world = |look: bool| {
            let mut e = bare(43, 4, |c| c.bare_lux = None);
            let who = e.info().head.unwrap();
            let c = e.attach(who, ControlMode::External).unwrap();
            if look {
                e.observe(c).unwrap();
            }
            decide(&mut e, c);
            e.run_until_decision(Span::minutes(30)).unwrap();
            e.detach(c).unwrap();
            e.commit_input().unwrap();
            let live = (all_gaps(&e), e.fingerprint().unwrap());
            let again = Engine::open(e.into_store(), None).unwrap();
            assert_eq!(all_gaps(&again), live.0, "decision {i}, look {look}");
            assert_eq!(
                again.fingerprint().unwrap(),
                live.1,
                "decision {i}, look {look}"
            );
            live
        };
        assert_eq!(world(true), world(false), "decision {i}");
    }
}

#[test]
fn looking_outside_a_decision_point_changes_nothing() {
    let mut e = bare(43, 4, |c| c.bare_lux = None);
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    e.wait(c, Span::hours(1)).unwrap();
    assert!(e.waiting().is_empty());
    let (fp, gaps) = (e.fingerprint().unwrap(), all_gaps(&e));
    assert_eq!(e.observe(c).unwrap().place.light, LightView::Dark);
    assert_eq!(e.fingerprint().unwrap(), fp);
    assert_eq!(all_gaps(&e), gaps);
}

#[test]
fn a_known_light_is_shown_without_a_gap() {
    let mut e = bare(43, 4, |_| {});
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    assert_ne!(e.observe(c).unwrap().place.light, LightView::Dark);
    e.wait(c, Span::hours(1)).unwrap();
    assert!(light_gaps(&e).is_empty());
}

/// P3, P34: a street has more exits than a menu has rows. Home, work and the place he came from are the
/// first ones, and all three are offered.
#[test]
fn the_street_menu_leads_home_to_work_and_back() {
    let mut e = bare(43, 12, |_| {});
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let site = e.st.people.get(who).unwrap().core.site;
    let g = &e.graphs[&site];
    let (street, home, work) = (g.street, g.home_of[&who], g.work_of.get(&who).copied());
    let exits: Vec<PlaceId> = g.neighbours(street).into_iter().map(|(to, _)| to).collect();
    // The last exit of the graph, which its order would offer last.
    let from = *exits.last().unwrap();
    assert!(
        from != home && Some(from) != work && exits.len() > WAYS_KEPT,
        "the set-up"
    );
    let (me, now) = (ActorId::Person(who), e.st.now);
    e.st.whereabouts
        .relocate(me, from, None, now.saturating_add(Span::minutes(-10)));
    e.st.whereabouts.relocate(me, street, None, now);

    let obs = e.observe(c).unwrap();
    let go: Vec<PlaceId> = e.sessions[&c]
        .menu
        .iter()
        .filter_map(|m| match m.kind {
            MenuKind::Go { to } => Some(to),
            _ => None,
        })
        .collect();
    let want: Vec<PlaceId> = [Some(home), work, Some(from)]
        .into_iter()
        .flatten()
        .collect();
    assert!(go.starts_with(&want), "{go:?}, want {want:?}");
    assert!(go.len() >= WAYS_KEPT, "{:?}", obs.menu);
    assert!(obs.menu.len() <= e.cfg.scene.can_max, "{:?}", obs.menu);
    assert_eq!(obs.menu.last().map(|m| m.verb.as_str()), Some("wait"));
}

/// Among many people with something in each hand he could give either to everybody: only as many rows are judged as a menu has
/// room for, one for each of them.
#[test]
fn in_a_crowd_no_more_gifts_are_judged_than_a_menu_holds() {
    let mut e = bare(43, 14, |_| {});
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let (me, now) = (ActorId::Person(who), e.st.now);
    let here = e.st.whereabouts.bound_for(me).unwrap();
    let others: Vec<PersonId> = e.st.people.keys().filter(|p| *p != who).collect();
    for p in &others {
        e.st.whereabouts
            .relocate(ActorId::Person(*p), here, None, now);
    }
    for id in e.st.items.on(me).iter().map(|i| i.id).collect::<Vec<_>>() {
        let slot = PersonSlot::Bag;
        e.st.items.get_mut(id).unwrap().at = ItemAt::Person { slot, holder: me };
    }
    for _ in 0..2 {
        let slot = PersonSlot::Hand;
        e.st.items.create(
            &mut e.st.ids,
            we_contracts::scales::ItemKind::Misc,
            SpecKey::new("spoon").unwrap(),
            0.05,
            we_contracts::scales::ItemSize::Small,
            ItemAt::Person { slot, holder: me },
            Some(me),
        );
    }
    let held = e.observe(c).unwrap().me.held;
    assert!(held.len() >= 2);
    let mut s = e.sessions[&c].clone();
    let near: Vec<(PersonId, EntityRef)> = (others.iter())
        .map(|p| {
            let h = s.handle(HKey::Actor(ActorId::Person(*p)));
            (*p, EntityRef::Stranger(Handle(h)))
        })
        .collect();
    let rows = e.act_drafts(&s, who, &near, &held, &[]);
    let gifts: Vec<_> = rows.iter().filter(|d| d.verb.ends_with(".give")).collect();
    assert_eq!(gifts.len(), e.cfg.scene.can_max - 1);
    let to: std::collections::BTreeSet<_> =
        gifts.iter().map(|d| format!("{:?}", d.target)).collect();
    assert_eq!(to.len(), gifts.len());
}

/// Whoever is sleepy finds sleep in the menu of his home, whatever else could be done there, and work by day.
#[test]
fn a_full_menu_keeps_sleep_for_the_sleepy() {
    let mut e = bare(43, 12, |_| {});
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let b = e.st.people.get_mut(who).and_then(|p| p.body.as_mut());
    let n = &mut b.unwrap().needs;
    (n.sleep.asleep, n.sleep.since) = (false, n.sleep.since - 2.0 * 1440.0);
    (n.reserves.store_kcal, n.reserves.gut_kcal) = (-500.0, 0.0);
    let obs = e.observe(c).unwrap();
    assert!(
        obs.me.needs[&NeedKey::Sleep] >= Band4::Strong,
        "{:?}",
        obs.me.needs
    );
    let verbs: Vec<&str> = obs.menu.iter().map(|m| m.verb.as_str()).collect();
    assert!(verbs.contains(&"sleep"), "{verbs:?}");
}

/// REQ-SIM-29: a wound outside the wound schema does not bleed, so its bearer is not told
/// that it does, and it does not hide the bleeding of a valid wound. The wounds of the
/// view leave it out (w3 3.6.3).
#[test]
fn a_wound_outside_the_schema_is_not_shown_as_bleeding() {
    let mut e = bare(43, 4, |_| {});
    let who = e.info().head.unwrap();
    let c = e.attach(who, ControlMode::External).unwrap();
    let now = e.st.now;
    let cut = |id: u64, part: BodyPart| Wound::new(WoundId(id), part, WoundKind::Cut, 3, 50.0, now);
    let valid = cut(1, BodyPart::LeftLeg);
    let mut severity = cut(2, BodyPart::RightLeg);
    severity.severity = 9;
    let mut rate = cut(3, BodyPart::LeftArm);
    rate.bleed_ml_min = f64::NAN;
    assert!(valid.fits_schema() && !severity.fits_schema() && !rate.fits_schema());
    for (wounds, want) in [
        (vec![severity.clone(), rate.clone()], vec![]),
        (vec![valid, severity, rate], vec![(BodyPart::LeftLeg, true)]),
    ] {
        let body = e.st.people.get_mut(who).and_then(|p| p.body.as_mut());
        body.unwrap().wounds = wounds;
        let me = e.observe(c).unwrap().me;
        let shown: Vec<(BodyPart, bool)> = me.wounds.iter().map(|w| (w.part, w.bleeding)).collect();
        assert_eq!(shown, want);
        let told = me.signs.contains(&OwnSign::Bleeding);
        assert_eq!(told, !want.is_empty(), "{:?}", me.signs);
    }
}
