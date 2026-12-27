use super::*;

/// Action menu.
pub fn offer(x: &KFacts) -> Vec<OfferRow> {
    let mut rows = Vec::new();
    let me = x.actor;
    let mut try_row = |cls: KCls, f: KFrame, target: Option<Ent>, score: i32| {
        if judge(&f, x).ok() && data_gap(&f, x).is_none() {
            rows.push(OfferRow {
                cls: format!("{FAMILY}.{}", cls.key()),
                target,
                score,
            });
        }
    };
    for (id, e) in &x.entities {
        if !e.seen {
            continue;
        }
        if e.is_text() {
            try_row(
                KCls::ReadAloud,
                KFrame::new(KCls::ReadAloud, me).patient(id.clone()),
                Some(id.clone()),
                2,
            );
            try_row(
                KCls::CopyText,
                KFrame::new(KCls::CopyText, me).patient(id.clone()),
                Some(id.clone()),
                1,
            );
        }
        if e.kind == KKind::Group || e.count.unwrap_or(0) > 1 {
            try_row(
                KCls::Count,
                KFrame::new(KCls::Count, me).patient(id.clone()),
                Some(id.clone()),
                2,
            );
        }
        if e.kind == KKind::Thing && (e.reach || e.held) {
            try_row(
                KCls::StudyThing,
                KFrame::new(KCls::StudyThing, me).patient(id.clone()),
                Some(id.clone()),
                1,
            );
            if e.held {
                try_row(
                    KCls::Weigh,
                    KFrame::new(KCls::Weigh, me).patient(id.clone()),
                    Some(id.clone()),
                    1,
                );
            }
        }
        if surface_of(e).is_some() && (e.reach || e.held || e.has(KProp::Wall)) {
            try_row(
                KCls::DrawSign,
                KFrame::new(KCls::DrawSign, me).patient(id.clone()),
                Some(id.clone()),
                1,
            );
        }
    }
    if !x.traces.is_empty() {
        try_row(KCls::StudyTrace, KFrame::new(KCls::StudyTrace, me), None, 3);
    }
    if !x.place.indoors {
        try_row(KCls::Orient, KFrame::new(KCls::Orient, me), None, 1);
        try_row(KCls::TimeBySky, KFrame::new(KCls::TimeBySky, me), None, 1);
        try_row(KCls::Forecast, KFrame::new(KCls::Forecast, me), None, 1);
    }
    try_row(KCls::Observe, KFrame::new(KCls::Observe, me), None, 1);
    try_row(KCls::TallyDays, KFrame::new(KCls::TallyDays, me), None, 0);
    if let Some(r) = &x.recipient {
        for s in r.skills.keys() {
            if let Some(n) = s.builtin_name() {
                let mut f = KFrame::new(KCls::Learn, me).topic(n);
                f.recipient = Some(r.id);
                try_row(KCls::Learn, f, Some(Ent::Actor(r.id)), 2);
            }
        }
    }
    for (s, lvl) in &x.skills {
        if *lvl > 0 {
            if let Some(n) = s.builtin_name() {
                try_row(
                    KCls::Practice,
                    KFrame::new(KCls::Practice, me).topic(n),
                    None,
                    1,
                );
            }
        }
    }
    sort_offers(&mut rows);
    rows
}
