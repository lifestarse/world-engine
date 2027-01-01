//! Ledger operations: knowers, learning, rehearsal, suspension, forgetting, beliefs, views, claim checks, engine truth and snapshots.

use super::*;
use we_contracts::world::MindCard;

impl Ledger {
    pub(crate) fn stream(&self, d: Domain) -> Stream {
        Stream::root(self.seed).domain(d)
    }

    /// Engine-side read of a knower's memory.
    pub fn memory(&self, a: ActorId) -> Option<&KnowerMemory> {
        self.minds.get(&a)
    }

    /// Knowers in id order.
    pub fn knowers(&self) -> Vec<ActorId> {
        self.minds.keys().copied().collect()
    }

    pub(crate) fn mind(&self, a: ActorId) -> Option<Mind<'_>> {
        let mem = self.minds.get(&a)?;
        Some(Mind {
            actor: a,
            mem,
            tl: Timeline::of(&mem.gaps),
            passed: mem.mark.filter(|_| !mem.immortal),
            cfg: &self.cfg,
            forget: self.stream(D_FORGET),
            distort: self.stream(D_DISTORT),
            shape: self.stream(D_SHAPE),
        })
    }

    /// Set the optional opaque self card shown in the knower's views.
    pub fn set_card(&mut self, a: ActorId, card: Option<SelfCard>) {
        self.minds.entry(a).or_default().card = card;
    }

    /// \[NEW\] How long the mind of this kind keeps things.
    pub fn set_keeps(&mut self, a: ActorId, card: &MindCard) {
        let k = card.keeps();
        self.minds.entry(a).or_default().keeps = (k != 1.0).then_some(k);
    }

    /// \[NEW\] Mark an archival knower (never forgets).
    pub fn set_immortal(&mut self, a: ActorId, on: bool) {
        self.minds.entry(a).or_default().immortal = on;
    }

    pub fn advance(&mut self, t: Instant) {
        self.now = Some(self.now.map_or(t, |n| n.max(t)));
    }

    /// s08 3.1.4 `check_alive`: the start instant itself is alive, the end instant is alive.
    pub fn check_alive(&self, a: ActorId, t: Instant) -> KResult<()> {
        let Some(mem) = self.minds.get(&a) else {
            return Ok(());
        };
        for g in mem.gaps.iter().rev() {
            if t <= g.start {
                continue;
            }
            return match g.end {
                None => Err(KnowledgeError::Dead),
                Some(e) if t < e => Err(KnowledgeError::Dead),
                Some(_) => Ok(()),
            };
        }
        Ok(())
    }

    /// Subjective standard years of the actor at t.
    pub fn subjective_years(&self, a: ActorId, t: Instant) -> f64 {
        match self.minds.get(&a) {
            Some(m) => Timeline::of(&m.gaps).sub_years(t),
            None => years(t),
        }
    }

    /// s08 3.1.1.
    pub fn learn(&mut self, a: ActorId, l: Learn) -> KResult<RecordId> {
        match l.source {
            MemorySource::Heard | MemorySource::Lie if l.from.is_none() => {
                return Err(KnowledgeError::Source("heard or lie needs a teller"))
            }
            MemorySource::Inferred if l.because.is_empty() => {
                return Err(KnowledgeError::Source("inferred needs bases"))
            }
            _ => {}
        }
        if !(l.conf.is_finite() && (0.0..=1.0).contains(&l.conf)) {
            return Err(KnowledgeError::Range("conf"));
        }
        if !(l.imp.is_finite() && (0.0..=1.0).contains(&l.imp)) {
            return Err(KnowledgeError::Range("imp"));
        }
        self.check_alive(a, l.t)?;
        l.value.validate()?;
        if let Some(al) = &l.alts {
            for v in al {
                v.validate()?;
            }
        }
        if let Some(g) = &l.gist {
            g.validate()?;
        }
        let mut because = l.because.clone();
        because.sort();
        because.dedup();
        for b in &because {
            if self.belief(a, b, l.t).is_none() {
                return Err(KnowledgeError::Unknown(b.to_string()));
            }
        }
        let value = l.value.clone().normalized();
        let alts = l
            .alts
            .clone()
            .map(|v| v.into_iter().map(Value::normalized).collect::<Vec<_>>());
        let gist = l.gist.clone().map(Value::normalized);
        let id = record_id(a, &l, &value, &because, &alts, &gist);
        if let Some(bucket) = self.minds.get(&a).and_then(|m| m.records.get(&l.fact)) {
            if bucket.iter().any(|r| r.id == id) {
                return Ok(id);
            }
        }
        let mergeable = self.cfg.merge_seen_repeats
            && matches!(
                l.source,
                MemorySource::Seen | MemorySource::Heard | MemorySource::Lie
            )
            && l.supersedes.is_none()
            && because.is_empty();
        if mergeable {
            if let Some(rid) = self.merge_repeats(a, &l, &value, &alts, &gist) {
                return Ok(rid);
            }
        }
        let rec = Record {
            id: id.clone(),
            fact: l.fact.clone(),
            value,
            t: l.t,
            source: l.source,
            from: l.from,
            because,
            conf: l.conf,
            imp: l.imp,
            alts,
            gist,
            rehearsals: Vec::new(),
            repeats: Vec::new(),
            supersedes: l.supersedes,
            as_of: l.as_of,
            cold: false,
            holds: Holds::default(),
        };
        let mem = self.minds.entry(a).or_default();
        let bucket = mem.records.entry(l.fact).or_default();
        let pos = bucket.partition_point(|r| (r.t, &r.id) < (rec.t, &rec.id));
        bucket.insert(pos, rec);
        mem.last_write = Some(mem.last_write.map_or(l.t, |w| w.max(l.t)));
        self.advance(l.t);
        Ok(id)
    }

    /// s08 3.1.1 merge of repeated learns into rehearsals, done as an order-independent
    /// canonicalisation (spec invariant 13): every record of the fact with the same source, value,
    /// conf, imp, alts and gist, from the same tellers (and no bases or supersedes) is a member of one class.
    /// \[NEW\] So is what is heard: the same said again by the same people is heard again, not a new memory.
    /// The class's learn instants are re-folded greedily in time order: the earliest instant is
    /// the base record, each later instant becomes a repeat (and rehearsal) of the current record
    /// while that record is still alive at it, otherwise it starts a new record. Explicit
    /// rehearsals of class members are kept and given to every rebuilt record they postdate.
    /// Returns None when the class is empty (plain insert), else the id of the record holding `l.t`.
    pub(super) fn merge_repeats(
        &mut self,
        a: ActorId,
        l: &Learn,
        value: &Value,
        alts: &Option<Vec<Value>>,
        gist: &Option<Value>,
    ) -> Option<RecordId> {
        let member = |r: &Record| {
            r.source == l.source
                && r.value.same(value)
                && r.conf == l.conf
                && r.imp == l.imp
                && &r.alts == alts
                && &r.gist == gist
                && r.supersedes.is_none()
                && r.because.is_empty()
                && r.from == l.from
                && r.as_of == l.as_of
        };
        let bucket = self.minds.get_mut(&a)?.records.get_mut(&l.fact)?;
        if !bucket.iter().any(&member) {
            return None;
        }
        if let Some(r) = bucket
            .iter()
            .find(|r| member(r) && (r.t == l.t || r.repeats.contains(&l.t)))
        {
            return Some(r.id.clone());
        }
        // In the order of time, as a life goes, the folded class stays as it is: the last record takes it or a new
        // one begins.
        let last = bucket.iter().rposition(&member)?;
        if bucket
            .iter()
            .filter(|r| member(r))
            .all(|r| r.t.max(r.rehearsals.last().copied().unwrap_or(r.t)) < l.t)
        {
            let m = self.mind(a)?;
            let rec = &m.mem.records.get(&l.fact)?[last];
            if !m.alive_at(rec, l.t) {
                return None;
            }
            let mem = self.minds.get_mut(&a)?;
            let rec = &mut mem.records.get_mut(&l.fact)?[last];
            rec.rehearsals.push(l.t);
            rec.repeats.push(l.t);
            rec.cold = false;
            let rid = rec.id.clone();
            mem.last_write = Some(mem.last_write.map_or(l.t, |w| w.max(l.t)));
            self.advance(l.t);
            return Some(rid);
        }
        let mut class: Vec<Record> = Vec::new();
        let mut keep: Vec<Record> = Vec::new();
        for r in bucket.drain(..) {
            if member(&r) {
                class.push(r)
            } else {
                keep.push(r)
            }
        }
        *bucket = keep;
        let mut times: Vec<Instant> = vec![l.t];
        let mut explicit: Vec<Instant> = Vec::new();
        for r in &class {
            times.push(r.t);
            times.extend(r.repeats.iter().copied());
            explicit.extend(
                r.rehearsals
                    .iter()
                    .copied()
                    .filter(|x| !r.repeats.contains(x)),
            );
        }
        times.sort();
        times.dedup();
        explicit.sort();
        explicit.dedup();
        let base_of = |t: Instant| {
            let mut ll = l.clone();
            ll.t = t;
            let id = record_id(a, &ll, value, &[], alts, gist);
            Record {
                id,
                fact: l.fact.clone(),
                value: value.clone(),
                t,
                source: l.source,
                from: l.from.clone(),
                because: Vec::new(),
                conf: l.conf,
                imp: l.imp,
                alts: alts.clone(),
                gist: gist.clone(),
                rehearsals: explicit.iter().copied().filter(|x| *x > t).collect(),
                repeats: Vec::new(),
                supersedes: None,
                as_of: l.as_of,
                cold: false,
                holds: Holds::default(),
            }
        };
        let mut built: Vec<Record> = Vec::new();
        let mut cur = base_of(times[0]);
        for &ti in &times[1..] {
            let alive = self.mind(a).is_some_and(|m| m.alive_at(&cur, ti));
            if alive {
                cur.repeats.push(ti);
                if !cur.rehearsals.contains(&ti) {
                    let p = cur.rehearsals.partition_point(|x| *x < ti);
                    cur.rehearsals.insert(p, ti);
                }
            } else {
                built.push(std::mem::replace(&mut cur, base_of(ti)));
            }
        }
        built.push(cur);
        let rid = built
            .iter()
            .find(|r| r.t == l.t || r.repeats.contains(&l.t))
            .map(|r| r.id.clone());
        let mem = self.minds.get_mut(&a)?;
        let bucket = mem.records.get_mut(&l.fact)?;
        for rec in built {
            let pos = bucket.partition_point(|r| (r.t, &r.id) < (rec.t, &rec.id));
            bucket.insert(pos, rec);
        }
        mem.last_write = Some(mem.last_write.map_or(l.t, |w| w.max(l.t)));
        self.advance(l.t);
        rid
    }

    /// `believe`: Inferred when bases are given, else Guess.
    #[allow(clippy::too_many_arguments)]
    pub fn believe(
        &mut self,
        a: ActorId,
        fact: FactId,
        value: Value,
        t: Instant,
        because: Vec<FactId>,
        conf: f64,
        imp: f64,
    ) -> KResult<RecordId> {
        let src = if because.is_empty() {
            MemorySource::Guess
        } else {
            MemorySource::Inferred
        };
        self.learn(
            a,
            Learn::new(fact, value, t)
                .with_source(src)
                .with_because(because)
                .with_conf(conf)
                .with_imp(imp),
        )
    }

    /// s08 3.1.2. A rehearsal after the forgetting moment has no effect.
    pub fn rehearse(&mut self, a: ActorId, fact: &FactId, t: Instant) -> KResult<bool> {
        self.check_alive(a, t)?;
        // What a pass has found gone, and was gone by now, is not brought back by speaking of it.
        let lost: Vec<RecordId> = self.mind(a).map_or_else(Vec::new, |m| {
            let bucket = m.mem.records.get(fact).into_iter().flatten();
            bucket
                .filter(|r| r.cold && !m.alive_at(r, t))
                .map(|r| r.id.clone())
                .collect()
        });
        let mut touched: Vec<RecordId> = Vec::new();
        if let Some(mem) = self.minds.get_mut(&a) {
            for rec in mem.records.get_mut(fact).into_iter().flatten() {
                if rec.t < t && !lost.contains(&rec.id) && rec.rehearsals.binary_search(&t).is_err()
                {
                    let pos = rec.rehearsals.partition_point(|m| *m < t);
                    rec.rehearsals.insert(pos, t);
                    rec.cold = false; // per-record thaw (bug B17)
                    touched.push(rec.id.clone());
                }
            }
        }
        if touched.is_empty() {
            return Ok(false);
        }
        self.advance(t);
        let Some(m) = self.mind(a) else {
            return Ok(false);
        };
        let bucket = m.mem.records.get(fact).map(Vec::as_slice).unwrap_or(&[]);
        Ok(bucket
            .iter()
            .filter(|r| touched.contains(&r.id))
            .any(|r| m.alive_at(r, t)))
    }

    /// \[NEW\] A rehearsal of the memory the actor goes by: only the record his belief stands on. What it
    /// has replaced is left to fade, where `rehearse` would refresh a former value along with the present
    /// one. False when he holds no belief about the fact, or this instant is already in the record.
    pub fn rehearse_held(&mut self, a: ActorId, fact: &FactId, t: Instant) -> KResult<bool> {
        self.check_alive(a, t)?;
        let Some(held) = self.belief(a, fact, t).map(|b| b.record.id) else {
            return Ok(false);
        };
        let Some(rec) = self
            .minds
            .get_mut(&a)
            .and_then(|m| m.records.get_mut(fact))
            .and_then(|b| b.iter_mut().find(|r| r.id == held))
        else {
            return Ok(false);
        };
        if rec.t >= t || rec.rehearsals.contains(&t) {
            return Ok(false);
        }
        let pos = rec.rehearsals.partition_point(|m| *m < t);
        rec.rehearsals.insert(pos, t);
        rec.cold = false;
        self.advance(t);
        Ok(true)
    }

    /// s08 3.1.4 `suspend`.
    pub fn suspend(&mut self, a: ActorId, t: Instant) -> KResult<()> {
        let mem = self.minds.entry(a).or_default();
        if let Some(last) = mem.gaps.last() {
            match last.end {
                None => return Err(KnowledgeError::Gap("already suspended")),
                Some(e) if t < e => return Err(KnowledgeError::Gap("before the last resume")),
                _ => {}
            }
        }
        if mem.records.values().flatten().any(|r| r.t > t) {
            return Err(KnowledgeError::Gap("records after the suspension start"));
        }
        mem.gaps.push(Suspension {
            start: t,
            end: None,
        });
        for r in mem.records.values_mut().flatten() {
            r.cold = false;
        }
        mem.mark = None;
        self.advance(t);
        Ok(())
    }

    /// s08 3.1.4 `resume`.
    pub fn resume(&mut self, a: ActorId, t: Instant) -> KResult<()> {
        let mem = self
            .minds
            .get_mut(&a)
            .ok_or(KnowledgeError::Gap("no open suspension"))?;
        let last = mem
            .gaps
            .last_mut()
            .ok_or(KnowledgeError::Gap("no open suspension"))?;
        if last.end.is_some() {
            return Err(KnowledgeError::Gap("no open suspension"));
        }
        if t < last.start {
            return Err(KnowledgeError::Gap("resume before start"));
        }
        last.end = Some(t);
        for r in mem.records.values_mut().flatten() {
            r.cold = false;
        }
        mem.mark = None;
        self.advance(t);
        Ok(())
    }

    /// Engine truth timeline (engine-only): replace the point at the same t, keep sorted.
    pub fn set_truth(&mut self, fact: FactId, value: Value, t: Instant) -> KResult<()> {
        value.validate()?;
        let line = self.truth.entry(fact).or_default();
        match line.binary_search_by(|(x, _)| x.cmp(&t)) {
            Ok(i) => line[i].1 = value.normalized(),
            Err(i) => line.insert(i, (t, value.normalized())),
        }
        Ok(())
    }

    /// Engine-side belief (s08 3.2.4).
    pub fn belief(&self, a: ActorId, fact: &FactId, t: Instant) -> Option<Belief> {
        self.mind(a)?.belief(fact, t)
    }

    /// \[NEW\] What he knows of a thing that is so only for a while and is told of as of `seen`: the record the later
    /// sight replaces, if he has one. None = he knows it as late or later himself.
    pub(crate) fn replaces(
        &self,
        a: ActorId,
        fact: &FactId,
        seen: Instant,
        now: Instant,
    ) -> Option<Option<RecordId>> {
        match self.belief(a, fact, now) {
            Some(b) if b.as_of() >= seen => None,
            held => Some(held.map(|b| b.record.id)),
        }
    }

    /// Every belief of an actor at t, by fact.
    pub fn beliefs(&self, a: ActorId, t: Instant) -> BTreeMap<FactId, Belief> {
        let Some(m) = self.mind(a) else {
            return BTreeMap::new();
        };
        m.mem
            .records
            .keys()
            .filter_map(|f| m.belief(f, t).map(|b| (f.clone(), b)))
            .collect()
    }

    /// s08 3.3.1 `all_items`, engine-side and unbounded (bug B4): sorted by (-(0.6 imp + 0.4 R), fact).
    pub fn ranked(&self, a: ActorId, t: Instant) -> Vec<Ranked> {
        let Some(m) = self.mind(a) else {
            return Vec::new();
        };
        let beliefs: BTreeMap<FactId, Belief> = m
            .mem
            .records
            .keys()
            .filter_map(|f| m.belief(f, t).map(|b| (f.clone(), b)))
            .collect();
        let mut out: Vec<(f64, Ranked)> = beliefs
            .iter()
            .map(|(f, b)| {
                let score = -(0.6 * b.record.imp + 0.4 * b.r);
                let because: Vec<FactId> = b
                    .record
                    .because
                    .iter()
                    .filter(|x| beliefs.contains_key(*x))
                    .cloned()
                    .collect();
                (score, m.ranked_item(f, b.clone(), because, t))
            })
            .collect();
        out.sort_by(|x, y| {
            x.0.total_cmp(&y.0)
                .then_with(|| x.1.item.fact.cmp(&y.1.item.fact))
        });
        out.into_iter().map(|(_, r)| r).collect()
    }

    /// The first `n` items of `ranked` whose fact `keep` takes and whose value is not blurred, without the work for the
    /// others.
    pub(crate) fn ranked_first(
        &self,
        a: ActorId,
        t: Instant,
        n: usize,
        keep: impl Fn(&FactId) -> bool,
    ) -> Vec<Ranked> {
        let Some(m) = self.mind(a) else {
            return Vec::new();
        };
        let mut held: Vec<(f64, &FactId, Belief)> = m
            .mem
            .records
            .keys()
            .filter(|f| keep(f))
            .filter_map(|f| {
                m.belief(f, t)
                    .map(|b| (-(0.6 * b.record.imp + 0.4 * b.r), f, b))
            })
            .filter(|(_, _, b)| !b.value.is_blurred())
            .collect();
        held.sort_by(|x, y| x.0.total_cmp(&y.0).then_with(|| x.1.cmp(y.1)));
        held.truncate(n);
        held.into_iter()
            .map(|(_, f, b)| {
                let because = b
                    .record
                    .because
                    .iter()
                    .filter(|x| m.belief(x, t).is_some())
                    .cloned()
                    .collect();
                m.ranked_item(f, b, because, t)
            })
            .collect()
    }

    /// The bounded view an agent may read (s08 3.3.2). `limit` is clamped to the view cap.
    pub fn view(&self, a: ActorId, t: Instant, limit: usize) -> View {
        let items: Vec<ViewItem> = self.ranked(a, t).into_iter().map(|r| r.item).collect();
        let card = self.minds.get(&a).and_then(|m| m.card.clone());
        slice_view(card, &items, limit, &self.cfg)
    }

    /// The sealed port of one moment (s08 3.3.4).
    pub fn port(&self, a: ActorId, t: Instant) -> AgentPort {
        let items: Vec<ViewItem> = self.ranked(a, t).into_iter().map(|r| r.item).collect();
        let card = self.minds.get(&a).and_then(|m| m.card.clone());
        AgentPort::new(card, items, self.cfg.clone())
    }

    /// Whether any record of the fact learned at or before t exists (alive or not).
    pub fn ever_learned(&self, a: ActorId, fact: &FactId, t: Instant) -> bool {
        self.minds
            .get(&a)
            .and_then(|m| m.records.get(fact))
            .is_some_and(|b| b.iter().any(|r| r.t <= t))
    }

    /// s08 3.3.3 (engine side: distinguishes Forgotten).
    pub fn can_assert(&self, a: ActorId, fact: &str, value: Option<&Value>, t: Instant) -> Verdict {
        let Ok(fid) = FactId::new(fact) else {
            return Verdict::BadClaim;
        };
        if value.is_some_and(|v| !v.is_finite()) {
            return Verdict::BadClaim;
        }
        match self.belief(a, &fid, t) {
            None => {
                if self.ever_learned(a, &fid, t) {
                    Verdict::Forgotten
                } else {
                    Verdict::Unknown
                }
            }
            Some(b) => match value {
                Some(v) if !v.same(&b.value) => Verdict::ValueDiffers { held: b.value },
                _ => Verdict::Ok,
            },
        }
    }

    /// Failing verdicts of a list of claims, with their index.
    pub fn check(&self, a: ActorId, claims: &[Claim], t: Instant) -> Vec<(usize, Verdict)> {
        claims
            .iter()
            .enumerate()
            .filter_map(
                |(i, c)| match self.can_assert(a, &c.fact, c.value.as_ref(), t) {
                    Verdict::Ok => None,
                    v => Some((i, v)),
                },
            )
            .collect()
    }

    /// s08 3.2.5: move dead records to the cold layer; report facts whose hot layer emptied now.
    /// \[NEW\] The living ones lose the rehearsals that no longer tell on them (`Mind::thinned`), or a life of talk
    /// would be read over whole at every word.
    /// Every query answer at `t` or later is the same with or without it.
    pub fn forget_tick(&mut self, t: Instant, only: Option<ActorId>) -> Vec<(ActorId, FactId)> {
        let mut plan: Vec<(ActorId, FactId, Vec<RecordId>)> = Vec::new();
        let mut thin: Vec<(ActorId, FactId, RecordId, Vec<Instant>)> = Vec::new();
        for (a, mem) in &self.minds {
            if only.is_some_and(|o| o != *a) || mem.mark.is_some_and(|m| t < m) {
                continue;
            }
            let Some(m) = self.mind(*a) else { continue };
            for (f, bucket) in &mem.records {
                let mut dead: Vec<RecordId> = Vec::new();
                for r in bucket.iter().filter(|r| !r.cold && r.t <= t) {
                    if !m.alive_at(r, t) {
                        dead.push(r.id.clone());
                    } else if let Some(kept) = m.thinned(r, t) {
                        thin.push((*a, f.clone(), r.id.clone(), kept));
                    }
                }
                plan.push((*a, f.clone(), dead));
            }
        }
        for (a, f, id, kept) in thin {
            let bucket = self.minds.get_mut(&a).and_then(|m| m.records.get_mut(&f));
            if let Some(r) = bucket.and_then(|b| b.iter_mut().find(|r| r.id == id)) {
                r.repeats.retain(|x| kept.binary_search(x).is_ok());
                r.rehearsals = kept;
            }
        }
        let mut gone = Vec::new();
        let mut marked: BTreeSet<ActorId> = BTreeSet::new();
        for (a, f, dead) in plan {
            let Some(mem) = self.minds.get_mut(&a) else {
                continue;
            };
            marked.insert(a);
            if let Some(bucket) = mem.records.get_mut(&f) {
                for r in bucket.iter_mut() {
                    if dead.contains(&r.id) {
                        r.cold = true;
                    }
                }
                if !dead.is_empty() && bucket.iter().all(|r| r.cold) {
                    gone.push((a, f));
                }
            }
        }
        for a in marked {
            if let Some(mem) = self.minds.get_mut(&a) {
                mem.mark = Some(t);
            }
        }
        gone
    }

    /// Engine-only snapshot (s08 5.4).
    pub fn to_snapshot(&self) -> LedgerSnapshot {
        LedgerSnapshot::from(self.clone())
    }

    pub fn from_snapshot(s: LedgerSnapshot) -> KResult<Ledger> {
        Ledger::try_from(s)
    }
}

pub(super) fn record_id(
    a: ActorId,
    l: &Learn,
    value: &Value,
    because: &[FactId],
    alts: &Option<Vec<Value>>,
    gist: &Option<Value>,
) -> RecordId {
    let j = |x: &dyn erased::Ser| x.json();
    let mut parts: Vec<serde_json::Value> = vec![
        j(&a),
        j(&l.fact),
        value.to_json(),
        j(&l.t),
        j(&l.source),
        j(&l.from),
        j(&because.to_vec()),
        j(&l.conf),
        j(&l.imp),
        alts.as_ref()
            .map(|v| serde_json::Value::Array(v.iter().map(Value::to_json).collect()))
            .unwrap_or(serde_json::Value::Null),
        gist.as_ref()
            .map(Value::to_json)
            .unwrap_or(serde_json::Value::Null),
        j(&l.supersedes),
    ];
    parts.extend(l.as_of.as_ref().map(|t| j(t)));
    let bytes = we_core::canon::to_canon_bytes(&parts).unwrap_or_default();
    RecordId(we_core::canon::hash128(&bytes).hex()[..20].to_string())
}

impl From<Ledger> for LedgerSnapshot {
    fn from(l: Ledger) -> LedgerSnapshot {
        LedgerSnapshot {
            version: SNAPSHOT_VERSION,
            seed: l.seed,
            config: l.cfg,
            now: l.now,
            truth: l
                .truth
                .into_iter()
                .map(|(f, v)| {
                    (
                        f,
                        v.into_iter()
                            .map(|(t, value)| TruthPoint { t, value })
                            .collect(),
                    )
                })
                .collect(),
            minds: l
                .minds
                .into_iter()
                .map(|(actor, memory)| MindEntry { actor, memory })
                .collect(),
            evidence: l.evidence.into_values().collect(),
            experiments: l.experiments,
            observables: l.observables,
        }
    }
}

impl TryFrom<LedgerSnapshot> for Ledger {
    type Error = KnowledgeError;
    fn try_from(s: LedgerSnapshot) -> KResult<Ledger> {
        if s.version != SNAPSHOT_VERSION {
            return Err(KnowledgeError::Version(s.version));
        }
        let mut l = Ledger::with_config(s.seed, s.config);
        l.now = s.now;
        for (f, pts) in s.truth {
            let mut line: Vec<(Instant, Value)> = pts.into_iter().map(|p| (p.t, p.value)).collect();
            line.sort_by_key(|a| a.0);
            line.dedup_by(|a, b| a.0 == b.0);
            l.truth.insert(f, line);
        }
        for m in s.minds {
            let mut mem = m.memory;
            for b in mem.records.values_mut() {
                b.sort_by(|x, y| (x.t, &x.id).cmp(&(y.t, &y.id)));
            }
            if l.minds.insert(m.actor, mem).is_some() {
                return Err(KnowledgeError::Row(format!(
                    "duplicate knower {:?}",
                    m.actor
                )));
            }
        }
        for ev in s.evidence {
            if l.evidence.insert(ev.id, ev).is_some() {
                return Err(KnowledgeError::Event("duplicate evidence id"));
            }
        }
        l.experiments = s.experiments;
        l.observables = s.observables;
        Ok(l)
    }
}
