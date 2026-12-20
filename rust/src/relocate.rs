//! Translate known absolute positions when importing Java Edition chunks.
//! Coordinates in block palettes, command strings and unknown mod tags remain opaque.
use crate::{
    selection::{Region, Selection},
    world::World,
};
use anyhow::{Context, Result, bail, ensure};
use fastnbt::Value;
use std::collections::HashMap;

type Tags = HashMap<String, Value>;
type Coord = (i32, i32);

pub struct Transfer<'a> {
    pub source: &'a World,
    pub targets: Selection,
    mapping: Mapping,
}
enum Mapping {
    Translate(Coord),
    Swap(Coord, Coord),
}
impl<'a> Transfer<'a> {
    pub fn import(
        dst: &World,
        source: &'a World,
        sel: &Selection,
        delta: Coord,
        overwrite: bool,
    ) -> Result<Self> {
        let mut targets = Selection::default();
        for (&r, &present) in &source.regions {
            let mask = present.intersect(sel.mask(r));
            if mask.is_empty() {
                continue;
            }
            if delta == (0, 0) {
                let mut add = mask;
                if !overwrite && let Some(existing) = dst.regions.get(&r) {
                    add = add.intersect(existing.inverted());
                }
                targets.set_mask(r, add);
                continue;
            }
            for i in mask.indices() {
                let (x, z) = r.chunk(i);
                let a = x.checked_add(delta.0).context("X overflow")?;
                let b = z.checked_add(delta.1).context("Z overflow")?;
                ensure!(
                    a.unsigned_abs() <= 1_875_000 && b.unsigned_abs() <= 1_875_000,
                    "target outside Minecraft block range"
                );
                let (to, j) = Region::at(a, b);
                if overwrite || !dst.regions.get(&to).is_some_and(|m| m.contains(j)) {
                    targets.set(a, b, true);
                }
            }
        }
        Ok(Self {
            source,
            targets,
            mapping: Mapping::Translate(delta),
        })
    }
    pub fn restrict(&mut self, selection: &Selection) {
        self.targets.regions.retain(|&r, mask| {
            *mask = mask.intersect(selection.mask(r));
            !mask.is_empty()
        });
    }
    pub fn swap(source: &'a World, sel: &Selection) -> Result<Self> {
        ensure!(
            source.count_selected(sel) == 2,
            "select exactly two existing chunks to swap"
        );
        let targets = source.selected(sel);
        let chunks: Vec<_> = targets
            .regions
            .iter()
            .flat_map(|(&r, m)| m.indices().map(move |i| r.chunk(i)))
            .collect();
        Ok(Self {
            source,
            targets,
            mapping: Mapping::Swap(chunks[0], chunks[1]),
        })
    }
    pub fn origin(&self, dst: Coord) -> Coord {
        match self.mapping {
            Mapping::Translate((dx, dz)) => (dst.0 - dx, dst.1 - dz),
            Mapping::Swap(a, b) => {
                if dst == a {
                    b
                } else {
                    a
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Offset {
    chunks: Coord,
    blocks: Coord,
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
fn vec3(tag: &mut Value, delta: Coord) -> Result<()> {
    match tag {
        Value::IntArray(a) if a.len() == 3 => {
            add(&mut a[0], delta.0)?;
            add(&mut a[2], delta.1)?;
        }
        Value::List(a) if a.len() == 3 => {
            number(&mut a[0], delta.0)?;
            number(&mut a[2], delta.1)?;
        }
        Value::Compound(t) => {
            pair(t, "X", "Z", delta)?;
            pair(t, "x", "z", delta)?;
        }
        _ => bail!("invalid three-axis position"),
    }
    Ok(())
}
fn each(
    tags: &mut Tags,
    name: &str,
    mut update: impl FnMut(&mut Tags) -> Result<()>,
) -> Result<()> {
    if let Some(Value::List(list)) = tags.get_mut(name) {
        for item in list {
            let Value::Compound(t) = item else {
                bail!("invalid {name} entry")
            };
            update(t)?;
        }
    }
    Ok(())
}
impl Offset {
    fn entity(&self, t: &mut Tags) -> Result<()> {
        for key in [
            "Pos",
            "Leash",
            "WanderTarget",
            "BeamTarget",
            "HomePos",
            "SleepingPos",
            "block_pos",
            "home_pos",
            "bound_pos",
            "treasure_pos",
            "hive_pos",
            "flower_pos",
        ] {
            if let Some(tag) = t.get_mut(key) {
                vec3(tag, self.blocks)?;
            }
        }
        for (x, z) in [
            ("xTile", "zTile"),
            ("TileX", "TileZ"),
            ("SleepingX", "SleepingZ"),
            ("TreasurePosX", "TreasurePosZ"),
            ("HomePosX", "HomePosZ"),
            ("TravelPosX", "TravelPosZ"),
            ("BoundX", "BoundZ"),
            ("AX", "AZ"),
            ("APX", "APZ"),
        ] {
            pair(t, x, z, self.blocks)?;
        }
        if let Some(Value::Compound(brain)) = t.get_mut("Brain")
            && let Some(Value::Compound(memories)) = brain.get_mut("memories")
        {
            for memory in memories.values_mut() {
                if let Value::Compound(entry) = memory
                    && let Some(Value::Compound(value)) = entry.get_mut("value")
                    && let Some(pos) = value.get_mut("pos")
                {
                    vec3(pos, self.blocks)?;
                }
            }
        }
        each(t, "Passengers", |e| self.entity(e))?;
        if let Some(Value::Compound(riding)) = t.get_mut("Riding") {
            self.entity(riding)?;
        }
        Ok(())
    }
    fn structure(&self, t: &mut Tags) -> Result<()> {
        if let Some(Value::Compound(refs)) = t.get_mut("References") {
            for value in refs.values_mut() {
                if let Value::LongArray(a) = value {
                    for coord in a.iter_mut() {
                        let (mut x, mut z) = (*coord as i32, (*coord >> 32) as i32);
                        add(&mut x, self.chunks.0)?;
                        add(&mut z, self.chunks.1)?;
                        *coord = ((z as i64) << 32) | x as u32 as i64;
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
        if let Some(Value::IntArray(bb)) = t.get_mut("BB") {
            ensure!(bb.len() == 6, "invalid structure bounding box");
            for i in [0, 3] {
                add(&mut bb[i], self.blocks.0)?;
                add(&mut bb[i + 2], self.blocks.1)?;
            }
        }
        for (x, z) in [("TPX", "TPZ"), ("PosX", "PosZ"), ("source_x", "source_z")] {
            pair(t, x, z, self.blocks)?;
        }
        if let Some(pos) = t.get_mut("Pos") {
            vec3(pos, self.blocks)?;
        }
        each(t, "junctions", |j| {
            pair(j, "source_x", "source_z", self.blocks)
        })?;
        Ok(())
    }
    fn terrain(&self, t: &mut Tags, to: Coord) -> Result<()> {
        t.insert("xPos".into(), Value::Int(to.0));
        t.insert("zPos".into(), Value::Int(to.1));
        for list in [
            "TileEntities",
            "block_entities",
            "TileTicks",
            "LiquidTicks",
            "block_ticks",
            "fluid_ticks",
        ] {
            each(t, list, |item| {
                pair(item, "x", "z", self.blocks)?;
                if let Some(portal) = item.get_mut("ExitPortal") {
                    vec3(portal, self.blocks)?;
                }
                Ok(())
            })?;
        }
        for name in ["Entities", "entities"] {
            each(t, name, |e| self.entity(e))?;
        }
        for name in ["Structures", "structures"] {
            if let Some(Value::Compound(s)) = t.get_mut(name) {
                self.structure(s)?;
            }
        }
        Ok(())
    }
    fn poi(&self, t: &mut Tags) -> Result<()> {
        if let Some(Value::Compound(sections)) = t.get_mut("Sections") {
            for section in sections.values_mut() {
                if let Value::Compound(tags) = section {
                    ensure!(
                        !matches!(tags.get("Records"), Some(Value::LongArray(_))),
                        "packed POI layout is not supported for offsets"
                    );
                    each(tags, "Records", |record| {
                        vec3(
                            record
                                .get_mut("pos")
                                .context("missing point of interest position")?,
                            self.blocks,
                        )
                    })?;
                }
            }
        }
        Ok(())
    }
}
pub fn translate(data: &[u8], layer: &str, from: Coord, to: Coord) -> Result<Vec<u8>> {
    let chunks = (to.0 - from.0, to.1 - from.1);
    let shift = Offset {
        chunks,
        blocks: (
            chunks.0.checked_mul(16).context("X offset overflow")?,
            chunks.1.checked_mul(16).context("Z offset overflow")?,
        ),
    };
    let mut value: Value = fastnbt::from_bytes(data)?;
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
            shift.terrain(body, to)?;
        }
        "entities" => {
            root.insert(
                "Position".into(),
                Value::IntArray(fastnbt::IntArray::new(vec![to.0, to.1])),
            );
            each(root, "Entities", |e| shift.entity(e))?;
        }
        "poi" => shift.poi(root)?,
        _ => bail!("unknown layer"),
    }
    let out = fastnbt::to_bytes(&value)?;
    ensure!(
        fastnbt::from_bytes::<Value>(&out)? == value,
        "failed to verify relocated NBT"
    );
    Ok(out)
}
