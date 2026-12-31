//! \[NEW\] How a plant grows, read off its card (`we_contracts::plants::PlantCard`): how thin its leaves are and how long they
//! live, where its sugar goes, what its parts are made of, when the cold strips it. The trees of a ground and its grass and
//! herbs are each the mean of the plants of the place by what grows of them there (`Wild`); a field has the kind of its one
//! crop (`PlantKind::field`). The numbers of the laws are data (data/land_ground.json, `cards`).

use super::data::data;
use super::ground::Matter;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::OnceLock;
use we_contracts::animals::ALL_LANDS;
use we_contracts::plants::{given, stands, PlantCard, PlantStand};
use we_core::math;

/// Days of a year by which the ages of the cards are given.
const YEAR_D: f64 = 365.25;

/// How the card of a plant tells its growth \[A\].
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CardRow {
    /// Area of a g of carbon in the leaf of a low plant, m2; what lives long and stands in sight of all mouths has tough
    /// leaves (Feeny 1976): the area falls e times when toughness rises by 1 over `tough`, and with this power of the height.
    pub sla: f64,
    pub tough: f64,
    pub high: f64,
    /// Wood of a plant whose bitterness is all in tough leaves; that of a herb is poison and costs no area.
    pub tough_wood: f64,
    /// Such a thin leaf lives so many days, a thicker one longer by this power of its thickness (Wright et al. 2004). One that
    /// lives under a year falls in the cold, one of over three years stays.
    pub leaf_days: f64,
    pub thick_pow: f64,
    pub root_days: f64,
    /// The mean age at which wood dies, of the life of a tree: most die young, in the shade of others.
    pub wood_life: f64,
    /// Leaf area at which no more leaves are made.
    pub full: f64,
    /// Carbon over nitrogen and phosphorus: of a soft leaf, and how much more a tough one has; of roots and of wood.
    pub leaf_cn: f64,
    pub leaf_cp: f64,
    pub tough_cn: f64,
    pub root_cn: f64,
    pub root_cp: f64,
    pub wood_cn: f64,
    pub wood_cp: f64,
    /// Part of the nitrogen that one who binds it has more.
    pub binds_more: f64,
    /// Straw at the harvest, and that of one who binds nitrogen.
    pub straw_cn: f64,
    pub straw_cp: f64,
    pub binds_straw_cn: f64,
    /// Of what goes into leaves that fall every year this part is kept for the next spring.
    pub keeps_leaf: f64,
    /// Share of the minerals drawn back out of a falling leaf.
    pub back: f64,
    /// Leaves fall so far above the cold in which growth ends, growth is full so far above it, C.
    pub fall_over: f64,
    pub warm_over: f64,
    /// Share of the sugar without nitrogen that goes to free binders at the roots, and to the guests of one who has them. In
    /// a mean of many the binders take the places where nitrogen is short: their share counts by its root.
    pub free_fix: f64,
    pub binds_fix: f64,
    /// Share of trees that a day without water kills where they want a land as wet as the second.
    pub drought_a_day: f64,
    pub drought_wet: f64,
    /// Carbon of seed that the wind brings in a year for each part of the growth of the country that is seed, g/m2.
    pub wind_seed_c: f64,
}

/// A kind of plant as the ground grows it.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlantKind {
    /// Leaf area of a g of carbon, m2.
    pub sla: f64,
    /// Where new growth goes; the four add up to 1.
    pub leaf: f64,
    pub root: f64,
    pub wood: f64,
    pub keep: f64,
    /// Carbon over nitrogen and over phosphorus, by mass.
    pub leaf_cn: f64,
    pub leaf_cp: f64,
    pub root_cn: f64,
    pub root_cp: f64,
    /// How long they live, days.
    pub leaf_days: f64,
    pub root_days: f64,
    pub wood_days: f64,
    /// Share of its leaves that falls every cold season.
    pub sheds: f64,
    /// Below the first the leaves fall; growth from the second, full at the third, C.
    pub fall_c: f64,
    pub cold_c: f64,
    pub warm_c: f64,
    /// Share of the sugar that finds no nitrogen given to those who bind it.
    pub fix: f64,
    /// Share of the wood that a day without any water kills.
    pub drought_a_day: f64,
    /// Seed blown in, g C/m2 a year.
    pub seed_c_y: f64,
}

impl PlantKind {
    /// Nothing of the kind lives here.
    pub(super) const NONE: PlantKind = PlantKind {
        sla: 0.0,
        leaf: 0.5,
        root: 0.5,
        wood: 0.0,
        keep: 0.0,
        leaf_cn: 25.0,
        leaf_cp: 300.0,
        root_cn: 50.0,
        root_cp: 700.0,
        leaf_days: 1.0e9,
        root_days: 1.0e9,
        wood_days: 1.0e9,
        sheds: 0.0,
        fall_c: 0.0,
        cold_c: 0.0,
        warm_c: 1.0,
        fix: 0.0,
        drought_a_day: 0.0,
        seed_c_y: 0.0,
    };

    /// A plant that grows by itself.
    pub fn of(card: &PlantCard) -> PlantKind {
        let r = &data().ground.cards;
        let tough = card.bitter * (card.wood / r.tough_wood).min(1.0);
        let area = math::exp(-r.tough * tough) * math::powf(card.height_m.max(0.01), -r.high);
        let leaf_days = r.leaf_days * math::powf(area, -r.thick_pow);
        let stays = ((leaf_days / YEAR_D - 1.0) / 2.0).clamp(0.0, 1.0);
        let next = r.keeps_leaf * (1.0 - stays) * card.leaf;
        let store = card.keeps * card.root;
        let poor = (1.0 + r.tough_cn * tough) * (1.0 - r.binds_more * card.binds);
        PlantKind {
            sla: r.sla * area,
            leaf: card.leaf - next,
            root: card.root - store,
            wood: card.wood,
            keep: card.seed + next + store,
            leaf_cn: r.leaf_cn * poor,
            leaf_cp: r.leaf_cp * (1.0 + r.tough_cn * tough),
            root_cn: r.root_cn * (1.0 - r.binds_more * card.binds),
            root_cp: r.root_cp,
            leaf_days,
            root_days: r.root_days,
            wood_days: (r.wood_life * card.life_y * YEAR_D).max(YEAR_D),
            sheds: 1.0 - stays,
            fall_c: card.grows_c + r.fall_over,
            cold_c: card.grows_c,
            warm_c: card.grows_c + r.warm_over,
            fix: r.free_fix + r.binds_fix * card.binds,
            drought_a_day: r.drought_a_day * card.wet.0 / r.drought_wet,
            seed_c_y: r.wind_seed_c * card.seed,
        }
    }

    /// A plant on a field: it lives from its seed to its harvest, and its top (with what is dug, if `dug`) is made of
    /// `share` fruit, as rich as `fruit`, and of straw.
    pub fn field(card: &PlantCard, dug: bool, fruit: Matter, share: f64) -> PlantKind {
        let r = &data().ground.cards;
        let wild = PlantKind::of(card);
        let root = if dug {
            card.root * (1.0 - card.keeps)
        } else {
            card.root
        };
        let straw_cn = r.straw_cn + (r.binds_straw_cn - r.straw_cn) * card.binds;
        let rich = |x: f64, straw: f64| {
            let of_fruit = if fruit.c > 0.0 {
                x / fruit.c
            } else {
                1.0 / straw
            };
            1.0 / (share * of_fruit + (1.0 - share) / straw)
        };
        PlantKind {
            // Half of a stalk with fibres in it is no leaf.
            sla: wild.sla * card.leaf / (1.0 - root) * (1.0 - 0.5 * card.fibre),
            leaf: 1.0 - root,
            root,
            wood: 0.0,
            keep: 0.0,
            leaf_cn: rich(fruit.n, straw_cn),
            leaf_cp: rich(fruit.p, r.straw_cp),
            leaf_days: 1.0e9,
            root_days: 1.0e9,
            wood_days: 1.0e9,
            sheds: 0.0,
            seed_c_y: 0.0,
            ..wild
        }
    }

    /// The mean of kinds by their weights.
    fn mean(rows: &[(f64, PlantKind)]) -> PlantKind {
        let all: f64 = rows.iter().map(|(w, _)| w).sum();
        if all <= 0.0 {
            return PlantKind::NONE;
        }
        let of = |f: fn(&PlantKind) -> f64| rows.iter().map(|(w, k)| w / all * f(k)).sum::<f64>();
        PlantKind {
            sla: of(|k| k.sla),
            leaf: of(|k| k.leaf),
            root: of(|k| k.root),
            wood: of(|k| k.wood),
            keep: of(|k| k.keep),
            leaf_cn: of(|k| k.leaf_cn),
            leaf_cp: of(|k| k.leaf_cp),
            root_cn: of(|k| k.root_cn),
            root_cp: of(|k| k.root_cp),
            leaf_days: of(|k| k.leaf_days),
            root_days: of(|k| k.root_days),
            wood_days: of(|k| k.wood_days),
            sheds: of(|k| k.sheds),
            fall_c: of(|k| k.fall_c),
            cold_c: of(|k| k.cold_c),
            warm_c: of(|k| k.warm_c),
            fix: of(|k| k.fix),
            drought_a_day: of(|k| k.drought_a_day),
            seed_c_y: of(|k| k.seed_c_y),
        }
    }
}

/// What grows by itself on a ground: its trees, and all that is lower.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Wild {
    pub trees: PlantKind,
    pub grass: PlantKind,
}

impl Wild {
    /// The plants of a place, by what grows of each in a year; the wind brings the seed of each by the same measure.
    pub fn of(flora: &BTreeMap<String, PlantStand>) -> Wild {
        let r = &data().ground.cards;
        let land = || flora.values().filter(|s| !s.card.in_water && s.g_m2 > 0.0);
        let all: f64 = land().map(|s| s.g_m2).sum();
        let mean = |tree: bool| {
            let of = || land().filter(move |s| s.card.is_tree() == tree);
            let rows: Vec<(f64, PlantKind)> =
                of().map(|s| (s.g_m2, PlantKind::of(&s.card))).collect();
            let here: f64 = of().map(|s| s.g_m2).sum();
            let binds: f64 = of().map(|s| s.g_m2 * s.card.binds).sum::<f64>() / here.max(1.0e-12);
            let mut kind = PlantKind::mean(&rows);
            if here > 0.0 {
                kind.fix = r.free_fix + r.binds_fix * math::sqrt(binds);
                kind.seed_c_y *= here / all;
            }
            kind
        };
        Wild {
            trees: mean(true),
            grass: mean(false),
        }
    }
    /// The given plants of a mild country: for a ground whose plants nobody has told yet.
    pub fn given() -> &'static Wild {
        static MILD: OnceLock<Wild> = OnceLock::new();
        MILD.get_or_init(|| Wild::of(&stands(given(), ALL_LANDS, 10.0, 0.6, 1000.0, false)))
    }
}
