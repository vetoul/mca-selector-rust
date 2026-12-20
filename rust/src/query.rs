use crate::script::{self, Program};
use crate::{
    region::Reader,
    selection::{Mask, Region, Selection},
    world::World,
};
use anyhow::{Context, Result, bail, ensure};
use fastnbt::Value;
use rayon::prelude::*;
use serde::Deserialize;
use std::sync::Arc;
use std::{
    collections::HashSet,
    path::Path,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

/// One scan per progress handle. Cancellation discards the entire partial result.
#[derive(Default)]
pub struct Progress {
    stopped: AtomicBool,
    finished: AtomicUsize,
}
impl Progress {
    pub(crate) fn finish_region(&self) {
        self.finished.fetch_add(1, Ordering::Relaxed);
    }
    pub fn cancel(&self) {
        self.stopped.store(true, Ordering::Relaxed);
    }
    pub fn cancelled(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }
    pub fn completed(&self) -> usize {
        self.finished.load(Ordering::Relaxed)
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
#[allow(non_snake_case)]
struct Fields {
    DataVersion: i32,
    InhabitedTime: i64,
    LastUpdate: i64,
    LightPopulated: i8,
    xPos: Option<i32>,
    yPos: Option<i32>,
    zPos: Option<i32>,
    Status: Option<String>,
    Level: Option<Box<Fields>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Op {
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
    All,
    None,
    Any,
}
impl Op {
    fn names(
        self,
        wanted: &[String],
        has: impl Fn(&String) -> bool,
        covered: impl FnOnce() -> bool,
    ) -> bool {
        match self {
            Op::All => wanted.iter().all(has),
            Op::None => !wanted.iter().all(has),
            Op::Any => wanted.iter().any(has),
            Op::Eq | Op::Ne => (self == Op::Eq) == (wanted.iter().all(has) && covered()),
            _ => false,
        }
    }
    fn compare(self, l: i64, r: i64) -> bool {
        match self {
            Self::Eq => l == r,
            Self::Ne => l != r,
            Self::Lt => l < r,
            Self::Gt => l > r,
            Self::Le => l <= r,
            Self::Ge => l >= r,
            _ => false,
        }
    }
}

enum Test {
    Number(String, Op, i64),
    Names(String, Op, Vec<String>),
    Custom(bool, Box<Program>),
    Circle(bool, Vec<(i32, i32, i32)>),
    Selection(bool, Selection),
}
enum Expr {
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
    Test(Phase, Test),
}

#[derive(Clone, Copy, PartialOrd, PartialEq)]
enum Phase {
    Position,
    Header,
    Metadata,
    Structures,
    Full,
}
#[derive(Default)]
struct Needs {
    positions: bool,
    timestamps: bool,
    method: bool,
    fields: bool,
    references: bool,
    starts: bool,
    full: bool,
    entities: bool,
    poi: bool,
    palette: bool,
    biomes: bool,
}
pub struct Query {
    expr: Expr,
    needs: Needs,
}

fn tokenize(s: &str) -> Result<Vec<String>> {
    let mut p = s.chars().peekable();
    let mut tokens = Vec::new();
    while let Some(c) = p.next() {
        if c.is_whitespace() {
            continue;
        }
        let mut token = String::new();
        if c == '"' {
            loop {
                match p.next() {
                    Some('"') => break,
                    Some('\\') if p.peek() == Some(&'"') => token.push(p.next().unwrap()),
                    Some(c) => token.push(c),
                    None => bail!("unterminated quote"),
                }
            }
        } else {
            token.push(c);
            if "<>!".contains(c) && p.peek() == Some(&'=') {
                token.push(p.next().unwrap());
            } else if !"()=<>".contains(c) {
                while p
                    .peek()
                    .is_some_and(|c| !c.is_whitespace() && !"()=<>!\"".contains(*c))
                {
                    token.push(p.next().unwrap());
                }
            }
        }
        tokens.push(token);
        ensure!(tokens.len() <= 512, "query too long");
    }
    Ok(tokens)
}

struct Parser {
    words: std::iter::Peekable<std::vec::IntoIter<String>>,
}
impl Parser {
    fn take(&mut self) -> Result<String> {
        self.words.next().context("incomplete filter")
    }
    fn eat(&mut self, s: &str) -> bool {
        if self.words.peek().is_some_and(|t| t.eq_ignore_ascii_case(s)) {
            self.words.next();
            true
        } else {
            false
        }
    }
    fn expr(&mut self, min: u8) -> Result<Expr> {
        let mut left = if self.eat("!") || self.eat("not") {
            Expr::Not(Box::new(self.expr(3)?))
        } else if self.eat("(") {
            let e = self.expr(0)?;
            ensure!(self.eat(")"), "expected closing parenthesis");
            e
        } else {
            let test = self.predicate()?;
            Expr::Test(test.phase(), test)
        };
        loop {
            if min <= 2 && self.eat("AND") {
                left = Expr::And(Box::new(left), Box::new(self.expr(3)?))
            } else if min <= 1 && self.eat("OR") {
                left = Expr::Or(Box::new(left), Box::new(self.expr(2)?))
            } else {
                break;
            }
        }
        Ok(left)
    }
    fn predicate(&mut self) -> Result<Test> {
        let field = self.take()?.to_ascii_lowercase();
        let op = match self.take()?.to_ascii_lowercase().as_str() {
            "=" => Op::Eq,
            "!=" | "≠" => Op::Ne,
            "<" => Op::Lt,
            ">" => Op::Gt,
            "<=" | "≤" => Op::Le,
            ">=" | "≥" => Op::Ge,
            "contains" | "⊃" => Op::All,
            "!contains" | "⊅" => Op::None,
            "intersects" | "∩" => Op::Any,
            s => bail!("invalid comparator {s}"),
        };
        let value = self.take()?;
        let contains = matches!(op, Op::All | Op::None);
        match field.as_str() {
            "custom" => {
                ensure!(matches!(op, Op::Eq | Op::Ne), "Custom expects = or !=");
                Ok(Test::Custom(
                    op == Op::Eq,
                    Box::new(Program::compile(&value)?),
                ))
            }
            "circle" => {
                ensure!(contains, "Circle expects contains or !contains");
                let mut circles = Vec::new();
                for spec in value.split(',') {
                    let v = spec
                        .split(';')
                        .map(|n| n.trim().parse::<i32>())
                        .collect::<Result<Vec<_>, _>>()?;
                    ensure!(v.len() == 3 && v[2] >= 0, "expected x;z;radius");
                    circles.push((v[0], v[1], v[2]));
                }
                Ok(Test::Circle(op == Op::All, circles))
            }
            "playerlocation" | "playerspawn" => {
                ensure!(contains, "Player filters expect contains or !contains");
                Ok(Test::Selection(
                    op == Op::All,
                    crate::players::load(&value, field == "playerspawn")?,
                ))
            }
            "selection" => {
                ensure!(contains, "Selection expects contains or !contains");
                Ok(Test::Selection(
                    op == Op::All,
                    Selection::load(Path::new(&value))?,
                ))
            }
            "palette" | "biome" | "status" | "entities" | "structures" | "structurestarts" => {
                ensure!(
                    matches!(op, Op::Eq | Op::Ne | Op::All | Op::None | Op::Any),
                    "invalid text comparison"
                );
                let names: Vec<_> = value
                    .split(',')
                    .map(|n| {
                        let value = short(n.trim().trim_matches('\''));
                        if matches!(field.as_str(), "structures" | "structurestarts") {
                            crate::structures::canonical(value)
                        } else {
                            value.to_owned()
                        }
                    })
                    .collect();
                ensure!(names.iter().all(|n| !n.is_empty()), "empty name");
                Ok(Test::Names(field, op, names))
            }
            "inhabitedtime" | "lastupdate" | "dataversion" | "timestamp" | "xpos" | "ypos"
            | "zpos" | "lightpopulated" | "compression" | "#tileentities" | "#entities"
            | "#protoentities" | "border" => {
                ensure!(!contains && op != Op::Any, "invalid numeric comparison");
                let number = match field.as_str() {
                    "inhabitedtime" | "lastupdate" => duration(&value)?,
                    "compression" => compression(&value)?,
                    "timestamp" => timestamp(&value)?,
                    _ => value.parse().context("expected an integer")?,
                };
                Ok(Test::Number(field, op, number))
            }
            _ => bail!("unknown filter {field}"),
        }
    }
}
pub(crate) fn timestamp(input: &str) -> Result<i64> {
    use jiff::{
        civil::{Date, Time},
        tz::TimeZone,
    };
    let input = input.trim();
    if let Ok(n) = input.parse::<i64>() {
        return Ok(n);
    }
    let (day, clock) = input.split_once(' ').unwrap_or((input, "00"));
    let date = Date::strptime("%Y-%m-%d", day)?;
    let format = match clock.len() {
        2 => "%H",
        5 => "%H:%M",
        8 => "%H:%M:%S",
        _ => bail!("expected YYYY-MM-DD HH:MM:SS or epoch seconds"),
    };
    let time = Time::strptime(format, clock)?;
    Ok(date
        .to_datetime(time)
        .to_zoned(TimeZone::system())?
        .timestamp()
        .as_second())
}

pub(crate) fn duration(s: &str) -> Result<i64> {
    if let Ok(n) = s.parse() {
        return Ok(n);
    }
    let mut terms = s.split_whitespace();
    let mut ticks = 0i64;
    ensure!(!s.trim().is_empty(), "missing duration");
    while let Some(amount) = terms.next() {
        let n = amount.parse::<i64>()?;
        let seconds = match terms
            .next()
            .context("missing time unit")?
            .trim_end_matches('s')
        {
            "second" => 1,
            "minute" => 60,
            "hour" => 3600,
            "day" => 86400,
            "week" => 604800,
            "month" => 2592000,
            "year" => 31536000,
            _ => bail!("invalid time unit"),
        };
        ticks = n
            .checked_mul(seconds * 20)
            .and_then(|v| ticks.checked_add(v))
            .context("duration overflow")?;
    }
    Ok(ticks)
}
pub(crate) fn compression(v: &str) -> Result<i64> {
    if let Ok(i) = v.parse::<i8>() {
        return Ok(i.into());
    }
    let upper = v.to_ascii_uppercase();
    let n = match upper.trim_end_matches("_EXT") {
        "GZIP" => 1,
        "ZLIB" => 2,
        "UNCOMPRESSED" => 3,
        "LZ4" => 4,
        _ => bail!("unknown codec"),
    };
    Ok(if upper.ends_with("_EXT") { n - 128 } else { n })
}
fn short(s: &str) -> &str {
    s.strip_prefix("minecraft:").unwrap_or(s)
}
pub fn get<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
    match node {
        Value::Compound(map) => map.get(key),
        _ => None,
    }
}
fn list(v: Option<&Value>) -> &[Value] {
    match v {
        Some(Value::List(a)) => a,
        _ => &[],
    }
}
struct Record<'a> {
    x: i32,
    z: i32,
    stamp: u32,
    method: u8,
    fields: Fields,
    root: Option<Arc<Value>>,
    entities: Option<Arc<Value>>,
    poi: Option<Arc<Value>>,
    references: HashSet<String>,
    starts: Vec<String>,
    legacy_blocks: Option<HashSet<u16>>,
    legacy_biomes: Option<HashSet<i32>>,
    world: &'a World,
}
impl Record<'_> {
    fn body(&self) -> Option<&Value> {
        self.root.as_deref().map(|r| get(r, "Level").unwrap_or(r))
    }
    fn entries(&self) -> &[Value] {
        list(
            self.entities
                .as_deref()
                .or_else(|| self.body())
                .and_then(|r| get(r, "Entities")),
        )
    }
    fn number(&self, name: &str) -> i64 {
        let f = self.fields.Level.as_deref().unwrap_or(&self.fields);
        match name {
            "timestamp" => self.stamp.into(),
            "compression" => self.method as i8 as i64,
            "inhabitedtime" => f.InhabitedTime,
            "lastupdate" => f.LastUpdate,
            "dataversion" => self.fields.DataVersion.into(),
            "lightpopulated" => f.LightPopulated.into(),
            "xpos" => f.xPos.unwrap_or(self.x).into(),
            "zpos" => f.zPos.unwrap_or(self.z).into(),
            "ypos" => f.yPos.unwrap_or_default().into(),
            "#entities" => self.entries().len() as i64,
            "#tileentities" => list(
                self.body()
                    .and_then(|r| get(r, "block_entities").or_else(|| get(r, "TileEntities"))),
            )
            .len() as i64,
            "#protoentities" => list(self.body().and_then(|r| get(r, "entities"))).len() as i64,
            "border" => {
                if !f.Status.as_deref().is_some_and(|s| short(s) == "full") {
                    return 9;
                }
                let mut empty = 0;
                for z in self.z - 1..=self.z + 1 {
                    for x in self.x - 1..=self.x + 1 {
                        let (r, i) = Region::at(x, z);
                        if !self.world.regions.get(&r).is_some_and(|m| m.contains(i)) {
                            empty += 1;
                        }
                    }
                }
                empty
            }
            _ => unreachable!(),
        }
    }
    fn names(&self, field: &str) -> HashSet<&str> {
        let mut out = HashSet::new();
        if field == "status" {
            let f = self.fields.Level.as_deref().unwrap_or(&self.fields);
            if let Some(s) = f.Status.as_deref() {
                out.insert(short(s));
            }
            return out;
        }
        let Some(body) = self.body() else { return out };
        match field {
            "entities" => {
                for e in self.entries() {
                    if let Some(id) = get(e, "id").and_then(Value::as_str) {
                        out.insert(short(id));
                    }
                }
            }
            _ => {
                for section in list(get(body, "sections").or_else(|| get(body, "Sections"))) {
                    let entries = if field == "biome" {
                        get(section, "biomes").and_then(|b| get(b, "palette"))
                    } else {
                        get(section, "block_states")
                            .and_then(|b| get(b, "palette"))
                            .or_else(|| get(section, "Palette"))
                    };
                    for entry in list(entries) {
                        if let Some(name) = crate::blocks::name(entry) {
                            out.insert(short(name));
                        }
                    }
                }
            }
        }
        out
    }
}
impl Test {
    fn phase(&self) -> Phase {
        match self {
            Self::Selection(..) | Self::Circle(..) => Phase::Position,
            Self::Number(s, ..) if s == "timestamp" => Phase::Header,
            Self::Custom(..) => Phase::Full,
            Self::Number(s, ..) if s.starts_with('#') => Phase::Full,
            Self::Names(s, ..) if matches!(s.as_str(), "structures" | "structurestarts") => {
                Phase::Structures
            }
            Self::Names(s, ..) if s != "status" => Phase::Full,
            _ => Phase::Metadata,
        }
    }
    fn position(&self, x: i32, z: i32) -> bool {
        match self {
            Test::Circle(on, circles) => {
                *on == circles.iter().any(|&(a, b, d)| {
                    (x as i128 - a as i128).pow(2) + (z as i128 - b as i128).pow(2)
                        <= (10 * d as i128 + 3).pow(2) / 100
                })
            }
            Test::Selection(on, sel) => *on == sel.contains(x, z),
            _ => unreachable!("not a positional filter"),
        }
    }
    fn matches(&self, r: &Record) -> bool {
        match self {
            Test::Custom(..) => unreachable!("script evaluation is fallible"),
            Test::Number(field, op, v) => op.compare(r.number(field), *v),
            Test::Circle(..) | Test::Selection(..) => self.position(r.x, r.z),
            Test::Names(field, op, wanted) => {
                if field == "structures" {
                    return op.names(
                        wanted,
                        |s| r.references.contains(s),
                        || r.references.iter().all(|n| wanted.contains(n)),
                    );
                }
                if field == "structurestarts" {
                    return op.names(
                        wanted,
                        |s| r.starts.contains(s),
                        || r.starts.iter().all(|n| wanted.contains(n)),
                    );
                }
                if field == "palette"
                    && let Some(found) = &r.legacy_blocks
                {
                    return op.names(
                        wanted,
                        |s| crate::legacy::variants(s).iter().any(|v| found.contains(v)),
                        || {
                            found.iter().all(|v| {
                                wanted
                                    .iter()
                                    .any(|s| crate::legacy::variants(s).contains(v))
                            })
                        },
                    );
                }
                if field == "biome"
                    && let Some(found) = &r.legacy_biomes
                {
                    return op.names(
                        wanted,
                        |s| crate::legacy::biome_id(s).is_some_and(|id| found.contains(&id)),
                        || {
                            found.iter().all(|&id| {
                                wanted
                                    .iter()
                                    .any(|s| crate::legacy::biome_id(s) == Some(id))
                            })
                        },
                    );
                }
                let found = r.names(field);
                op.names(
                    wanted,
                    |s| {
                        if field == "biome"
                            && let Ok(id) = s.parse::<i32>()
                        {
                            return crate::legacy::biome_name(id)
                                .is_some_and(|name| found.contains(name));
                        }
                        found.contains(s.as_str())
                    },
                    || found.len() == wanted.len(),
                )
            }
        }
    }
}
impl Expr {
    /// Java's selection CSV can include unused slots. Missing NBT fields
    /// such as xPos have no numeric value, even for a != comparison.
    fn vacant(&self, x: i32, z: i32) -> bool {
        match self {
            Self::Not(a) => !a.vacant(x, z),
            Self::And(a, b) => a.vacant(x, z) && b.vacant(x, z),
            Self::Or(a, b) => a.vacant(x, z) || b.vacant(x, z),
            Self::Test(_, test) => match test {
                Test::Custom(..) => false,
                Test::Names(_, op, _) => matches!(op, Op::Ne | Op::None),
                Test::Number(field, op, value) => match field.as_str() {
                    "border" => op.compare(9, *value),
                    "inhabitedtime" | "lastupdate" | "lightpopulated" | "#entities"
                    | "#tileentities" | "#protoentities" => op.compare(0, *value),
                    _ => false,
                },
                Test::Circle(..) | Test::Selection(..) => test.position(x, z),
            },
        }
    }
    /// None means the result depends on data we have not read yet. Either
    /// operand may decide AND or OR, regardless of the user's clause order.
    fn evaluate(&self, r: &Record, available: Phase) -> Result<Option<bool>> {
        Ok(match self {
            Self::Test(required, _) if *required > available => None,
            Self::Test(_, Test::Custom(on, program)) => Some(
                *on == program.test(
                    r.root.as_ref().context("Missing script input")?,
                    r.entities.as_ref(),
                    r.poi.as_ref(),
                    (r.x, r.z),
                )?,
            ),
            Self::Test(_, test) => Some(test.matches(r)),
            Self::Not(a) => a.evaluate(r, available)?.map(|v| !v),
            Self::And(a, b) => match a.evaluate(r, available)? {
                Some(false) => Some(false),
                Some(true) => b.evaluate(r, available)?,
                None => b.evaluate(r, available)?.filter(|v| !*v),
            },
            Self::Or(a, b) => match a.evaluate(r, available)? {
                Some(true) => Some(true),
                Some(false) => b.evaluate(r, available)?,
                None => b.evaluate(r, available)?.filter(|v| *v),
            },
        })
    }
    fn needs(&self, n: &mut Needs) {
        match self {
            Self::And(a, b) | Self::Or(a, b) => {
                a.needs(n);
                b.needs(n);
            }
            Self::Not(a) => a.needs(n),
            Self::Test(Phase::Position, _) => n.positions = true,
            Self::Test(Phase::Header, _) => n.timestamps = true,
            Self::Test(Phase::Metadata, Test::Number(s, ..)) if s == "compression" => {
                n.method = true
            }
            Self::Test(Phase::Metadata, _) => n.fields = true,
            Self::Test(Phase::Structures, t) => {
                n.references |= matches!(t, Test::Names(s,..) if s=="structures");
                n.starts |= matches!(t, Test::Names(s,..) if s=="structurestarts");
            }
            Self::Test(Phase::Full, t) => {
                n.full = true;
                if let Test::Custom(_, program) = t {
                    n.entities |= program.mentions("entities");
                    n.poi |= program.mentions("poi");
                }
                n.palette |= matches!(t,Test::Names(k,..) if k=="palette");
                n.biomes |= matches!(t,Test::Names(k,..) if k=="biome");
                n.entities |= matches!(t,Test::Names(k,..)|Test::Number(k,..) if k=="entities"||k=="#entities");
            }
        }
    }
}

impl Query {
    pub fn parse(s: &str) -> Result<Self> {
        if let Some(text) = s.trim_start().strip_prefix("Script:") {
            let expr = Expr::Test(
                Phase::Full,
                Test::Custom(true, Box::new(Program::compile(text)?)),
            );
            let mut needs = Needs::default();
            expr.needs(&mut needs);
            return Ok(Self { expr, needs });
        }
        let mut p = Parser {
            words: tokenize(s)?.into_iter().peekable(),
        };
        let expr = p.expr(0)?;
        ensure!(p.words.next().is_none(), "unexpected trailing query text");
        let mut needs = Needs::default();
        expr.needs(&mut needs);
        Ok(Self { expr, needs })
    }
    pub fn run(&self, world: &World, limit: Option<&Selection>) -> Result<Selection> {
        self.run_inner(world, limit, false, None)
    }
    pub fn run_with_progress(
        &self,
        world: &World,
        limit: Option<&Selection>,
        progress: &Progress,
    ) -> Result<Selection> {
        self.run_inner(world, limit, false, Some(progress))
    }
    /// Include empty coordinates for interchange with Java selection files.
    /// Editing and rendering operate on present terrain only.
    pub fn select(&self, world: &World, limit: Option<&Selection>) -> Result<Selection> {
        self.run_inner(world, limit, true, None)
    }
    fn run_inner(
        &self,
        world: &World,
        limit: Option<&Selection>,
        all_slots: bool,
        progress: Option<&Progress>,
    ) -> Result<Selection> {
        let check = || -> Result<()> {
            ensure!(
                !progress.is_some_and(Progress::cancelled),
                "Filter cancelled"
            );
            Ok(())
        };
        check()?;
        let include_vacant = all_slots && (self.needs.positions || self.expr.vacant(0, 0));
        let hits = world
            .regions
            .par_iter()
            .map(|(&pos, &mask)| -> Result<_> {
                check()?;
                let within = limit.map_or(Mask::FULL, |l| l.mask(pos));
                let mut selected = Mask::default();
                if include_vacant && mask != Mask::FULL {
                    let vacant = within.intersect(mask.inverted());
                    if self.needs.positions {
                        for i in vacant.indices() {
                            let (x, z) = pos.chunk(i);
                            selected.set(i, self.expr.vacant(x, z));
                        }
                    } else {
                        selected = vacant;
                    }
                }
                let mask = mask.intersect(within);
                if mask.is_empty() {
                    return Ok((pos, selected));
                }
                let mut region = None;
                let mut sidecar = None;
                let mut poi_file = None;
                let (mut buf, mut nbt) = (Vec::new(), Vec::new());
                let n = &self.needs;
                for i in mask.indices() {
                    check()?;
                    let (x, z) = pos.chunk(i);
                    let mut rec = Record {
                        x,
                        z,
                        stamp: 0,
                        method: 0,
                        world,
                        fields: Fields::default(),
                        root: None,
                        entities: None,
                        poi: None,
                        references: HashSet::new(),
                        starts: Vec::new(),
                        legacy_blocks: None,
                        legacy_biomes: None,
                    };
                    if n.positions
                        && let Some(hit) = self.expr.evaluate(&rec, Phase::Position)?
                    {
                        selected.set(i, hit);
                        continue;
                    }
                    let file = match &mut region {
                        Some(file) => file,
                        None => region.insert(Reader::open(&world.layers.region, pos)?),
                    };
                    rec.stamp = file.slots[i].timestamp;
                    if n.timestamps
                        && let Some(hit) = self.expr.evaluate(&rec, Phase::Header)?
                    {
                        selected.set(i, hit);
                        continue;
                    }
                    let (method, bytes) = if n.fields || n.full || n.references || n.starts {
                        file.decode_view(i, &mut buf, &mut nbt)
                            .with_context(|| format!("chunk {x},{z}"))?
                    } else if n.method {
                        (file.raw(i, &mut buf)?, &[][..])
                    } else {
                        (0, &[][..])
                    };
                    rec.method = method;
                    if n.fields {
                        rec.fields = fastnbt::from_bytes(bytes)?;
                    }
                    if (n.fields || n.method)
                        && let Some(hit) = self.expr.evaluate(&rec, Phase::Metadata)?
                    {
                        selected.set(i, hit);
                        continue;
                    }
                    if n.references {
                        rec.references = crate::structures::references(bytes)?;
                    }
                    if n.starts {
                        rec.starts = crate::structures::starts(bytes)?;
                    }
                    if (n.starts || n.references)
                        && let Some(hit) = self.expr.evaluate(&rec, Phase::Structures)?
                    {
                        selected.set(i, hit);
                        continue;
                    }
                    rec.root = Some(Arc::new(fastnbt::from_bytes(bytes)?));
                    if n.palette
                        && let Some(body) = rec.body()
                    {
                        rec.legacy_blocks = crate::legacy::palette(body)
                            .with_context(|| format!("Palette in chunk {x},{z}"))?;
                    }
                    if n.biomes
                        && let Some(body) = rec.body()
                    {
                        rec.legacy_biomes = crate::legacy::biomes(body)
                            .with_context(|| format!("Biomes in chunk {x},{z}"))?;
                    }
                    if n.entities || n.poi {
                        for (name, needed, file, dst) in [
                            ("entities", n.entities, &mut sidecar, &mut rec.entities),
                            ("poi", n.poi, &mut poi_file, &mut rec.poi),
                        ] {
                            if !needed {
                                continue;
                            }
                            if file.is_none() {
                                *file = Some(script::sidecar(&world.layers, pos, name, true)?);
                            }
                            if let Some(Some(reader)) = file
                                && reader.mask.contains(i)
                            {
                                let (_, bytes) = reader.decode_view(i, &mut buf, &mut nbt)?;
                                *dst = Some(Arc::new(fastnbt::from_bytes(bytes)?));
                            }
                        }
                    }
                    selected.set(
                        i,
                        self.expr
                            .evaluate(&rec, Phase::Full)?
                            .context("incomplete filter evaluation")?,
                    );
                }
                Ok((pos, selected))
            })
            .inspect(|result| {
                if result.is_ok()
                    && let Some(state) = progress
                {
                    state.finish_region();
                }
            })
            .collect::<Result<Vec<_>>>()?;
        check()?;
        Ok(Selection {
            regions: hits.into_iter().filter(|(_, m)| !m.is_empty()).collect(),
            inverted: false,
        })
    }
}
