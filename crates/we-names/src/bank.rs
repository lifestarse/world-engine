//! Optional real-name bank (s05 2.7, 3.7), loaded from a `DataPack`. No bank data ships with the engine
//! (decision 7); the mechanism is language-agnostic: culture-specific rules (feminine surname forms,
//! patronymics) are data in the pack, not code.
//!
//! Pack layout: `names/cultures.json` (`{"cultures": [NamingConvention, ...]}`) and one
//! `names/<code>.csv` per culture: leading `#` header marks (`# excluded: ...`, `# below-target-kept: ...`),
//! then the header `kind,sex,src,display,stress,indecl,weight,by` and rows in weight-descending order.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use we_core::canon::{hash128, Hash128};
use we_core::data::DataPack;
use we_core::id::WorldSeed;
use we_core::rng::{KeyHasher, KeyPart, Stream};

use crate::domains;
use crate::error::NameError;
use crate::key::{NameOrder, Number, Sex};
use crate::record::{Lexeme, NameDraft, NamePart, PartRole};

/// Conventions file inside the pack.
pub const CONVENTIONS_FILE: &str = "names/cultures.json";
/// Exact CSV header of a culture file.
pub const BANK_HEADER: &str = "kind,sex,src,display,stress,indecl,weight,by";
/// s05 2.7 `CAPS`: target pool sizes (male, female, family).
pub const CAPS: (usize, usize, usize) = (200, 200, 300);
/// s05 2.7 `MAX_SHARE`: no row above 5% of its pool's weight.
pub const MAX_SHARE: f64 = 0.05;

/// Culture code (`[a-z0-9_-]{1,16}`, e.g. "en").
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct CultureCode(String);

impl CultureCode {
    pub fn new(s: &str) -> Result<CultureCode, NameError> {
        let ok = !s.is_empty()
            && s.len() <= 16
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
        if ok {
            Ok(CultureCode(s.to_string()))
        } else {
            Err(NameError::BadCulture(s.to_string()))
        }
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
impl core::fmt::Display for CultureCode {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.0)
    }
}
impl Serialize for CultureCode {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0)
    }
}
impl<'de> Deserialize<'de> for CultureCode {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        CultureCode::new(&s).map_err(serde::de::Error::custom)
    }
}
impl KeyPart for CultureCode {
    fn absorb(&self, h: &mut KeyHasher) {
        h.str(&self.0);
    }
}

/// Given name or surname row.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BankKind {
    Given,
    Family,
}

/// How the display form was obtained.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisplayBy {
    /// Label from the source database.
    Label,
    /// Practical transcription rule.
    Translit,
    /// Native spelling unchanged.
    Native,
}

/// One bank row.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BankRow {
    pub kind: BankKind,
    pub sex: Option<Sex>,
    pub src: String,
    pub display: String,
    pub stress: Option<u8>,
    pub indeclinable: bool,
    pub weight: u32,
    pub display_by: DisplayBy,
}

/// Weighted pool in file order (weight descending).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pool {
    pub rows: Vec<BankRow>,
    pub cum: Vec<u64>,
    pub total: u64,
}

impl Pool {
    pub fn new(rows: Vec<BankRow>) -> Pool {
        let mut cum = Vec::with_capacity(rows.len());
        let mut total = 0u64;
        for r in &rows {
            total += u64::from(r.weight);
            cum.push(total);
        }
        Pool { rows, cum, total }
    }
    pub fn len(&self) -> usize {
        self.rows.len()
    }
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
    /// s05 3.7 `pick(u) = rows[min(bisect_right(cum, u * total), len - 1)]`.
    pub fn pick(&self, u: f64) -> Option<&BankRow> {
        if self.rows.is_empty() {
            return None;
        }
        let x = u * self.total as f64;
        let i = self.cum.partition_point(|&c| (c as f64) <= x);
        self.rows.get(i.min(self.rows.len() - 1))
    }
}

/// Ending replacement rule: a word that ends with `ending` (and has more than `min_len` characters) has the
/// ending replaced by `replace`. An empty ending matches everything (a fallback rule).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SuffixRule {
    pub ending: String,
    pub replace: String,
    #[serde(default)]
    pub min_len: usize,
}

impl SuffixRule {
    pub fn apply(&self, word: &str) -> Option<String> {
        if word.chars().count() <= self.min_len {
            return None;
        }
        let low = word.to_lowercase();
        if !low.ends_with(&self.ending.to_lowercase()) {
            return None;
        }
        let keep = word.chars().count() - self.ending.chars().count();
        let mut out: String = word.chars().take(keep).collect();
        out.push_str(&self.replace);
        Some(out)
    }
}

/// First matching rule wins.
pub fn apply_rules(rules: &[SuffixRule], word: &str) -> Option<String> {
    rules.iter().find_map(|r| r.apply(word))
}

/// Patronymic formation (data): exceptions by father's name, then ordered ending rules per bearer sex.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PatronymicRules {
    /// father's name -> [male form, female form]
    #[serde(default)]
    pub exceptions: BTreeMap<String, [String; 2]>,
    pub male: Vec<SuffixRule>,
    pub female: Vec<SuffixRule>,
}

/// Culture-specific naming convention (s05 2.7), all as data.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NamingConvention {
    pub code: CultureCode,
    pub order: NameOrder,
    /// Native parts written without a space.
    #[serde(default)]
    pub joined_src: bool,
    /// Wives keep their surname (children always take the father's).
    #[serde(default)]
    pub wife_keeps_surname: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patronymic: Option<PatronymicRules>,
    /// Feminine surname rules (gendered surnames); None = surnames are not gendered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feminine_surname: Option<Vec<SuffixRule>>,
    /// \[NEW\] Feminine surname rules for the native spelling (`src`) when it is in another script than
    /// the display; None applies `feminine_surname` to `src` as well (same script). Fixes B2: the whole
    /// `src` of a woman's name carries the feminine surname, like the display.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feminine_surname_src: Option<Vec<SuffixRule>>,
}

impl NamingConvention {
    pub fn has_patronymic(&self) -> bool {
        self.patronymic.is_some()
    }
    pub fn gendered_surname(&self) -> bool {
        self.feminine_surname.is_some()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConventionsFile {
    cultures: Vec<NamingConvention>,
}

/// One culture's pools.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CultureBank {
    pub code: CultureCode,
    /// Leading `#` lines.
    pub header: Vec<String>,
    pub male: Pool,
    pub female: Pool,
    pub family: Pool,
    pub excluded: bool,
    /// `# below-target-kept:` mark.
    pub kept_short: bool,
}

/// A problem found by `RealNameBank::validate` (s05 8.11).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BankIssue {
    OverCap {
        culture: String,
        pool: &'static str,
        count: usize,
        cap: usize,
    },
    NotDescending {
        culture: String,
        pool: &'static str,
        row: usize,
    },
    OverShare {
        culture: String,
        pool: &'static str,
        display: String,
        permille: u64,
    },
    Duplicate {
        culture: String,
        pool: &'static str,
        display: String,
    },
    Excluded {
        culture: String,
    },
}

/// Lower case, ё folded to е (Python `_norm`).
pub fn normalize(s: &str) -> String {
    s.to_lowercase().replace('ё', "е")
}

/// The loaded bank.
#[derive(Clone, Debug)]
pub struct RealNameBank {
    banks: BTreeMap<CultureCode, CultureBank>,
    conventions: BTreeMap<CultureCode, NamingConvention>,
    active: Vec<CultureCode>,
    index: BTreeMap<CultureCode, BTreeMap<String, u32>>,
    surname_base: BTreeMap<CultureCode, BTreeMap<String, String>>,
    hash: Hash128,
}

fn parse_culture(code: &CultureCode, file: &str, text: &str) -> Result<CultureBank, NameError> {
    let bad = |line: usize, reason: String| NameError::BankData {
        file: file.to_string(),
        line,
        reason,
    };
    let mut header = Vec::new();
    let mut excluded = false;
    let mut kept_short = false;
    let mut saw_header = false;
    let (mut male, mut female, mut family) = (Vec::new(), Vec::new(), Vec::new());
    for (i, raw) in text.lines().enumerate() {
        let n = i + 1;
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if !saw_header {
            if line.starts_with('#') {
                if line.starts_with("# excluded:") {
                    excluded = true;
                }
                if line.starts_with("# below-target-kept:") {
                    kept_short = true;
                }
                header.push(line.to_string());
                continue;
            }
            if line.trim() != BANK_HEADER {
                return Err(bad(n, format!("header {line:?}")));
            }
            saw_header = true;
            continue;
        }
        if line.trim().is_empty() {
            continue;
        }
        if line.contains('"') {
            return Err(bad(n, "quoted fields are not supported".into()));
        }
        let f: Vec<&str> = line.split(',').map(str::trim).collect();
        if f.len() != 8 {
            return Err(bad(n, format!("{} fields", f.len())));
        }
        let kind = match f[0] {
            "given" => BankKind::Given,
            "family" => BankKind::Family,
            k => return Err(bad(n, format!("kind {k:?}"))),
        };
        let sex = match f[1] {
            "m" => Some(Sex::M),
            "f" => Some(Sex::F),
            "" => None,
            s => return Err(bad(n, format!("sex {s:?}"))),
        };
        if f[2].is_empty() || f[3].is_empty() {
            return Err(bad(n, "empty name".into()));
        }
        let stress = if f[4].is_empty() {
            None
        } else {
            Some(f[4].parse::<u8>().map_err(|e| bad(n, e.to_string()))?)
        };
        let indeclinable = match f[5] {
            "0" => false,
            "1" => true,
            s => return Err(bad(n, format!("indecl {s:?}"))),
        };
        let weight: u32 = f[6]
            .parse()
            .map_err(|_| bad(n, format!("weight {:?}", f[6])))?;
        let display_by = match f[7] {
            "label" => DisplayBy::Label,
            "translit" => DisplayBy::Translit,
            "native" | "" => DisplayBy::Native,
            s => return Err(bad(n, format!("by {s:?}"))),
        };
        let row = BankRow {
            kind,
            sex,
            src: f[2].to_string(),
            display: f[3].to_string(),
            stress,
            indeclinable,
            weight,
            display_by,
        };
        match (kind, sex) {
            (BankKind::Given, Some(Sex::M)) => male.push(row),
            (BankKind::Given, Some(Sex::F)) => female.push(row),
            (BankKind::Given, None) => return Err(bad(n, "given name without sex".into())),
            (BankKind::Family, _) => family.push(row),
        }
    }
    if !saw_header {
        return Err(bad(0, "no header".into()));
    }
    let short = male.len() < CAPS.0 / 2 || female.len() < CAPS.1 / 2 || family.len() < CAPS.2 / 2;
    if short && !kept_short {
        excluded = true;
    }
    Ok(CultureBank {
        code: code.clone(),
        header,
        male: Pool::new(male),
        female: Pool::new(female),
        family: Pool::new(family),
        excluded,
        kept_short,
    })
}

impl RealNameBank {
    /// Load from a data pack (hash-verified reads).
    pub fn from_pack(pack: &DataPack) -> Result<RealNameBank, NameError> {
        let io = |e: we_core::data::DataError| NameError::BankData {
            file: CONVENTIONS_FILE.into(),
            line: 0,
            reason: e.to_string(),
        };
        let conv = pack.read(CONVENTIONS_FILE).map_err(io)?;
        let parsed: ConventionsFile =
            serde_json::from_str(&conv).map_err(|e| NameError::BankData {
                file: CONVENTIONS_FILE.into(),
                line: e.line(),
                reason: e.to_string(),
            })?;
        let mut files = Vec::new();
        for c in &parsed.cultures {
            let name = format!("names/{}.csv", c.code);
            let text = pack.read(&name).map_err(|e| NameError::BankData {
                file: name.clone(),
                line: 0,
                reason: e.to_string(),
            })?;
            files.push((c.code.clone(), text));
        }
        RealNameBank::build(parsed.cultures, files, pack.hash())
    }

    /// Load from in-memory texts (tests, tools). The hash covers every text.
    pub fn from_texts(
        conventions_json: &str,
        files: &[(&str, &str)],
    ) -> Result<RealNameBank, NameError> {
        let parsed: ConventionsFile =
            serde_json::from_str(conventions_json).map_err(|e| NameError::BankData {
                file: CONVENTIONS_FILE.into(),
                line: e.line(),
                reason: e.to_string(),
            })?;
        let mut owned = Vec::new();
        let mut all = Vec::new();
        all.extend_from_slice(conventions_json.as_bytes());
        for (code, text) in files {
            owned.push((CultureCode::new(code)?, (*text).to_string()));
            all.extend_from_slice(&(code.len() as u64).to_le_bytes());
            all.extend_from_slice(code.as_bytes());
            all.extend_from_slice(&(text.len() as u64).to_le_bytes());
            all.extend_from_slice(text.as_bytes());
        }
        RealNameBank::build(parsed.cultures, owned, hash128(&all))
    }

    fn build(
        convs: Vec<NamingConvention>,
        files: Vec<(CultureCode, String)>,
        hash: Hash128,
    ) -> Result<RealNameBank, NameError> {
        let mut conventions = BTreeMap::new();
        for c in convs {
            if conventions.insert(c.code.clone(), c.clone()).is_some() {
                return Err(NameError::BankData {
                    file: CONVENTIONS_FILE.into(),
                    line: 0,
                    reason: format!("duplicate culture {}", c.code),
                });
            }
        }
        let mut banks = BTreeMap::new();
        for (code, text) in files {
            if !conventions.contains_key(&code) {
                return Err(NameError::UnknownCulture(code.to_string()));
            }
            let b = parse_culture(&code, &format!("names/{code}.csv"), &text)?;
            banks.insert(code, b);
        }
        let active: Vec<CultureCode> = banks
            .values()
            .filter(|b| {
                !b.excluded && !b.male.is_empty() && !b.female.is_empty() && !b.family.is_empty()
            })
            .map(|b| b.code.clone())
            .collect();
        let mut bank = RealNameBank {
            banks,
            conventions,
            active,
            index: BTreeMap::new(),
            surname_base: BTreeMap::new(),
            hash,
        };
        bank.build_indexes();
        Ok(bank)
    }

    fn build_indexes(&mut self) {
        let mut index = BTreeMap::new();
        let mut bases = BTreeMap::new();
        for code in &self.active {
            let Some(b) = self.banks.get(code) else {
                continue;
            };
            let mut idx: BTreeMap<String, u32> = BTreeMap::new();
            let mut base: BTreeMap<String, String> = BTreeMap::new();
            let add = |idx: &mut BTreeMap<String, u32>, s: &str, w: u32| {
                let e = idx.entry(normalize(s)).or_insert(0);
                *e = (*e).max(w);
            };
            for r in b.male.rows.iter().chain(b.female.rows.iter()) {
                add(&mut idx, &r.display, r.weight);
            }
            for r in &b.family.rows {
                add(&mut idx, &r.display, r.weight);
                base.entry(normalize(&r.display))
                    .or_insert_with(|| r.display.clone());
                let fem = self.surname_form(&r.display, Sex::F, code);
                if fem != r.display {
                    add(&mut idx, &fem, r.weight);
                    base.entry(normalize(&fem))
                        .or_insert_with(|| r.display.clone());
                }
            }
            index.insert(code.clone(), idx);
            bases.insert(code.clone(), base);
        }
        self.index = index;
        self.surname_base = bases;
    }

    /// Hash of the data the bank was built from (enters the generator hash).
    pub fn hash(&self) -> Hash128 {
        self.hash
    }
    /// Active cultures, sorted.
    pub fn cultures(&self) -> &[CultureCode] {
        &self.active
    }
    pub fn culture(&self, c: &CultureCode) -> Option<&CultureBank> {
        self.banks.get(c)
    }
    pub fn convention(&self, c: &CultureCode) -> Option<&NamingConvention> {
        self.conventions.get(c)
    }
    fn active_bank(&self, c: &CultureCode) -> Result<&CultureBank, NameError> {
        if !self.active.contains(c) {
            return Err(NameError::UnknownCulture(c.to_string()));
        }
        self.banks
            .get(c)
            .ok_or_else(|| NameError::UnknownCulture(c.to_string()))
    }

    /// Culture of language `k` of a world (s05 3.7 `culture_for`).
    pub fn culture_for(&self, world: WorldSeed, lang_index: u32) -> Option<CultureCode> {
        if self.active.is_empty() {
            return None;
        }
        let u = Stream::root(world)
            .domain(domains::CULTURE)
            .sub(lang_index)
            .unit_at(0);
        let i = ((u * self.active.len() as f64) as usize).min(self.active.len() - 1);
        self.active.get(i).cloned()
    }

    fn unit(world: WorldSeed, c: &CultureCode, key: &str, purpose: &str, sex: Option<Sex>) -> f64 {
        Stream::root(world)
            .domain(domains::BANK)
            .sub((c, key, purpose, sex))
            .unit_at(0)
    }

    /// Feminine surname form (only for sex f in a gendered culture).
    pub fn surname_form(&self, base: &str, sex: Sex, c: &CultureCode) -> String {
        if sex != Sex::F {
            return base.to_string();
        }
        match self
            .conventions
            .get(c)
            .and_then(|v| v.feminine_surname.as_ref())
        {
            Some(rules) => apply_rules(rules, base).unwrap_or_else(|| base.to_string()),
            None => base.to_string(),
        }
    }

    /// Feminine form of a surname's native spelling (`src`): `feminine_surname_src` rules, else the
    /// display rules; unchanged when no rule matches or the bearer is not a woman.
    pub fn surname_src_form(&self, base_src: &str, sex: Sex, c: &CultureCode) -> String {
        if sex != Sex::F {
            return base_src.to_string();
        }
        let Some(conv) = self.conventions.get(c) else {
            return base_src.to_string();
        };
        match conv
            .feminine_surname_src
            .as_ref()
            .or(conv.feminine_surname.as_ref())
        {
            Some(rules) => apply_rules(rules, base_src).unwrap_or_else(|| base_src.to_string()),
            None => base_src.to_string(),
        }
    }

    /// Patronymic of a father's given name (None if the culture has none or no rule matches).
    pub fn patronymic(&self, father: &str, sex: Sex, c: &CultureCode) -> Option<String> {
        let rules = self.conventions.get(c)?.patronymic.as_ref()?;
        let i = match sex {
            Sex::M => 0,
            Sex::F => 1,
        };
        if let Some(ex) = rules.exceptions.get(father) {
            return Some(ex[i].clone());
        }
        let list = match sex {
            Sex::M => &rules.male,
            Sex::F => &rules.female,
        };
        apply_rules(list, father)
    }

    fn row_draft(row: &BankRow, sex: Sex) -> NameDraft {
        NameDraft {
            phonemes: None,
            src: row.src.clone(),
            display: row.display.clone(),
            gender: sex.gender(),
            animate: true,
            stress: row.stress,
            indeclinable: row.indeclinable,
            meanings: Vec::new(),
            number: Number::Sg,
            order: None,
            parts: Vec::new(),
            lexeme: None,
        }
    }

    fn family_part(&self, row: &BankRow, sex: Sex, c: &CultureCode) -> NameDraft {
        let mut d = RealNameBank::row_draft(row, sex);
        let form = self.surname_form(&row.display, sex, c);
        let src_form = self.surname_src_form(&row.src, sex, c);
        if form != row.display || src_form != row.src {
            d.lexeme = Some(Lexeme {
                src: row.src.clone(),
                display: row.display.clone(),
            });
            d.display = form;
            d.src = src_form;
        }
        d
    }

    fn assemble(&self, parts: Vec<NamePart>, sex: Sex, conv: &NamingConvention) -> NameDraft {
        let sep = if conv.joined_src { "" } else { " " };
        let mut d = NameDraft::compound(parts, sex.gender(), true, Some(conv.order), sep);
        d.indeclinable = false;
        d
    }

    /// Full person name (s05 3.7 `person`). `father_given` is the real father's given name when the kin
    /// graph knows him (fixes B3); otherwise a father is drawn from the male pool.
    pub fn person(
        &self,
        world: WorldSeed,
        c: &CultureCode,
        key: &str,
        sex: Sex,
        father_given: Option<&str>,
    ) -> Result<NameDraft, NameError> {
        let b = self.active_bank(c)?;
        let conv = self
            .conventions
            .get(c)
            .ok_or_else(|| NameError::UnknownCulture(c.to_string()))?;
        let pool = match sex {
            Sex::M => &b.male,
            Sex::F => &b.female,
        };
        let given = pool
            .pick(RealNameBank::unit(world, c, key, "given", Some(sex)))
            .ok_or(NameError::BankMissing)?;
        let fam = b
            .family
            .pick(RealNameBank::unit(world, c, key, "family", None))
            .ok_or(NameError::BankMissing)?;
        let given_part = NamePart {
            role: PartRole::Given,
            draft: RealNameBank::row_draft(given, sex),
        };
        let family_part = NamePart {
            role: PartRole::Family,
            draft: self.family_part(fam, sex, c),
        };
        let parts = match conv.order {
            NameOrder::FamilyGiven => vec![family_part, given_part],
            NameOrder::GivenFamily => {
                let mut v = vec![given_part];
                if conv.has_patronymic() {
                    let father = match father_given {
                        Some(f) => Some(f.to_string()),
                        None => b
                            .male
                            .pick(RealNameBank::unit(world, c, key, "father", None))
                            .map(|r| r.display.clone()),
                    };
                    if let Some(p) = father.and_then(|f| self.patronymic(&f, sex, c)) {
                        let mut d = NameDraft::simple(&p, &p, sex.gender());
                        d.animate = true;
                        v.push(NamePart {
                            role: PartRole::Patronymic,
                            draft: d,
                        });
                    }
                }
                v.push(family_part);
                v
            }
        };
        Ok(self.assemble(parts, sex, conv))
    }

    /// Family name of a lineage key (masculine base form).
    pub fn family(
        &self,
        world: WorldSeed,
        c: &CultureCode,
        key: &str,
    ) -> Result<NameDraft, NameError> {
        let b = self.active_bank(c)?;
        let row = b
            .family
            .pick(RealNameBank::unit(world, c, key, "family", None))
            .ok_or(NameError::BankMissing)?;
        let mut d = RealNameBank::row_draft(row, Sex::M);
        d.gender = crate::key::Gender::M;
        Ok(d)
    }

    /// Replace the family part of a bank person name by a lineage surname (base form, must be in the bank).
    pub fn with_lineage(
        &self,
        draft: &NameDraft,
        c: &CultureCode,
        sex: Sex,
        surname: &str,
    ) -> Result<NameDraft, NameError> {
        let not_in = || NameError::SurnameNotInBank {
            culture: c.to_string(),
            surname: surname.to_string(),
        };
        let base = self
            .surname_base
            .get(c)
            .and_then(|m| m.get(&normalize(surname)))
            .ok_or_else(not_in)?;
        if base != surname {
            return Err(not_in());
        }
        let b = self.active_bank(c)?;
        let row = b
            .family
            .rows
            .iter()
            .find(|r| r.display == *base)
            .ok_or_else(not_in)?;
        let conv = self
            .conventions
            .get(c)
            .ok_or_else(|| NameError::UnknownCulture(c.to_string()))?;
        let mut parts = draft.parts.clone();
        let new_part = NamePart {
            role: PartRole::Family,
            draft: self.family_part(row, sex, c),
        };
        match parts.iter().position(|p| p.role == PartRole::Family) {
            Some(i) => parts[i] = new_part,
            None => parts.push(new_part),
        }
        Ok(self.assemble(parts, sex, conv))
    }

    /// Culture whose bank contains every word of a name, highest weight sum wins; ties go to the earlier
    /// culture in sorted order (B12, documented).
    pub fn culture_of_name(&self, name: &str) -> Option<CultureCode> {
        let words: Vec<String> = name.split_whitespace().map(normalize).collect();
        if words.is_empty() {
            return None;
        }
        let mut best: Option<(u64, &CultureCode)> = None;
        for c in &self.active {
            let Some(idx) = self.index.get(c) else {
                continue;
            };
            let mut score = 0u64;
            let mut all = true;
            for w in &words {
                match idx.get(w) {
                    Some(v) => score += u64::from(*v),
                    None => {
                        all = false;
                        break;
                    }
                }
            }
            if all && best.is_none_or(|(s, _)| score > s) {
                best = Some((score, c));
            }
        }
        best.map(|(_, c)| c.clone())
    }

    /// Base surname of a full name (first word for family-given cultures, else the last), if in the bank.
    pub fn family_of(&self, full: &str, c: &CultureCode) -> Option<String> {
        let conv = self.conventions.get(c)?;
        let mut words = full.split_whitespace();
        let w = match conv.order {
            NameOrder::FamilyGiven => words.next(),
            NameOrder::GivenFamily => words.last(),
        }?;
        self.surname_base.get(c)?.get(&normalize(w)).cloned()
    }

    /// Build-time checks (s05 8.11): caps, descending weights, max share, duplicates, exclusions.
    pub fn validate(&self) -> Vec<BankIssue> {
        let mut out = Vec::new();
        for (code, b) in &self.banks {
            let culture = code.to_string();
            if b.excluded {
                out.push(BankIssue::Excluded {
                    culture: culture.clone(),
                });
            }
            for (pool, p, cap) in [
                ("m", &b.male, CAPS.0),
                ("f", &b.female, CAPS.1),
                ("family", &b.family, CAPS.2),
            ] {
                if p.len() > cap {
                    out.push(BankIssue::OverCap {
                        culture: culture.clone(),
                        pool,
                        count: p.len(),
                        cap,
                    });
                }
                let mut seen = std::collections::BTreeSet::new();
                for (i, r) in p.rows.iter().enumerate() {
                    if i > 0 && r.weight > p.rows[i - 1].weight {
                        out.push(BankIssue::NotDescending {
                            culture: culture.clone(),
                            pool,
                            row: i,
                        });
                    }
                    if p.total > 0 && (r.weight as f64) > MAX_SHARE * p.total as f64 + 1e-9 {
                        out.push(BankIssue::OverShare {
                            culture: culture.clone(),
                            pool,
                            display: r.display.clone(),
                            permille: u64::from(r.weight) * 1000 / p.total,
                        });
                    }
                    if !seen.insert(r.display.clone()) {
                        out.push(BankIssue::Duplicate {
                            culture: culture.clone(),
                            pool,
                            display: r.display.clone(),
                        });
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A synthetic two-culture bank: "aa" (given-family, gendered surnames, patronymics) and "bb"
    /// (family-given, joined native script).
    pub(crate) fn sample_bank() -> RealNameBank {
        let conv = r#"{"cultures": [
            {"code": "aa", "order": "given_family",
             "feminine_surname": [{"ending": "ov", "replace": "ova"}, {"ending": "sky", "replace": "ska"}],
             "patronymic": {"exceptions": {"Ilya": ["Ilyich", "Ilyinichna"]},
                            "male": [{"ending": "y", "replace": "yevich", "min_len": 3}, {"ending": "", "replace": "ovich"}],
                            "female": [{"ending": "y", "replace": "yevna", "min_len": 3}, {"ending": "", "replace": "ovna"}]}},
            {"code": "bb", "order": "family_given", "joined_src": true, "wife_keeps_surname": true},
            {"code": "cc", "order": "given_family"}
        ]}"#;
        let mut aa =
            String::from("# source: synthetic test data\n# below-target-kept: tiny test pools\n");
        aa.push_str(BANK_HEADER);
        aa.push('\n');
        for (i, n) in ["Ivan", "Pyotr", "Sergey", "Ilya"].iter().enumerate() {
            aa.push_str(&format!("given,m,{n},{n},,0,{},label\n", 40 - i * 5));
        }
        for (i, n) in ["Anna", "Olga", "Galina"].iter().enumerate() {
            aa.push_str(&format!("given,f,{n},{n},,0,{},label\n", 30 - i * 5));
        }
        for (i, n) in ["Petrov", "Popov", "Dostoevsky", "Shevchenko"]
            .iter()
            .enumerate()
        {
            aa.push_str(&format!("family,,{n},{n},,0,{},label\n", 50 - i * 5));
        }
        let mut bb = String::from("# below-target-kept: test\n");
        bb.push_str(BANK_HEADER);
        bb.push('\n');
        bb.push_str("given,m,건희,Gonhi,,0,10,translit\ngiven,f,지우,Jiu,,0,10,translit\nfamily,,윤,Yun,,0,10,translit\nfamily,,김,Kim,,0,9,translit\n");
        let mut cc = String::from(BANK_HEADER);
        cc.push_str("\ngiven,m,Tom,Tom,,0,1,native\ngiven,f,Ann,Ann,,0,1,native\nfamily,,Smith,Smith,,0,1,native\n");
        RealNameBank::from_texts(conv, &[("aa", &aa), ("bb", &bb), ("cc", &cc)]).unwrap()
    }

    #[test]
    fn loads_and_excludes_short_unmarked_cultures() {
        let b = sample_bank();
        let codes: Vec<&str> = b.cultures().iter().map(|c| c.as_str()).collect();
        assert_eq!(codes, vec!["aa", "bb"]); // cc is short and not marked below-target-kept
        assert!(
            b.culture(&CultureCode::new("cc").unwrap())
                .unwrap()
                .excluded
        );
        assert!(b
            .validate()
            .iter()
            .any(|i| matches!(i, BankIssue::Excluded { culture } if culture == "cc")));
        assert!(b
            .validate()
            .iter()
            .any(|i| matches!(i, BankIssue::OverShare { .. })));
    }

    #[test]
    fn feminine_surname_src_follows_the_display() {
        // B2: native spelling in another script gets its own rule, so the whole src is feminine too.
        let conv = r#"{"cultures": [{"code": "dd", "order": "given_family",
            "feminine_surname": [{"ending": "ov", "replace": "ova"}],
            "feminine_surname_src": [{"ending": "ов", "replace": "ова"}]}]}"#;
        let csv = format!(
            "# below-target-kept: t\n{BANK_HEADER}\ngiven,m,Иван,Ivan,,0,5,label\ngiven,f,Анна,Anna,,0,5,label\nfamily,,Петров,Petrov,,0,5,label\n"
        );
        let b = RealNameBank::from_texts(conv, &[("dd", &csv)]).unwrap();
        let dd = CultureCode::new("dd").unwrap();
        let d = b.person(WorldSeed(1), &dd, "k", Sex::F, None).unwrap();
        assert_eq!(d.display, "Anna Petrova");
        assert_eq!(d.src, "Анна Петрова");
        let fam = &d.parts[1].draft;
        let lex = fam.lexeme.as_ref().unwrap();
        assert_eq!(
            (lex.src.as_str(), lex.display.as_str()),
            ("Петров", "Petrov")
        );
        let m = b.person(WorldSeed(1), &dd, "k", Sex::M, None).unwrap();
        assert_eq!(m.src, "Иван Петров");
        assert!(m.parts[1].draft.lexeme.is_none());
        // Without src rules the display rules apply to src (same script).
        assert_eq!(b.surname_src_form("Petrov", Sex::F, &dd), "Petrov");
        let s = sample_bank();
        let aa = CultureCode::new("aa").unwrap();
        assert_eq!(s.surname_src_form("Petrov", Sex::F, &aa), "Petrova");
    }

    #[test]
    fn suffix_rules() {
        let b = sample_bank();
        let aa = CultureCode::new("aa").unwrap();
        assert_eq!(b.surname_form("Petrov", Sex::F, &aa), "Petrova");
        assert_eq!(b.surname_form("Dostoevsky", Sex::F, &aa), "Dostoevska");
        assert_eq!(b.surname_form("Shevchenko", Sex::F, &aa), "Shevchenko");
        assert_eq!(b.surname_form("Petrov", Sex::M, &aa), "Petrov");
        assert_eq!(
            b.patronymic("Ivan", Sex::M, &aa).as_deref(),
            Some("Ivanovich")
        );
        assert_eq!(
            b.patronymic("Ivan", Sex::F, &aa).as_deref(),
            Some("Ivanovna")
        );
        assert_eq!(
            b.patronymic("Sergey", Sex::M, &aa).as_deref(),
            Some("Sergeyevich")
        );
        assert_eq!(
            b.patronymic("Ilya", Sex::F, &aa).as_deref(),
            Some("Ilyinichna")
        );
        assert_eq!(
            b.patronymic("Ivan", Sex::M, &CultureCode::new("bb").unwrap()),
            None
        );
    }

    #[test]
    fn persons_follow_conventions() {
        let b = sample_bank();
        let aa = CultureCode::new("aa").unwrap();
        let bb = CultureCode::new("bb").unwrap();
        for k in 0..30 {
            let key = format!("42-L0|person:{k}");
            let f = b.person(WorldSeed(42), &aa, &key, Sex::F, None).unwrap();
            assert_eq!(f.parts.len(), 3);
            assert_eq!(f.parts[1].role, PartRole::Patronymic);
            assert!(f.parts[1].draft.display.ends_with("na"));
            assert!(f
                .parts
                .iter()
                .all(|p| p.draft.gender == crate::key::Gender::F));
            let fam = &f.parts[2].draft;
            let base = fam
                .lexeme
                .as_ref()
                .map(|l| l.display.clone())
                .unwrap_or(fam.display.clone());
            assert_eq!(fam.display, b.surname_form(&base, Sex::F, &aa));
            assert_eq!(f, b.person(WorldSeed(42), &aa, &key, Sex::F, None).unwrap());
            let m = b.person(WorldSeed(42), &bb, &key, Sex::M, None).unwrap();
            assert_eq!(m.parts.len(), 2);
            assert_eq!(m.parts[0].role, PartRole::Family);
            assert_eq!(m.order, Some(NameOrder::FamilyGiven));
            assert!(!m.src.contains(' '));
        }
        let with_father = b
            .person(WorldSeed(42), &aa, "k", Sex::M, Some("Pyotr"))
            .unwrap();
        assert_eq!(with_father.parts[1].draft.display, "Pyotrovich");
    }

    #[test]
    fn lineage_override_and_lookup() {
        let b = sample_bank();
        let aa = CultureCode::new("aa").unwrap();
        let d = b
            .person(WorldSeed(1), &aa, "x", Sex::F, Some("Ivan"))
            .unwrap();
        let o = b.with_lineage(&d, &aa, Sex::F, "Popov").unwrap();
        assert!(o.display.ends_with("Popova"));
        assert!(matches!(
            b.with_lineage(&d, &aa, Sex::F, "Popova"),
            Err(NameError::SurnameNotInBank { .. })
        ));
        assert!(matches!(
            b.with_lineage(&d, &aa, Sex::F, "Nobody"),
            Err(NameError::SurnameNotInBank { .. })
        ));
        assert_eq!(
            b.family_of("Anna Ivanovna Popova", &aa).as_deref(),
            Some("Popov")
        );
        assert_eq!(
            b.family_of("Yun Gonhi", &CultureCode::new("bb").unwrap())
                .as_deref(),
            Some("Yun")
        );
        assert_eq!(
            b.culture_of_name("Olga Petrova")
                .map(|c| c.to_string())
                .as_deref(),
            Some("aa")
        );
        assert_eq!(
            b.culture_of_name("Kim Jiu")
                .map(|c| c.to_string())
                .as_deref(),
            Some("bb")
        );
        assert_eq!(b.culture_of_name("Tavrisk Keladovich"), None);
        assert_eq!(b.culture_of_name(""), None);
    }

    #[test]
    fn culture_for_is_deterministic() {
        let b = sample_bank();
        let a: Vec<_> = (0..20).map(|k| b.culture_for(WorldSeed(42), k)).collect();
        let c: Vec<_> = (0..20).map(|k| b.culture_for(WorldSeed(42), k)).collect();
        assert_eq!(a, c);
        assert!(a.iter().all(|x| x.is_some()));
        let set: std::collections::BTreeSet<_> = a.into_iter().flatten().collect();
        assert_eq!(set.len(), 2);
    }

    #[test]
    fn bad_data_is_reported() {
        let conv = r#"{"cultures": [{"code": "aa", "order": "given_family"}]}"#;
        let bad = format!("{BANK_HEADER}\ngiven,x,A,A,,0,1,label\n");
        assert!(matches!(
            RealNameBank::from_texts(conv, &[("aa", &bad)]),
            Err(NameError::BankData { line: 2, .. })
        ));
        assert!(RealNameBank::from_texts(conv, &[("aa", "nope\n")]).is_err());
        assert!(CultureCode::new("EN").is_err());
    }
}
