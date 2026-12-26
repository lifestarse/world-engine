//! Described things and what happens when two of them meet \[NEW\].
//!
//! Records only; the law itself is `we_environ::contact`. A thing is a mass, a material and measured
//! sizes. Nothing here says what a thing is good for: no name, no recipe and no label decides a result.
//!
//! Not in the prelude: import `we_contracts::matter` by name.

use crate::error::ContractError;
use crate::keys::MaterialKey;
use crate::validate::{Errs, Record};
use serde::{Deserialize, Serialize};

/// Outer size of a thing, m: longest, middle and least extent.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Form {
    pub l_m: f64,
    pub w_m: f64,
    pub t_m: f64,
    /// The section across the length is round (a stick, a cobble), not a rectangle (a board, a flake).
    #[serde(default)]
    pub round: bool,
}

impl Form {
    /// The form with these three extents, given in any order.
    pub fn sorted(a: f64, b: f64, c: f64, round: bool) -> Form {
        let mut x = [a, b, c];
        x.sort_by(|p, q| q.total_cmp(p));
        Form { l_m: x[0], w_m: x[1], t_m: x[2], round }
    }
}

impl Record for Form {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.positive("form.l_m", self.l_m);
        e.positive("form.w_m", self.w_m);
        e.positive("form.t_m", self.t_m);
        e.rule(self.l_m < self.w_m || self.w_m < self.t_m, "form", "l_m >= w_m >= t_m");
        e.finish()
    }
}

/// The thin side of a thing in numbers; whether it cuts is for the law to say.
#[derive(Copy, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edge {
    /// Width of the tip, m.
    pub tip_m: f64,
    /// Angle between the two faces, degrees.
    pub angle_deg: f64,
    pub len_m: f64,
}

impl Record for Edge {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.positive("edge.tip_m", self.tip_m);
        e.positive("edge.angle_deg", self.angle_deg);
        e.rule(self.angle_deg >= 180.0, "edge.angle_deg", "below 180");
        e.positive("edge.len_m", self.len_m);
        e.finish()
    }
}

/// What a thing consists of. The parts that change with time (water, heat, a rubbed spot, a heap of dust,
/// what it lies on) come with the movements, in the next branch.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Matter {
    /// A row of the material table, never guessed from a name.
    pub mat: MaterialKey,
    pub form: Form,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edge: Option<Edge>,
    /// Outer angle between the struck face and the side at the usable rim, degrees; None = rounded all over, or
    /// not known (after a split): a blow at the rim (`Drive::Blow::rim_m`) then has the gap `b.rim_deg`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rim_deg: Option<f64>,
}

impl Record for Matter {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.nested(&self.form);
        if let Some(x) = &self.edge {
            e.nested(x);
        }
        e.rule(self.edge.is_some_and(|x| x.len_m > self.form.l_m), "matter.edge", "no longer than the thing");
        e.opt_positive("matter.rim_deg", self.rim_deg);
        e.rule(self.rim_deg.is_some_and(|x| x >= 180.0), "matter.rim_deg", "below 180");
        e.finish()
    }
}

/// A described thing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Thing {
    /// Dry mass, kg.
    pub kg: f64,
    /// Water in it, kg per kg of dry mass.
    #[serde(default)]
    pub water_kg_per_kg: f64,
    pub matter: Matter,
}

impl Record for Thing {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.positive("thing.kg", self.kg);
        e.nonneg("thing.water_kg_per_kg", self.water_kg_per_kg);
        e.nested(&self.matter);
        e.finish()
    }
}

/// How the two things are brought together.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "how", rename_all = "snake_case", deny_unknown_fields)]
pub enum Drive {
    /// A person of `body_kg` holds `a` and strikes `b` with it.
    Blow {
        speed_m_s: f64,
        body_kg: f64,
        /// How far in from the rim of `b` the blow lands (platform depth), m; None = not at a rim.
        #[serde(default)]
        rim_m: Option<f64>,
        /// The edge of `a` lands first.
        #[serde(default)]
        with_edge: bool,
    },
    /// `a` is pressed on `b`.
    Press {
        force_n: f64,
        /// The edge of `a` lies on `b`.
        #[serde(default)]
        with_edge: bool,
    },
    /// `b` is bent.
    Bend {
        force_n: f64,
        /// Between the two supports, or from the fixed end to the force, m.
        span_m: f64,
        /// Held at one end only.
        #[serde(default)]
        one_end: bool,
    },
}

impl Record for Drive {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        match *self {
            Drive::Blow { speed_m_s, body_kg, rim_m, with_edge } => {
                e.positive("drive.speed_m_s", speed_m_s);
                e.positive("drive.body_kg", body_kg);
                e.opt_positive("drive.rim_m", rim_m);
                e.rule(rim_m.is_some() && with_edge, "drive.rim_m", "not together with with_edge");
            }
            Drive::Press { force_n, with_edge: _ } => e.positive("drive.force_n", force_n),
            Drive::Bend { force_n, span_m, one_end: _ } => {
                e.positive("drive.force_n", force_n);
                e.positive("drive.span_m", span_m);
            }
        }
        e.finish()
    }
}

/// Two things and how they meet: the input of the contact law.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContactTry {
    pub a: Thing,
    pub b: Thing,
    pub drive: Drive,
}

impl Record for ContactTry {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.nested(&self.a);
        e.nested(&self.b);
        e.nested(&self.drive);
        match self.drive {
            Drive::Blow { with_edge, .. } | Drive::Press { with_edge, .. } => {
                e.rule(with_edge && self.a.matter.edge.is_none(), "drive.with_edge", "a has no edge");
            }
            Drive::Bend { span_m, .. } => {
                e.rule(span_m > self.b.matter.form.l_m, "drive.span_m", "longer than b");
            }
        }
        e.finish()
    }
}

scale!(
    /// What gave way first.
    Limit {
        /// A piece came off at the rim.
        Flake => "flake",
        /// The struck place was crushed.
        Crush => "crush",
        /// It fell apart into grains.
        Crumble => "crumble",
        /// The whole thing came apart.
        Split => "split",
        /// An edge went in.
        Cut => "cut",
        /// The surface was pressed in.
        Dent => "dent",
        /// It broke in bending.
        Snap => "snap",
    });

/// One of the two things after the contact.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct After {
    /// What is left of it; always more than nothing.
    pub thing: Thing,
    /// Depth of the dent in it, m. A side that came apart has 0: no dent is told for it.
    pub dent_m: f64,
    /// Depth of the cut in it, m.
    pub cut_m: f64,
}

impl Record for After {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.nested(&self.thing);
        e.nonneg("after.dent_m", self.dent_m);
        e.nonneg("after.cut_m", self.cut_m);
        e.finish()
    }
}

/// The answer of the contact law. Dry mass is kept: a.kg + b.kg before = the two `After` things + pieces +
/// fines.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContactOut {
    /// The limit that gave way. None = none did, if `not_known` is empty or holds only `edge.wear` and
    /// `flake.half_of_core` (they leave the end of the meeting known); with any other name it cannot be told.
    pub first: Option<Limit>,
    /// Energy brought in, J; None = not known or no such number for this drive.
    pub energy_j: Option<f64>,
    /// Force of the drive, N; None = not known. Of a blow: the force it reaches against a contact that holds, also
    /// where a limit below it gave. Of a press or a bend: the force it was given. Of a cut: the force at its end.
    pub peak_n: Option<f64>,
    pub a: After,
    pub b: After,
    /// New things that came off.
    pub pieces: Vec<Thing>,
    /// Grains and splinters too small to be things, kg.
    pub fines_kg: f64,
    /// Every number or law that was missing, by name.
    pub not_known: Vec<String>,
}

impl Record for ContactOut {
    fn errors(&self) -> Vec<ContractError> {
        let mut e = Errs::new();
        e.opt_nonneg("contact.energy_j", self.energy_j);
        e.opt_nonneg("contact.peak_n", self.peak_n);
        e.nested(&self.a);
        e.nested(&self.b);
        for p in &self.pieces {
            e.nested(p);
        }
        e.nonneg("contact.fines_kg", self.fines_kg);
        e.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::validate::{parse, to_json};

    const EDGE: Edge = Edge { tip_m: 1e-5, angle_deg: 33.0, len_m: 0.04 };

    fn stone(kg: f64, rim_deg: Option<f64>) -> Thing {
        Thing { kg, water_kg_per_kg: 0.0, matter: Matter { mat: MaterialKey::new("flint").unwrap(), form: Form { l_m: 0.10, w_m: 0.08, t_m: 0.06, round: rim_deg.is_none() }, edge: None, rim_deg } }
    }

    fn blow(rim_m: Option<f64>, with_edge: bool) -> Drive {
        Drive::Blow { speed_m_s: 4.0, body_kg: 70.0, rim_m, with_edge }
    }

    fn trial() -> ContactTry {
        ContactTry { a: stone(0.5, None), b: stone(0.8, Some(75.0)), drive: blow(Some(0.006), false) }
    }

    #[test]
    fn form_sorts_its_extents() {
        let f = Form::sorted(0.02, 0.3, 0.05, true);
        assert_eq!(f, Form { l_m: 0.3, w_m: 0.05, t_m: 0.02, round: true });
        assert!(f.check().is_ok());
        assert!(Form::sorted(0.1, 0.1, 0.1, true).check().is_ok(), "a ball");
        assert!(Form::sorted(0.1, 0.0, 0.1, true).check().is_err());
    }

    #[test]
    fn contact_try_round_trips() {
        let mut edged = trial();
        edged.a.matter.edge = Some(EDGE);
        edged.a.water_kg_per_kg = 0.1;
        for drive in [blow(None, true), Drive::Press { force_n: 50.0, with_edge: true }, Drive::Bend { force_n: 50.0, span_m: 0.1, one_end: true }] {
            edged.drive = drive;
            assert_eq!(parse::<ContactTry>(&to_json(&edged).unwrap()).unwrap(), edged);
        }
        let t = trial();
        assert_eq!(parse::<ContactTry>(&to_json(&t).unwrap()).unwrap(), t);
    }

    #[test]
    fn a_hand_written_file_parses_and_a_label_does_not() {
        let text = |extra: &str| {
            format!(
                r#"{{"a":{{"kg":1,"matter":{{"mat":"flint","form":{{"l_m":0.1,"w_m":0.08,"t_m":0.06}}{extra}}}}},
                "b":{{"kg":2,"matter":{{"mat":"wood_oak","form":{{"l_m":1,"w_m":0.05,"t_m":0.05,"round":true}}}}}},
                "drive":{{"how":"blow","speed_m_s":4,"body_kg":70}}}}"#
            )
        };
        let t: ContactTry = parse(&text("")).unwrap();
        assert_eq!(t.drive, blow(None, false));
        assert_eq!((t.a.water_kg_per_kg, t.a.matter.form.round, t.b.matter.rim_deg), (0.0, false, None));
        assert!(parse::<ContactTry>(&text(r#","sharp":true"#)).is_err());
        assert!(parse::<ContactTry>(&text("").replace("body_kg", "luck")).is_err());
        assert!(parse::<ContactTry>(&text("").replace(r#""how":"blow""#, r#""how":"wish""#)).is_err());
        assert!(parse::<ContactTry>(&text("").replace(r#""body_kg":70"#, r#""body_kg":70,"luck":1"#)).is_err());
    }

    #[test]
    fn every_rule_refuses_its_bad_input() {
        assert!(trial().errors().is_empty(), "{:?}", trial().errors());
        let bad: Vec<(&str, ContactTry)> = vec![
            ("thing.kg", ContactTry { a: stone(0.0, None), ..trial() }),
            ("thing.kg", ContactTry { b: stone(f64::NAN, None), ..trial() }),
            ("drive.speed_m_s", ContactTry { drive: Drive::Blow { speed_m_s: 0.0, body_kg: 70.0, rim_m: None, with_edge: false }, ..trial() }),
            ("drive.body_kg", ContactTry { drive: Drive::Blow { speed_m_s: 4.0, body_kg: f64::INFINITY, rim_m: None, with_edge: false }, ..trial() }),
            ("drive.rim_m", ContactTry { drive: blow(Some(-0.001), false), ..trial() }),
            ("drive.force_n", ContactTry { drive: Drive::Press { force_n: -1.0, with_edge: false }, ..trial() }),
            ("drive.force_n", ContactTry { drive: Drive::Bend { force_n: 0.0, span_m: 0.1, one_end: false }, ..trial() }),
            ("drive.span_m", ContactTry { drive: Drive::Bend { force_n: 10.0, span_m: 0.0, one_end: false }, ..trial() }),
            ("drive.span_m", ContactTry { drive: Drive::Bend { force_n: 10.0, span_m: 0.11, one_end: false }, ..trial() }),
            ("drive.with_edge", ContactTry { drive: blow(None, true), ..trial() }),
            ("drive.with_edge", ContactTry { drive: Drive::Press { force_n: 10.0, with_edge: true }, ..trial() }),
        ];
        for (field, t) in bad {
            assert!(t.errors().iter().any(|e| e.field() == Some(field)), "{field}: {:?}", t.errors());
        }

        // Both at once, although the edge is there.
        let mut both = trial();
        both.a.matter.edge = Some(EDGE);
        both.drive = blow(Some(0.006), true);
        assert_eq!(fields(&both), ["drive.rim_m"]);
    }

    fn fields<R: Record>(r: &R) -> Vec<&'static str> {
        r.errors().iter().filter_map(|e| e.field()).collect()
    }

    #[test]
    fn a_thing_that_is_wrong_in_itself_is_refused() {
        fn wrong(f: fn(&mut Thing)) -> Vec<&'static str> {
            let mut t = trial();
            t.a.matter.edge = Some(EDGE);
            assert!(t.errors().is_empty(), "{:?}", t.errors());
            f(&mut t.a);
            fields(&t)
        }
        assert_eq!(wrong(|x| x.water_kg_per_kg = -0.1), ["thing.water_kg_per_kg"]);
        assert_eq!(wrong(|x| x.matter.form.w_m = 0.2), ["form"]);
        assert_eq!(wrong(|x| x.matter.form.t_m = 0.0), ["form.t_m"]);
        assert_eq!(wrong(|x| x.matter.rim_deg = Some(180.0)), ["matter.rim_deg"]);
        assert_eq!(wrong(|x| x.matter.edge = Some(Edge { tip_m: 0.0, ..EDGE })), ["edge.tip_m"]);
        assert_eq!(wrong(|x| x.matter.edge = Some(Edge { angle_deg: 180.0, ..EDGE })), ["edge.angle_deg"]);
        assert_eq!(wrong(|x| x.matter.edge = Some(Edge { len_m: f64::NAN, ..EDGE })), ["edge.len_m"]);
        assert_eq!(wrong(|x| x.matter.edge = Some(Edge { len_m: 0.11, ..EDGE })), ["matter.edge"]);
    }

    #[test]
    fn contact_out_round_trips_and_refuses_an_impossible_answer() {
        let whole = |t: Thing| After { thing: t, dent_m: 0.0, cut_m: 0.0 };
        let mut out = ContactOut { first: Some(Limit::Flake), energy_j: Some(7.2), peak_n: None, a: whole(stone(0.5, None)), b: whole(stone(0.78, Some(75.0))), pieces: vec![stone(0.02, None)], fines_kg: 0.0, not_known: vec!["flint.hard_pa".into()] };
        assert_eq!(parse::<ContactOut>(&to_json(&out).unwrap()).unwrap(), out);
        out.b.thing.kg = 0.0;
        out.fines_kg = -0.1;
        assert_eq!(fields(&out), ["thing.kg", "contact.fines_kg"]);
    }
}
