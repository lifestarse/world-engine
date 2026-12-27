use super::*;

/// The talk menu.
pub fn offer(x: &TFacts) -> Vec<OfferRow> {
    let me = x.actor.id;
    let mut rows = Vec::new();
    for cls in TCls::ALL {
        let c = class(*cls);
        let target = x.recipient.as_ref().filter(|r| r.present).map(|r| r.id);
        let ok = match c.offer {
            TOffer::Never => false,
            TOffer::PersonNear => target.is_some(),
            TOffer::PendingToMe => x.pending.as_ref().is_some_and(|p| p.to == me),
            TOffer::Employs => x.recipient.as_ref().is_some_and(|r| r.employed),
            TOffer::Authority => x.authority == Some(true) && target.is_some(),
            TOffer::Grieved => x.grieved,
            TOffer::KinOrClose => x
                .recipient
                .as_ref()
                .is_some_and(|r| r.kin || r.close >= WELCOME_CLOSE),
        };
        if !ok {
            continue;
        }
        let f = TFrame::new(
            *cls,
            me,
            if c.needs.contains(&TNeed::Recipient) || c.offer != TOffer::PendingToMe {
                target
            } else {
                None
            },
        );
        if judge(&f, x).ok() {
            let score = match c.offer {
                TOffer::PendingToMe => 5,
                TOffer::Grieved => 3,
                TOffer::KinOrClose => 2,
                _ => 1,
            };
            rows.push(OfferRow {
                cls: format!("{FAMILY}.{}", cls.key()),
                target: f.recipient.map(Ent::Actor),
                score,
            });
        }
    }
    sort_offers(&mut rows);
    rows
}
