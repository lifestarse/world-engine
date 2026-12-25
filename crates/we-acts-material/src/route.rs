//! [NEW] Residue routing (pass 4; a local workaround for request 1).
//!
//! The act pipeline's 'ActEffect' cannot carry made-thing mass and food state, kcal and ml,
//! intoxication, poisoning, symbolic deltas, creature patches, element port calls or deferred
//! processes. A staged act keeps them as a 'family::Residue'. 'ResidueRouter' sends each such effect
//! to the owner the world registers ('ResidueSink'), runs port calls through an 'ElementPort'
//! (for example 'elements::ports::LocalPorts') and keeps deferred 'Process' effects in a queue that
//! releases them in a fixed order (due time, act seq, position) once the world clock reaches them.
//!
//! The router is plain data (serde), so a save keeps the pending queue.

use crate::common::*;
use crate::elements::{ElementPort, PortCall, PortReply};
use crate::family::Residue;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::actions::{EntityId, TargetRef};
use we_contracts::keys::ClassId;
use we_core::id::ActorId;

/// The store that owns an effect.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Owner {
    /// The actor's time budget (already charged by the pipeline for the act itself).
    Time,
    /// A person's body: needs, intoxication, poisoning, wounds, mood, body-care deltas.
    Body,
    /// A creature record (herds, tame progress, beast wounds).
    Creature,
    /// Item and place state: consumed and made things, numeric and symbolic patches, food state.
    Things,
    /// Fire, water and hazard subsystems.
    Port,
    /// What the actor perceives and the traces left behind.
    Knowledge,
    /// Social qualifications and events for observers.
    Society,
    /// Deferred effects (they are queued, then routed when due).
    Deferred,
}

fn owner_of_entity(e: Option<&EntityId>) -> Owner {
    match e {
        Some(TargetRef::Actor(ActorId::Person(_))) => Owner::Body,
        Some(TargetRef::Actor(ActorId::Creature(_))) => Owner::Creature,
        Some(_) => Owner::Things,
        None => Owner::Body,
    }
}

/// The owner of one family effect.
pub fn owner_of(e: &MatEffect) -> Owner {
    match e {
        MatEffect::Time { .. } => Owner::Time,
        MatEffect::Need { who, .. } | MatEffect::Intox { who, .. } | MatEffect::Poison { who, .. } | MatEffect::PoisonCut { who, .. } | MatEffect::Wound { who, .. } | MatEffect::Mood { who, .. } => owner_of_entity(Some(who)),
        MatEffect::Symbolic { who, .. } => owner_of_entity(who.as_ref()),
        MatEffect::Consumed { .. } | MatEffect::Made(_) | MatEffect::FoodSet { .. } => Owner::Things,
        MatEffect::State { entity, .. } | MatEffect::Num { entity, .. } => match entity {
            TargetRef::Actor(ActorId::Creature(_)) => Owner::Creature,
            TargetRef::Actor(ActorId::Person(_)) => Owner::Body,
            _ => Owner::Things,
        },
        MatEffect::Creature { .. } => Owner::Creature,
        MatEffect::Port(_) => Owner::Port,
        MatEffect::Perceived { .. } | MatEffect::Trace { .. } => Owner::Knowledge,
        MatEffect::Qual(_) | MatEffect::Event { .. } => Owner::Society,
        MatEffect::Process { .. } => Owner::Deferred,
    }
}

/// Where the world takes routed effects. Every method has a no-op default, so a world implements
/// only the owners it has.
pub trait ResidueSink {
    /// One effect of act '_seq' of class '_class', at once or when its process came due.
    fn apply(&mut self, _owner: Owner, _seq: u64, _actor: ActorId, _class: &ClassId, _effect: &MatEffect) {}
    /// The reply of a port call (after the port ran); its effects are (who, what, key, delta).
    fn port_reply(&mut self, _seq: u64, _call: &PortCall, _reply: &PortReply) {}
}

/// A sink that just collects (owner, seq, effect) in order; useful for tests and logs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Collect {
    pub effects: Vec<(Owner, u64, MatEffect)>,
    pub replies: Vec<(u64, PortReply)>,
}

impl ResidueSink for Collect {
    fn apply(&mut self, owner: Owner, seq: u64, _actor: ActorId, _class: &ClassId, effect: &MatEffect) {
        self.effects.push((owner, seq, effect.clone()));
    }
    fn port_reply(&mut self, seq: u64, _call: &PortCall, reply: &PortReply) {
        self.replies.push((seq, reply.clone()));
    }
}

/// One queued deferred effect group.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Deferred {
    /// World second at which the group lands.
    pub due_s: f64,
    pub seq: u64,
    /// Position in the act's residue (keeps the order stable).
    pub k: u32,
    pub actor: ActorId,
    /// The class of the act (the kind of the memories it leaves, s07 3.3).
    pub class: ClassId,
    /// The actor must stay at the work; 'cancel' drops it.
    pub attend: bool,
    pub effects: Vec<MatEffect>,
}

/// What one routing pass did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RouteReport {
    pub routed: BTreeMap<Owner, u32>,
    pub queued: u32,
    pub port_replies: Vec<PortReply>,
}

/// [NEW] Routes residues to their owners and holds deferred effects.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ResidueRouter {
    /// Kept sorted by (due_s, seq, k).
    pub queue: Vec<Deferred>,
}

fn order(a: &Deferred, b: &Deferred) -> std::cmp::Ordering {
    a.due_s.total_cmp(&b.due_s).then(a.seq.cmp(&b.seq)).then(a.k.cmp(&b.k))
}

impl ResidueRouter {
    pub fn new() -> ResidueRouter {
        ResidueRouter::default()
    }

    fn push(&mut self, d: Deferred) {
        let i = self.queue.partition_point(|x| order(x, &d) != std::cmp::Ordering::Greater);
        self.queue.insert(i, d);
    }

    #[allow(clippy::too_many_arguments)]
    fn send(&mut self, effects: &[MatEffect], seq: u64, actor: ActorId, class: &ClassId, now_s: f64, k0: &mut u32, ports: &mut Option<&mut dyn ElementPort>, sink: &mut dyn ResidueSink, rep: &mut RouteReport) {
        for e in effects {
            let owner = owner_of(e);
            match e {
                MatEffect::Process { left_s, attend, then } => {
                    let left = if left_s.is_finite() { left_s.max(0.0) } else { 0.0 };
                    self.push(Deferred { due_s: now_s + left, seq, k: *k0, actor, class: class.clone(), attend: *attend, effects: then.clone() });
                    *k0 += 1;
                    rep.queued += 1;
                }
                MatEffect::Port(call) => {
                    if let Some(p) = ports.as_deref_mut() {
                        let reply = if p.serves(&call.port) { p.call(call) } else { PortReply { ok: false, reason: Some("no_port".into()), ..PortReply::default() } };
                        sink.port_reply(seq, call, &reply);
                        rep.port_replies.push(reply);
                    }
                    sink.apply(owner, seq, actor, class, e);
                }
                _ => sink.apply(owner, seq, actor, class, e),
            }
            *rep.routed.entry(owner).or_insert(0) += 1;
        }
    }

    /// Route one residue at world second 'now_s'. Process effects are queued; everything else goes
    /// to 'sink' at once, port calls through 'ports' first (when given).
    pub fn route(&mut self, r: &Residue, now_s: f64, mut ports: Option<&mut dyn ElementPort>, sink: &mut dyn ResidueSink) -> RouteReport {
        let mut rep = RouteReport::default();
        let mut k = 0;
        self.send(&r.effects, r.seq, r.actor, &r.class, now_s, &mut k, &mut ports, sink, &mut rep);
        rep
    }

    /// Release every queued group due at or before 'now_s', in order. A nested process is queued
    /// again relative to its parent's due time.
    pub fn due(&mut self, now_s: f64, mut ports: Option<&mut dyn ElementPort>, sink: &mut dyn ResidueSink) -> RouteReport {
        let mut rep = RouteReport::default();
        while self.queue.first().is_some_and(|d| d.due_s <= now_s) {
            let d = self.queue.remove(0);
            let mut k = d.k.saturating_mul(1000).saturating_add(1);
            self.send(&d.effects, d.seq, d.actor, &d.class, d.due_s, &mut k, &mut ports, sink, &mut rep);
        }
        rep
    }

    /// The actor left the work: drop their attended groups (unattended ones, such as bread in an
    /// oven, still land). Returns how many were dropped.
    pub fn cancel(&mut self, actor: ActorId) -> usize {
        let before = self.queue.len();
        self.queue.retain(|d| !(d.attend && d.actor == actor));
        before - self.queue.len()
    }

    pub fn pending(&self) -> usize {
        self.queue.len()
    }

    /// The earliest due second, if any.
    pub fn next_due(&self) -> Option<f64> {
        self.queue.first().map(|d| d.due_s)
    }
}

/// [NEW] Local workaround for request 8: the act number the pipeline will give the next committed
/// attempt ('ActsStore.n' is incremented just before the roll). Stage with this seq right before
/// 'ActsStore::attempt' so MadeKey.n, wound n and the dice key match 'ActLogEntry.n'.
pub fn next_act_n(store: &we_acts::ActsStore) -> u64 {
    store.n + 1
}

#[cfg(test)]
mod tests {
    use super::*;
    use we_core::id::{CreatureId, ItemId, PersonId};

    fn me() -> ActorId {
        ActorId::Person(PersonId(1))
    }

    fn residue(effects: Vec<MatEffect>, seq: u64) -> Residue {
        Residue { seq, actor: me(), class: ClassId::new("food.eat").unwrap(), effects }
    }

    #[test]
    fn effects_go_to_their_owners() {
        let p = TargetRef::Actor(me());
        let c = TargetRef::Actor(ActorId::Creature(CreatureId(2)));
        let t = TargetRef::Item(ItemId(3));
        assert_eq!(owner_of(&MatEffect::Need { who: p.clone(), need: NeedKind::Kcal, delta: 100.0 }), Owner::Body);
        assert_eq!(owner_of(&MatEffect::Wound { who: c.clone(), kind: "bite".into(), part: "leg".into(), sev: 1, cause: "x".into() }), Owner::Creature);
        assert_eq!(owner_of(&MatEffect::Num { entity: t.clone(), key: "mass_kg".into(), value: 1.0 }), Owner::Things);
        assert_eq!(owner_of(&MatEffect::Symbolic { who: Some(t), role: "patient".into(), what: "x".into(), key: "k".into(), delta: "+1".into() }), Owner::Things);
        assert_eq!(owner_of(&MatEffect::Intox { who: p, ethanol_g: 10.0 }), Owner::Body);
        assert_eq!(owner_of(&MatEffect::Process { left_s: 1.0, attend: false, then: vec![] }), Owner::Deferred);
    }

    #[test]
    fn processes_wait_until_due_and_land_in_order() {
        let p = TargetRef::Actor(me());
        let need = |d: f64| MatEffect::Need { who: p.clone(), need: NeedKind::Kcal, delta: d };
        let mut r = ResidueRouter::new();
        let mut sink = Collect::default();
        let rep = r.route(&residue(vec![need(1.0), MatEffect::Process { left_s: 600.0, attend: false, then: vec![need(2.0), MatEffect::Process { left_s: 60.0, attend: false, then: vec![need(3.0)] }] }], 7), 1000.0, None, &mut sink);
        assert_eq!((rep.queued, sink.effects.len()), (1, 1));
        r.route(&residue(vec![MatEffect::Process { left_s: 100.0, attend: true, then: vec![need(9.0)] }], 8), 1000.0, None, &mut sink);
        assert_eq!(r.next_due(), Some(1100.0));
        r.due(1599.0, None, &mut sink);
        assert_eq!(sink.effects.len(), 2);
        r.due(2000.0, None, &mut sink);
        let ds: Vec<f64> = sink.effects.iter().filter_map(|(_, _, e)| if let MatEffect::Need { delta, .. } = e { Some(*delta) } else { None }).collect();
        assert_eq!(ds, vec![1.0, 9.0, 2.0, 3.0]);
        assert_eq!(r.pending(), 0);
    }

    /// The sink learns the class of the act for every effect: one at once, one of a process that came
    /// due and one of a process inside it (the queue is a save's, so the class is kept with it).
    #[test]
    fn every_effect_reaches_the_sink_with_the_class_of_its_act() {
        #[derive(Default)]
        struct Classes(Vec<(ClassId, f64)>);
        impl ResidueSink for Classes {
            fn apply(&mut self, _owner: Owner, _seq: u64, _actor: ActorId, class: &ClassId, effect: &MatEffect) {
                if let MatEffect::Need { delta, .. } = effect {
                    self.0.push((class.clone(), *delta));
                }
            }
        }
        let need = |d: f64| MatEffect::Need { who: TargetRef::Actor(me()), need: NeedKind::Kcal, delta: d };
        let after = |left_s: f64, then: Vec<MatEffect>| MatEffect::Process { left_s, attend: false, then };
        let mut r = ResidueRouter::new();
        let mut sink = Classes::default();
        r.route(&residue(vec![need(1.0), after(600.0, vec![need(2.0), after(60.0, vec![need(3.0)])])], 7), 0.0, None, &mut sink);
        let mut r: ResidueRouter = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
        r.due(1000.0, None, &mut sink);
        let eat = ClassId::new("food.eat").unwrap();
        assert_eq!(sink.0, [(eat.clone(), 1.0), (eat.clone(), 2.0), (eat, 3.0)]);
    }

    #[test]
    fn cancel_drops_only_attended_work_of_that_actor() {
        let mut r = ResidueRouter::new();
        let mut sink = Collect::default();
        r.route(&residue(vec![MatEffect::Process { left_s: 10.0, attend: true, then: vec![] }, MatEffect::Process { left_s: 10.0, attend: false, then: vec![] }], 1), 0.0, None, &mut sink);
        assert_eq!(r.cancel(ActorId::Person(PersonId(9))), 0);
        assert_eq!(r.cancel(me()), 1);
        assert_eq!(r.pending(), 1);
        let j = serde_json::to_string(&r).unwrap();
        assert_eq!(serde_json::from_str::<ResidueRouter>(&j).unwrap(), r);
    }

    #[test]
    fn port_calls_run_through_the_local_ports() {
        use crate::elements::{ports::LocalPorts, judge, outcome, ElFacts, ElFrame, ElItem};
        use we_core::scale::Degree;
        let mut f = ElFacts::human(me());
        f.materials = ElFacts::place_materials("yard", Some("dry"), false);
        f.held.push(ElItem::of(TargetRef::Item(ItemId(1)), "firewood", None, 1.0));
        f.held.push(ElItem::of(TargetRef::Item(ItemId(2)), "flint_steel", None, 1.0));
        let mut fr = ElFrame::new("kindle");
        fr.roles.insert("material".into(), TargetRef::Item(ItemId(1)));
        let ru = judge(&fr, &f).unwrap();
        let o = outcome(&fr, &ru, Some(Degree::Success), &f).unwrap();
        let mut ports = LocalPorts::default();
        let mut sink = Collect::default();
        let rep = ResidueRouter::new().route(&residue(o.effects, 4), 0.0, Some(&mut ports), &mut sink);
        assert!(!rep.port_replies.is_empty() && rep.port_replies.iter().all(|r| r.ok));
        assert!(ports.fires.get("t1").is_some_and(|x| x.lit), "{ports:?}");
        assert_eq!(sink.replies.len(), rep.port_replies.len());
    }

    #[test]
    fn next_act_n_matches_the_pipeline_counter() {
        let mut s = we_acts::ActsStore::new();
        assert_eq!(next_act_n(&s), 1);
        s.n = 41;
        assert_eq!(next_act_n(&s), 42);
    }
}
