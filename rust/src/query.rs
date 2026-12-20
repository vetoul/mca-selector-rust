use crate::{
    region::Reader,
    selection::{Mask, Region, Selection},
    world::World,
};
use anyhow::{Context, Result, bail, ensure};
use fastnbt::Value;
use rayon::prelude::*;
use serde::Deserialize;
use std::{collections::HashSet, path::Path};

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
    Circle(bool, Vec<(i32, i32, i32)>),
    Selection(bool, Selection),
}
enum Expr {
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
    Test(Test),
}

pub struct Query {
    expr: Expr,
    fields: bool,
    full: bool,
    entities: bool,
    method: bool,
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
            Expr::Test(self.predicate()?)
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
            "palette" | "biome" | "status" | "entities" | "structures" => {
                ensure!(
                    matches!(op, Op::Eq | Op::Ne | Op::All | Op::None | Op::Any),
                    "invalid text comparison"
                );
                let names: Vec<_> = value
                    .split(',')
                    .map(|n| short(n.trim().trim_matches('\'')).to_owned())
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
    root: Option<Value>,
    entities: Option<Value>,
    world: &'a World,
}
impl Record<'_> {
    fn body(&self) -> Option<&Value> {
        self.root.as_ref().map(|r| get(r, "Level").unwrap_or(r))
    }
    fn entries(&self) -> &[Value] {
        list(
            self.entities
                .as_ref()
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
            "structures" => {
                if let Some(Value::Compound(starts)) = get(body, "structures")
                    .or_else(|| get(body, "Structures"))
                    .and_then(|s| get(s, "starts").or_else(|| get(s, "Starts")))
                {
                    for (k, v) in starts {
                        if get(v, "id").and_then(Value::as_str) != Some("INVALID") {
                            out.insert(short(k));
                        }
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
                        if let Some(name) = get(entry, "Name").unwrap_or(entry).as_str() {
                            out.insert(short(name));
                        }
                    }
                }
            }
        }
        out
    }
}
impl Expr {
    fn matches(&self, r: &Record) -> bool {
        match self {
            Expr::And(a, b) => a.matches(r) && b.matches(r),
            Expr::Or(a, b) => a.matches(r) || b.matches(r),
            Expr::Not(a) => !a.matches(r),
            Expr::Test(t) => match t {
                Test::Number(field, op, v) => op.compare(r.number(field), *v),
                Test::Circle(on, circles) => {
                    *on == circles.iter().any(|&(x, z, d)| {
                        (x as i128 - r.x as i128).pow(2) + (z as i128 - r.z as i128).pow(2)
                            <= (10 * d as i128 + 3).pow(2) / 100
                    })
                }
                Test::Selection(on, sel) => *on == sel.contains(r.x, r.z),
                Test::Names(field, op, wanted) => {
                    let found = r.names(field);
                    let has = |s: &String| found.contains(s.as_str());
                    match op {
                        Op::All => wanted.iter().all(has),
                        Op::None => !wanted.iter().all(has),
                        Op::Any => wanted.iter().any(has),
                        Op::Eq | Op::Ne => {
                            (*op == Op::Eq)
                                == (found.len() == wanted.len() && wanted.iter().all(has))
                        }
                        _ => false,
                    }
                }
            },
        }
    }
    fn needs(&self, fields: &mut HashSet<String>) {
        match self {
            Self::And(a, b) | Self::Or(a, b) => {
                a.needs(fields);
                b.needs(fields);
            }
            Self::Not(a) => a.needs(fields),
            Self::Test(Test::Number(s, ..) | Test::Names(s, ..)) => {
                fields.insert(s.clone());
            }
            _ => {}
        }
    }
}

impl Query {
    pub fn parse(s: &str) -> Result<Self> {
        let mut p = Parser {
            words: tokenize(s)?.into_iter().peekable(),
        };
        let expr = p.expr(0)?;
        ensure!(p.words.next().is_none(), "unexpected trailing query text");
        let mut keys = HashSet::new();
        expr.needs(&mut keys);
        let full = keys.iter().any(|k| {
            matches!(
                k.as_str(),
                "palette"
                    | "biome"
                    | "structures"
                    | "entities"
                    | "#entities"
                    | "#tileentities"
                    | "#protoentities"
            )
        });
        let fields = keys.iter().any(|k| {
            !matches!(
                k.as_str(),
                "timestamp"
                    | "compression"
                    | "palette"
                    | "biome"
                    | "structures"
                    | "entities"
                    | "#entities"
                    | "#tileentities"
                    | "#protoentities"
            )
        });
        Ok(Self {
            expr,
            fields,
            full,
            entities: keys.contains("entities") || keys.contains("#entities"),
            method: keys.contains("compression"),
        })
    }
    pub fn run(&self, world: &World, limit: Option<&Selection>) -> Result<Selection> {
        let hits = world
            .regions
            .par_iter()
            .map(|(&pos, &mask)| -> Result<_> {
                let mask = limit.map_or(mask, |l| mask.intersect(l.mask(pos)));
                if mask.is_empty() {
                    return Ok((pos, mask));
                }
                let mut region = Reader::open(&world.root.join("region"), pos)?;
                let dir = world.root.join("entities");
                let mut entities = if self.entities && dir.join(pos.name()).try_exists()? {
                    Some(Reader::open(&dir, pos)?)
                } else {
                    None
                };
                let mut selected = Mask::default();
                let (mut buf, mut nbt) = (Vec::new(), Vec::new());
                for i in mask.indices() {
                    let (x, z) = pos.chunk(i);
                    let method = if self.fields || self.full {
                        region
                            .decode(i, &mut buf, &mut nbt)
                            .with_context(|| format!("chunk {x},{z}"))?
                    } else if self.method {
                        region.raw(i, &mut buf)?
                    } else {
                        0
                    };
                    let mut rec = Record {
                        x,
                        z,
                        stamp: region.slots[i].timestamp,
                        method,
                        world,
                        fields: if self.fields {
                            fastnbt::from_bytes(&nbt)?
                        } else {
                            Fields::default()
                        },
                        root: if self.full {
                            Some(fastnbt::from_bytes(&nbt)?)
                        } else {
                            None
                        },
                        entities: None,
                    };
                    if let Some(e) = entities.as_mut().filter(|e| e.mask.contains(i)) {
                        e.decode(i, &mut buf, &mut nbt)?;
                        rec.entities = Some(fastnbt::from_bytes(&nbt)?);
                    }
                    if self.expr.matches(&rec) {
                        selected.set(i, true);
                    }
                }
                Ok((pos, selected))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Selection {
            regions: hits.into_iter().filter(|(_, m)| !m.is_empty()).collect(),
            inverted: false,
        })
    }
}
