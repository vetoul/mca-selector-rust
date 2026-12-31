//! Block-state changes act on the original indices. A replacement never becomes
//! the source of a later rule, even when several states collapse to one.
use crate::legacy::tiles::{self, Tiles, Variant};
use crate::nbt_wire::{PaletteOrder, Records};
use crate::{query::get, sections, tags};
use anyhow::{Context, Result, bail, ensure};
use fastnbt::{LongArray, Value};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, OnceLock},
};

#[path = "block_packing.rs"]
mod block_packing;
#[path = "block_palette.rs"]
mod block_palette;
#[path = "block_totals.rs"]
mod totals;
pub(crate) use block_packing::pack;

type Tags = HashMap<String, Value>;
type Point = (i32, i32);

pub(crate) fn name(entry: &Value) -> Option<&str> {
    entry.as_str().or_else(|| {
        ["Name", "id", ""]
            .into_iter()
            .find_map(|key| get(entry, key)?.as_str())
    })
}

pub(crate) fn properties(entry: &Value) -> Option<&Value> {
    get(entry, "Properties").or_else(|| get(entry, "properties"))
}

pub(crate) fn id(text: &str) -> Result<String> {
    resource_id(text.trim().trim_matches('\''), "block")
}

/// Blocks and biomes use the same resource location syntax. Callers decide
/// whether to normalize case and how to handle quotes before validation.
pub(crate) fn resource_id(text: &str, kind: &str) -> Result<String> {
    let (ns, path) = text.split_once(':').unwrap_or(("minecraft", text));
    let valid = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b);
    ensure!(
        !ns.is_empty()
            && !path.is_empty()
            && ns.bytes().all(valid)
            && path.bytes().all(|b| valid(b) || b == b'/'),
        "invalid {kind} ID {text}"
    );
    Ok(format!("{ns}:{path}"))
}

/// Shared by the command parser and the editor's diagnostic pass. A
/// backslash escapes the next character only inside a quoted string.
#[derive(Default)]
pub(crate) struct Quotes {
    pub(crate) open: Option<char>,
    escape: bool,
}

impl Quotes {
    pub(crate) fn consumes(&mut self, c: char) -> bool {
        if self.escape {
            self.escape = false;
        } else if let Some(q) = self.open {
            if c == '\\' {
                self.escape = true;
            } else if c == q {
                self.open = None;
            }
        } else if matches!(c, '\'' | '"') {
            self.open = Some(c);
        } else {
            return false;
        }
        true
    }
}

#[derive(Debug)]
pub(crate) enum SplitError {
    Unexpected,
    Incomplete,
}

impl std::fmt::Display for SplitError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unexpected => "unexpected closing delimiter",
            Self::Incomplete => "incomplete field value",
        })
    }
}

impl std::error::Error for SplitError {}

pub(crate) fn split(input: &str, sep: char) -> Result<Vec<&str>> {
    let (mut start, mut depth) = (0, 0usize);
    let mut quotes = Quotes::default();
    let mut parts = vec![];
    for (i, c) in input.char_indices() {
        if quotes.consumes(c) {
            continue;
        }
        if matches!(c, '{' | '[') {
            depth += 1
        } else if matches!(c, '}' | ']') {
            depth = depth.checked_sub(1).ok_or(SplitError::Unexpected)?
        } else if c == sep && depth == 0 {
            parts.push(input[start..i].trim());
            start = i + 1;
        }
    }
    ensure!(quotes.open.is_none() && depth == 0, SplitError::Incomplete);
    parts.push(input[start..].trim());
    Ok(parts)
}

#[path = "air_sections.rs"]
mod air_sections;
pub(crate) use air_sections::clear_blocks;
#[path = "block_change.rs"]
mod block_change;
use block_change::BlockChange;
#[path = "block_patterns.rs"]
mod block_patterns;
use block_patterns::{ChunkRules, Patterns};
#[path = "block_property_error.rs"]
mod property_error;
pub use property_error::{BlockPropertyError, PropertyProblem};
#[path = "block_properties.rs"]
mod block_properties;
#[path = "placement_versions.rs"]
mod placement_versions;
use block_properties::PropertyEdit;
#[path = "container_changes.rs"]
mod container_changes;
#[path = "control_ticks.rs"]
mod control_ticks;
#[path = "door_properties.rs"]
mod doors;
#[path = "legacy_properties.rs"]
mod legacy_properties;
#[path = "note_blocks.rs"]
mod notes;
#[path = "packed_ticks.rs"]
mod packed_ticks;
#[path = "structure_blocks.rs"]
mod structure_blocks;
use container_changes::ContainerChanges;

// A pattern can cover many different source IDs. Share even large, user-
// supplied state and block entity compounds across all of them.
struct Destination {
    name: String,
    props: Option<Value>,
    tile: Option<(Tags, usize)>,
}

struct Target {
    state: Arc<Destination>,
    change: BlockChange,
    edit: PropertyEdit,
    limit: Option<&'static placement_versions::Limit>,
}
impl Target {
    fn resolve(from: &str, state: Arc<Destination>) -> Result<Arc<Self>> {
        let change = BlockChange::between(from, &state.name);
        let edit = PropertyEdit::parse(from, &state.name, change, state.props.as_ref())?;
        if let PropertyEdit::Structure(mode) = edit
            && let Some((template, _)) = &state.tile
        {
            ensure!(mode.matches(template)?, "conflicting structure block modes");
        }
        Ok(Arc::new(Self {
            limit: placement_versions::Limit::for_target(&state.name, state.props.as_ref()),
            state,
            change,
            edit,
        }))
    }

    fn check_version(&self, version: i64) -> Result<()> {
        if let Some(limit) = self.limit {
            limit.check(&self.state.name, version)?;
        }
        self.edit.check_version(version)
    }

    // Explicit states must qualify for scheduled updates from their own properties.
    fn inherits_placement(&self) -> bool {
        self.state.props.is_none()
            && matches!(
                self.change,
                BlockChange::Material
                    | BlockChange::Compatible
                    | BlockChange::Container(_)
                    | BlockChange::Rail { .. }
                    | BlockChange::Mount { .. }
            )
    }

    fn merges_properties(&self) -> bool {
        match self.edit {
            PropertyEdit::Literal => false,
            PropertyEdit::Note(_) => self.change == BlockChange::Same,
            _ => true,
        }
    }

    fn preserves_entity(&self) -> bool {
        !matches!(
            self.change,
            BlockChange::Replace
                | BlockChange::Material
                | BlockChange::Rail { .. }
                | BlockChange::WallTorch { .. }
        )
    }

    fn simple_replacement(&self) -> bool {
        self.state.tile.is_none() && !self.preserves_entity() && !self.settings_only()
    }

    // These controls still require tick cleanup. Mount and signal edits
    // within a vanilla family leave opacity, emission and heights alone.
    fn keeps_terrain(&self) -> bool {
        if self.state.tile.is_some() {
            return false;
        }
        if matches!(self.edit, PropertyEdit::Control) || self.settings_only() {
            return true;
        }
        // Distance and persistence do not affect the same leaf's opacity or
        // height. Changing its water can change MOTION_BLOCKING_NO_LEAVES.
        if self.change == BlockChange::Same
            && matches!(
                self.edit,
                PropertyEdit::Leaves {
                    edits_water: false,
                    ..
                }
            )
        {
            return true;
        }
        // Material changes without explicit properties bypass patch parsing.
        self.change == BlockChange::Material
            && self.state.props.is_none()
            && (self.state.name.ends_with("_button")
                || self.state.name.ends_with("_pressure_plate"))
    }

    fn settings_only(&self) -> bool {
        matches!(
            self.edit,
            PropertyEdit::Note(_)
                | PropertyEdit::BedOccupancy
                | PropertyEdit::Storage
                | PropertyEdit::Structure(_)
        ) && self.change == BlockChange::Same
            && self.state.tile.is_none()
    }

    fn identity(&self) -> bool {
        self.change == BlockChange::Same && self.state.props.is_none() && self.state.tile.is_none()
    }
}

#[derive(Clone)]
struct NumericRule {
    target: Arc<Target>,
    state: Option<u16>,
    variant: Option<Variant>,
    bed_occupancy: Option<tiles::BedOccupancy>,
    same_block: bool,
}

impl NumericRule {
    // Resolve per source state during compilation. Unsupported combinations
    // are errors only if the world actually contains a matching numeric block.
    fn placed(&self, source: Option<u16>, placement: Option<u16>, targets: &[u16]) -> Self {
        let mut rule = self.clone();
        if rule.bed_occupancy.is_some() {
            // A color source covers all 16 metadata values. Read the
            // actual head/foot and direction at the matching position.
            rule.state = None;
            return rule;
        }
        if let PropertyEdit::Structure(mode) = self.target.edit {
            rule.state = Some(mode.numeric());
            return rule;
        }
        rule.state = match (&self.target.state.props, self.target.edit.door()) {
            (_, Some(door)) => placement.and_then(|base| door.apply(base)),
            (Some(Value::Compound(props)), None) => match self.variant {
                None => placement
                    .and_then(|base| legacy_properties::resolve(source, base, targets, props)),
                Some(Variant::Head(head))
                    if self.target.state.name != "minecraft:skull"
                        && self.target.state.tile.is_none() =>
                {
                    legacy_properties::head_orientation(head.wall, props).map(|value| {
                        let head = head.oriented(value);
                        rule.variant = Some(Variant::Head(head));
                        head.state(source.unwrap_or(0))
                    })
                }
                // Color names have no standalone numeric states. The mount
                // supplies the ID and the explicit property fills the nibble.
                Some(Variant::Banner(banner)) => {
                    let mounts = crate::legacy::variants(banner.alias());
                    mounts
                        .first()
                        .and_then(|&base| legacy_properties::resolve(None, base, mounts, props))
                }
                _ => None,
            },
            (Some(_), None) => None,
            (None, None) if self.same_block => placement,
            (None, None) => placement.map(crate::legacy::stored_placement),
        };
        rule
    }
}

// Only numeric sections treat different names as aliases. The first
// variant is a placement default, so order can differ. Overlap alone
// (for example birch_planks and planks) does not imply identity.
fn numeric_aliases(from: &str, to: &str) -> bool {
    fn states(name: &str) -> &'static [u16] {
        // The older filters also match reserved metadata for these three
        // blocks. Compare the registered states without changing what
        // each filter selects or writing a new value to a reserved slot.
        crate::legacy::variants(match name {
            "minecraft:moving_piston" => "piston_extension",
            "minecraft:oak_door" => "wooden_door",
            "minecraft:cobblestone_stairs" => "stone_stairs",
            _ => name,
        })
    }
    let a = states(from);
    let b = states(to);
    !a.is_empty() && a.len() == b.len() && a.iter().all(|v| b.contains(v))
}

/// Rejections specific to pre-flattening sections. The native editor
/// adds a localized hint. The CLI and Details keep the exact rule names.
#[derive(Clone, Debug)]
pub enum NumericBlockError {
    Overlap([String; 2]),
    Properties(String),
    UnknownId(String),
    Bed,
}

impl NumericBlockError {
    fn overlap(a: &str, b: &str) -> Self {
        let mut names = [a.to_owned(), b.to_owned()];
        names.sort_unstable();
        Self::Overlap(names)
    }
}

impl std::fmt::Display for NumericBlockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Overlap([a, b]) => {
                write!(f, "overlapping numeric replacement rules for {a} and {b}")
            }
            Self::Properties(name) => {
                write!(f, "numeric blocks cannot store these properties for {name}")
            }
            Self::UnknownId(name) => write!(f, "no numeric ID for {name}"),
            Self::Bed => {
                f.write_str("a colored bed target requires a bed half from 17w15a or later")
            }
        }
    }
}

impl std::error::Error for NumericBlockError {}

struct NumericRules {
    states: Vec<Option<NumericRule>>,
    by_name: HashMap<&'static str, NumericRule>,
    source_ids: Box<[u8]>,
    direct: Option<DirectLookup>,
}

enum DirectTable {
    Plain(Box<[u16; 4096]>),
    WithProperties(Box<[DirectEdit]>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DirectEdit {
    Keep,
    Replace(u16),
    RetainEntity(u16),
    CheckProperties,
}

impl DirectEdit {
    fn compile(source: u16, rule: &NumericRule) -> Option<Self> {
        if rule.target.state.tile.is_some() {
            return None;
        }
        let explicit = rule.target.state.props.is_some();
        if rule.same_block && !explicit {
            return Some(Self::Keep);
        }
        if matches!(
            rule.target.edit,
            PropertyEdit::Note(_) | PropertyEdit::Structure(_)
        ) || (explicit && rule.state.is_none())
        {
            return Some(Self::CheckProperties);
        }
        let next = rule.state?;
        let compatible = tiles::remap_state(source, next);
        if rule.variant.is_some()
            || crate::legacy::plant_base(source)
            || (compatible.is_some() && rule.target.change != BlockChange::Compatible)
        {
            return None;
        }
        // Compatible pairs without container or neighbor work can
        // keep the original record directly from the lookup table.
        let next = if explicit {
            next
        } else {
            compatible.unwrap_or(next)
        };
        Some(if source == next {
            Self::Keep
        } else if crate::legacy::reserved_facing(next) {
            Self::CheckProperties
        } else if compatible.is_some() || (explicit && source >> 4 == next >> 4) {
            Self::RetainEntity(next)
        } else {
            Self::Replace(next)
        })
    }
}

// A context-dependent rule (e.g. a chest swap) only disqualifies
// sections that actually contain the source ID. Block entities that
// override numeric names are checked separately before using the table.
struct DirectLookup {
    context_ids: Box<[u8]>,
    table: DirectTable,
}

impl DirectLookup {
    fn compile(states: &[Option<NumericRule>], source_ids: &[u8]) -> Option<Self> {
        let mut edits = vec![DirectEdit::Keep; 4096].into_boxed_slice();
        let mut context_ids = Vec::new();
        for &id in source_ids {
            let start = usize::from(id) * 16;
            for i in start..start + 16 {
                if let Some(rule) = &states[i] {
                    let Some(edit) = DirectEdit::compile(i as u16, rule) else {
                        // Reject the whole ID, including upper plant halves
                        // whose species can come from a different section.
                        context_ids.push(id);
                        edits[start..start + 16].fill(DirectEdit::Keep);
                        break;
                    };
                    edits[i] = edit;
                }
            }
        }
        if context_ids.len() == source_ids.len() {
            return None;
        }
        let table = if edits.iter().any(|entry| {
            matches!(
                entry,
                DirectEdit::RetainEntity(_) | DirectEdit::CheckProperties
            )
        }) {
            DirectTable::WithProperties(edits)
        } else {
            DirectTable::Plain(Box::new(std::array::from_fn(|i| match edits[i] {
                DirectEdit::Replace(next) => next,
                _ => i as u16,
            })))
        };
        Some(Self {
            context_ids: context_ids.into(),
            table,
        })
    }

    fn for_section(&self, blocks: &[i8]) -> Option<&DirectTable> {
        (!contains_id(blocks, &self.context_ids)).then_some(&self.table)
    }
}

// Search up to three low ID bytes per pass. A hit still needs a state
// check because the Add nibble can change the block ID.
fn contains_id(blocks: &[i8], ids: &[u8]) -> bool {
    let bytes = bytemuck::cast_slice(blocks);
    ids.chunks(3).any(|group| match *group {
        [a, b, c] => memchr::memchr3(a, b, c, bytes).is_some(),
        [a, b] => memchr::memchr2(a, b, bytes).is_some(),
        [a] => memchr::memchr(a, bytes).is_some(),
        _ => unreachable!("groups of one to three source IDs"),
    })
}

impl NumericRules {
    fn may_match(&self, blocks: &[i8], tiles: &Tiles) -> bool {
        // Some names exist only on block entities or implicit red beds.
        contains_id(blocks, &self.source_ids)
            || (!self.by_name.is_empty() && tiles.in_section(blocks))
    }
}

pub(crate) struct Replacements {
    named: HashMap<String, Arc<Target>>,
    patterns: Option<Box<Patterns>>,
    numeric: OnceLock<Result<NumericRules, NumericBlockError>>,
    changes_controls: bool,
    changes_doors: bool,
    check_water_ticks: bool,
}

impl Replacements {
    pub(crate) fn is_identity(&self) -> bool {
        self.patterns.is_none() && self.named.values().all(|target| target.identity())
    }

    pub(crate) fn parse(text: &str) -> Result<Self> {
        let mut rules = HashMap::new();
        let mut patterns = Vec::new();
        for clause in split(text, ',')? {
            let (from, to) = clause.split_once('=').context("expected source=target")?;
            let parts = split(to, ';')?;
            ensure!(parts.len() <= 2, "one block entity per replacement");
            let (to, props) = if parts[0].starts_with('{') {
                let state = tags::parse(parts[0])?;
                let to = id(name(&state).context("block state requires Name")?)?;
                let props = properties(&state);
                if let Some(v) = props {
                    let Value::Compound(values) = v else {
                        bail!("block properties must be strings");
                    };
                    if let Some((key, _)) = values.iter().find(|(_, p)| p.as_str().is_none()) {
                        let mut issue =
                            BlockPropertyError::new(&to, key, PropertyProblem::NotString);
                        issue.locate(text, parts[0]);
                        return Err(issue.into());
                    }
                }
                ensure!(
                    matches!(&state,Value::Compound(t) if t.keys().all(|k| matches!(k.as_str(),"Name"|"id"|"Properties"|"properties"))),
                    "unknown block state field"
                );
                (to, props.cloned())
            } else {
                (id(parts[0])?, None)
            };
            let tile = if let Some(s) = parts.get(1) {
                let value = tags::parse(s)?;
                let size = fastnbt::to_bytes(&value)?.len() + 32;
                let Value::Compound(mut tags) = value else {
                    bail!("expected a block entity compound")
                };
                let block_id = id(tags
                    .get("id")
                    .and_then(Value::as_str)
                    .context("block entity requires id")?)?;
                tags.insert("id".into(), Value::String(block_id));
                Some((tags, size))
            } else {
                None
            };
            let state = Arc::new(Destination {
                name: to,
                props,
                tile,
            });
            match id(from) {
                Ok(block) => {
                    let target = Target::resolve(&block, state).map_err(|mut error| {
                        if let Some(issue) = error.downcast_mut::<BlockPropertyError>() {
                            issue.locate(text, parts[0]);
                        }
                        error
                    })?;
                    ensure!(
                        rules.insert(block, target).is_none(),
                        "duplicate replacement rule"
                    );
                }
                Err(error) => {
                    let Some(pattern) = block_patterns::source(from.trim()) else {
                        return Err(error);
                    };
                    patterns.push((pattern, state));
                }
            }
        }
        Ok(Self {
            patterns: Patterns::compile(patterns)?,
            changes_doors: rules.values().any(|rule| rule.edit.door().is_some()),
            check_water_ticks: rules
                .values()
                .any(|rule| control_ticks::carries_water(rule)),
            changes_controls: rules
                .iter()
                .any(|(source, target)| control_ticks::needs_index(source, target)),
            named: rules,
            numeric: OnceLock::new(),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Outcome {
    Unchanged,
    Settings,
    CheckHeights,
}

#[derive(Default)]
struct Pending {
    settings_changed: bool,
    storage_changed: bool,
    invalidate_terrain: bool,
    edges: crate::legacy::PlantEdges,
    tiles: Tiles,
    update_tiles: Vec<(u32, Variant)>,
    notes: Option<(notes::Patch, Affected)>,
    structures: structure_blocks::Patch,
    control_ticks: control_ticks::ControlTicks,
    // Compatible changes keep the original block entity.
    preserve_entities: Affected,
    containers: ContainerChanges,
    affected: Affected,
    new_tiles: Vec<Value>,
    size: usize,
}

// Section::read validated the arrays. Each byte carries two adjacent blocks'
// metadata. Read both states before writing either, including overlapping
// swaps. The high ID nibble belongs to the modded block and stays untouched.
fn rewrite_pairs(tags: &mut Tags, states: &[u16; 4096]) -> [u64; 64] {
    let [
        Some(Value::ByteArray(ids)),
        Some(Value::ByteArray(data)),
        add,
    ] = tags.get_disjoint_mut(["Blocks", "Data", "Add"])
    else {
        unreachable!("validated numeric section")
    };
    let add = match add {
        Some(Value::ByteArray(bytes)) => Some(bytes),
        _ => None,
    };
    let mut mask = [0u64; 64];
    for (i, ([a, b], bits)) in ids
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .zip(data.iter_mut())
        .enumerate()
    {
        let byte = *bits as u8;
        let left = u16::from(*a as u8) << 4 | u16::from(byte & 15);
        let right = u16::from(*b as u8) << 4 | u16::from(byte >> 4);
        let high = add.as_ref().map_or(0, |bytes| bytes[i] as u8);
        let next_left = if high & 0x0f == 0 {
            states[left as usize]
        } else {
            left
        };
        let next_right = if high & 0xf0 == 0 {
            states[right as usize]
        } else {
            right
        };
        let changed = u64::from(next_left != left) | (u64::from(next_right != right) << 1);
        if changed != 0 {
            *a = (next_left >> 4) as i8;
            *b = (next_right >> 4) as i8;
            *bits = ((next_left & 15) | (next_right << 4)) as i8;
            mask[i / 32] |= changed << (2 * (i % 32));
        }
    }
    mask
}

impl Pending {
    fn record_numeric(
        &mut self,
        y: i32,
        mask: [u64; 64],
        sites: Option<&mut Affected>,
    ) -> Result<()> {
        self.invalidate_terrain = true;
        ensure!(
            self.affected.0.insert(y, mask).is_none(),
            "duplicate section Y"
        );
        if let Some(sites) = sites {
            sites.0.insert(y, mask);
        }
        Ok(())
    }

    fn insert(&mut self, template: &(Tags, usize), chunk: Point, y: i32, i: usize) -> Result<()> {
        self.size += template.1;
        ensure!(
            self.size <= 32 * 1024 * 1024,
            "new block entities exceed 32 MiB"
        );
        let mut t = template.0.clone();
        let x = chunk.0.checked_mul(16).context("chunk X overflow")? + (i % 16) as i32;
        let z = chunk.1.checked_mul(16).context("chunk Z overflow")? + ((i / 16) % 16) as i32;
        for (key, v) in [("x", x), ("y", y * 16 + (i / 256) as i32), ("z", z)] {
            t.insert(key.into(), Value::Int(v));
        }
        self.new_tiles.push(Value::Compound(t));
        Ok(())
    }
}

impl Replacements {
    // Allocate the 256 IDs × 16 metadata table only if we encounter a numeric
    // section. Every section in the batch shares the same immutable rules.
    fn numeric_rules(&self) -> Result<&NumericRules> {
        self.numeric
            .get_or_init(|| {
                // Resolve the other source name only on conflict. Each
                // parsed clause owns a distinct Arc, even for equal targets.
                let overlap = |name: &str, previous: NumericRule| {
                    let (other, _) = self
                        .named
                        .iter()
                        .find(|(_, target)| Arc::ptr_eq(target, &previous.target))
                        .expect("compiled rule belongs to this replacement");
                    NumericBlockError::overlap(name, other)
                };
                let mut states = vec![None; 4096];
                let mut by_name = HashMap::new();
                for (name, target) in &self.named {
                    let targets = crate::legacy::variants(&target.state.name);
                    let rule = NumericRule {
                        target: target.clone(),
                        state: targets.first().copied(),
                        variant: Variant::target(&target.state.name),
                        bed_occupancy: if target.state.tile.is_none() {
                            tiles::BedOccupancy::parse(
                                name,
                                &target.state.name,
                                target.state.props.as_ref(),
                            )
                        } else {
                            None
                        },
                        same_block: target.change == BlockChange::Same
                            || numeric_aliases(name, &target.state.name),
                    };
                    if let Some(kind) = Variant::named(name) {
                        let placed = rule.placed(None, rule.state, targets);
                        if let Some(previous) = by_name.insert(kind.name(), placed) {
                            return Err(overlap(name, previous));
                        }
                        if let Some(alias) = kind.alias() {
                            let other = format!("minecraft:{alias}");
                            if self.named.contains_key(&other) {
                                return Err(NumericBlockError::overlap(name, &other));
                            }
                        }
                    }
                    let sources = crate::legacy::variants(name);
                    for &source in sources {
                        let placement = crate::legacy::replacement_state(source, sources, targets);
                        let mapped = rule.placed(Some(source), placement, targets);
                        if let Some(previous) = states[source as usize].replace(mapped) {
                            return Err(overlap(name, previous));
                        }
                    }
                }
                let (by_id, _) = states.as_chunks::<16>();
                let source_ids: Box<[u8]> = by_id
                    .iter()
                    .enumerate()
                    .filter(|(_, group)| group.iter().any(Option::is_some))
                    .map(|(id, _)| id as u8)
                    .collect();
                Ok(NumericRules {
                    direct: DirectLookup::compile(&states, &source_ids),
                    states,
                    by_name,
                    source_ids,
                })
            })
            .as_ref()
            .map_err(|error| error.clone().into())
    }

    fn numeric_section(
        &self,
        t: &mut Tags,
        version: i64,
        chunk: Point,
        work: &mut Pending,
        sites: Option<&mut Affected>,
    ) -> Result<()> {
        let Some(section) = crate::legacy::Section::read(t)? else {
            return Ok(());
        };
        let y = i32::try_from(
            t.get("Y")
                .and_then(Value::as_i64)
                .context("missing section Y")?,
        )?;
        ensure!((0..16).contains(&y), "legacy section outside world height");
        let rules = self.numeric_rules()?;
        if !rules.may_match(section.blocks, &work.tiles) {
            return Ok(());
        }
        work.control_ticks.numeric(y, &section, rules);
        let direct = match rules
            .direct
            .as_ref()
            .filter(|_| !work.tiles.in_section(section.blocks))
            .and_then(|lookup| lookup.for_section(section.blocks))
        {
            Some(DirectTable::Plain(states)) => {
                let mask = rewrite_pairs(t, states);
                if mask.iter().any(|&word| word != 0) {
                    work.record_numeric(y, mask, sites)?;
                }
                return Ok(());
            }
            Some(DirectTable::WithProperties(edits)) => Some(edits),
            None => None,
        };
        let mut changes = None;
        let mut mask = [0u64; 64];
        let mut preserve_entities = [0u64; 64];
        let mut write = |i: usize, next: u16, change: Outcome| {
            if change == Outcome::CheckHeights {
                mask[i / 64] |= 1 << (i % 64);
            }
            let (ids, bits) =
                changes.get_or_insert_with(|| (section.blocks.to_vec(), section.data.to_vec()));
            ids[i] = (next >> 4) as i8;
            crate::legacy::put_nibble(bits, i, next);
        };
        for i in 0..4096 {
            let state = section.state(i);
            if let Some(states) = direct {
                // Extended IDs lie outside the vanilla state table.
                match states.get(state as usize) {
                    None | Some(DirectEdit::Keep) => continue,
                    Some(&DirectEdit::Replace(next)) => {
                        write(i, next, Outcome::CheckHeights);
                        continue;
                    }
                    Some(&DirectEdit::RetainEntity(next)) => {
                        write(i, next, Outcome::CheckHeights);
                        preserve_entities[i / 64] |= 1 << (i % 64);
                        continue;
                    }
                    Some(DirectEdit::CheckProperties) => {}
                }
            }
            let matched = work.edges.resolve(&section, Some(y), i, state);
            let stored = work.tiles.at(state, Some(y), i);
            let by_state = || rules.states.get(matched as usize).and_then(Option::as_ref);
            let rule = match stored {
                Some(record) => rules.by_name.get(record.name()).or_else(|| {
                    // Broad aliases are keyed by the original physical ID.
                    if record.variant.and_then(Variant::alias).is_some() {
                        by_state()
                    } else {
                        None
                    }
                }),
                None => by_state(),
            };
            let Some(rule) = rule else { continue };
            let target = &rule.target;
            if rule.same_block && target.state.tile.is_none() && target.state.props.is_none() {
                continue;
            }
            if let PropertyEdit::Structure(mode) = target.edit
                && target.state.tile.is_none()
            {
                work.structures.mark(mode, y, i)?;
                if state != mode.numeric() {
                    write(i, mode.numeric(), Outcome::Settings);
                    work.settings_changed = true;
                }
                continue;
            }
            if let PropertyEdit::Note(patch) = target.edit
                && patch.numeric()
                && target.state.tile.is_none()
            {
                // Both names resolve to the single state 25:0. Overlap
                // checks ensure that only one patch can match in a chunk.
                let (_, positions) = work
                    .notes
                    .get_or_insert_with(|| (patch, Affected::default()));
                ensure!(positions.mark(y, i), "duplicate note block position");
                continue;
            }
            // Occupancy and wool color are independent. After updating the
            // head bit, use the ordinary color path to keep the original
            // record, including its numeric tag width and extra fields.
            let state = if let Some(occupancy) = rule.bed_occupancy {
                let next = occupancy.apply(state);
                if next != state {
                    write(i, next, Outcome::Settings);
                    work.settings_changed = true;
                }
                next
            } else {
                state
            };
            let explicit = rule.bed_occupancy.is_none() && target.state.props.is_some();
            ensure!(
                !explicit || rule.state.is_some(),
                NumericBlockError::Properties(target.state.name.clone())
            );
            let variant = rule
                .variant
                .map(|kind| kind.for_record(&target.state.name, stored));
            // An exact head name covers several metadata values, so its
            // no-drop flag is only known at the matching position.
            let placement = match variant {
                Some(Variant::Head(head)) if explicit => Some(head.state(state)),
                _ => rule.state,
            };
            if target.state.tile.is_none() {
                // A record can change while the physical state remains
                // identical. Conversely, an identity edit must not drop
                // custom tag data, stale metadata or ticks.
                if (target.state.name == "minecraft:skull" && tiles::is_skull(state))
                    || (target.state.name == "minecraft:bed" && tiles::is_bed(state))
                {
                    continue;
                }
                if let Some(kind) = variant {
                    let unchanged = match stored {
                        Some(old) => {
                            old.name() == kind.name()
                                && (!explicit
                                    || (placement == Some(state)
                                        && kind.rotation().is_none_or(|r| old.rotation == Some(r))))
                        }
                        // An explicit color needs a new record even when
                        // the requested orientation is already stored.
                        None => placement == Some(state) && (!explicit || rule.same_block),
                    };
                    if unchanged {
                        continue;
                    }
                }
            }
            // Color is local to a single half. Never turn an unrelated
            // block into an unpaired colored bed or change the other half.
            if matches!(variant, Some(Variant::Bed(_))) {
                ensure!(tiles::can_color_bed(state, version), NumericBlockError::Bed);
            }
            let variant = variant.filter(|kind| {
                !matches!(kind, Variant::Pot(_))
                    || version > 0
                    || stored.is_some()
                    || target.state.tile.is_some()
            });
            let next = match (explicit, rule.same_block, variant) {
                // A block entity template alone does not reset metadata.
                (false, true, _) => state,
                (false, _, Some(kind)) => kind.state(state),
                _ => placement
                    .with_context(|| NumericBlockError::UnknownId(target.state.name.clone()))?,
            };
            let compatible = tiles::remap_state(state, next);
            let next = if explicit {
                // The compiled state already accounts for the source's
                // placement. Reapplying it would undo an explicit facing.
                next
            } else if let Some(remapped) = compatible {
                remapped
            } else if matched != state && crate::legacy::plant_base(next) {
                // A different tall plant changes species at the lower block.
                // Keep the upper flag and any orientation bits intact.
                state
            } else {
                next
            };
            if next == state && target.state.tile.is_none() && variant.is_none() && stored.is_none()
            {
                continue;
            }
            // Explicit facing can repair a reserved direction, but
            // a material change must never propagate it.
            ensure!(
                next == state || !crate::legacy::reserved_facing(next),
                NumericBlockError::Properties(target.state.name.clone())
            );
            if let Some(tile) = &target.state.tile {
                work.insert(tile, chunk, y, i)?;
            } else if compatible.is_some()
                || (explicit
                    && state >> 4 == next >> 4
                    && (variant.is_none() || rule.same_block)
                    && variant.and_then(Variant::rotation).is_none())
            {
                // A color change still needs the variant update below,
                // even if the numeric block ID stays the same.
                preserve_entities[i / 64] |= 1 << (i % 64);
                if let BlockChange::Container(kind) = target.change {
                    work.containers.mark(y, i, kind, false, version);
                }
            } else if let Some(kind) = variant {
                if let Some(index) = kind.kept_index(stored) {
                    work.update_tiles.push((index, kind));
                    if next == state || matches!(kind, Variant::Pot(_)) {
                        // A color or floor rotation only changes the record.
                        // Replanting can also clear stale pot metadata. Neither
                        // needs section cleanup, relighting or tick removal.
                        if next != state {
                            write(i, next, Outcome::Settings);
                        }
                        work.settings_changed = true;
                        continue;
                    }
                    preserve_entities[i / 64] |= 1 << (i % 64);
                } else {
                    work.insert(&kind.tile(version, stored), chunk, y, i)?;
                    if matches!(kind, Variant::Bed(_)) && next == state {
                        // Adding a missing color record to an existing bed
                        // leaves the block, its lighting and ticks intact.
                        work.settings_changed = true;
                        continue;
                    }
                }
            }
            write(i, next, Outcome::CheckHeights);
        }
        if mask.iter().any(|&word| word != 0) {
            work.record_numeric(y, mask, sites)?;
            if preserve_entities.iter().any(|&word| word != 0) {
                work.preserve_entities.0.insert(y, preserve_entities);
            }
        }
        if let Some((ids, bits)) = changes {
            t.insert(
                "Blocks".into(),
                Value::ByteArray(fastnbt::ByteArray::new(ids)),
            );
            t.insert(
                "Data".into(),
                Value::ByteArray(fastnbt::ByteArray::new(bits)),
            );
        }
        Ok(())
    }
}

impl ChunkRules<'_> {
    fn section(
        &self,
        t: &mut Tags,
        version: i64,
        chunk: Point,
        work: &mut Pending,
        sites: Option<&mut Affected>,
        edits: &mut packed_ticks::SectionEdits<'_>,
    ) -> Result<Option<PaletteOrder>> {
        if t.contains_key("Blocks") {
            if !self.base.named.is_empty() {
                self.base.numeric_section(t, version, chunk, work, sites)?;
            }
            return Ok(None);
        }
        let Some(states) = States::read(t)? else {
            return Ok(None);
        };
        let y = i32::from(i8::try_from(
            t.get("Y")
                .and_then(Value::as_i64)
                .context("missing section Y")?,
        )?);
        let mut structure_mode = None;
        let rules = states
            .palette
            .iter()
            .map(|entry| {
                let block = name(entry).context("missing block ID")?;
                let props = properties(entry);
                let matched = self.get(block).filter(|rule| {
                    // The block entity can still hold the old mode after
                    // an earlier palette-only edit. Check it even on a no-op.
                    if let PropertyEdit::Structure(mode) = rule.edit
                        && rule.state.tile.is_none()
                    {
                        structure_mode = Some(mode);
                    }
                    rule.state.tile.is_some()
                        || rule.change != BlockChange::Same
                        || rule.changes_properties(props)
                });
                Ok(matched.map(|rule| (rule, sites.is_some() && !rule.keeps_poi(block, props))))
            })
            .collect::<Result<Vec<_>>>()?;
        let unchanged = rules.iter().all(Option::is_none);
        if unchanged && structure_mode.is_none() {
            return Ok(None);
        }
        let mut indices = [0u16; 4096];
        if let Some(mode) = structure_mode {
            states.unpack(&mut indices)?;
            let matching: Vec<_> = states
                .palette
                .iter()
                .map(|entry| name(entry) == Some("minecraft:structure_block"))
                .collect();
            for (i, &slot) in indices.iter().enumerate() {
                if matching[slot as usize] {
                    work.structures.mark(mode, y, i)?;
                }
            }
        }
        if unchanged {
            return Ok(None);
        }
        work.control_ticks.named(y, &states, &rules)?;
        edits.filter_ticks(y, &states, &rules)?;
        let strings = states.palette[0].as_str().is_some();
        let fmt = if strings
            && !rules.iter().flatten().any(|(r, _)| {
                r.state.props.is_some() || matches!(r.change, BlockChange::Mount { .. })
            }) {
            Format::Strings
        } else if strings || get(&states.palette[0], "Name").is_none() {
            Format::Modern
        } else {
            Format::Classic
        };

        let mut mask = [0u64; 64];
        let mut preserve_entities = [0u64; 64];
        let mut remove_sites = [0u64; 64];
        let mut remap = vec![None; states.palette.len()];
        let mut output = block_palette::Palette::new(states.palette.len());
        // A single-state section with no stored indices (or the classic
        // all-zero array) needs one remap. Explicit tile templates still
        // need every coordinate, and nonzero words need full validation.
        let uniform = matches!(rules.as_slice(), [Some((rule, _))] if rule.state.tile.is_none())
            && (states.words.is_empty()
                || (states.words.len() == 256 && states.words.iter().all(|&word| word == 0)));
        let count = if uniform { 1 } else { indices.len() };
        let plain = !uniform
            && rules
                .iter()
                .flatten()
                .all(|(rule, remove)| rule.simple_replacement() && (sites.is_none() || *remove));
        let four: Option<&[u64; 256]> = states.words.try_into().ok().filter(|_| plain);
        if !uniform && four.is_none() && structure_mode.is_none() {
            states.unpack(&mut indices)?;
        }
        let mut invalidate_terrain = work.invalidate_terrain;
        let mut resolve = |old: usize| -> Result<u16> {
            use block_palette::Entry;
            // Only used entries take part. An unused palette entry must
            // not force a relight, and a later section cannot undo one.
            if !invalidate_terrain && let Some((rule, _)) = rules[old] {
                invalidate_terrain = !rule.keeps_terrain();
            }
            let entry = match rules[old] {
                Some((rule, _))
                    if rule.change != BlockChange::Same || rule.state.props.is_some() =>
                {
                    rule.check_version(version)?;
                    Entry::Changed(rule.value(fmt, &states.palette[old])?)
                }
                _ if strings && fmt == Format::Modern => Entry::Changed(Value::Compound(
                    Tags::from([(String::new(), states.palette[old].clone())]),
                )),
                _ => Entry::Original(old),
            };
            Ok(output.insert(states.palette, entry))
        };
        let mut settings_changed = false;
        let mut packed = None;
        if plain {
            // No per-position block entity or settings work. All of these
            // changes remove obsolete POIs if a companion file is present.
            let map = |old: usize| Ok((resolve(old)?, rules[old].is_some()));
            if let Some(words) = four {
                packed = block_packing::remap_four(words, &mut remap, &mut mask, map)?;
            } else {
                block_packing::remap_plain(&mut indices, &mut remap, &mut mask, map)?;
            }
            if sites.is_some() {
                remove_sites = mask;
            }
        } else {
            for (i, dst) in indices[..count].iter_mut().enumerate() {
                let old = usize::from(*dst);
                // Keep these positions out of the cleanup mask even in a
                // mixed edit that removes records on neighboring blocks.
                if let Some((rule, _)) = rules[old]
                    && rule.settings_only()
                {
                    settings_changed = true;
                    work.storage_changed |= matches!(rule.edit, PropertyEdit::Storage);
                } else if let Some((rule, remove_site)) = rules[old] {
                    let bit = 1 << (i % 64);
                    mask[i / 64] |= bit;
                    if remove_site {
                        remove_sites[i / 64] |= bit;
                    }
                    if let Some(tile) = &rule.state.tile {
                        work.insert(tile, chunk, y, i)?;
                    } else if rule.preserves_entity() {
                        preserve_entities[i / 64] |= bit;
                        if let BlockChange::Container(kind) = rule.change {
                            work.containers.mark(y, i, kind, uniform, version);
                        }
                    }
                }
                if let Some(mapped) = remap[old] {
                    *dst = mapped;
                    continue;
                }

                *dst = resolve(old)?;
                remap[old] = Some(*dst);
            }
        }
        if uniform {
            for bits in [&mut mask, &mut preserve_entities, &mut remove_sites] {
                if bits[0] != 0 {
                    bits.fill(u64::MAX);
                }
            }
        }
        if !settings_changed && mask.iter().all(|v| *v == 0) {
            return Ok(None);
        }
        work.settings_changed |= settings_changed;
        work.invalidate_terrain = invalidate_terrain;
        ensure!(
            work.affected.0.insert(y, mask).is_none(),
            "duplicate section Y"
        );
        if let Some(sites) = sites
            && remove_sites.iter().any(|&word| word != 0)
        {
            sites.0.insert(y, remove_sites);
        }
        if preserve_entities.iter().any(|&word| word != 0) {
            work.preserve_entities.0.insert(y, preserve_entities);
        }
        let nested = t.contains_key("block_states");
        // The palette can shrink without a corresponding repack. Only
        // 4- and 8-bit widths have identical compact and padded layouts.
        let padded = match states.words.len() {
            0 | 256 | 512 => nested || version >= 2529,
            words => !words.is_multiple_of(64),
        };
        // A block's settings can change without changing its palette
        // index. Only reuse the original words after full index validation
        // and a width check. Some saves retain oversized packed arrays.
        let bits = width(remap.len());
        let word_count = if padded {
            4096usize.div_ceil(64 / bits)
        } else {
            64 * bits
        };
        let reuse_words = states.words.len() == word_count
            && remap
                .iter()
                .enumerate()
                .all(|(i, &new)| new == Some(i as u16));
        let repack = four.is_none() && !reuse_words;
        let (states, p, d) = if nested {
            let Some(Value::Compound(b)) = t.get_mut("block_states") else {
                bail!("missing states")
            };
            (b, "palette", "data")
        } else {
            (t, "Palette", "BlockStates")
        };
        let Some(Value::List(original)) = states.get_mut(p) else {
            bail!("missing block palette")
        };
        let track_indices = output.track_indices;
        let palette = output.finish(original);
        if palette.len() == 1 && nested {
            states.remove(d);
        } else if let Some(data) = packed {
            states.insert(d.into(), Value::LongArray(data));
        } else if repack {
            let data = if uniform {
                LongArray::new(vec![0; 256])
            } else {
                pack(&indices, width(palette.len()), padded)
            };
            states.insert(d.into(), Value::LongArray(data));
        }
        states.insert(p.into(), Value::List(palette));
        Ok(track_indices.then_some(remap))
    }
}

impl Replacements {
    pub fn apply(
        &self,
        t: &mut Tags,
        version: i64,
        chunk: Point,
        legacy_span: Option<crate::heights::Span>,
        moves: &mut Records,
        mut sites: Option<&mut Affected>,
    ) -> Result<Outcome> {
        let legacy = legacy_span.is_some();
        for (key, coord) in [("xPos", chunk.0), ("zPos", chunk.1)] {
            if let Some(tag) = t.get(key) {
                ensure!(
                    tag.as_i64() == Some(i64::from(coord)),
                    "chunk {key} disagrees with the region slot"
                );
            }
        }
        let mut work = Pending {
            tiles: Tiles::read(t, version)?,
            ..Pending::default()
        };
        let section_key = if t.contains_key("sections") {
            "sections"
        } else {
            "Sections"
        };
        let rules = ChunkRules::resolve(self, t.get(section_key))?;
        if rules.changes_controls || rules.check_water_ticks {
            work.control_ticks = control_ticks::ControlTicks::read(t, chunk, &rules);
        }
        if let Some((sections, mut edits)) =
            packed_ticks::SectionEdits::split(t, section_key, legacy_span, moves)?
        {
            if rules.changes_doors {
                rules.validate_doors(sections, &work.tiles)?;
            }
            work.edges = crate::legacy::PlantEdges::read(sections)?;
            for (index, section) in sections.iter_mut().enumerate() {
                let Value::Compound(tags) = section else {
                    bail!("invalid terrain section")
                };
                if let Some(order) = rules.section(
                    tags,
                    version,
                    chunk,
                    &mut work,
                    sites.as_deref_mut(),
                    &mut edits,
                )? {
                    edits.records.palette(section_key, index, order);
                }
            }
        }
        // Apply by original index before removals compact the list. The
        // coordinate and entity type were checked when reading the section.
        if !work.update_tiles.is_empty() {
            let Some(Value::List(records)) = t.get_mut("TileEntities") else {
                bail!("missing numeric block entities")
            };
            for &(index, kind) in &work.update_tiles {
                let Some(Value::Compound(tags)) = records.get_mut(index as usize) else {
                    bail!("missing numeric block entity at index {index}")
                };
                kind.update_kept(tags, version);
            }
        }
        work.settings_changed |= work.structures.apply(t, chunk, legacy)?;
        let retuned = match &work.notes {
            Some((patch, positions)) => patch.apply(t, chunk, positions)?,
            None => false,
        };
        let settings_only = work.settings_changed
            && work
                .affected
                .0
                .values()
                .all(|mask| mask.iter().all(|word| *word == 0));
        if !settings_only {
            if work.affected.0.is_empty() {
                return Ok(if retuned {
                    Outcome::Settings
                } else {
                    Outcome::Unchanged
                });
            }
            work.clean(t, chunk, moves)?;
        }
        // A settings edit can add a missing record. Append after cleanup
        // so a mixed edit never removes a newly inserted block entity.
        if !work.new_tiles.is_empty() {
            let key = if legacy {
                "TileEntities"
            } else {
                "block_entities"
            };
            let Value::List(tiles) = t
                .entry(key.into())
                .or_insert_with(|| Value::List(Vec::new()))
            else {
                bail!("invalid block entities")
            };
            tiles.extend(work.new_tiles);
        }
        // Storage edits still fill missing maps without discarding light.
        if settings_only {
            return Ok(if work.storage_changed {
                Outcome::CheckHeights
            } else {
                Outcome::Settings
            });
        }
        if work.invalidate_terrain {
            sections::invalidate_blocks(t);
        }
        Ok(Outcome::CheckHeights)
    }
}

fn width(len: usize) -> usize {
    ((usize::BITS - (len - 1).leading_zeros()) as usize).max(4)
}

#[derive(Clone, Copy, PartialEq)]
enum Format {
    Classic,
    Modern,
    Strings,
}

impl Target {
    fn changes_properties(&self, original: Option<&Value>) -> bool {
        if self.merges_properties()
            && let Some(Value::Compound(edits)) = &self.state.props
            && let Some(Value::Compound(old)) = original
        {
            return edits.iter().any(|(key, value)| old.get(key) != Some(value));
        }
        self.state.props.is_some() && original != self.state.props.as_ref()
    }

    fn value(&self, fmt: Format, original: &Value) -> Result<Value> {
        let mut explicit = if self.merges_properties() {
            let mut props = match (self.change, properties(original)) {
                (BlockChange::Rail { plain }, Some(Value::Compound(old))) => {
                    BlockChange::rail_properties(plain, old)
                }
                (_, Some(Value::Compound(old))) => old.clone(),
                _ if self.edit.door().is_some() => bail!("missing door properties"),
                (_, None) => Tags::new(),
                _ => bail!("invalid properties for {}", self.state.name),
            };
            if let Some(Value::Compound(edits)) = &self.state.props {
                self.change.remount(&mut props, Some(edits))?;
                self.edit.merge(&mut props, edits)?;
            }
            Some(Value::Compound(props))
        } else {
            self.state.props.clone()
        };
        // Changing properties on the same block leaves its extension data
        // in place. The compact empty-key spelling needs an explicit id
        // once it has properties.
        if self.change == BlockChange::Same
            && let Value::Compound(old) = original
            && let Some(props) = explicit.take()
        {
            let mut state = old.clone();
            if !state.contains_key("Name")
                && !state.contains_key("id")
                && let Some(id) = state.remove("")
            {
                state.insert("id".into(), id);
            }
            let key = if state.contains_key("Properties")
                || (state.contains_key("Name") && !state.contains_key("properties"))
            {
                "Properties"
            } else {
                "properties"
            };
            state.insert(key.into(), props);
            return Ok(Value::Compound(state));
        }
        let n = Value::String(self.state.name.clone());
        if fmt == Format::Strings {
            return Ok(n);
        }
        let values = match explicit {
            Some(explicit) => Some(explicit),
            None => self.change.inherited(original)?,
        };
        let (id, props) = match fmt {
            Format::Classic => ("Name", "Properties"),
            _ if values.is_some() => ("id", "properties"),
            _ => ("", "properties"),
        };
        let mut t = Tags::from([(id.into(), n)]);
        if let Some(v) = values {
            t.insert(props.into(), v);
        }
        Ok(Value::Compound(t))
    }
}

// Counts borrow just the identifiers. Editors keep the complete state tags.
// Both views share the same packed layout and index validation.
pub(crate) struct States<'a, T = Value> {
    pub palette: &'a [T],
    words: &'a [u64],
}
impl<'a> States<'a> {
    pub fn read(section: &'a Tags) -> Result<Option<Self>> {
        ensure!(
            !section.contains_key("Blocks"),
            "pre-flattening numeric blocks are unsupported for this operation"
        );
        let (states, p, d) = match section.get("block_states") {
            Some(Value::Compound(t)) => (t, "palette", "data"),
            None if !section.contains_key("Palette") && !section.contains_key("BlockStates") => {
                return Ok(None);
            }
            None => (section, "Palette", "BlockStates"),
            _ => bail!("invalid block states"),
        };
        let Some(Value::List(palette)) = states.get(p) else {
            bail!("missing block palette")
        };
        let words = match states.get(d) {
            Some(Value::LongArray(v)) => Some(&v[..]),
            None => None,
            _ => bail!("missing packed block indices"),
        };
        Self::from_arrays(palette, words).map(Some)
    }
}
impl<'a, T> States<'a, T> {
    pub(crate) fn from_arrays(palette: &'a [T], words: Option<&'a [i64]>) -> Result<Self> {
        ensure!(
            words.is_some() || palette.len() == 1,
            "missing packed block indices"
        );
        let view = Self {
            palette,
            words: bytemuck::cast_slice(words.unwrap_or_default()),
        };
        view.index(0)?;
        Ok(view)
    }

    pub fn index(&self, i: usize) -> Result<usize> {
        conic_worldmap::decode_block_index(self.words, self.palette.len(), i)
            .context("invalid packed block index")
    }
}

#[derive(Default)]
pub(crate) struct Affected(BTreeMap<i32, [u64; 64]>);

impl Affected {
    // Only touch records at selected positions. Check every position before
    // updating the first one, even if its requested setting already matches.
    fn changed_records(
        &self,
        records: &[Value],
        chunk: Point,
        kind: &str,
        changed: impl Fn(&Tags) -> Result<bool>,
    ) -> Result<Vec<usize>> {
        let mut seen = Self::default();
        let mut indices = Vec::new();
        for (index, record) in records.iter().enumerate() {
            let Value::Compound(tags) = record else {
                continue;
            };
            let coord = |key: &str| i32::try_from(tags.get(key)?.as_i64()?).ok();
            let (Some(x), Some(y), Some(z)) = (coord("x"), coord("y"), coord("z")) else {
                continue;
            };
            if !self.hit(chunk, x, y, z) {
                continue;
            }
            let i = ((y & 15) * 256 + (z & 15) * 16 + (x & 15)) as usize;
            ensure!(
                seen.mark(y >> 4, i),
                "duplicate {kind} entity at {x}, {y}, {z}"
            );
            if changed(tags).with_context(|| format!("invalid {kind} at {x}, {y}, {z}"))? {
                indices.push(index);
            }
        }
        ensure!(seen.0 == self.0, "missing {kind} entity");
        Ok(indices)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn mark(&mut self, section: i32, i: usize) -> bool {
        let word = &mut self.0.entry(section).or_insert([0; 64])[i / 64];
        let bit = 1 << (i % 64);
        let fresh = *word & bit == 0;
        *word |= bit;
        fresh
    }

    fn hit(&self, chunk: Point, x: i32, y: i32, z: i32) -> bool {
        if (x >> 4, z >> 4) != chunk {
            return false;
        }
        let i = ((y & 15) * 256 + (z & 15) * 16 + (x & 15)) as usize;
        self.0
            .get(&(y >> 4))
            .is_some_and(|mask| mask[i / 64] & (1 << (i % 64)) != 0)
    }
    pub fn clean_poi(&self, tags: &mut Tags, chunk: Point, moves: &mut Records) -> Result<bool> {
        let Some(sections) = tags.get_mut("Sections") else {
            return Ok(false);
        };
        let Value::Compound(sections) = sections else {
            bail!("invalid POI sections")
        };
        let mut changed = false;
        for y in self.0.keys() {
            let Some(section) = sections.get_mut(&y.to_string()) else {
                continue;
            };
            let Value::Compound(t) = section else {
                bail!("invalid POI section")
            };
            if let Some(records) = sections::poi_records(t)? {
                moves.filter_poi(*y, records, |record| {
                    !matches!(get(record, "pos"),Some(Value::IntArray(p))
                        if p.len() == 3 && self.hit(chunk, p[0], p[1], p[2]))
                });
            }
            t.insert("Valid".into(), Value::Byte(0));
            changed = true;
        }
        Ok(changed)
    }
}

impl Pending {
    fn clean(&self, tags: &mut Tags, chunk: Point, moves: &mut Records) -> Result<()> {
        for key in [
            "block_entities",
            "TileEntities",
            "block_ticks",
            "fluid_ticks",
            "TileTicks",
            "LiquidTicks",
        ] {
            if let Some(list) = tags.get_mut(key) {
                let Value::List(records) = list else {
                    bail!("invalid {key}")
                };
                moves.filter(key, records, |rec| {
                    let coord = |k| i32::try_from(get(rec, k)?.as_i64()?).ok();
                    let (Some(x), Some(y), Some(z)) = (coord("x"), coord("y"), coord("z")) else {
                        return true;
                    };
                    if !self.affected.hit(chunk, x, y, z) {
                        return true;
                    }
                    let i = ((y & 15) * 256 + (z & 15) * 16 + (x & 15)) as usize;
                    if matches!(key, "block_ticks" | "TileTicks") {
                        return self.control_ticks.redirect(y >> 4, i, rec);
                    }
                    if matches!(key, "fluid_ticks" | "LiquidTicks") {
                        return self.control_ticks.keep_water(y >> 4, i, rec);
                    }
                    if matches!(key, "block_entities" | "TileEntities")
                        && self.preserve_entities.hit(chunk, x, y, z)
                    {
                        self.containers.update(chunk, x, y, z, rec);
                        return true;
                    }
                    false
                });
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastnbt::nbt;

    impl Replacements {
        pub(super) fn replace(
            &self,
            t: &mut Tags,
            version: i64,
            chunk: Point,
            legacy: bool,
            moves: &mut Records,
            sites: Option<&mut Affected>,
        ) -> Result<bool> {
            let span = legacy.then(crate::heights::Span::default);
            Ok(self.apply(t, version, chunk, span, moves, sites)? != Outcome::Unchanged)
        }
    }

    #[test]
    fn ordinary_replacements_skip_tick_indexing() -> Result<()> {
        let simple = Replacements::parse("stone=dirt,red_wool=blue_wool,lantern=air")?;
        assert!(!simple.changes_controls && !simple.check_water_ticks);
        let lamp = Replacements::parse("lantern=soul_lantern")?;
        assert!(!lamp.changes_controls && lamp.check_water_ticks);
        for (wet, expected) in [("true", true), ("false", false)] {
            let rule = format!("oak_slab={{Name:oak_slab,Properties:{{waterlogged:'{wet}'}}}}");
            let parsed = Replacements::parse(&rule)?;
            assert_eq!(parsed.check_water_ticks, expected);
            assert!(!parsed.changes_controls);
        }
        let mixed = Replacements::parse("stone=dirt,lightning_rod=exposed_lightning_rod")?;
        assert!(mixed.changes_controls && mixed.check_water_ticks);
        Ok(())
    }

    #[test]
    fn direct_edits_match_the_general_path_for_every_numeric_state() -> Result<()> {
        let ids = (0..4096).map(|n| (n >> 4) as i8).collect::<Vec<_>>();
        // Every ID occupies sixteen consecutive slots with metadata 0..=15.
        let bits = [0x10u8, 0x32, 0x54, 0x76, 0x98, 0xba, 0xdc, 0xfe]
            .map(|pair| pair as i8)
            .repeat(256);
        let plain = "stone=dirt,dirt=stone,log=birch_log,oak_stairs=brick_stairs,\
                     red_wool=blue_wool,blue_wool=red_wool,flowing_water=lava,\
                     portal=nether_portal,stone_button=wooden_button,\
                     cobblestone={Name:rail,Properties:{shape:north_east}}";
        let mixed = format!(
            "{plain},repeater={{Name:repeater,Properties:{{delay:'3'}}}},\
             vine={{Name:vine,Properties:{{west:'true'}}}},\
             redstone_lamp={{Name:redstone_lamp,Properties:{{lit:'false'}}}},\
             chain_command_block=command_block,red_shulker_box=blue_shulker_box"
        );
        let check = |edit: &Replacements, add: Option<u8>| -> Result<_> {
            let Value::Compound(mut section) = nbt!({
                "Y":3i8, "Blocks":fastnbt::ByteArray::new(ids.clone()),
                "Data":fastnbt::ByteArray::new(bits.clone())
            }) else {
                unreachable!()
            };
            if let Some(high) = add {
                section.insert(
                    "Add".into(),
                    Value::ByteArray(fastnbt::ByteArray::new(vec![high as i8; 2048])),
                );
            }
            let mut pending = Pending::default();
            let mut sites = Affected::default();
            edit.numeric_section(&mut section, 1343, (0, 0), &mut pending, Some(&mut sites))?;
            let both_extended = add.is_some_and(|v| v & 15 != 0 && v >> 4 != 0);
            assert_eq!(pending.affected.0.is_empty(), both_extended);
            assert_eq!(sites.0, pending.affected.0);
            Ok((section, pending.affected.0, pending.preserve_entities.0))
        };
        for (rules, simple) in [(plain, true), (mixed.as_str(), false)] {
            let edit = Replacements::parse(rules)?;
            let table = &edit.numeric_rules()?.direct.as_ref().unwrap().table;
            assert_eq!(matches!(table, DirectTable::Plain(_)), simple);
            let mut general = Replacements::parse(rules)?;
            general.numeric_rules()?;
            general.numeric.get_mut().unwrap().as_mut().unwrap().direct = None;
            // Test both an absent Add array and every combination of high
            // nibbles on the two sides of the same metadata byte.
            for add in std::iter::once(None).chain((0..=255).map(Some)) {
                assert_eq!(check(&edit, add)?, check(&general, add)?, "{add:?}");
            }
        }
        Ok(())
    }

    #[test]
    fn numeric_prefilter_checks_every_group_and_falls_back_to_tiles() -> Result<()> {
        let old = Tiles::read(&Tags::new(), 100)?;
        let mut clauses = vec!["red_bed=stone".to_owned()];
        // Each ore contributes one low ID. Exercise every remainder,
        // including a signed byte above 127 and a tile-only source.
        for ore in ["gold", "iron", "coal", "lapis", "diamond", "emerald"] {
            clauses.push(format!("{ore}_ore=stone"));
            let edit = Replacements::parse(&clauses.join(","))?;
            let rules = edit.numeric_rules()?;
            assert_eq!(rules.source_ids.len(), clauses.len() - 1);
            let mut blocks = [0i8; 4096];
            assert!(!rules.may_match(&blocks, &old));
            for id in rules.source_ids.iter().copied().chain([26]) {
                blocks[4095] = id as i8;
                assert!(rules.may_match(&blocks, &old), "{ore} / {id}");
            }
        }
        Ok(())
    }

    #[test]
    fn numeric_shortcuts_keep_context_dependent_edits() -> Result<()> {
        let commands = Replacements::parse("command_block=chain_command_block")?;
        let DirectTable::WithProperties(table) =
            &commands.numeric_rules()?.direct.as_ref().unwrap().table
        else {
            panic!("command swaps should compile to direct edits");
        };
        assert_eq!(
            table[137 * 16 + 13],
            DirectEdit::RetainEntity(211 * 16 + 13)
        );
        assert_eq!(table[137 * 16 + 14], DirectEdit::CheckProperties);
        let stairs = Replacements::parse("oak_stairs={Name:oak_stairs,Properties:{half:top}}")?;
        let DirectTable::WithProperties(table) =
            &stairs.numeric_rules()?.direct.as_ref().unwrap().table
        else {
            panic!("reserved metadata needs a checked lookup");
        };
        assert_eq!(table[53 * 16], DirectEdit::RetainEntity(53 * 16 + 4));
        assert_eq!(table[53 * 16 + 4], DirectEdit::Keep);
        assert_eq!(table[53 * 16 + 8], DirectEdit::CheckProperties);
        for rule in [
            "lilac=rose_bush",
            "stone=potted_poppy",
            "chest=trapped_chest",
            "stone=mod:unknown",
        ] {
            assert!(
                Replacements::parse(rule)?.numeric_rules()?.direct.is_none(),
                "{rule}"
            );
        }
        let mut ids = [0i8; 4096];
        let old = Tiles::read(&Tags::new(), 100)?;
        for rule in ["red_bed=stone", "red_bed=stone,dirt=gravel"] {
            let edit = Replacements::parse(rule)?;
            let rules = edit.numeric_rules()?;
            ids[4095] = 0;
            assert!(!rules.may_match(&ids, &old));
            ids[4095] = 26;
            assert!(rules.may_match(&ids, &old));
        }
        Ok(())
    }

    #[test]
    fn mixed_numeric_rules_use_the_table_only_outside_context_sections() -> Result<()> {
        let changes = "oak_stairs=brick_stairs,oak_door=birch_door,chest=trapped_chest,\
                       lilac=peony,stone=potted_poppy,dirt=mod:unknown";
        let parsed = Replacements::parse(changes)?;
        let rules = parsed.numeric_rules()?;
        let lookup = rules.direct.as_ref().unwrap();
        let mut ids = [53_i8; 4096];
        ids[0] = 64;
        let Some(DirectTable::Plain(states)) = lookup.for_section(&ids) else {
            panic!("stairs and doors need no block entity lookups");
        };
        for meta in 0..16 {
            assert_eq!(states[53 * 16 + meta], 108 * 16 + (meta as u16 % 8));
            let upper = if meta >= 12 { meta - 4 } else { meta };
            assert_eq!(states[64 * 16 + meta], 194 * 16 + upper as u16);
        }
        // Every position matters, including the final byte and the last
        // source after the first group of three IDs.
        for id in [54, 175_u8 as i8, 1, 3] {
            ids[4095] = id;
            assert!(lookup.for_section(&ids).is_none());
        }
        Ok(())
    }

    #[test]
    fn a_palette_match_alone_never_consumes_an_original_state() -> Result<()> {
        let rule = Replacements::parse("stone=dirt")?;
        // Every position points to the first state except possibly the
        // last. Exercise both an unused match and a bad final index.
        for last in [0, 2] {
            let mut words = vec![0i64; 256];
            words[255] = last << 60;
            let Value::Compound(mut body) = nbt!({
                "sections":[{"Y":0i8,"block_states":{
                    "palette":[{"Name":"mod:cable","data":{"value":25i64}}, {"Name":"minecraft:stone"}],
                    "data": LongArray::new(words)
                }}]
            }) else {
                unreachable!()
            };
            let original = body.clone();
            let result = rule.replace(
                &mut body,
                3465,
                (0, 0),
                false,
                &mut Records::default(),
                None,
            );
            if last == 0 {
                assert!(!result?);
            } else {
                assert!(result.is_err());
            }
            assert_eq!(body, original);
        }
        Ok(())
    }

    #[test]
    fn numeric_groups_do_not_expand_in_named_palettes() -> Result<()> {
        let Value::Compound(mut body) = nbt!({
            "sections":[{"Y":0i8,"block_states":{"palette":[{"Name":"minecraft:oak_planks"}]}}]
        }) else {
            unreachable!()
        };
        let original = body.clone();
        let rule = Replacements::parse("planks=stone,mod:oak_planks=sand")?;
        assert!(!rule.replace(
            &mut body,
            3465,
            (0, 0),
            false,
            &mut Records::default(),
            None
        )?);
        assert_eq!(body, original);
        Ok(())
    }

    #[test]
    fn mixed_poi_rules_keep_only_compatible_sites_on_palette_collapse() -> Result<()> {
        let data = pack(
            &std::array::from_fn::<_, 4096, _>(|i| (i % 3) as u16),
            4,
            true,
        );
        let Value::Compound(original) = nbt!({
            "sections":[{"Y":0i8,"block_states":{"palette":[
                {"Name":"minecraft:cauldron"},{"Name":"minecraft:stone"},{"Name":"minecraft:water_cauldron"}],
                "data":data}}]
        }) else {
            unreachable!()
        };
        for (edit, removed) in [
            ("cauldron=stone,water_cauldron=stone", [true, false, true]),
            (
                "cauldron=water_cauldron,stone=water_cauldron",
                [false, true, false],
            ),
        ] {
            let mut body = original.clone();
            let mut sites = Affected::default();
            assert!(Replacements::parse(edit)?.replace(
                &mut body,
                3465,
                (0, 0),
                false,
                &mut Records::default(),
                Some(&mut sites)
            )?);
            for i in 0..4096 {
                assert_eq!(
                    sites.hit((0, 0), i & 15, i >> 8, (i >> 4) & 15),
                    removed[(i % 3) as usize]
                );
            }
            let Value::List(sections) = &body["sections"] else {
                unreachable!()
            };
            let Value::Compound(section) = &sections[0] else {
                unreachable!()
            };
            assert_eq!(States::read(section)?.unwrap().palette.len(), 1);
        }
        Ok(())
    }

    #[test]
    fn uniform_edits_cover_every_coordinate_and_keep_compatible_inventories() -> Result<()> {
        let far = nbt!({"x":-1,"y":-1,"z":15,"Items":[{"id":"minecraft:diamond"}]});
        let near = nbt!({"x":-16,"y":-16,"z":0});
        let Value::Compound(mut body) = nbt!({
            "sections":[{"Y":-1i8,"block_states":{"palette":[{"Name":"minecraft:red_shulker_box"}]}}],
            "block_entities":[near.clone(),far.clone()],
            "block_ticks":[near.clone(),far.clone()]
        }) else {
            unreachable!()
        };
        let mut sites = Affected::default();
        let mut moves = Records::default();
        let recolor = Replacements::parse("red_shulker_box=blue_shulker_box")?;
        assert!(recolor.replace(
            &mut body,
            3465,
            (-1, 0),
            false,
            &mut moves,
            Some(&mut sites)
        )?);
        assert_eq!(body["block_entities"], nbt!([near, far]));
        assert!(matches!(&body["block_ticks"],Value::List(items) if items.is_empty()));
        assert!(sites.hit((-1, 0), -1, -1, 15));
        assert!(!sites.hit((-1, 0), -1, 0, 15));
        let replace = Replacements::parse("blue_shulker_box=stone")?;
        assert!(replace.replace(&mut body, 3465, (-1, 0), false, &mut moves, None)?);
        assert!(matches!(&body["block_entities"],Value::List(items) if items.is_empty()));
        Ok(())
    }

    #[test]
    fn uniform_tile_templates_have_distinct_absolute_positions() -> Result<()> {
        let Value::Compound(mut body) = nbt!({
            "sections":[{"Y":-1i8,"block_states":{"palette":[{"Name":"minecraft:air"}]}}]
        }) else {
            unreachable!()
        };
        let rule = Replacements::parse("air=barrel;{id:barrel}")?;
        assert!(rule.replace(
            &mut body,
            3465,
            (-1, 2),
            false,
            &mut Records::default(),
            None
        )?);
        let Value::List(items) = &body["block_entities"] else {
            panic!("missing templates")
        };
        assert_eq!(items.len(), 4096);
        for (i, item) in items.iter().enumerate() {
            let i = i as i32;
            assert_eq!(get(item, "x"), Some(&Value::Int(-16 + (i & 15))));
            assert_eq!(get(item, "y"), Some(&Value::Int(-16 + (i >> 8))));
            assert_eq!(get(item, "z"), Some(&Value::Int(32 + ((i >> 4) & 15))));
        }
        Ok(())
    }
}
