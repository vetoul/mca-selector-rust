use crate::entity_lists::{EntityLists, LiveSource};
use crate::nbt_wire::{Fields, StructureTags};
use crate::players::Sources;
pub use crate::players::has_player_files;
use crate::script::{self, Program};
use crate::{
    region::Reader,
    selection::{ChunkRect, Mask, Region, Selection},
    world::World,
};
use anyhow::{Context, Result, bail, ensure};
use fastnbt::Value;
use scan::{ScanInput, ScanWorld};
use std::sync::Arc;
use std::{
    collections::HashSet,
    path::Path,
    sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
};

/// One scan per progress handle. Cancellation discards the entire partial result.
#[derive(Default)]
pub struct Progress {
    pub(crate) groovy: crate::groovy::Interrupt,
    preview: Option<Box<preview::Preview>>,
    state: AtomicU8,
    regions: AtomicUsize,
    finished: AtomicUsize,
    indexed: AtomicBool,
    verified_regions: AtomicUsize,
}
impl Progress {
    const ACTIVE: u8 = 0;
    const CANCELLED: u8 = 1;
    const COMMITTED: u8 = 2;

    pub(crate) fn begin_regions(&self, count: usize) {
        self.regions.store(count, Ordering::Relaxed);
    }
    /// During a world open the incoming region count becomes known only
    /// after inventorying the files. The previous world's count is unrelated.
    pub fn total_regions(&self) -> usize {
        self.regions.load(Ordering::Relaxed)
    }
    pub(crate) fn finish_region(&self) {
        self.finished.fetch_add(1, Ordering::Release);
    }
    pub(crate) fn report_bytes(&self, bytes: u64, total: u64) {
        let percent = bytes.saturating_mul(100).checked_div(total).unwrap_or(100);
        self.finished
            .store(percent.min(100) as usize, Ordering::Relaxed);
    }
    pub fn cancel(&self) {
        if self.transition(Self::CANCELLED) {
            self.groovy.cancel();
        }
    }
    pub fn cancelled(&self) -> bool {
        self.state.load(Ordering::Relaxed) == Self::CANCELLED
    }
    pub fn cancellable(&self) -> bool {
        self.state.load(Ordering::Relaxed) == Self::ACTIVE
    }
    /// Claim the result before updating recent worlds. A cancellation that
    /// won the race must also prevent changes to the history database.
    pub fn commit(&self) -> bool {
        self.transition(Self::COMMITTED)
    }
    fn transition(&self, next: u8) -> bool {
        self.state
            .compare_exchange(Self::ACTIVE, next, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
    }
    /// Regions where verified metadata avoided a chunk read.
    pub fn verified_regions(&self) -> usize {
        self.verified_regions.load(Ordering::Relaxed)
    }
    pub fn used_index(&self) -> bool {
        self.indexed.load(Ordering::Relaxed)
    }
    /// Number of finished regions, or the percentage read for CSV loads.
    pub fn completed(&self) -> usize {
        self.finished.load(Ordering::Acquire)
    }
}

#[path = "query_biomes.rs"]
mod biomes;
#[path = "query_border.rs"]
mod border;
#[path = "query_columns.rs"]
mod columns;
#[path = "query_coordinates.rs"]
pub(crate) mod coordinates;
#[path = "palette_filter.rs"]
mod palette_filter;
#[path = "query_palettes.rs"]
mod palettes;
#[path = "query_positions.rs"]
mod positions;
pub use positions::{CoordinateQuery, CsvQuery};

#[path = "query_preview.rs"]
mod preview;
#[path = "query_scan.rs"]
mod scan;
pub use preview::MAX_PREVIEW_REGIONS;

#[path = "query_layers.rs"]
mod layers;
pub use layers::ChunkReadError;

#[path = "query_index.rs"]
mod index;
pub use index::FilterIndex;

#[path = "query_syntax.rs"]
pub mod syntax;
use syntax::{Op, Rule};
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
    Entities(Op, Box<palette_filter::PaletteSet>),
    Blocks(Op, Box<palette_filter::Blocks>),
    Biomes(Op, Box<biomes::Filter>),
    Stages(index::Stages),
    ExactStatus(bool, String),
    Custom {
        equal: bool,
        inline: bool,
        program: Box<Program>,
    },
    Circle(bool, Vec<(i32, i32, i32)>),
    Rectangle(bool, Vec<ChunkRect>),
    Selection(bool, Selection),
    Player(bool, Arc<Selection>),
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
    Compression,
    Metadata,
    Structures,
    Counts,
    Full,
}
#[derive(Default)]
struct Needs {
    positions: bool,
    stored_axes: bool,
    activity: bool,
    last_update: bool,
    light: bool,
    status: bool,
    data_version: bool,
    y_pos: bool,
    surrounded: Option<bool>,
    neighbors: bool,
    timestamps: bool,
    method: bool,
    layer_methods: bool,
    fields: bool,
    references: bool,
    starts: bool,
    script: bool,
    counts: bool,
    terrain_counts: bool,
    entities: bool,
    entity_names: bool,
    poi: bool,
    palettes: palettes::Projection,
}

/// Additional data to read if the earlier, cheaper tests are inconclusive.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Payload {
    None,
    Lists,
    Palettes(palettes::Lists),
    Full,
}

impl Needs {
    fn shared_columns(&self) -> bool {
        self.activity
            || self.last_update
            || self.status
            || self.data_version
            || self.y_pos
            || self.light
    }

    fn uses_layout(&self) -> bool {
        self.stored_axes || self.shared_columns()
    }

    fn scalar_metadata(&self) -> bool {
        self.fields
            && !self.method
            && !self.starts
            && !self.references
            && self.payload() == Payload::None
    }

    fn payload(&self) -> Payload {
        if self.script {
            return Payload::Full;
        }
        if self.palettes.needs_blocks() || self.palettes.biomes {
            return Payload::Palettes(if self.entity_names {
                palettes::Lists::Names
            } else if self.counts {
                palettes::Lists::Counts
            } else {
                palettes::Lists::Skip
            });
        }
        if self.counts || self.entity_names {
            Payload::Lists
        } else {
            Payload::None
        }
    }
}

pub struct Query {
    expr: Expr,
    needs: Needs,
}

impl Rule {
    fn compile(self, players: &mut Sources<'_>) -> Result<Expr> {
        Ok(match self {
            Rule::And(a, b) => {
                Expr::And(Box::new(a.compile(players)?), Box::new(b.compile(players)?))
            }
            Rule::Or(a, b) => {
                Expr::Or(Box::new(a.compile(players)?), Box::new(b.compile(players)?))
            }
            Rule::Not(inner) => Expr::Not(Box::new(inner.compile(players)?)),
            // Keep the operator editable, but use the same evaluation as
            // !(field intersects ...), including vacant slots and failed reads.
            Rule::Check(field, Op::Disjoint, value) => Expr::Not(Box::new(
                Rule::Check(field, Op::Any, value).compile(players)?,
            )),
            Rule::Check(field, op, value) => {
                let test = Test::compile(field.name.to_ascii_lowercase(), op, value, players)
                    .map_err(|err| match field.name {
                        "Circle" | "Rectangle" | "Timestamp" | "InhabitedTime" | "LastUpdate"
                        | "Compression" => err.context(syntax::FilterInput::Value(field, op)),
                        _ => err,
                    })?;
                Expr::Test(test.phase(), test)
            }
        })
    }
}

#[path = "query_names.rs"]
mod names;
pub use names::{UnknownFilterName, block_choices, entity_choices, structure_choices};

fn coordinates<const N: usize>(spec: &str, expected: &'static str) -> Result<[i32; N]> {
    let mut parts = spec.split(';');
    let mut numbers = [0; N];
    for number in &mut numbers {
        *number = parts
            .next()
            .context(expected)?
            .trim()
            .parse()
            .context(expected)?;
    }
    ensure!(parts.next().is_none(), expected);
    Ok(numbers)
}

impl Test {
    fn compile(field: String, op: Op, value: String, players: &mut Sources<'_>) -> Result<Self> {
        match field.as_str() {
            "custom" => Ok(Test::Custom {
                equal: op == Op::Eq,
                inline: true,
                program: Box::new(Program::compile(&value)?),
            }),
            "circle" => {
                let mut circles = Vec::new();
                for spec in value.split(',') {
                    let [x, z, radius] = coordinates(spec, "expected x;z;radius")?;
                    ensure!(radius >= 0, "expected x;z;radius");
                    circles.push((x, z, radius));
                }
                Ok(Test::Circle(op == Op::All, circles))
            }
            "rectangle" => {
                let mut rectangles = Vec::new();
                for spec in value.split(',') {
                    let [x0, z0, x1, z1] = coordinates(spec, "expected x1;z1;x2;z2")?;
                    rectangles.push(ChunkRect::new(x0, z0, x1, z1));
                }
                Ok(Test::Rectangle(op == Op::All, rectangles))
            }
            "playerlocation" | "playerspawn" => Ok(Test::Player(
                op == Op::All,
                players.load(value, field == "playerspawn")?,
            )),
            "selection" => Ok(Test::Selection(
                op == Op::Eq,
                Selection::load(Path::new(&value))?,
            )),
            "status" if matches!(op, Op::Eq | Op::Ne) => {
                ensure!(
                    !value.contains(','),
                    "Compare one status at a time. Join exclusions with AND.   ·   Status != full AND Status != empty"
                );
                let name = value.trim();
                let exact = names::parse(&field, name)?;
                if name.starts_with('\'') {
                    return Ok(match index::Stages::single(op, exact, true) {
                        Some(stages) => Test::Stages(stages),
                        None => Test::ExactStatus(op == Op::Eq, exact.to_owned()),
                    });
                }
                let name = short(name);
                Ok(match index::Stages::single(op, name, false) {
                    Some(stages) => Test::Stages(stages),
                    None => Test::Names(field, op, vec![name.to_owned()]),
                })
            }
            "structures" | "structurestarts" => {
                let names = value
                    .split(',')
                    .map(|item| names::parse(&field, item).map(crate::structures::canonical))
                    .collect::<Result<_>>()?;
                Ok(Test::Names(field, op, names))
            }
            "palette" | "entities" | "biome" => {
                let names = value
                    .split(',')
                    .map(|item| names::saved_id(&field, item))
                    .collect::<Result<Vec<_>>>()?;
                if field == "biome" {
                    Ok(Test::Biomes(op, Box::new(biomes::Filter::new(names))))
                } else if field == "palette" {
                    Ok(Test::Blocks(
                        op,
                        Box::new(palette_filter::Blocks::new(op, names)),
                    ))
                } else {
                    Ok(Test::Entities(
                        op,
                        Box::new(palette_filter::PaletteSet::identifiers(op, &names)),
                    ))
                }
            }
            "status" => {
                let names = value
                    .split(',')
                    .map(|n| {
                        let path = short(names::parse(&field, n)?);
                        ensure!(!path.is_empty(), "empty name");
                        Ok(path.to_owned())
                    })
                    .collect::<Result<Vec<_>>>()?;
                if let Some(stages) = index::Stages::aliases(op, &names) {
                    return Ok(Test::Stages(stages));
                }
                Ok(Test::Names(field, op, names))
            }
            "inhabitedtime" | "lastupdate" | "dataversion" | "timestamp" | "xpos" | "ypos"
            | "zpos" | "lightpopulated" | "compression" | "#tileentities" | "#entities"
            | "#protoentities" | "border" => {
                let number = match field.as_str() {
                    "inhabitedtime" | "lastupdate" => duration(&value)?,
                    "compression" => compression(&value)?,
                    "timestamp" => timestamp(&value)?.into(),
                    _ => filter_integer(&field, &value)?,
                };
                Ok(Test::Number(field, op, number))
            }
            _ => bail!("unknown filter {field}"),
        }
    }
}
/// The scanner widens numeric fields to i64. Keep comparisons inside the
/// source field's range so an impossible exclusion cannot match every chunk.
#[derive(Debug)]
pub struct FilterRange {
    pub min: i32,
    pub max: i32,
}

impl std::fmt::Display for FilterRange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Expected a filter value from {} to {}",
            self.min, self.max
        )
    }
}

impl std::error::Error for FilterRange {}

fn filter_integer(field: &str, value: &str) -> Result<i64> {
    let (min, max) = match field {
        "lightpopulated" => (0, 1),
        // Eight neighbors and the incomplete or missing chunk sentinel.
        "border" => (0, 9),
        "dataversion" | "#entities" | "#protoentities" | "#tileentities" => (0, i32::MAX),
        "xpos" | "ypos" | "zpos" => (i32::MIN, i32::MAX),
        _ => unreachable!("not an integer filter"),
    };
    value
        .parse::<i32>()
        .ok()
        .filter(|n| (min..=max).contains(n))
        .map(i64::from)
        .context(FilterRange { min, max })
}

pub(crate) fn timestamp(input: &str) -> Result<i32> {
    use jiff::{
        civil::{Date, Time},
        tz::TimeZone,
    };
    const RANGE: &str =
        "Timestamp must fit signed 32-bit epoch seconds (-2147483648 to 2147483647)";
    let input = input.trim();
    if let Ok(n) = input.parse::<i64>() {
        return i32::try_from(n).context(RANGE);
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
    date.to_datetime(time)
        .to_zoned(TimeZone::system())?
        .timestamp()
        .as_second()
        .try_into()
        .context(RANGE)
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
        let unit = terms.next().context("missing time unit")?;
        let seconds = match unit.strip_suffix('s').unwrap_or(unit) {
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
        ensure!(matches!(i, -128..=-124 | 0..=4), "unknown codec");
        return Ok(i.into());
    }
    let upper = v.to_ascii_uppercase();
    let (name, offset) = match upper.strip_suffix("_EXT") {
        Some(name) => (name, 128),
        None => (upper.as_str(), 0),
    };
    let n = match name {
        "NONE" => 0,
        "GZIP" => 1,
        "ZLIB" => 2,
        "UNCOMPRESSED" => 3,
        "LZ4" => 4,
        _ => bail!("unknown codec"),
    };
    Ok(n - offset)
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
    selected: bool,
    x: i32,
    z: i32,
    stamp: i32,
    method: u8,
    mixed: bool,
    fields: Fields,
    lists: Option<EntityLists>,
    palettes: Option<&'a palettes::Palettes<'a>>,
    root: Option<Arc<Value>>,
    entities: Option<Arc<Value>>,
    poi: Option<Arc<Value>>,
    references: HashSet<String>,
    starts: Vec<String>,
    legacy_blocks: Option<crate::legacy::Palette>,
    legacy_biomes: Option<(biomes::Ids, bool)>,
    world: ScanWorld<'a>,
}
impl<'a> Record<'a> {
    fn empty(world: ScanWorld<'a>, x: i32, z: i32) -> Self {
        Self {
            x,
            z,
            selected: false,
            stamp: 0,
            method: 0,
            mixed: false,
            world,
            fields: Fields::default(),
            lists: None,
            palettes: None,
            root: None,
            entities: None,
            poi: None,
            references: HashSet::new(),
            starts: Vec::new(),
            legacy_blocks: None,
            legacy_biomes: None,
        }
    }

    fn body(&self) -> Option<&Value> {
        self.root.as_deref().map(|r| get(r, "Level").unwrap_or(r))
    }
    fn grid(&self) -> Option<Result<crate::legacy::BiomeGrid<'_>>> {
        if let Some(p) = &self.palettes {
            return Some(p.grid.as_ref()?.view());
        }
        let Value::Compound(root) = self.root.as_deref()? else {
            return None;
        };
        let version = root
            .get("DataVersion")
            .or_else(|| get(root.get("Level")?, "DataVersion"))
            .and_then(Value::as_i64)
            .unwrap_or_default();
        let body = match crate::legacy::biome_body(root, version) {
            Ok(body) => body,
            Err(error) => return Some(Err(error)),
        };
        let grid = body.get("Biomes")?;
        if crate::legacy::biome_placeholder(body, version) {
            return None;
        }
        Some(
            crate::legacy::check_numeric_layout(body, version)
                .and_then(|()| crate::legacy::BiomeGrid::read(grid)),
        )
    }
    fn live_source(&self) -> LiveSource {
        let version = self
            .root
            .as_deref()
            .and_then(|r| get(r, "DataVersion"))
            .and_then(Value::as_i64)
            .unwrap_or_default();
        LiveSource::for_version(version)
    }
    fn entity_tag(&self) -> Option<&Value> {
        match self.live_source() {
            LiveSource::Embedded => self.body(),
            LiveSource::Separate => self.entities.as_deref(),
            LiveSource::Unversioned => self.entities.as_deref().or_else(|| self.body()),
        }
        .and_then(|r| get(r, "Entities"))
    }
    fn entries(&self) -> &[Value] {
        list(self.entity_tag())
    }
    fn entity_placeholder(&self) -> bool {
        match &self.lists {
            Some(lists) => lists.entities.is_none(),
            None => matches!(self.entity_tag(), Some(Value::LongArray(a)) if a.is_empty()),
        }
    }
    fn status_code(&self) -> i64 {
        self.fields
            .status()
            .and_then(index::status_code)
            .unwrap_or(0)
            .into()
    }
    fn number(&self, name: &str) -> Option<i64> {
        let f = self.fields.Level.as_deref().unwrap_or(&self.fields);
        Some(match name {
            "timestamp" => self.stamp.into(),
            // Both mixed and entirely absent layers compare unequal to
            // every signed byte, including the four external codec IDs.
            "compression" if self.mixed || self.method == 0 => 128,
            "compression" => self.method as i8 as i64,
            "inhabitedtime" => self.fields.inhabited_time(),
            "lastupdate" => f.LastUpdate,
            "dataversion" => self.fields.data_version()?.into(),
            "lightpopulated" => self.fields.light().into(),
            "xpos" | "ypos" | "zpos" => self.fields.coordinate(name)?.into(),
            "#entities" if let Some(c) = &self.lists => c.entities?,
            "#tileentities" if let Some(c) = &self.lists => c.blocks,
            "#protoentities" if let Some(c) = &self.lists => c.proto?,
            "#entities" => self.entries().len() as i64,
            "#tileentities" => list(
                self.body()
                    .and_then(|r| get(r, "block_entities").or_else(|| get(r, "TileEntities"))),
            )
            .len() as i64,
            "#protoentities" => match self.root.as_deref().and_then(|r| get(r, "entities")) {
                Some(Value::List(list)) => list.len() as i64,
                _ => return None,
            },
            "status" => self.status_code(),
            "border" => {
                if !self.fields.status().is_some_and(|s| {
                    crate::chunk_status::finished(short(s), self.fields.layout_version().into())
                }) {
                    return Some(9);
                }
                border::missing_neighbors(self.world.neighbors(), self.x, self.z)
            }
            _ => unreachable!(),
        })
    }
    fn biome_names(&self, version: i64) -> impl Iterator<Item = &str> {
        self.body().into_iter().flat_map(move |body| {
            let pending =
                crate::chunk_status::pending(version, get(body, "status").and_then(Value::as_str));
            list(get(body, "sections").or_else(|| get(body, "Sections")))
                .iter()
                .flat_map(move |section| {
                    let noise = pending.then(|| get(section, "noise_biomes")).flatten();
                    list(
                        noise
                            .or_else(|| get(section, "biomes"))
                            .and_then(|b| get(b, "palette")),
                    )
                })
                .filter_map(crate::blocks::name)
        })
    }

    fn matches_entities(&self, op: Op, wanted: &palette_filter::PaletteSet) -> bool {
        if let Some(lists) = &self.lists {
            return wanted.matches(op, lists.names.iter().map(AsRef::as_ref));
        }
        let found = self
            .entries()
            .iter()
            .filter_map(|item| get(item, "id").and_then(Value::as_str));
        wanted.matches(op, found)
    }
}
impl Test {
    fn phase(&self) -> Phase {
        match self {
            Self::Player(..) | Self::Selection(..) | Self::Circle(..) | Self::Rectangle(..) => {
                Phase::Position
            }
            Self::Number(s, ..) if s == "timestamp" => Phase::Header,
            Self::Number(s, ..) if s == "compression" => Phase::Compression,
            Self::Custom { .. } | Self::Blocks(..) | Self::Biomes(..) | Self::Entities(..) => {
                Phase::Full
            }
            Self::Number(s, ..) if s.starts_with('#') => Phase::Counts,
            Self::Names(s, ..) if matches!(s.as_str(), "structures" | "structurestarts") => {
                Phase::Structures
            }
            _ => Phase::Metadata,
        }
    }
    fn position(&self, x: i32, z: i32) -> bool {
        match self {
            Test::Circle(on, circles) => {
                *on == circles.iter().any(|&(a, b, d)| {
                    (x as i128 - a as i128).pow(2) + (z as i128 - b as i128).pow(2)
                        <= positions::radius_squared(d)
                })
            }
            Test::Rectangle(on, rectangles) => *on == rectangles.iter().any(|r| r.contains(x, z)),
            Test::Selection(on, sel) => *on == sel.contains(x, z),
            Test::Player(on, sel) => *on == sel.contains(x, z),
            _ => unreachable!("not a positional filter"),
        }
    }
    fn requires_entity_list(&self) -> bool {
        matches!(self, Test::Entities(..))
            || matches!(self, Test::Number(name, ..)
            if matches!(name.as_str(), "#protoentities" | "#entities"))
    }

    fn matches(&self, r: &Record) -> bool {
        match self {
            Test::Custom { .. } => unreachable!("script evaluation is fallible"),
            Test::Number(field, op, v)
                if field == "compression" && !matches!(op, Op::Eq | Op::Ne) =>
            {
                op.compare(r.method as i8 as i64, *v)
            }
            Test::Number(field, op, v) => r.number(field).is_some_and(|n| op.compare(n, *v)),
            Test::Circle(..) | Test::Rectangle(..) | Test::Selection(..) | Test::Player(..) => {
                self.position(r.x, r.z)
            }
            Test::Stages(stages) => stages.matches(r.status_code()),
            Test::ExactStatus(equal, value) => {
                *equal == (r.fields.status() == Some(value.as_str()))
            }
            Test::Blocks(op, filter) => filter.matches(*op, r),
            Test::Entities(op, filter) => r.matches_entities(*op, filter),
            Test::Biomes(op, filter) => filter.matches(*op, r),
            Test::Names(field, op, wanted) => {
                if field == "status" {
                    let status = r.fields.status().map(short);
                    return op.names(
                        wanted,
                        |name| status == Some(name.as_str()),
                        || wanted.len() == usize::from(status.is_some()),
                    );
                }
                if field == "structures" {
                    return op.names(
                        wanted,
                        |s| r.references.contains(s),
                        || r.references.iter().all(|n| wanted.contains(n)),
                    );
                }
                debug_assert_eq!(field, "structurestarts");
                op.names(
                    wanted,
                    |s| r.starts.contains(s),
                    || r.starts.iter().all(|n| wanted.contains(n)),
                )
            }
        }
    }
}
impl Expr {
    /// Negation alone never needs a larger palette or a full biome set.
    fn single_test(&self) -> Option<(&Test, bool)> {
        let mut expr = self;
        let mut negated = false;
        while let Self::Not(inner) = expr {
            negated = !negated;
            expr = inner;
        }
        match expr {
            Self::Test(_, test) => Some((test, negated)),
            _ => None,
        }
    }

    fn evaluate(&self, r: &Record, available: Phase) -> Result<Option<bool>> {
        // An unavailable list aborts this chunk only when evaluation reaches
        // that predicate. Negation must not turn a failed read into a hit.
        enum Failure {
            Unavailable,
            Script(anyhow::Error),
        }
        let result = self.resolve_occupied(&|required, test| {
            if required > available {
                return Ok(None);
            }
            Ok(Some(match test {
                Test::Number(name, op, v) if name == "#protoentities" => {
                    op.compare(r.number(name).ok_or(Failure::Unavailable)?, *v)
                }
                _ if test.requires_entity_list() && r.entity_placeholder() => {
                    return Err(Failure::Unavailable);
                }
                Test::Custom { equal, program, .. } => {
                    *equal
                        == program
                            .test(
                                r.root
                                    .as_ref()
                                    .context("Missing script input")
                                    .map_err(Failure::Script)?,
                                r.entities.as_ref(),
                                r.poi.as_ref(),
                                (r.x, r.z),
                                r.selected,
                            )
                            .map_err(Failure::Script)?
                }
                _ => test.matches(r),
            }))
        });
        match result {
            Ok(value) => Ok(value),
            Err(Failure::Unavailable) => Ok(Some(false)),
            Err(Failure::Script(err)) => Err(err),
        }
    }
    /// A later test can rule a slot out, but it cannot accept it if Java
    /// would first try to read a possibly unavailable list. Only occupied
    /// terrain has this distinction. Vacant slots have separate defaults.
    fn resolve_occupied<E>(
        &self,
        leaf: &impl Fn(Phase, &Test) -> Result<Option<bool>, E>,
    ) -> Result<Option<bool>, E> {
        let mut pending_list = false;
        let result = self.try_resolve(&mut |phase, test| {
            let value = leaf(phase, test)?;
            pending_list |= value.is_none() && test.requires_entity_list();
            Ok(value)
        })?;
        Ok(result.filter(|hit| !*hit || !pending_list))
    }

    /// None means the result depends on data we have not read yet.
    fn resolve(
        &self,
        leaf: &impl Fn(Phase, &Test) -> Result<Option<bool>>,
    ) -> Result<Option<bool>> {
        self.try_resolve(&mut |phase, test| leaf(phase, test))
    }
    fn try_resolve<E>(
        &self,
        leaf: &mut impl FnMut(Phase, &Test) -> Result<Option<bool>, E>,
    ) -> Result<Option<bool>, E> {
        Ok(match self {
            Self::Test(phase, test) => leaf(*phase, test)?,
            Self::Not(a) => a.try_resolve(leaf)?.map(|v| !v),
            Self::And(a, b) => match a.try_resolve(leaf)? {
                Some(false) => Some(false),
                Some(true) => b.try_resolve(leaf)?,
                None => b.try_resolve(leaf)?.filter(|v| !*v),
            },
            Self::Or(a, b) => match a.try_resolve(leaf)? {
                Some(true) => Some(true),
                Some(false) => b.try_resolve(leaf)?,
                None => b.try_resolve(leaf)?.filter(|v| *v),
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
            Self::Test(Phase::Compression, test) => {
                n.method = true;
                n.layer_methods |= matches!(test, Test::Number(_, Op::Eq | Op::Ne, _));
            }
            Self::Test(Phase::Metadata, t) => {
                n.fields = true;
                n.neighbors |= matches!(t, Test::Number(name, ..) if name == "border");
                n.status |= matches!(t, Test::Stages(_));
                n.activity |= matches!(t, Test::Number(name, ..) if name == "inhabitedtime");
                n.last_update |= matches!(t, Test::Number(name, ..) if name == "lastupdate");
                n.light |= matches!(t, Test::Number(name, ..) if name == "lightpopulated");
                n.data_version |= matches!(t, Test::Number(name, ..) if name == "dataversion");
                n.y_pos |= matches!(t, Test::Number(name, ..) if name == "ypos");
                n.stored_axes |=
                    matches!(t, Test::Number(name, ..) if matches!(name.as_str(), "xpos" | "zpos"));
            }
            Self::Test(Phase::Structures, t) => {
                n.references |= matches!(t, Test::Names(s,..) if s=="structures");
                n.starts |= matches!(t, Test::Names(s,..) if s=="structurestarts");
            }
            Self::Test(Phase::Counts, t) => {
                n.counts = true;
                if matches!(t, Test::Number(k, ..) if k == "#entities") {
                    n.entities = true;
                } else {
                    n.terrain_counts = true;
                }
            }
            Self::Test(Phase::Full, t) => {
                if let Test::Custom { program, .. } = t {
                    n.script = true;
                    n.entities |= program.mentions("entities");
                    n.poi |= program.mentions("poi");
                }
                if let Test::Blocks(op, filter) = t {
                    n.palettes.require_blocks(*op, &filter.names);
                }
                n.palettes.biomes |= matches!(t, Test::Biomes(..));
                if matches!(t, Test::Entities(..)) {
                    n.entity_names = true;
                    n.entities = true;
                }
            }
        }
    }
}

impl Query {
    fn test_record(&self, mut rec: Record<'_>) -> Result<bool> {
        if self.needs.palettes.biomes
            && let Some(grid) = rec.grid()
        {
            let grid = grid.with_context(|| format!("Biomes in chunk {},{}", rec.x, rec.z))?;
            if let Some((Test::Biomes(op, filter), negated)) = self.expr.single_test()
                && let Some(hit) = filter.direct(*op, &grid)
            {
                return Ok(hit != negated);
            }
            let columns = matches!(grid, crate::legacy::BiomeGrid::Columns(_));
            rec.legacy_biomes = Some((biomes::Ids::read(grid), columns));
        }
        self.expr
            .evaluate(&rec, Phase::Full)?
            .context("incomplete filter evaluation")
    }

    pub fn parse(s: &str) -> Result<Self> {
        Self::compile(s, Sources::default())
    }
    /// Bind @world to the selected dimension at the start of this scan.
    pub fn parse_for_world(s: &str, world: &World, progress: Option<&Progress>) -> Result<Self> {
        Self::compile(s, Sources::new(world, progress))
    }
    fn compile(s: &str, mut players: Sources<'_>) -> Result<Self> {
        if let Some(text) = s.trim_start().strip_prefix("Script:") {
            let expr = Expr::Test(
                Phase::Full,
                Test::Custom {
                    equal: true,
                    inline: false,
                    program: Box::new(Program::standalone(text, script::Purpose::Filter)?),
                },
            );
            let mut needs = Needs::default();
            expr.needs(&mut needs);
            return Ok(Self { expr, needs });
        }
        Self::from_expr(Rule::parse(s)?.compile(&mut players)?)
    }

    fn standalone_filter(&self) -> bool {
        matches!(self.expr, Expr::Test(_, Test::Custom { inline: false, .. }))
    }

    fn from_expr(expr: Expr) -> Result<Self> {
        let mut needs = Needs::default();
        expr.needs(&mut needs);
        if needs.neighbors && !needs.script {
            needs.surrounded = border::surrounded_result(&expr)?;
        }
        Ok(Self { expr, needs })
    }
    pub fn run(&self, world: &World, limit: Option<&Selection>) -> Result<Selection> {
        self.run_inner(world, limit, false, None, None, None)
    }
    pub fn run_with_progress(
        &self,
        world: &World,
        limit: Option<&Selection>,
        progress: &Progress,
    ) -> Result<Selection> {
        self.run_inner(world, limit, false, Some(progress), None, None)
    }
    /// Include empty coordinates for interchange with Java selection files.
    /// Editing and rendering operate on present terrain only.
    pub fn select(&self, world: &World, limit: Option<&Selection>) -> Result<Selection> {
        self.run_inner(world, limit, true, None, None, None)
    }
    /// Read-only CSV export can share previously validated coordinate layouts
    /// with the desktop. World edits always use a fresh scan.
    pub fn select_with_cache(
        &self,
        world: &World,
        limit: Option<&Selection>,
        progress: &Progress,
    ) -> Result<Selection> {
        self.run_inner(
            world,
            limit,
            true,
            Some(progress),
            None,
            coordinates::cache_root().as_deref(),
        )
    }

    fn run_inner(
        &self,
        world: &World,
        limit: Option<&Selection>,
        all_slots: bool,
        progress: Option<&Progress>,
        capture: Option<&index::Capture>,
        cache_root: Option<&Path>,
    ) -> Result<Selection> {
        Self::check_cancelled(progress)?;
        let n = &self.needs;
        let checks = if (n.scalar_metadata() && !n.timestamps)
            || (n.uses_layout() && !n.script && !n.layer_methods)
        {
            cache_root.and_then(|parent| coordinates::Checks::open(world, self, parent))
        } else {
            None
        };
        // A script can observe traversal order. Keep its existing schedule,
        // and never put output or vacant-slot queries in the preview path.
        let input = match progress.and_then(|p| p.preview.as_deref()) {
            Some(preview) if !all_slots && !n.script => ScanInput::Preview(world, preview),
            _ => ScanInput::Indexed(world),
        };
        // A captured desktop column has its own revision check before
        // publication. Other previews still need a final check even when
        // this query cannot use the persistent coordinate cache.
        let validate =
            checks.is_some() || (capture.is_none() && matches!(input, ScanInput::Preview(..)));
        let selected =
            self.run_checked(input, limit, all_slots, progress, capture, checks.as_ref())?;
        if validate {
            Self::publish_checks(world, progress, checks)?;
        }
        Ok(selected)
    }

    fn publish_checks(
        world: &World,
        progress: Option<&Progress>,
        checks: Option<coordinates::Checks>,
    ) -> Result<()> {
        world.check_revision_while(|| Self::check_cancelled(progress))?;
        Self::check_cancelled(progress)?;
        if let Some(cache) = checks {
            let _ = cache.save(world);
        }
        Ok(())
    }

    fn check_cancelled(progress: Option<&Progress>) -> Result<()> {
        ensure!(
            !progress.is_some_and(Progress::cancelled),
            "Filter cancelled"
        );
        Ok(())
    }

    fn run_checked(
        &self,
        input: ScanInput<'_>,
        limit: Option<&Selection>,
        all_slots: bool,
        progress: Option<&Progress>,
        capture: Option<&index::Capture>,
        coordinates: Option<&coordinates::Checks>,
    ) -> Result<Selection> {
        let check = || Self::check_cancelled(progress);
        check()?;
        let payload = self.needs.payload();
        let n = &self.needs;
        let metadata = n.scalar_metadata();
        // A live entity filter may still need physical positions and the
        // terrain timestamp. Block and proto counts require the terrain list
        // values at evaluation time, so keep them on the mixed reader.
        let live_lists_only = payload == Payload::Lists
            && n.entities
            && !n.terrain_counts
            && !n.method
            && !n.fields
            && !n.references
            && !n.starts;
        let world = input.view();
        let extra = if all_slots
            && (self.needs.positions
                || self
                    .expr
                    .vacant(0, 0, Phase::Position, None, limit.is_some())?
                    != Some(false))
        {
            layers::extra_regions(world)
        } else {
            Default::default()
        };
        input.select(
            extra,
            limit,
            !n.timestamps && !n.positions,
            coordinates,
            progress,
            |pos, mask, opened| {
                check()?;
                let within = limit.map_or(Mask::FULL, |l| l.mask(pos));
                let within = if all_slots {
                    within
                } else {
                    within.intersect(mask)
                };
                let (mut selected, mut undecided) = if n.positions && !within.is_empty() {
                    self.expr.positions(pos, mask, within)
                } else {
                    (Mask::default(), within)
                };
                // A surrounded center is either complete (0) or unfinished (9).
                // If both lead to the same result, avoid reading its payload.
                let mut capture = capture;
                if let Some(matches) = n.surrounded
                    && !undecided.is_empty()
                    && !mask.is_empty()
                {
                    let resolved =
                        border::surrounded(world.neighbors(), pos, &mask).intersect(undecided);
                    if !resolved.is_empty() {
                        if matches {
                            selected = selected.union(resolved);
                        }
                        undecided = undecided.intersect(resolved.inverted());
                        // No generation status was read for these positions.
                        // Never cache their result as a complete numeric column.
                        if let Some(index) = capture.take() {
                            index.discard();
                        }
                    }
                }
                if undecided.is_empty() {
                    return Ok(selected);
                }
                // Only standalone scripts can declare this callback. An inline
                // Custom clause is never allowed to suppress other OR branches.
                if let Expr::Test(
                    _,
                    Test::Custom {
                        inline: false,
                        program,
                        ..
                    },
                ) = &self.expr
                    && !program.matches_region(pos)?
                {
                    return Ok(selected);
                }
                // Other predicates in a combined query can need nested values.
                let (terrain_input, sidecar_input) = match &self.expr {
                    Expr::Test(_, Test::Custom { program, .. }) => {
                        (program.terrain_input(), program.sidecar_input())
                    }
                    _ => Default::default(),
                };
                let mut sidecar = layers::Sidecar::new(world, pos, "entities", &undecided);
                let mut poi_file = layers::Sidecar::new(world, pos, "poi", &undecided);
                if all_slots && mask != Mask::FULL {
                    selected = selected.union(self.vacant_slots(
                        undecided.intersect(mask.inverted()),
                        &mut sidecar,
                        &mut poi_file,
                        limit.is_some(),
                        check,
                    )?);
                }
                let mut pending = mask.intersect(undecided);
                let mut cached = columns::Decoded::default();
                let mut header_pending = Mask::default();
                // Both passes may prune the same region. Count it once, and
                // only if at least one occupied slot leaves the read plan.
                let mut credit = progress;
                let mut pruned = || {
                    if let Some(state) = credit.take() {
                        state.verified_regions.fetch_add(1, Ordering::Relaxed);
                    }
                };
                if !pending.is_empty()
                    && let Some(cache) = coordinates
                    && n.uses_layout()
                    && let Some(result) = cache.narrow(pos, mask, pending, self, &mut capture)
                {
                    if result.rest != pending {
                        pruned();
                    }
                    selected = selected.union(result.hits);
                    pending = result.rest;
                    header_pending = result.header_pending;
                    cached = result.columns;
                }
                if pending.is_empty() {
                    return Ok(selected);
                }
                let file = match opened {
                    Some(file) => file,
                    None => crate::region::ScanFile::open(
                        &world.layers.region,
                        pos,
                        pending == mask && !n.timestamps,
                    )?,
                };
                ensure!(
                    file.mask() == mask,
                    "Region changed. Reload the world first."
                );
                // Keep the no-open shortcut above. If the header is needed,
                // combine its signed timestamps with verified metadata before
                // planning reads. Exceptions still take the normal scan path.
                if !header_pending.is_empty() {
                    let (hits, rest) = self.expr.verified_positions(
                        pos,
                        mask,
                        header_pending,
                        &cached,
                        Some(file.slots()),
                    );
                    if rest != header_pending {
                        pruned();
                    }
                    selected = selected.union(hits);
                    pending = pending.intersect(header_pending.inverted()).union(rest);
                    if pending.is_empty() {
                        return Ok(selected);
                    }
                }
                // Resolve timestamps before sizing read-ahead, including for
                // palette, structure and entity scans. Unchecked slots can use
                // physical positions here, never unverified stored X/Z tags.
                // A desktop capture still needs every value in its column.
                if n.timestamps && capture.is_none() {
                    let unchecked = pending.intersect(header_pending.inverted());
                    if !unchecked.is_empty() {
                        let (hits, rest) =
                            self.expr
                                .header_positions(pos, mask, unchecked, file.slots());
                        selected = selected.union(hits);
                        pending = pending.intersect(header_pending).union(rest);
                        if pending.is_empty() {
                            return Ok(selected);
                        }
                    }
                }
                let mut file = file.reader(&pending);
                let (mut buf, mut nbt) = (Vec::new(), Vec::new());
                let mut entity_nbt = Vec::new();
                let mut values = capture.map(|index| index.rows(pos, mask, pending, cached));
                if live_lists_only {
                    let mut rec = Record::empty(world, 0, 0);
                    sidecar.scan_live(
                        file,
                        &pending,
                        n.entity_names,
                        check,
                        |i, stamp, lists| {
                            (rec.x, rec.z) = pos.chunk(i);
                            rec.stamp = stamp;
                            rec.lists = Some(lists);
                            if let Some(rows) = &mut values {
                                rows.record(i, &rec);
                            } else {
                                selected.set(
                                    i,
                                    self.expr
                                        .evaluate(&rec, Phase::Full)?
                                        .context("incomplete entity filter")?,
                                );
                            }
                            Ok(())
                        },
                    )?;
                    if let (Some(index), Some(rows)) = (capture, values) {
                        selected = index.add(pos, mask, rows, false);
                    }
                    return Ok(selected);
                }
                // A complete in-memory column can also use the layout on
                // filesystems where persistent checks are unavailable.
                let mut exceptions = Mask::default();
                let check_axes = (coordinates.is_some() || capture.is_some())
                    && n.fields
                    && pending == mask
                    && !n.method;
                // A hit from the cache or a partial selection can leave gaps.
                let mut learned = coordinates
                    .filter(|_| check_axes)
                    .map(|cache| cache.collect_columns(pos, n))
                    .unwrap_or_default();
                let mut observe = |i: usize, method, rec: &Record<'_>| {
                    if !check_axes {
                        return false;
                    }
                    if !coordinates::agrees(&rec.fields, method, rec.x, rec.z) {
                        exceptions.set(i, true);
                        return false;
                    }
                    learned.record(i, &rec.fields);
                    true
                };
                if metadata {
                    // Predict X/Z decisions in bulk but still decode every
                    // pending slot. Only trust a prediction after checking
                    // the actual stored tags and the compression method.
                    let unresolved = if n.stored_axes && check_axes && capture.is_none() {
                        let (hits, rest) = self.expr.verified_positions(
                            pos,
                            mask,
                            pending,
                            &columns::Decoded::default(),
                            n.timestamps.then_some(&file.slots),
                        );
                        selected = selected.union(hits);
                        rest
                    } else {
                        pending
                    };
                    let mut rec = Record::empty(world, 0, 0);
                    for i in file.scan_order(pending) {
                        check()?;
                        let (x, z) = pos.chunk(i);
                        (rec.x, rec.z) = (x, z);
                        let (method, fields) = file.filter_fields(i, &mut buf, &mut nbt)?;
                        rec.fields = fields;
                        if observe(i, method, &rec) && !unresolved.contains(i) {
                            continue;
                        }
                        if n.timestamps {
                            rec.stamp = file.slots[i].epoch_seconds();
                        }
                        if let Some(rows) = &mut values {
                            rows.record(i, &rec);
                        } else {
                            selected.set(
                                i,
                                self.expr
                                    .evaluate(&rec, Phase::Metadata)?
                                    .context("incomplete metadata filter")?,
                            );
                        }
                    }
                    if check_axes && let Some(cache) = coordinates {
                        cache.remember(pos, &mask, &exceptions, learned);
                    }
                    if let (Some(index), Some(rows)) = (capture, values) {
                        selected = index.add(pos, mask, rows, check_axes && exceptions.is_empty());
                    }
                    return Ok(selected);
                }
                let order = file.selected_slots(pending);
                sidecar.follow_terrain(&order);
                poi_file.follow_terrain(&order);
                for i in order.iter().copied().map(usize::from) {
                    check()?;
                    let (x, z) = pos.chunk(i);
                    let mut rec = Record::empty(world, x, z);
                    rec.selected = limit.is_some();
                    rec.stamp = file.slots[i].epoch_seconds();
                    if n.method {
                        rec.method = file.filter_method(i)?;
                        if n.layer_methods {
                            sidecar.add_method(i, &mut rec)?;
                            poi_file.add_method(i, &mut rec)?;
                        }
                        if capture.is_none()
                            && let Some(hit) = self.expr.evaluate(&rec, Phase::Compression)?
                        {
                            selected.set(i, hit);
                            continue;
                        }
                    }
                    let (method, bytes) =
                        if n.fields || payload != Payload::None || n.references || n.starts {
                            file.filter_data(i, &mut buf, &mut nbt)?
                        } else {
                            (0, &[][..])
                        };
                    let terrain = || file.chunk_error(i, method);
                    if n.fields {
                        rec.fields = Fields::read(bytes).with_context(terrain)?;
                        observe(i, method, &rec);
                    }
                    if !n.counts
                        && let Some(rows) = &mut values
                    {
                        rows.record(i, &rec);
                        continue;
                    }
                    if n.fields
                        && let Some(hit) = self.expr.evaluate(&rec, Phase::Metadata)?
                    {
                        selected.set(i, hit);
                        continue;
                    }
                    if n.starts || n.references {
                        let tags = StructureTags::read(bytes, n.references, n.starts)
                            .with_context(terrain)?;
                        if n.references {
                            rec.references = tags.reference_names();
                        }
                        if n.starts {
                            rec.starts = tags.start_names().with_context(terrain)?;
                        }
                        if let Some(hit) = self.expr.evaluate(&rec, Phase::Structures)? {
                            selected.set(i, hit);
                            continue;
                        }
                    }
                    match payload {
                        Payload::None => bail!("incomplete filter evaluation"),
                        Payload::Lists => {
                            rec.lists = Some(
                                EntityLists::terrain(bytes, n.entity_names)
                                    .with_context(terrain)?,
                            )
                        }
                        Payload::Palettes(lists) => {
                            // The section names borrow terrain bytes. Use separate
                            // scratch space for live entities and fall back to
                            // the full reader for nonstandard list shapes.
                            debug_assert!(!n.poi && capture.is_none());
                            let mut projected = palettes::Palettes::read(bytes, n.palettes, lists);
                            if n.entities
                                && let Some(counts) =
                                    projected.as_mut().and_then(|p| p.lists.as_mut())
                                && counts.accepts_sidecar()
                                && let Some(reader) = sidecar.get(i)?
                            {
                                let (_, data) = reader.filter_data(i, &mut buf, &mut entity_nbt)?;
                                if counts.use_sidecar(data, n.entity_names).is_err() {
                                    projected = None;
                                }
                            }
                            if let Some(mut p) = projected {
                                let projected = Record {
                                    lists: p.lists.take(),
                                    legacy_blocks: p.numeric.take(),
                                    palettes: Some(&p),
                                    ..rec
                                };
                                selected.set(i, self.test_record(projected)?);
                                continue;
                            }
                        }
                        Payload::Full => {}
                    }
                    if rec.lists.is_none() {
                        rec.root = Some(terrain_input.read(bytes).with_context(terrain)?);
                    }
                    if n.palettes.needs_blocks()
                        && let Some(root) = rec.root.as_deref()
                    {
                        rec.legacy_blocks = crate::legacy::palette(root)
                            .with_context(|| format!("Palette in chunk {x},{z}"))?;
                    }
                    if n.entities || n.poi {
                        // Scripts can inspect raw layers independently of the live list.
                        let read_entities = n.entities
                            && (n.script
                                || rec.lists.as_ref().map_or_else(
                                    || rec.live_source() != LiveSource::Embedded,
                                    EntityLists::accepts_sidecar,
                                ));
                        for (name, needed, file, dst) in [
                            ("entities", read_entities, &mut sidecar, &mut rec.entities),
                            ("poi", n.poi, &mut poi_file, &mut rec.poi),
                        ] {
                            if !needed {
                                continue;
                            }
                            if let Some(reader) = file.get(i)? {
                                let (method, bytes) = reader.filter_data(i, &mut buf, &mut nbt)?;
                                let location = || reader.chunk_error(i, method);
                                if let Some(c) = &mut rec.lists {
                                    debug_assert_eq!(name, "entities");
                                    c.use_sidecar(bytes, n.entity_names)
                                        .with_context(location)?;
                                } else {
                                    *dst = Some(sidecar_input.read(bytes).with_context(location)?);
                                }
                            }
                        }
                    }
                    if let Some(rows) = &mut values {
                        rows.record(i, &rec);
                    } else {
                        selected.set(i, self.test_record(rec)?);
                    }
                }
                if check_axes && let Some(cache) = coordinates {
                    cache.remember(pos, &mask, &exceptions, learned);
                }
                if let (Some(index), Some(row)) = (capture, values) {
                    selected = index.add(pos, mask, row, check_axes && exceptions.is_empty());
                }
                Ok(selected)
            },
        )
    }
}
