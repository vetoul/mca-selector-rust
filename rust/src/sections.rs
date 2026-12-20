//! Inclusive vertical section ranges and the records tied to each section.
use anyhow::{Context, Result, bail, ensure};
use fastnbt::Value;
use std::collections::HashMap;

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

fn index(tag: &Value, name: &str) -> Result<i32> {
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
        ensure!(y.is_finite(), "invalid entity height");
        Ok(y.floor() as i32 >> 4)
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
fn body(root: &mut Value) -> Result<&mut Tags> {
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
fn base_y(tags: &Tags) -> Result<i32> {
    Ok(tags
        .get("yPos")
        .and_then(Value::as_i64)
        .unwrap_or(
            if matches!(tags.get("Biomes"),Some(Value::IntArray(b)) if b.len()==1536) {
                -4
            } else {
                0
            },
        )
        .try_into()?)
}
pub(crate) fn invalidate(t: &mut Tags) {
    for name in ["Heightmaps", "HeightMap", "isLightOn", "LightPopulated"] {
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
fn biome_layers(t: &Tags) -> Result<Option<usize>> {
    match t.get("Biomes") {
        None => Ok(None),
        Some(Value::ByteArray(b)) if b.len() == 256 => Ok(None),
        Some(Value::IntArray(b)) if b.len() == 256 => Ok(None),
        Some(Value::IntArray(b)) if matches!(b.len(), 1024 | 1536) => {
            Ok(Some(b.len() / BIOME_CELLS))
        }
        _ => bail!("unsupported legacy biome array shape"),
    }
}
impl Sections {
    fn move_biomes(&self, t: &mut Tags) -> Result<()> {
        let Some(layers) = biome_layers(t)? else {
            return Ok(());
        };
        let bottom = base_y(t)?;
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
    fn merge_biomes(&self, s: &Tags, d: &mut Tags, bottom: i32) -> Result<()> {
        let layers = biome_layers(s)?;
        ensure!(
            layers == biome_layers(d)?,
            "incompatible legacy biome grids"
        );
        if layers.is_none() {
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
        let mut ranges = vec![];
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
            ranges.push(pair);
        }
        Ok(Self { ranges, shift })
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
    pub(crate) fn clear(&self, root: &mut Value, layer: &str) -> Result<bool> {
        self.retain(root, layer, Role::Clear)
    }
    pub(crate) fn extract(&self, root: &mut Value, layer: &str) -> Result<()> {
        self.retain(root, layer, Role::Source)?;
        Ok(())
    }
    pub(crate) fn cut(&self, root: &mut Value, layer: &str) -> Result<()> {
        self.retain(root, layer, Role::Destination)?;
        Ok(())
    }
    fn retain(&self, root: &mut Value, layer: &str, role: Role) -> Result<bool> {
        let t = body(root)?;
        let dy = if role == Role::Source { self.shift } else { 0 };
        let mut changed = false;
        if layer == "poi" {
            if let Some(sections) = t.get_mut("Sections") {
                let Value::Compound(map) = sections else {
                    bail!("invalid POI sections")
                };
                for (k, v) in std::mem::take(map) {
                    let y = i32::from(k.parse::<i8>()?);
                    if self.included(y, role) {
                        let to = i8::try_from(y + dy).context("POI section overflow")?;
                        ensure!(
                            map.insert(to.to_string(), v).is_none(),
                            "duplicate POI section"
                        );
                    } else {
                        changed = true;
                    }
                }
            }
            return Ok(changed);
        }
        if layer == "region" && role != Role::Clear {
            if role == Role::Source {
                self.move_biomes(t)?;
            }
            if !self.all() {
                for key in ["structures", "Structures"] {
                    if let Some(Value::Compound(tags)) = t.get(key) {
                        ensure!(
                            !tags
                                .values()
                                .any(|v| matches!(v,Value::Compound(m) if !m.is_empty())),
                            "cannot split a chunk with structure metadata"
                        );
                    }
                }
            }
        }
        let legacy_limits = if layer == "region" && role == Role::Source {
            let bottom = base_y(t)?;
            biome_layers(t)?.map(|n| bottom..bottom.saturating_add(n as i32))
        } else {
            None
        };
        for &name in LISTS {
            let Some(value) = t.get_mut(name) else {
                continue;
            };
            let Value::List(items) = value else {
                bail!("expected list for {name}")
            };
            let mut seen = std::collections::HashSet::new();
            for mut entry in std::mem::take(items) {
                let y = index(&entry, name)?;
                let keep = self.included(y, role);
                if !keep {
                    changed = true;
                }
                if !keep && !(role == Role::Clear && name == "sections") {
                    continue;
                }
                if matches!(name, "sections" | "Sections") {
                    ensure!(seen.insert(y), "duplicate terrain section {y}");
                    let Value::Compound(section) = &mut entry else {
                        bail!("invalid section")
                    };
                    if let Some(limits) = &legacy_limits
                        && !limits.contains(&y.checked_add(dy).context("section overflow")?)
                    {
                        // Edge sections containing only lighting are discarded on relight.
                        if section
                            .keys()
                            .all(|k| matches!(k.as_str(), "Y" | "BlockLight" | "SkyLight"))
                        {
                            continue;
                        }
                        bail!("terrain section {y} would leave its legacy biome grid");
                    }
                    if dy != 0 {
                        section.insert(
                            "Y".into(),
                            Value::Byte(i8::try_from(
                                y.checked_add(dy).context("section overflow")?,
                            )?),
                        );
                    }
                    if !keep {
                        // Modern sections also store biomes. Keep these and clear only block states.
                        section.insert(
                            "block_states".into(),
                            fastnbt::nbt!({"palette":[{"Name":"minecraft:air"}]}),
                        );
                    }
                }
                items.push(entry);
            }
        }
        if layer == "region" {
            let bottom = base_y(t)?;
            for &name in INDEXED {
                if let Some(value) = t.get_mut(name) {
                    let Value::List(rows) = value else {
                        bail!("invalid {name}")
                    };
                    let old = std::mem::replace(rows, vec![Value::List(vec![]); rows.len()]);
                    for (i, entry) in old.into_iter().enumerate() {
                        let Value::List(ref items) = entry else {
                            bail!("invalid sublist in {name}")
                        };
                        if items.is_empty() {
                            continue;
                        }
                        if self.included(
                            bottom.checked_add(i as i32).context("height overflow")?,
                            role,
                        ) {
                            let to = usize::try_from(i as i32 + dy)?;
                            *rows
                                .get_mut(to)
                                .context("post-processing data outside height range")? = entry;
                        } else {
                            changed = true;
                        }
                    }
                }
            }
            if role != Role::Clear || changed {
                invalidate(t);
            }
        }
        Ok(changed)
    }
    /// Merge already translated input into a destination stripped of the target ranges.
    pub(crate) fn merge(&self, source: &mut Value, dest: &mut Value, layer: &str) -> Result<()> {
        use crate::query::get;
        ensure!(
            get(source, "DataVersion") == get(dest, "DataVersion"),
            "cannot merge different DataVersions"
        );
        ensure!(
            get(source, "Level").is_some() == get(dest, "Level").is_some(),
            "incompatible section layouts"
        );
        self.cut(dest, layer)?;
        let (s, d) = (body(source)?, body(dest)?);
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
            return Ok(());
        }
        for &name in LISTS {
            if let Some(Value::List(mut entries)) = s.remove(name) {
                let Value::List(to) = d.entry(name.into()).or_insert_with(|| Value::List(vec![]))
                else {
                    bail!("invalid destination list")
                };
                to.append(&mut entries);
                if matches!(name, "sections" | "Sections") {
                    to.sort_by_key(|item| get(item, "Y").and_then(Value::as_i64));
                }
            }
        }
        if layer == "region" {
            let bottom = base_y(s)?;
            ensure!(bottom == base_y(d)?, "different dimension minimum heights");
            self.merge_biomes(s, d, bottom)?;
            for &name in INDEXED {
                if let Some(Value::List(rows)) = s.remove(name) {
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
        Ok(())
    }
}
