use super::*;

pub(in super::super) fn mark_pair(
    f: &KFrame,
    x: &KFacts,
    v: &mut KVerdict,
) -> Option<(KReason, bool)> {
    // Surface: the given patient (reachable or a wall), else a found writable/notchable thing, else the place.
    let given = f
        .patient
        .as_ref()
        .and_then(|p| x.entities.get(p).map(|e| (p, e)))
        .filter(|(_, e)| (e.reach || e.held || e.has(KProp::Wall)) && surface_of(e).is_some());
    let surface = match given {
        Some((id, e)) => surface_of(e).map(|k| MarkSurface::Thing(id.clone(), k)),
        None => reachable(x)
            .into_iter()
            .find(|(_, e)| e.has(KProp::Writable) || e.has(KProp::Notchable))
            .and_then(|(id, e)| surface_of(e).map(|k| MarkSurface::Thing(id.clone(), k)))
            .or_else(|| {
                [
                    SurfaceKind::Ground,
                    SurfaceKind::Sand,
                    SurfaceKind::Snow,
                    SurfaceKind::Wall,
                ]
                .into_iter()
                .find(|s| x.place.surfaces.contains(s))
                .map(MarkSurface::Place)
            }),
    };
    let Some(surface) = surface else {
        return Some((KReason::NoMaterial, false));
    };
    let k = surface.kind();
    let finger = matches!(
        k,
        SurfaceKind::Ground | SurfaceKind::Sand | SurfaceKind::Snow
    );
    let surf_id = match &surface {
        MarkSurface::Thing(id, _) => Some(id.clone()),
        MarkSurface::Place(_) => None,
    };
    let tool = f
        .instrument
        .as_ref()
        .and_then(|i| x.entities.get(i).map(|e| (i, e)))
        .filter(|(_, e)| tool_fits(k, e) && (e.has(KProp::Writing) || e.has(KProp::Sharp)))
        .or_else(|| {
            reachable(x).into_iter().find(|(id, e)| {
                Some(*id) != surf_id.as_ref()
                    && (e.has(KProp::Writing) || e.has(KProp::Sharp))
                    && tool_fits(k, e)
            })
        });
    match tool {
        Some((id, _)) => {
            v.bind.insert(Role::Instrument, id.clone());
        }
        None if finger => {}
        None => return Some((KReason::NoTool, false)),
    }
    if let Some(id) = &surf_id {
        v.bind.insert(Role::Destination, id.clone());
    }
    v.surface = Some(surface);
    None
}

pub(in super::super) fn traces_here<'a>(f: &KFrame, x: &'a KFacts) -> Vec<&'a TraceFact> {
    let mut t: Vec<&TraceFact> = x
        .traces
        .iter()
        .filter(|t| {
            f.patient.is_none()
                || t.on.as_ref() == f.patient.as_ref()
                || f.patient.as_ref().is_some_and(|p| p.fact_word() == t.id)
        })
        .collect();
    t.sort_by(|a, b| {
        a.age_min
            .total_cmp(&b.age_min)
            .then_with(|| a.id.cmp(&b.id))
    });
    t
}

/// Source and destination languages of a translation.
pub(in super::super) fn langs_of(f: &KFrame, x: &KFacts) -> (String, String) {
    let text_lang = f
        .patient
        .as_ref()
        .and_then(|p| x.entities.get(p))
        .and_then(|e| e.lang.clone());
    let rec_native = x.recipient.as_ref().map(|r| r.native.clone());
    match text_lang {
        Some(l) => (l, rec_native.unwrap_or_else(|| x.mind.native.clone())),
        None => (
            x.mind.native.clone(),
            rec_native.unwrap_or_else(|| x.mind.native.clone()),
        ),
    }
}

// ---------------------------------------------------------------------------------------------
// Check spec and cost (s13 5.3.2, 5.3.3)
// ---------------------------------------------------------------------------------------------

/// Check spec of a judged frame.
pub fn check_spec(f: &KFrame, x: &KFacts, v: &KVerdict) -> Option<CheckSpec> {
    let c = class(f.cls);
    let (skill, d) = match c.check {
        KCheck::None | KCheck::Delegate => return None,
        KCheck::Skill(s, d) => (s, d),
        KCheck::Topic(d) => (f.topic_skill()?, d),
    };
    let mut m = 0;
    let pat = f.patient.as_ref().and_then(|p| x.entities.get(p));
    let dark = x.place.lux_ok == Some(false);
    if dark
        && matches!(
            f.cls,
            KCls::Observe
                | KCls::StudyThing
                | KCls::Count
                | KCls::DrawMap
                | KCls::DrawPicture
                | KCls::Verify
                | KCls::Measure
        )
    {
        m += DARK_MOD;
    }
    if f.cls == KCls::Count {
        let n = pat.and_then(|e| e.count).unwrap_or(1);
        if n > COUNT_VERY_HARD_AT {
            m += COUNT_VERY_HARD_MOD;
        } else if n > COUNT_HARD_AT {
            m += COUNT_HARD_MOD;
        }
        if pat.is_some_and(|e| e.moving) {
            m += MOVING_MOD;
        }
    }
    if matches!(f.cls, KCls::Measure | KCls::Weigh) {
        m += if v.bind.contains_key(&Role::Instrument) {
            TOOL_BONUS
        } else {
            NO_TOOL_MOD
        };
    }
    if f.cls == KCls::StudyTrace {
        if let Some(t) = traces_here(f, x).first() {
            if t.fade_min > 0.0 && t.age_min / t.fade_min > TRACE_OLD {
                m += TRACE_OLD_MOD;
            }
        }
        if x.species.nose {
            m += NOSE_MOD;
        } else if dark {
            m += DARK_MOD;
        }
    }
    if matches!(f.cls, KCls::Orient | KCls::Forecast | KCls::TimeBySky) {
        let cloud = x.sky.as_ref().map_or(0.0, |s| s.cloud.clamp(0.0, 1.0));
        m += we_core::math::round_half_even(CLOUD_MOD * cloud) as i32;
    }
    if f.cls == KCls::Translate {
        let (src, dst) = langs_of(f, x);
        let worst = [src, dst]
            .iter()
            .filter_map(|l| x.mind.level(l))
            .map(lang_mod)
            .min()
            .unwrap_or(-40);
        m += worst;
    }
    if f.cls == KCls::Reckon && x.literacy().flatten().unwrap_or(0) >= 2 {
        m += LITERACY_RECKON_MOD;
    }
    if f.cls == KCls::Learn && x.recipient.as_ref().is_none_or(|r| !r.present) {
        m += RARE_SKILL_MOD;
    }
    Some(CheckSpec {
        skill,
        difficulty: d,
        modifier: m,
        versus: None,
        opponent: None,
    })
}

pub fn cost(f: &KFrame, x: &KFacts) -> KCost {
    let c = class(f.cls);
    let handy = c
        .needs
        .iter()
        .any(|n| matches!(n, KNeed::Hands | KNeed::Fine));
    let mut pace = if x.body.tempo.is_finite() && x.body.tempo > 0.0 {
        x.body.tempo
    } else {
        1.0
    };
    if handy {
        if x.body.cold_hands {
            pace *= COLD_HANDS_PACE;
        }
        if x.body.hurt_hands {
            pace *= HURT_HANDS_PACE;
        }
    }
    let pace = pace.max(MIN_PACE);
    let pat = f.patient.as_ref().and_then(|p| x.entities.get(p));
    let work = match c.unit {
        KUnit::Fixed => c.work_s,
        KUnit::Text => {
            let chars = pat
                .and_then(|e| e.chars)
                .map(f64::from)
                .or_else(|| f.topic.as_ref().map(|t| t.chars().count() as f64))
                .unwrap_or(0.0);
            c.work_s * (chars / TEXT_UNIT_CHARS).max(1.0)
        }
        KUnit::Count => c.work_s * f64::from(pat.and_then(|e| e.count).unwrap_or(1).max(1)),
        KUnit::Session => f
            .amount_s
            .unwrap_or(c.work_s)
            .clamp(SESSION_MIN_S, SESSION_MAX_S),
    };
    let seconds = r2(work / pace);
    KCost {
        seconds,
        met: met_of(&c, f.topic_skill()),
        process: seconds > x.step_s,
    }
}

/// grade(degree, fraction).
pub fn grade(degree: Option<i8>, fraction: f64) -> KGrade {
    let g = match degree {
        None => KGrade::Ok,
        Some(d) if d >= 1 => KGrade::Ok,
        Some(-1) => KGrade::Rough,
        Some(-2) => KGrade::Wrong,
        Some(_) => KGrade::Fumble,
    };
    if fraction < 1.0 && g != KGrade::Fumble {
        if fraction < HALF_DONE {
            return KGrade::Partial;
        }
        return match g {
            KGrade::Ok => KGrade::Rough,
            KGrade::Rough => KGrade::Wrong,
            other => other,
        };
    }
    g
}

impl Scale {
    /// Upper bounds of the buckets (the last is open).
    pub fn bounds(self) -> &'static [f64] {
        const INF: f64 = f64::INFINITY;
        match self {
            Scale::Count => &[1.0, 2.0, 4.0, 6.0, 12.0, 30.0, 70.0, 150.0, 600.0, INF],
            Scale::Length => &[
                0.05, 0.2, 0.5, 1.0, 2.0, 6.0, 20.0, 80.0, 300.0, 1500.0, INF,
            ],
            Scale::LengthFine => &[
                0.01, 0.03, 0.05, 0.1, 0.2, 0.35, 0.5, 0.75, 1.0, 1.5, 2.0, 4.0, 6.0, 12.0, 20.0,
                50.0, 100.0, 300.0, 1500.0, INF,
            ],
            Scale::Mass => &[0.05, 0.5, 2.0, 10.0, 30.0, 80.0, INF],
            Scale::MassFine => &[
                0.01, 0.05, 0.15, 0.5, 1.0, 2.0, 5.0, 10.0, 20.0, 30.0, 50.0, 80.0, INF,
            ],
            Scale::DayParts => &[0.0625, 0.1875, 0.27, 0.42, 0.54, 0.70, 0.80, 0.90, INF],
            Scale::Compass => &[0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0],
            Scale::Trend => &[0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0],
            Scale::Freshness => &[TRACE_FRESH, TRACE_OLD, INF],
            // things_exchange weight bands (s13 6.2): hand-felt and with scales.
            Scale::WeightHand => &[0.05, 0.5, 3.0, 15.0, 40.0, INF],
            Scale::WeightScales => &[0.02, 0.2, 1.0, 5.0, 20.0, INF],
        }
    }

    /// Ring scales wrap around (compass, trend).
    pub fn ring(self) -> bool {
        matches!(self, Scale::Compass | Scale::Trend)
    }
}

/// Bucket index of a value, moved by the error shift (clamped, or wrapped on rings).
pub fn bucket(scale: Scale, value: f64, shift: i32) -> u8 {
    let b = scale.bounds();
    let n = b.len() as i32;
    let i = if scale.ring() {
        (value.round() as i32).rem_euclid(n)
    } else {
        b.iter().position(|ub| value <= *ub).unwrap_or(b.len() - 1) as i32
    };
    let j = if scale.ring() {
        (i + shift).rem_euclid(n)
    } else {
        (i + shift).clamp(0, n - 1)
    };
    j as u8
}

/// Error direction of a wrong result: from the keyed dice (fixes PY bug 8: no systematic +1).
pub fn shift_of(g: KGrade, phys: &dyn Physics, roll: &RollCtx) -> i32 {
    if g != KGrade::Wrong {
        return 0;
    }
    if phys.die(&roll.key("shift"), 2) == 1 {
        -1
    } else {
        1
    }
}

// ---------------------------------------------------------------------------------------------
// Outcome (s13 5.3.6)
// ---------------------------------------------------------------------------------------------

/// Freshness bucket of a trace.
pub fn freshness(age: f64, fade: f64) -> u8 {
    if fade <= 0.0 {
        return 0;
    }
    bucket(Scale::Freshness, age / fade, 0)
}
