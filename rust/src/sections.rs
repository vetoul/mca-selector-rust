//! Inclusive vertical section ranges and the records tied to each section.
use crate::{
    heights::{SavedSections, Span, has_terrain},
    nbt_wire::{Records, SectionEdits},
};
use anyhow::{Context, Result, bail, ensure};
use fastnbt::Value;
use std::collections::HashMap;

#[path = "section_biomes.rs"]
mod section_biomes;
#[path = "upgrade_data.rs"]
pub(crate) mod upgrade_data;
pub(crate) use section_biomes::convert_grids;

type Tags = HashMap<String, Value>;
const LISTS: &[&str] = &[
    "sections",
    "Sections",
    "block_entities",
    "TileEntities",
    "block_ticks",
    "TileTicks",
    "fluid_ticks",
    "LiquidTicks",
    "Entities",
    "entities",
];
const INDEXED: &[&str] = &[
    "PostProcessing",
    "ToBeTicked",
    "LiquidsToBeTicked",
    "Lights",
];

#[derive(Clone, Debug)]
pub struct Sections {
    ranges: Vec<(i32, i32)>,
    pub(crate) shift: i32,
}
#[derive(Clone, Copy, PartialEq)]
enum Role {
    Source,
    Destination,
    Clear,
}

pub(crate) fn entity_section(y: f64) -> Result<i32> {
    ensure!(y.is_finite(), "invalid entity height");
    Ok(y.floor() as i32 >> 4)
}

pub(crate) fn index(tag: &Value, name: &str) -> Result<i32> {
    let Value::Compound(t) = tag else {
        bail!("expected a compound in {name}")
    };
    if matches!(name, "Entities" | "entities") {
        let Some(Value::List(pos)) = t.get("Pos") else {
            bail!("missing entity position")
        };
        let y = pos
            .get(1)
            .and_then(Value::as_f64)
            .context("missing entity height")?;
        entity_section(y)
    } else if matches!(name, "Sections" | "sections") {
        Ok(t.get("Y")
            .and_then(Value::as_i64)
            .context("missing section height")?
            .try_into()?)
    } else {
        Ok(i32::try_from(
            t.get("y")
                .and_then(Value::as_i64)
                .context("missing record height")?,
        )? >> 4)
    }
}
pub(crate) fn body(root: &mut Value) -> Result<&mut Tags> {
    let Value::Compound(t) = root else {
        bail!("invalid NBT root")
    };
    if t.contains_key("Level") {
        let Some(Value::Compound(level)) = t.get_mut("Level") else {
            bail!("invalid Level")
        };
        Ok(level)
    } else {
        Ok(t)
    }
}

// Like old empty entity lists, a POI section can use an empty long array
// as a placeholder. Leave its tag type intact. A nonempty array might
// encode positions that we cannot safely move or invalidate.
pub(crate) fn poi_records(section: &mut Tags) -> Result<Option<&mut Vec<Value>>> {
    match section.get_mut("Records") {
        Some(Value::List(records)) => Ok(Some(records)),
        None => Ok(None),
        Some(Value::LongArray(words)) if words.is_empty() => Ok(None),
        Some(Value::LongArray(_)) => bail!("cannot edit packed POI records"),
        Some(_) => bail!("invalid POI record list"),
    }
}

// A block replacement keeps the dimension and generation history intact.
// A vertical cut or transfer can change both, so it discards all maps.
pub(crate) fn invalidate_blocks(t: &mut Tags) {
    if let Some(Value::Compound(maps)) = t.get_mut("Heightmaps") {
        maps.retain(|name, _| matches!(name.as_str(), "WORLD_SURFACE_WG" | "OCEAN_FLOOR_WG"));
        if maps.is_empty() {
            t.remove("Heightmaps");
        }
    }
    for name in ["HeightMap", "isLightOn", "LightPopulated"] {
        t.remove(name);
    }
    for name in ["sections", "Sections"] {
        if let Some(Value::List(list)) = t.get_mut(name) {
            for s in list {
                if let Value::Compound(section) = s {
                    section.remove("BlockLight");
                    section.remove("SkyLight");
                }
            }
        }
    }
}

// In 1.15–1.17, each consecutive 4 × 4 × 4 biome grid describes a
// 16-block-high section. Earlier 256-column maps have no vertical component.
const BIOME_CELLS: usize = 64;
impl Sections {
    fn move_biomes(&self, t: &mut Tags, span: Span) -> Result<()> {
        let Some(layers) = span.biome_layers() else {
            return Ok(());
        };
        let bottom = span.min;
        let Some(Value::IntArray(biomes)) = t.get_mut("Biomes") else {
            unreachable!()
        };
        let mut moved = vec![0; biomes.len()];
        for (i, src) in biomes.as_chunks::<BIOME_CELLS>().0.iter().enumerate() {
            let y = bottom
                .checked_add(i as i32)
                .context("invalid biome height")?;
            let j = i as i32 + self.shift;
            if self.contains(y) && (0..layers as i32).contains(&j) {
                let start = j as usize * BIOME_CELLS;
                moved[start..start + BIOME_CELLS].copy_from_slice(src);
            }
        }
        *biomes = fastnbt::IntArray::new(moved);
        Ok(())
    }
    fn merge_biomes(&self, s: &Tags, d: &mut Tags, span: Span) -> Result<()> {
        let bottom = span.min;
        if span.biome_layers().is_none() {
            return Ok(());
        }
        let (Some(Value::IntArray(src)), Some(Value::IntArray(dst))) =
            (s.get("Biomes"), d.get_mut("Biomes"))
        else {
            unreachable!()
        };
        for (i, row) in dst.as_chunks_mut::<BIOME_CELLS>().0.iter_mut().enumerate() {
            let y = bottom
                .checked_add(i as i32)
                .context("invalid biome height")?;
            if !self.included(y, Role::Destination) {
                let start = i * BIOME_CELLS;
                row.copy_from_slice(&src[start..start + BIOME_CELLS]);
            }
        }
        Ok(())
    }
    pub fn parse(input: &str, shift: i32) -> Result<Self> {
        ensure!(
            (-255..=255).contains(&shift),
            "section offset must be between -255 and 255"
        );
        let mut sections = Self {
            ranges: vec![],
            shift,
        };
        sections.add_ranges(input)?;
        Ok(sections)
    }

    // Repeated DeleteSections rows in one batch share a single pass over
    // every layer. A Custom field starts a new batch with its own ranges.
    pub(crate) fn add_ranges(&mut self, input: &str) -> Result<()> {
        for part in input.split(',').map(str::trim) {
            let pair = if part == "true" || input.trim().is_empty() {
                (i32::MIN, i32::MAX)
            } else if let Some((lo, hi)) = part.split_once(':') {
                let bound = |s: &str, default| -> Result<i32> {
                    if s.trim().is_empty() {
                        Ok(default)
                    } else {
                        Ok(s.trim().parse::<i8>()?.into())
                    }
                };
                (bound(lo, i32::MIN)?, bound(hi, i32::MAX)?)
            } else {
                let y = i32::from(part.parse::<i8>()?);
                (y, y)
            };
            ensure!(pair.0 <= pair.1, "reversed section range");
            self.ranges.push(pair);
        }
        Ok(())
    }
    /// Limit an open or overlapping source range before shifting it. The same
    /// restriction applies to the overwritten terrain, actors, POIs and starts.
    pub(crate) fn clipped(&self, valid: std::ops::Range<i32>) -> Result<Option<Self>> {
        if self
            .ranges
            .iter()
            .all(|&(lo, hi)| lo >= valid.start && hi < valid.end)
        {
            return Ok(None);
        }
        let ranges: Vec<_> = self
            .ranges
            .iter()
            .map(|&(lo, hi)| (lo.max(valid.start), hi.min(valid.end - 1)))
            .filter(|(lo, hi)| lo <= hi)
            .collect();
        ensure!(
            !ranges.is_empty(),
            "no selected source sections inside the saved build range {}..={}",
            valid.start,
            valid.end - 1
        );
        Ok(Some(Self {
            ranges,
            shift: self.shift,
        }))
    }

    // The source index has already clipped every known range. A remaining
    // open end cannot tell the merge where to stop clearing old records.
    pub(crate) fn check_overwrite(&self) -> Result<()> {
        ensure!(
            self.shift == 0
                || self
                    .ranges
                    .iter()
                    .all(|&(lo, hi)| lo != i32::MIN && hi != i32::MAX),
            "unknown source build range. Specify both ends of the section range before shifting over existing chunks"
        );
        Ok(())
    }

    pub fn all(&self) -> bool {
        self.ranges.contains(&(i32::MIN, i32::MAX))
    }
    pub fn contains(&self, y: i32) -> bool {
        self.ranges.iter().any(|&(a, b)| a <= y && y <= b)
    }
    fn included(&self, y: i32, role: Role) -> bool {
        match role {
            Role::Source => self.contains(y),
            Role::Destination => !self.contains(y.saturating_sub(self.shift)),
            Role::Clear => !self.contains(y),
        }
    }
    pub(crate) fn clear(
        &self,
        root: &mut Value,
        layer: &str,
        records: &mut Records,
    ) -> Result<bool> {
        let (changed, span) = self.retain(root, layer, Role::Clear, records)?;
        if changed && layer == "region" {
            span.refresh(body(root)?)?;
        }
        Ok(changed)
    }
    pub(crate) fn extract(
        &self,
        root: &mut Value,
        layer: &str,
        records: &mut Records,
    ) -> Result<Span> {
        Ok(self.retain(root, layer, Role::Source, records)?.1)
    }
    /// Report whether the shifted range removed any destination entries.
    pub(crate) fn cut(&self, root: &mut Value, layer: &str, records: &mut Records) -> Result<bool> {
        let (removed, span) = self.retain(root, layer, Role::Destination, records)?;
        span.refresh(body(root)?)?;
        Ok(removed)
    }
    fn retain(
        &self,
        root: &mut Value,
        layer: &str,
        role: Role,
        records: &mut Records,
    ) -> Result<(bool, Span)> {
        // The structure scan checks occupied terrain. POI and entity
        // records can exist even when their terrain slot is empty, so
        // check them on both merge and cut (missing source layer).
        if role == Role::Destination && layer != "region" {
            self.check_overwrite()?;
        }
        let span = if layer == "region" {
            Span::read(root)?
        } else {
            Span::default()
        };
        let legacy = layer == "region" && crate::query::get(root, "Level").is_some();
        let t = body(root)?;
        let dy = if role == Role::Source { self.shift } else { 0 };
        let mut changed = false;
        if layer == "poi" {
            if let Some(sections) = t.get_mut("Sections") {
                let Value::Compound(map) = sections else {
                    bail!("invalid POI sections")
                };
                let moved = records.poi();
                for (k, v) in std::mem::take(map) {
                    let y = i32::from(k.parse::<i8>()?);
                    if self.included(y, role) {
                        let to = i8::try_from(y + dy).context("POI section overflow")?;
                        moved.insert(k, to.to_string());
                        ensure!(
                            map.insert(to.to_string(), v).is_none(),
                            "duplicate POI section"
                        );
                    } else {
                        changed = true;
                    }
                }
            }
            return Ok((changed, span));
        }
        let build = if layer == "region" && role == Role::Source {
            self.move_biomes(t, span)?;
            if span.version >= 2834 {
                SavedSections::read(t)?.range()
            } else if legacy || span.layers.is_some() {
                span.legacy_range()?
            } else {
                None
            }
        } else {
            None
        };
        for &name in LISTS {
            let Some(value) = t.get_mut(name) else {
                continue;
            };
            // Some legacy spawn chunks store an empty long array at
            // Level.Entities. Keep the original tag until a mob is added.
            if legacy && name == "Entities" && matches!(value, Value::LongArray(a) if a.is_empty())
            {
                continue;
            }
            let Value::List(items) = value else {
                bail!("expected list for {name}")
            };
            let mut seen = std::collections::HashSet::new();
            let moves = records.list(name, items.len());
            for (old, mut entry) in std::mem::take(items).into_iter().enumerate() {
                let y = index(&entry, name)?;
                let keep = self.included(y, role);
                if matches!(name, "sections" | "Sections") {
                    let Value::Compound(section) = &mut entry else {
                        bail!("invalid section")
                    };
                    if !keep {
                        // Per-section biomes predate the move out of Level.Sections.
                        // A lighting row has no blocks to clear. Keep its position
                        // and extensions without creating air outside the world.
                        let modern =
                            name == "sections" || span.version >= 2834 || has_terrain(section);
                        if role != Role::Clear || !modern {
                            changed = true;
                            continue;
                        }
                        changed |= crate::blocks::clear_blocks(section, span.version)?;
                    }
                    ensure!(
                        moves.len() == 1 || seen.insert(y),
                        "duplicate terrain section {y}"
                    );
                    if let Some(range) = &build {
                        let target = y.checked_add(dy).context("section overflow")?;
                        if !range.contains(&target) || !range.contains(&y) {
                            if crate::heights::light_marker(section) {
                                continue;
                            }
                            if span.layers.is_some() {
                                bail!("terrain section {y} would leave its legacy biome grid");
                            }
                            bail!(
                                "section {y} shifted to {target} outside saved build range {}..={}",
                                range.start,
                                range.end - 1
                            );
                        }
                    }
                    if dy != 0 {
                        section.insert(
                            "Y".into(),
                            Value::Byte(i8::try_from(
                                y.checked_add(dy).context("section overflow")?,
                            )?),
                        );
                    }
                } else if !keep {
                    changed = true;
                    continue;
                } else if let Some(range) = &build
                    && !matches!(name, "Entities" | "entities")
                {
                    let target = y.checked_add(dy).context("section overflow")?;
                    ensure!(
                        range.contains(&target),
                        "{name} shifted outside saved build range"
                    );
                }
                moves[old] = Some(items.len() as u32);
                items.push(entry);
            }
        }
        if layer == "region" {
            let bottom = span.min;
            changed |= self.retain_upgrades(t, role, bottom, build.as_ref(), records)?;
            for &name in INDEXED {
                if let Some(value) = t.get_mut(name) {
                    let Value::List(rows) = value else {
                        bail!("invalid {name}")
                    };
                    let old = std::mem::replace(rows, vec![Value::List(vec![]); rows.len()]);
                    let moves = records.list(name, old.len());
                    for (i, entry) in old.into_iter().enumerate() {
                        let Value::List(ref items) = entry else {
                            bail!("invalid sublist in {name}")
                        };
                        if self.included(
                            bottom.checked_add(i as i32).context("height overflow")?,
                            role,
                        ) {
                            let to = (i as i32 + dy) as usize;
                            if let Some(row) = rows.get_mut(to) {
                                moves[i] = Some(to as u32);
                                *row = entry;
                            } else {
                                ensure!(
                                    items.is_empty(),
                                    "post-processing data outside height range"
                                );
                            }
                        } else if !items.is_empty() {
                            changed = true;
                        }
                    }
                    if role != Role::Source {
                        records.keep_empty_rows(name, true);
                    }
                }
            }
            if role != Role::Clear || changed {
                t.remove("Heightmaps");
                invalidate_blocks(t);
            }
        }
        Ok((changed, span))
    }
    /// Merge already translated input into a destination stripped of the target ranges.
    /// Return whether any destination list entries or POI sections were removed.
    pub(crate) fn merge(
        &self,
        source: &mut Value,
        dest: &mut Value,
        layer: &str,
        span: Span,
        edits: &mut SectionEdits,
    ) -> Result<bool> {
        use crate::query::get;
        ensure!(
            get(source, "DataVersion") == get(dest, "DataVersion"),
            "cannot merge different DataVersions"
        );
        ensure!(
            get(source, "Level").is_some() == get(dest, "Level").is_some(),
            "incompatible section layouts"
        );
        let (removed, other) =
            self.retain(dest, layer, Role::Destination, &mut edits.destination)?;
        ensure!(span.min == other.min, "different dimension minimum heights");
        ensure!(
            span.layers == other.layers && span.biome_layers() == other.biome_layers(),
            "incompatible legacy biome grids"
        );
        let (s, d) = (body(source)?, body(dest)?);
        // A partial import retains destination columns and generation status.
        // The game has supplied neither terrain nor columns for this placeholder.
        if layer == "region" && crate::legacy::biome_placeholder(d, other.version) {
            ensure!(
                !["Sections", "sections"]
                    .iter()
                    .any(|key| matches!(s.get(*key), Some(Value::List(rows)) if !rows.is_empty())),
                "destination has no biome columns yet. Import the whole chunk instead"
            );
        }
        if layer == "region" && span.version >= crate::chunk_status::NOISE_BIOMES {
            section_biomes::align(s, d, span.version)?;
        }
        if layer == "poi" {
            if let Some(Value::Compound(entries)) = s.remove("Sections") {
                let Value::Compound(to) = d
                    .entry("Sections".into())
                    .or_insert_with(|| Value::Compound(Tags::new()))
                else {
                    bail!("invalid POI destination")
                };
                to.extend(entries);
            }
            return Ok(removed);
        }
        let destination_range = if layer == "region" && span.version >= 2834 {
            SavedSections::read(d)?.range()
        } else {
            None
        };
        for &name in LISTS {
            if let Some(Value::List(mut entries)) = s.remove(name) {
                if let Some(range) = &destination_range
                    && !matches!(name, "Entities" | "entities")
                {
                    for entry in &entries {
                        let y = index(entry, name)?;
                        ensure!(
                            range.contains(&y),
                            "incoming {name} section {y} outside destination build range"
                        );
                    }
                }
                let target = d.entry(name.into()).or_insert_with(|| Value::List(vec![]));
                // retain validated all destination tags, including the
                // empty Level.Entities placeholder.
                if name == "Entities" && matches!(target, Value::LongArray(a) if a.is_empty()) {
                    if entries.is_empty() {
                        continue;
                    }
                    *target = Value::List(Vec::new());
                }
                let Value::List(to) = target else {
                    bail!("invalid destination list")
                };
                let split = to.len();
                to.append(&mut entries);
                edits.append(name, split, to)?;
            }
        }
        if layer == "region" {
            let bottom = span.min;
            self.merge_biomes(s, d, span)?;
            upgrade_data::merge(s, d, bottom, destination_range.as_ref(), edits)?;
            crate::structure_slice::merge(s, d, edits)?;
            for &name in INDEXED {
                if let Some(Value::List(rows)) = s.remove(name) {
                    // Even an untyped incoming row replaces the old type.
                    edits.destination.keep_empty_rows(name, false);
                    let Value::List(to) = d
                        .entry(name.into())
                        .or_insert_with(|| Value::List(vec![Value::List(vec![]); rows.len()]))
                    else {
                        bail!("invalid destination sublists")
                    };
                    ensure!(to.len() == rows.len(), "incompatible {name} size");
                    for (i, entry) in rows.into_iter().enumerate() {
                        if !self.included(bottom + i as i32, Role::Destination) {
                            to[i] = entry;
                        }
                    }
                }
            }
        }
        Ok(removed)
    }
}
