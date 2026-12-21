//! The generic process runner (w2 8, 3.14 "Processes") and the acts link (witness signatures).
//!
//! An action longer than the moment becomes a process: repeating the same verb sends KeepDoing, any
//! other verb sends Stop (partial results persist), an active process left idle for more than 1.5
//! moments pauses, passive phases advance without the actor. One runner for every family.

use crate::error::LinkResult;
use crate::ids::{LinkId, PortId};
use crate::registry::{Link, PortCall, PortReply, Primitive};
use crate::scene::{Moves, Percepts, Scene, SceneEvent, SceneEventKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use we_contracts::perception::{Percept, PerceptSource, WhatKey};
use we_contracts::scales::{BearingKey, PerceptLevel, SightLevel};
use we_core::id::ActorId;

/// Idle multiple of the moment after which an active process pauses.
pub const IDLE_PAUSE_STEPS: f64 = 1.5;

/// State of a process.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcState {
    Running,
    Paused,
    Finished,
    Stopped,
    Failed,
}

/// One long action.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Proc {
    pub actor: ActorId,
    /// The family verb that keeps it going.
    pub verb: String,
    pub port: PortId,
    pub call: PortCall,
    /// Advances without the actor (soak, firing, setting, cooking, smoking, drying, fermenting).
    pub passive: bool,
    pub idle_s: f64,
    pub state: ProcState,
    pub moments: u32,
}

/// The runner: processes by id.
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct ProcessRunner {
    pub procs: BTreeMap<u64, Proc>,
    pub next: u64,
    /// Witness signatures queued for the next perceive: (actor, level needed, what).
    pub signatures: Vec<(ActorId, PerceptLevel, WhatKey)>,
}

impl ProcessRunner {
    /// Starts a process: the first port call (Plan) is made now.
    pub fn start(s: &mut Scene, actor: ActorId, verb: &str, port: PortId, mut call: PortCall, passive: bool) -> (u64, PortReply) {
        // one active process per actor: a new one stops the old
        let old: Vec<u64> = s.processes.procs.iter().filter(|(_, p)| p.actor == actor && p.state == ProcState::Running && !p.passive).map(|(k, _)| *k).collect();
        for k in old {
            stop(s, k);
        }
        call.primitive = Primitive::Plan;
        call.step_s = s.step_s;
        let reply = crate::registry::standard().call_port(s, actor, port, &call);
        s.processes.next += 1;
        let id = s.processes.next;
        let state = if !reply.ok {
            ProcState::Failed
        } else if reply.finished {
            ProcState::Finished
        } else {
            ProcState::Running
        };
        s.processes.procs.insert(id, Proc { actor, verb: verb.to_string(), port, call, passive, idle_s: 0.0, state, moments: 1 });
        if reply.ok && !passive {
            sign(s, actor, PerceptLevel::Sight(SightLevel::Figure), verb);
        }
        (id, reply)
    }
    pub fn running_of(&self, a: ActorId) -> Vec<u64> {
        self.procs.iter().filter(|(_, p)| p.actor == a && matches!(p.state, ProcState::Running | ProcState::Paused)).map(|(k, _)| *k).collect()
    }
}

fn stop(s: &mut Scene, id: u64) {
    let Some(p) = s.processes.procs.get(&id).cloned() else { return };
    let mut call = p.call.clone();
    call.primitive = Primitive::Stop;
    let reply = crate::registry::standard().call_port(s, p.actor, p.port, &call);
    if !reply.ok {
        // the spec has no state for a refused stop: the process still stops (its partial results
        // persist, w2 3.14), and the refusal is recorded
        let why = reply.reason.map_or_else(|| "refused".to_string(), |r| format!("{r:?}"));
        s.gap(LinkId::Acts, "process.stop_refused", format!("{}:{why}", p.verb));
    }
    if let Some(x) = s.processes.procs.get_mut(&id) {
        x.state = ProcState::Stopped;
    }
}

/// One moment of every process (KeepDoing / Stop / pause / passive advance).
pub fn step(s: &mut Scene, moves: &Moves) -> Vec<SceneEvent> {
    let mut out = Vec::new();
    let step_s = s.step_s;
    let ids: Vec<u64> = s.processes.procs.iter().filter(|(_, p)| matches!(p.state, ProcState::Running | ProcState::Paused)).map(|(k, _)| *k).collect();
    for id in ids {
        let Some(p) = s.processes.procs.get(&id).cloned() else { continue };
        let mv = moves.get(&p.actor);
        let same = mv.is_some_and(|m| m.verb.as_deref() == Some(p.verb.as_str()));
        let other = mv.is_some_and(|m| !same && (m.verb.is_some() || m.action.is_some() || m.fight.is_some()));
        if other && !p.passive {
            stop(s, id);
            continue;
        }
        if !same && !p.passive {
            let idle = p.idle_s + step_s;
            if let Some(x) = s.processes.procs.get_mut(&id) {
                x.idle_s = idle;
                if idle > IDLE_PAUSE_STEPS * step_s {
                    x.state = ProcState::Paused;
                }
            }
            continue;
        }
        let mut call = p.call.clone();
        call.primitive = Primitive::KeepDoing;
        call.step_s = step_s;
        let reply = crate::registry::standard().call_port(s, p.actor, p.port, &call);
        if reply.ok && !p.passive {
            sign(s, p.actor, PerceptLevel::Sight(SightLevel::Figure), &p.verb);
        }
        if let Some(x) = s.processes.procs.get_mut(&id) {
            x.idle_s = 0.0;
            x.moments += 1;
            x.state = if !reply.ok {
                ProcState::Failed
            } else if reply.finished {
                ProcState::Finished
            } else {
                ProcState::Running
            };
            if x.state == ProcState::Finished {
                out.push(SceneEvent::new(SceneEventKind::ProcessDone { kind: x.verb.clone() }, Some(x.actor), s.moment));
            }
        }
    }
    out
}

/// Queues a witness signature of an act (notice.signature). \[NEW\] The runner signs every active
/// process it starts or keeps going: an observer who sees the actor at least as a figure sees what
/// he is doing (the verb); families may queue finer signatures (sound, smell) themselves.
pub fn sign(s: &mut Scene, actor: ActorId, need: PerceptLevel, what: &str) {
    if let Ok(w) = WhatKey::new(what) {
        s.processes.signatures.push((actor, need, w));
    }
}

/// Witness signatures: an observer that already perceives the actor at the needed level on that
/// channel gets the signature as a percept (no new ranges).
pub fn witness(s: &mut Scene, p: &mut Percepts) {
    // no observer list yet (the sensing pass has not run): the signatures wait
    if p.is_empty() {
        return;
    }
    let sigs = std::mem::take(&mut s.processes.signatures);
    for (actor, need, what) in sigs {
        for (obs, list) in p.iter_mut() {
            if *obs == actor {
                continue;
            }
            let src = PerceptSource::Actor(actor);
            let seen = list.iter().find(|x| x.src == src && x.level.channel() == need.channel() && x.level.rank() >= need.rank()).cloned();
            if let Some(base) = seen {
                list.push(Percept { src, level: need, bearing: base.bearing, what: vec![what.clone()], traits: vec![], flags: vec![], strength: base.strength });
            }
        }
    }
}

/// The acts link: witness signatures in perceive, the process runner in resolve.
pub struct ActsLink;

impl Link for ActsLink {
    fn id(&self) -> LinkId {
        LinkId::Acts
    }
    fn scene_start(&self, s: &mut Scene, _w: &mut crate::registry::LinkWorld<'_>) -> LinkResult<()> {
        s.processes = ProcessRunner::default();
        Ok(())
    }
    fn perceive(&self, s: &mut Scene, p: &mut Percepts) -> LinkResult<()> {
        witness(s, p);
        Ok(())
    }
    fn resolve(&self, s: &mut Scene, moves: &Moves) -> LinkResult<Vec<SceneEvent>> {
        Ok(step(s, moves))
    }
    fn scene_end(&self, s: &mut Scene, _w: &mut crate::registry::LinkWorld<'_>, _l: Option<&we_contracts::scene::SceneLog>) -> LinkResult<()> {
        let ids: Vec<u64> = s.processes.procs.iter().filter(|(_, p)| p.state == ProcState::Running && !p.passive).map(|(k, _)| *k).collect();
        for id in ids {
            stop(s, id);
        }
        Ok(())
    }
}

#[allow(dead_code)]
fn _bearing(_: BearingKey) {}
