//! The action menu: acts on visible things and known doors that the judge allows.

use super::*;

/// Action menu: take visible loose things, open/close containers and doors, give to present persons.
pub fn offer(x: &XFacts) -> Vec<OfferRow> {
    let me = x.actor;
    let mut rows = Vec::new();
    let mut push = |f: XFrame, target: Ent, score: i32| {
        if judge(&f, x).ok() {
            rows.push(OfferRow { cls: format!("{FAMILY}.{}", f.cls.key()), target: Some(target), score });
        }
    };
    for (i, it) in &x.items {
        if !x.visible.contains(i) {
            continue;
        }
        if !x.carried(*i) {
            push(XFrame::new(XCls::Take, me).p(XEnt::Item(*i)), Ent::Item(*i), 2);
        }
        if it.is_container() {
            let cls = if x.is_open(*i) { XCls::Close } else { XCls::Open };
            push(XFrame::new(cls, me).p(XEnt::Item(*i)), Ent::Item(*i), 1);
        }
        if x.carried(*i) {
            for p in &x.present {
                if *p != me {
                    push(XFrame::new(XCls::Give, me).p(XEnt::Item(*i)).to(*p), Ent::Actor(*p), 1);
                }
            }
        }
    }
    for (d, dd) in &x.doors {
        let cls = match dd.state {
            DoorState::Open => XCls::Close,
            DoorState::Closed => XCls::Open,
            DoorState::Locked => XCls::Unlock,
        };
        push(XFrame::new(cls, me).p(XEnt::Door(*d)), Ent::Door(*d), 1);
    }
    sort_offers(&mut rows);
    rows
}
