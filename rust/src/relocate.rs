//! Translate known absolute positions when importing Java Edition chunks.
//! Coordinates in block palettes, command strings and unknown mod tags remain opaque.
use crate::{
    sections::Sections,
    selection::{Mask, Region, Selection},
    world::World,
};
use anyhow::{Context, Result, bail, ensure};
use fastnbt::Value;
use std::collections::HashMap;

#[path = "entity_copies.rs"]
mod copies;
#[path = "relocate_entities.rs"]
mod entities;
pub(crate) const MAX_ACTOR_DEPTH: usize = entities::MAX_DEPTH;

type Tags = HashMap<String, Value>;
type Coord = (i32, i32);

pub struct Transfer<'a> {
    pub source: &'a World,
    pub targets: Selection,
    mapping: Mapping,
    dimensions: Option<(String, String)>,
    copies: copies::Plan,
    overwrite: bool,
    pub(crate) structures: Option<crate::structure_slice::Plan>,
}
#[derive(Clone, Copy)]
enum Mapping {
    Translate(Coord),
    Swap(Coord, Coord),
    Move(Coord, Coord),
}
fn swapped(point: Coord, a: Coord, b: Coord) -> Coord {
    if point == a {
        b
    } else if point == b {
        a
    } else {
        point
    }
}
impl Mapping {
    // A move only displaces its source. Existing links to the empty
    // destination must never be redirected back to the vacated slot.
    fn destination(self, point: Coord) -> Result<Coord> {
        let (mut x, mut z) = point;
        Ok(match self {
            Self::Translate((dx, dz)) => {
                add(&mut x, dx)?;
                add(&mut z, dz)?;
                (x, z)
            }
            Self::Swap(a, b) => swapped(point, a, b),
            Self::Move(from, to) => {
                if point == from {
                    to
                } else {
                    point
                }
            }
        })
    }

    fn reference(self, packed: i64) -> Result<i64> {
        let target = self.destination((packed as i32, (packed >> 32) as i32))?;
        Ok(crate::structures::packed(target))
    }
}

// Import destinations and origins are always concrete, non-inverted masks.
fn merge(selection: &mut Selection, r: Region, mask: Mask) {
    debug_assert!(!selection.inverted);
    if !mask.is_empty() {
        selection.union_raw(r, mask);
    }
}

fn dimensions(src: &World, dst: &World) -> Option<(String, String)> {
    // A backup carries no reliable dimension ID. Preserve qualified
    // lodestones and memories even when moving the containing chunk.
    if src.is_terrain_only() || dst.is_terrain_only() {
        return None;
    }
    Some((
        crate::world::dimension_id(&src.dimensions.get(src.dimension)?.0).to_owned(),
        crate::world::dimension_id(&dst.dimensions.get(dst.dimension)?.0).to_owned(),
    ))
}
/// Counts for a horizontal placement. The two sets are disjoint, so changing
/// overwrite protection does not require another traversal.
#[derive(Debug, Default, Clone, Copy, Eq, PartialEq)]
pub struct ImportCounts {
    pub empty: u64,
    pub occupied: u64,
}

impl ImportCounts {
    pub fn affected(self, overwrite: bool) -> u64 {
        self.empty + if overwrite { self.occupied } else { 0 }
    }

    pub fn preview(
        dst: &World,
        source: &World,
        selected: &Selection,
        delta: Coord,
        limit: Option<&Selection>,
    ) -> Result<Self> {
        Self::from_masks(dst, source.selection_masks(selected), delta, limit)
    }

    /// A clipboard already contains only slots verified against source
    /// headers. Empty or out-of-world CSV entries are never copied.
    pub fn copied(
        dst: &World,
        chunks: &Selection,
        delta: Coord,
        limit: Option<&Selection>,
    ) -> Result<Self> {
        ensure!(!chunks.inverted, "expected explicit copied chunks");
        let masks = chunks.regions.iter().map(|(&r, mask)| (r, **mask));
        Self::from_masks(dst, masks, delta, limit)
    }

    fn from_masks(
        dst: &World,
        masks: impl Iterator<Item = (Region, Mask)>,
        delta: Coord,
        limit: Option<&Selection>,
    ) -> Result<Self> {
        let mut counts = Self::default();
        visit_targets(
            masks,
            delta,
            &crate::operations::WriteProgress::default(),
            |r, mut part| {
                if let Some(scope) = limit {
                    part = part.intersect(scope.mask(r));
                }
                let occupied = dst
                    .regions
                    .get(&r)
                    .map_or(0, |present| part.intersect(*present).len());
                counts.occupied += u64::from(occupied);
                counts.empty += u64::from(part.len() - occupied);
            },
        )?;
        Ok(counts)
    }
}

// Translation is one-to-one. Fragments converging on a region never overlap.
fn visit_targets(
    masks: impl Iterator<Item = (Region, Mask)>,
    delta: Coord,
    progress: &crate::operations::WriteProgress,
    mut visit: impl FnMut(Region, Mask),
) -> Result<()> {
    progress.check()?;
    for (r, mask) in masks {
        progress.check()?;
        if mask.is_empty() {
            continue;
        }
        if delta == (0, 0) {
            visit(r, mask);
            continue;
        }
        // Validate the actual selection, not empty space in an edge region.
        if let Some((lo, hi)) = mask.bounds() {
            for slot in [lo, hi] {
                let (x, z) = r.chunk(slot);
                let a = x.checked_add(delta.0).context("X overflow")?;
                let b = z.checked_add(delta.1).context("Z overflow")?;
                ensure!(
                    World::HORIZONTAL_CHUNKS.contains(&a) && World::HORIZONTAL_CHUNKS.contains(&b),
                    "target outside Minecraft block range"
                );
            }
        }
        mask.translated(r, delta, &mut visit);
    }
    Ok(())
}

fn two_positions(selection: &Selection) -> Option<[Coord; 2]> {
    if selection.inverted || selection.regions.len() > 2 {
        return None;
    }
    let mut positions = selection
        .regions
        .iter()
        .flat_map(|(&r, m)| m.indices().map(move |i| r.chunk(i)));
    let pair = [positions.next()?, positions.next()?];
    positions.next().is_none().then_some(pair)
}

/// Only an explicit pair can name a vacant destination. Keep the raw
/// positions until the user picks an operation, including when loading CSV.
pub fn move_pair(world: &World, selection: &Selection) -> Option<[Coord; 2]> {
    let [a, b] = two_positions(selection)?;
    match (world.has_chunk(a), world.has_chunk(b)) {
        (true, false) => Some([a, b]),
        (false, true) => Some([b, a]),
        _ => None,
    }
}

impl<'a> Transfer<'a> {
    pub fn import(
        dst: &World,
        source: &'a World,
        sel: &Selection,
        delta: Coord,
        overwrite: bool,
    ) -> Result<Self> {
        Self::import_tracked(
            dst,
            source,
            sel,
            delta,
            overwrite,
            &crate::operations::WriteProgress::default(),
        )
    }

    pub(crate) fn import_tracked(
        dst: &World,
        source: &'a World,
        sel: &Selection,
        delta: Coord,
        overwrite: bool,
        progress: &crate::operations::WriteProgress,
    ) -> Result<Self> {
        let mut targets = Selection::default();
        visit_targets(
            source.selection_masks(sel),
            delta,
            progress,
            |to, mut part| {
                if !overwrite && let Some(existing) = dst.regions.get(&to) {
                    part = part.intersect(existing.inverted());
                }
                merge(&mut targets, to, part);
            },
        )?;
        Ok(Self {
            source,
            targets,
            structures: None,
            copies: copies::Plan::default(),
            overwrite,
            mapping: Mapping::Translate(delta),
            dimensions: dimensions(source, dst),
        })
    }
    // Terrain collisions are filtered by import_tracked. The other layers
    // can contain records in slots that have never held terrain.
    pub(crate) fn require_overwrite(&self, layer: &str, at: Coord) -> Result<()> {
        ensure!(
            self.overwrite,
            "Chunk {at:?} already has {layer} data. Exclude it or enable Overwrite (--overwrite) to replace that data."
        );
        Ok(())
    }
    pub(crate) fn same_location(&self) -> bool {
        matches!(self.mapping, Mapping::Translate((0, 0))) && !self.cross_dimension()
    }
    pub(crate) fn cross_dimension(&self) -> bool {
        self.dimensions
            .as_ref()
            .is_some_and(|(src, dst)| src != dst)
    }
    pub(crate) fn origins(&self, progress: &crate::operations::WriteProgress) -> Result<Selection> {
        let mut from = Selection::default();
        for (&r, m) in &self.targets.regions {
            progress.check()?;
            match self.mapping {
                Mapping::Translate((dx, dz)) => {
                    // Only offsets with an in-range destination can reach here.
                    m.translated(r, (-dx, -dz), |to, part| merge(&mut from, to, part));
                }
                Mapping::Move((x, z), _) => from.set(x, z, true),
                Mapping::Swap(..) => {
                    for slot in m.indices() {
                        let (x, z) = self.origin(r.chunk(slot));
                        from.set(x, z, true);
                    }
                }
            }
        }
        Ok(from)
    }
    pub fn restrict(&mut self, selection: &Selection) {
        self.targets.clip(selection);
    }
    pub fn swap(source: &'a World, sel: &Selection) -> Result<Self> {
        let (targets, mapping) = if let Some([from, to]) = move_pair(source, sel) {
            let (x, z) = to;
            ensure!(
                World::HORIZONTAL_CHUNKS.contains(&x) && World::HORIZONTAL_CHUNKS.contains(&z),
                "target outside Minecraft block range"
            );
            // An unowned external record may exist even without a region file.
            for layer in crate::region::LAYERS {
                let external = source.layers.dir(layer).join(format!("c.{x}.{z}.mcc"));
                ensure!(
                    !external.try_exists()?,
                    "Cannot move into {to:?}. Found an external {layer} file at {}",
                    external.display()
                );
            }
            (sel.clone(), Mapping::Move(from, to))
        } else {
            // Existing swaps can use a generated pair from an inverted selection.
            ensure!(
                source.count_selected(sel) == 2,
                "select two existing chunks or one existing chunk and one empty position"
            );
            let targets = source.selected(sel);
            let [a, b] = two_positions(&targets).context("missing swap positions")?;
            (targets, Mapping::Swap(a, b))
        };
        Ok(Self {
            source,
            targets,
            structures: None,
            copies: copies::Plan::default(),
            overwrite: true,
            mapping,
            dimensions: dimensions(source, source),
        })
    }

    pub(crate) fn moved_chunk(&self) -> Option<[Coord; 2]> {
        match self.mapping {
            Mapping::Move(from, to) => Some([from, to]),
            _ => None,
        }
    }

    // Both endpoints are rewritten. A move exchanges occupancy with a
    // verified hole, even though links only follow the moving chunk.
    pub fn origin(&self, dst: Coord) -> Coord {
        match self.mapping {
            Mapping::Translate((dx, dz)) => (dst.0 - dx, dst.1 - dz),
            Mapping::Swap(a, b) | Mapping::Move(a, b) => swapped(dst, a, b),
        }
    }
}

#[derive(Clone, Copy)]
struct Offset<'a> {
    mapping: Mapping,
    dimensions: Option<(&'a str, &'a str)>,
    chunks: Coord,
    blocks: Coord,
    dy: i32,
}

fn chunk_delta(from: Coord, to: Coord) -> Result<Coord> {
    Ok((
        to.0.checked_sub(from.0).context("X offset overflow")?,
        to.1.checked_sub(from.1).context("Z offset overflow")?,
    ))
}

fn block_delta((x, z): Coord) -> Result<Coord> {
    Ok((
        x.checked_mul(16).context("X offset overflow")?,
        z.checked_mul(16).context("Z offset overflow")?,
    ))
}

fn add(n: &mut i32, d: i32) -> Result<()> {
    *n = n.checked_add(d).context("absolute coordinate overflow")?;
    Ok(())
}
fn number(tag: &mut Value, d: i32) -> Result<()> {
    match tag {
        Value::Int(n) => add(n, d)?,
        Value::Short(n) => {
            *n = i16::try_from(i32::from(*n).checked_add(d).context("position overflow")?)?
        }
        Value::Long(n) => *n = n.checked_add(d as i64).context("position overflow")?,
        Value::Double(n) => *n += d as f64,
        Value::Float(n) => *n += d as f32,
        _ => bail!("expected numeric position"),
    }
    Ok(())
}
fn pair(tags: &mut Tags, x: &str, z: &str, delta: Coord) -> Result<()> {
    if let Some(v) = tags.get_mut(x) {
        number(v, delta.0)?;
    }
    if let Some(v) = tags.get_mut(z) {
        number(v, delta.1)?;
    }
    Ok(())
}
fn height(t: &mut Tags, name: &str, dy: i32) -> Result<()> {
    if dy != 0
        && let Some(v) = t.get_mut(name)
    {
        number(v, dy)?;
    }
    Ok(())
}
fn vec3(tag: &mut Value, delta: Coord, dy: i32) -> Result<()> {
    match tag {
        Value::IntArray(a) if a.len() == 3 => {
            add(&mut a[0], delta.0)?;
            add(&mut a[1], dy)?;
            add(&mut a[2], delta.1)?;
        }
        Value::List(a) if a.len() == 3 => {
            number(&mut a[0], delta.0)?;
            if dy != 0 {
                number(&mut a[1], dy)?;
            }
            number(&mut a[2], delta.1)?;
        }
        Value::Compound(t) => {
            height(t, "Y", dy)?;
            height(t, "y", dy)?;
            pair(t, "X", "Z", delta)?;
            pair(t, "x", "z", delta)?;
        }
        _ => bail!("invalid three-axis position"),
    }
    Ok(())
}
fn each(tags: &mut Tags, name: &str, update: impl FnMut(&mut Tags) -> Result<()>) -> Result<()> {
    if let Some(value) = tags.get_mut(name) {
        each_entry(name, value, update)?;
    }
    Ok(())
}

fn each_entry(
    name: &str,
    value: &mut Value,
    mut update: impl FnMut(&mut Tags) -> Result<()>,
) -> Result<()> {
    if let Value::List(list) = value {
        for item in list {
            let Value::Compound(t) = item else {
                bail!("invalid {name} entry")
            };
            update(t)?;
        }
    }
    Ok(())
}
impl Offset<'_> {
    fn structure(&self, t: &mut Tags) -> Result<()> {
        for key in ["References", "references"] {
            let Some(Value::Compound(refs)) = t.get_mut(key) else {
                continue;
            };
            for value in refs.values_mut() {
                if let Value::LongArray(a) = value {
                    for coord in a.iter_mut() {
                        *coord = self.mapping.reference(*coord)?;
                    }
                }
            }
        }
        for name in ["starts", "Starts"] {
            if let Some(Value::Compound(starts)) = t.get_mut(name) {
                for entry in starts.values_mut() {
                    if let Value::Compound(start) = entry
                        && start.get("id").and_then(Value::as_str) != Some("INVALID")
                    {
                        pair(start, "ChunkX", "ChunkZ", self.chunks)?;
                        each(start, "Processed", |p| pair(p, "X", "Z", self.chunks))?;
                        self.piece(start)?;
                        each(start, "Children", |piece| self.piece(piece))?;
                    }
                }
            }
        }
        Ok(())
    }
    fn piece(&self, t: &mut Tags) -> Result<()> {
        if let Some(Value::List(entrances)) = t.get_mut("Entrances") {
            for entry in entrances {
                let Value::IntArray(bb) = entry else {
                    bail!("invalid structure entrance")
                };
                self.box_offset(bb)?;
            }
        }
        if let Some(Value::IntArray(bb)) = t.get_mut("BB") {
            self.box_offset(bb)?;
        }
        self.positions(t)
    }
    fn box_offset(&self, bb: &mut [i32]) -> Result<()> {
        ensure!(bb.len() == 6, "invalid structure bounding box");
        for i in [0, 3] {
            add(&mut bb[i], self.blocks.0)?;
            add(&mut bb[i + 1], self.dy)?;
            add(&mut bb[i + 2], self.blocks.1)?;
        }
        Ok(())
    }
    fn positions(&self, t: &mut Tags) -> Result<()> {
        for (x, z) in [("TPX", "TPZ"), ("PosX", "PosZ"), ("source_x", "source_z")] {
            pair(t, x, z, self.blocks)?;
        }
        for y in ["TPY", "PosY", "source_ground_y", "source_y"] {
            height(t, y, self.dy)?;
        }
        if let Some(pos) = t.get_mut("Pos") {
            vec3(pos, self.blocks, self.dy)?;
        }
        each(t, "junctions", |j| {
            height(j, "source_ground_y", self.dy)?;
            height(j, "source_y", self.dy)?;
            pair(j, "source_x", "source_z", self.blocks)
        })?;
        Ok(())
    }
    fn terrain(&self, t: &mut Tags, to: Coord) -> Result<()> {
        t.insert("xPos".into(), Value::Int(to.0));
        t.insert("zPos".into(), Value::Int(to.1));
        crate::sections::upgrade_data::translate(t, self.blocks, self.dy)?;
        for list in ["TileEntities", "block_entities"] {
            each(t, list, |item| self.block_entity(item, 0))?;
        }
        for list in ["TileTicks", "LiquidTicks", "block_ticks", "fluid_ticks"] {
            each(t, list, |item| {
                pair(item, "x", "z", self.blocks)?;
                height(item, "y", self.dy)?;
                Ok(())
            })?;
        }
        for name in ["Entities", "entities"] {
            each(t, name, |e| self.entity(e, 0))?;
        }
        for name in ["Structures", "structures"] {
            if let Some(Value::Compound(s)) = t.get_mut(name) {
                self.structure(s)?;
            }
        }
        Ok(())
    }
    fn poi(&self, t: &mut Tags) -> Result<()> {
        let Some(sections) = t.get_mut("Sections") else {
            return Ok(());
        };
        let Value::Compound(sections) = sections else {
            bail!("invalid POI sections")
        };
        for section in sections.values_mut() {
            let Value::Compound(tags) = section else {
                bail!("invalid POI section")
            };
            let Some(records) = crate::sections::poi_records(tags)? else {
                continue;
            };
            for record in records {
                let Value::Compound(record) = record else {
                    bail!("invalid POI entry")
                };
                vec3(
                    record
                        .get_mut("pos")
                        .context("missing point of interest position")?,
                    self.blocks,
                    self.dy,
                )?;
            }
        }
        Ok(())
    }
}
/// Translate a single record without world context. Explicitly dimensioned
/// targets stay in place. World imports and swaps use the source and destination
/// dimensions to decide which of those targets to move.
pub fn translate(data: &[u8], layer: &str, from: Coord, to: Coord) -> Result<Vec<u8>> {
    let mut output = data.to_vec();
    transfer_record(&mut output, layer, from, to, None, None, None)?;
    Ok(output)
}
pub(crate) fn transfer_record(
    data: &mut Vec<u8>,
    layer: &str,
    from: Coord,
    to: Coord,
    sections: Option<&Sections>,
    base: Option<&[u8]>,
    transfer: Option<&Transfer<'_>>,
) -> Result<()> {
    let structures = transfer.and_then(|tr| tr.structures.as_ref());
    let chunks = chunk_delta(from, to)?;
    let shift = Offset {
        mapping: transfer.map_or(Mapping::Translate(chunks), |plan| plan.mapping),
        dimensions: transfer
            .and_then(|tr| tr.dimensions.as_ref())
            .map(|(a, b)| (a.as_str(), b.as_str())),
        chunks,
        dy: sections.map_or(0, |s| s.shift * 16),
        blocks: block_delta(chunks)?,
    };
    if layer == "region" && sections.is_none() && crate::nbt_wire::move_plain_terrain(data, to)? {
        return Ok(());
    }
    let mut value: Value = fastnbt::from_bytes(data)?;
    let mut edits = crate::nbt_wire::SectionEdits::default();
    let span = if let Some(slice) = sections {
        slice.extract(&mut value, layer, &mut edits.source)?
    } else {
        crate::heights::Span::default()
    };
    let Value::Compound(root) = &mut value else {
        bail!("invalid chunk root")
    };
    match layer {
        "region" => {
            let body = if let Some(Value::Compound(t)) = root.get_mut("Level") {
                t
            } else {
                root
            };
            if let Some(slice) = sections
                && !slice.all()
            {
                structures.context("missing structure index")?.source(
                    body,
                    slice,
                    &mut edits.source,
                )?;
            }
            if let Some(plan) = transfer {
                plan.copies.update(body)?;
            }
            shift.terrain(body, to)?;
        }
        "entities" => {
            root.insert(
                "Position".into(),
                Value::IntArray(fastnbt::IntArray::new(vec![to.0, to.1])),
            );
            if let Some(plan) = transfer {
                plan.copies.update(root)?;
            }
            each(root, "Entities", |e| shift.entity(e, 0))?;
        }
        "poi" => shift.poi(root)?,
        _ => bail!("unknown layer"),
    }
    if let (Some(slice), Some(other)) = (sections, base) {
        let mut destination: Value = fastnbt::from_bytes(other)?;
        if layer == "region" && !slice.all() {
            let Value::Compound(root) = &mut destination else {
                bail!("invalid destination root")
            };
            let body = if let Some(Value::Compound(t)) = root.get_mut("Level") {
                t
            } else {
                root
            };
            structures.context("missing structure index")?.destination(
                body,
                slice,
                &mut edits.destination,
            )?;
        }
        if slice.merge(&mut value, &mut destination, layer, span, &mut edits)? {
            transfer
                .context("missing import plan")?
                .require_overwrite(layer, to)?;
        }
        value = destination;
    }
    if sections.is_some() && layer == "region" {
        span.refresh(crate::sections::body(&mut value)?)?;
    }
    *data = edits.encode(&value, data, base)?;
    Ok(())
}
