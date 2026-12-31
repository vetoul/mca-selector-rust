//! Partial imports must consider starts before translating structure reference
//! arrays. A reference does not itself carry a Y coordinate. Index only the
//! selected starts that survive extraction, and the destination starts removed
//! by this overwrite. Keep unselected destinations outside the transfer intact.
use crate::{
    nbt_wire::{Records, SectionEdits, Start},
    query::get,
    region::Reader,
    relocate::Transfer,
    sections::Sections,
    selection::{Region, Selection},
    structures::{canonical, packed},
    world::World,
};
use anyhow::{Context, Result, bail, ensure};
use fastnbt::{IntArray, LongArray, Value};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};

#[path = "section_limits.rs"]
mod limits;
use limits::{Input, Limits, RegionSlices};

type Tags = HashMap<String, Value>;
type Starts = HashMap<i64, Vec<String>>;
#[derive(Clone, Copy, Eq, PartialEq)]
enum Side {
    Source,
    Destination,
}

#[derive(Default)]
pub(crate) struct Plan {
    import: Starts,
    remove: Starts,
    limits: Limits,
}

impl Plan {
    pub fn prepare(
        transfer: &Transfer,
        world: &World,
        slice: &Sections,
        progress: &crate::operations::WriteProgress,
    ) -> Result<Self> {
        let from = transfer.origins(progress)?;
        let mut plan = Self::default();
        let (import, limits) = index(transfer.source, &from, slice, None, progress)?;
        plan.import = import;
        plan.limits = limits;
        plan.remove = index(
            world,
            &transfer.targets,
            slice,
            Some((transfer, &plan)),
            progress,
        )?
        .0;
        Ok(plan)
    }

    pub fn for_source<'a>(&'a self, source: (i32, i32), requested: &'a Sections) -> &'a Sections {
        if self.limits.is_empty() {
            return requested;
        }
        let (region, slot) = Region::at(source.0, source.1);
        self.limits
            .get(&region)
            .and_then(|groups| groups.iter().find(|(mask, _)| mask.contains(slot)))
            .map_or(requested, |(_, slice)| slice)
    }

    pub fn imports(&self, id: i64, key: &str) -> bool {
        self.import
            .get(&id)
            .is_some_and(|keys| keys.iter().any(|s| s == key))
    }

    pub fn removes(&self, id: i64, key: &str) -> bool {
        self.remove
            .get(&id)
            .is_some_and(|keys| keys.iter().any(|s| s == key))
    }

    pub fn source(&self, t: &mut Tags, slice: &Sections, records: &mut Records) -> Result<()> {
        filter(t, slice, Side::Source, &self.import, records)
    }
    pub fn destination(&self, t: &mut Tags, slice: &Sections, records: &mut Records) -> Result<()> {
        filter(t, slice, Side::Destination, &self.remove, records)
    }
}

fn index(
    world: &World,
    which: &Selection,
    slice: &Sections,
    destination: Option<(&Transfer, &Plan)>,
    progress: &crate::operations::WriteProgress,
) -> Result<(Starts, Limits)> {
    let side = if destination.is_some() {
        Side::Destination
    } else {
        Side::Source
    };
    let dir = &world.layers.region;
    let regions = which
        .regions
        .par_iter()
        .map(|(&region, selected)| -> Result<_> {
            progress.check()?;
            let mut out = Vec::new();
            let mut limits = RegionSlices::default();
            let Some(mask) = world.regions.get(&region) else {
                return Ok((region, out, None));
            };
            let included = mask.intersect(**selected);
            if included.is_empty() {
                return Ok((region, out, None));
            }
            let mut file = Reader::open(dir, region)?;
            let (mut buf, mut data) = (Vec::new(), Vec::new());
            anyhow::ensure!(
                file.mask == *mask,
                "Region changed. Reload the world first."
            );
            for slot in file.scan_order(included) {
                progress.check()?;
                let (_, bytes) = file.decode_view(slot, &mut buf, &mut data)?;
                let input = Input::read(bytes, side == Side::Source).with_context(|| {
                    format!(
                        "reading build limits and starts in chunk {:?}",
                        region.chunk(slot)
                    )
                })?;
                let slice = match destination {
                    Some((transfer, plan)) => {
                        let origin = transfer.origin(region.chunk(slot));
                        let effective = plan.for_source(origin, slice);
                        effective
                            .check_overwrite()
                            .with_context(|| format!("source chunk {origin:?}"))?;
                        effective
                    }
                    None => limits
                        .source(slot, input.range, slice)
                        .with_context(|| format!("source chunk {:?}", region.chunk(slot)))?,
                };
                let mut affected = vec![];
                for (key, mut start) in input.starts {
                    if invalid(&start) {
                        continue;
                    }
                    let keep = retain(&mut start, slice, side, None)
                        .with_context(|| format!("structure {key} in {:?} slot {slot}", region))?;
                    if keep == (side == Side::Source) {
                        affected.push(canonical(&key));
                    }
                }
                if !affected.is_empty() {
                    out.push((packed(region.chunk(slot)), affected));
                }
            }
            Ok((region, out, limits.finish()))
        })
        .collect::<Result<Vec<_>>>()?;
    let mut starts = Starts::new();
    let mut limits = Limits::new();
    for (region, names, clipped) in regions {
        starts.extend(names);
        if let Some(groups) = clipped {
            limits.insert(region, groups);
        }
    }
    Ok((starts, limits))
}

fn bounds(value: &Value) -> Result<[i32; 6]> {
    let Some(Value::IntArray(bb)) = get(value, "BB") else {
        bail!("structure piece missing a bounding box")
    };
    crate::structures::box_coordinates(bb)
}
fn included(bb: [i32; 6], slice: &Sections, side: Side) -> Result<bool> {
    let start = bb[1].div_euclid(16);
    let end = bb[4].div_euclid(16);
    ensure!(end - start <= 256, "invalid structure height");
    Ok((start..=end).any(|y| match side {
        Side::Source => slice.contains(y),
        Side::Destination => !slice.contains(y - slice.shift),
    }))
}
fn invalid(tag: &Value) -> bool {
    get(tag, "id").and_then(Value::as_str) == Some("INVALID")
}

fn fit_bounds(start: &mut Tags) -> Result<()> {
    if !start.contains_key("BB") {
        return Ok(());
    }
    let Some(Value::List(children)) = start.get("Children") else {
        return Ok(());
    };
    let Some(first) = children.first() else {
        return Ok(());
    };
    let mut overall = bounds(first)?;
    for child in &children[1..] {
        let bb = bounds(child)?;
        for i in 0..3 {
            overall[i] = overall[i].min(bb[i]);
            overall[i + 3] = overall[i + 3].max(bb[i + 3]);
        }
    }
    start.insert(
        "BB".into(),
        Value::IntArray(IntArray::new(overall.to_vec())),
    );
    Ok(())
}

fn retain(
    start: &mut Value,
    slice: &Sections,
    side: Side,
    mut order: Option<&mut Start>,
) -> Result<bool> {
    if invalid(start) {
        return Ok(side == Side::Destination);
    }
    let enclosing = get(start, "BB").map(|_| bounds(start)).transpose()?;
    let Value::Compound(t) = start else {
        bail!("invalid structure start")
    };
    let items = match t.get_mut("Children") {
        Some(Value::List(items)) if !items.is_empty() => items,
        Some(Value::List(_)) | None => {
            return included(
                enclosing.context("structure start missing a bounding box")?,
                slice,
                side,
            );
        }
        _ => bail!("expected list of structure children"),
    };
    let total = items.len();
    for child in std::mem::take(items) {
        let keep = included(bounds(&child)?, slice, side)?;
        if let Some(map) = order.as_deref_mut() {
            map.children.push(keep.then_some(items.len() as u32));
        }
        if keep {
            items.push(child);
        }
    }
    if items.is_empty() {
        return Ok(false);
    }
    if items.len() != total {
        fit_bounds(t)?;
    }
    Ok(true)
}

fn filter(
    t: &mut Tags,
    slice: &Sections,
    side: Side,
    index: &Starts,
    records: &mut Records,
) -> Result<()> {
    for key in ["structures", "Structures"] {
        let Some(node) = t.get_mut(key) else {
            continue;
        };
        let Value::Compound(obj) = node else {
            bail!("invalid structure metadata")
        };
        for name in ["starts", "Starts"] {
            if let Some(node) = obj.get_mut(name) {
                let Value::Compound(starts) = node else {
                    bail!("invalid structure starts")
                };
                for (id, mut start) in std::mem::take(starts) {
                    let order = records.start(key, name, &id);
                    order.removed = !retain(&mut start, slice, side, Some(order))?;
                    if !order.removed {
                        starts.insert(id, start);
                    }
                }
            }
        }
        for key in ["References", "references"] {
            if let Some(node) = obj.get_mut(key) {
                let Value::Compound(refs) = node else {
                    bail!("invalid structure references")
                };
                for (name, list) in refs.iter_mut() {
                    let Value::LongArray(ids) = list else {
                        bail!("invalid reference array")
                    };
                    let family = canonical(name);
                    let kept = ids
                        .iter()
                        .copied()
                        .filter(|id| {
                            let hit = index.get(id).is_some_and(|names| names.contains(&family));
                            hit == (side == Side::Source)
                        })
                        .collect::<Vec<_>>();
                    if kept.len() != ids.len() {
                        *ids = LongArray::new(kept);
                    }
                }
            }
        }
    }
    Ok(())
}

fn merge_start(
    existing: &mut Value,
    incoming: Value,
    old_order: &mut Start,
    new_order: &mut Start,
) -> Result<()> {
    if invalid(existing) {
        old_order.removed = true;
        *existing = incoming;
        return Ok(());
    }
    if *existing == incoming {
        new_order.removed = true;
        return Ok(());
    }
    let (Value::Compound(old), Value::Compound(mut new)) = (existing, incoming) else {
        bail!("invalid start in merge");
    };
    for key in ["id", "ChunkX", "ChunkZ"] {
        ensure!(
            new.get(key) == old.get(key),
            "incompatible start field {key}"
        );
    }
    let (Some(Value::List(dst)), Some(Value::List(src))) =
        (old.get_mut("Children"), new.remove("Children"))
    else {
        bail!("cannot merge overlapping starts without child pieces")
    };
    ensure!(
        !dst.is_empty() && !src.is_empty(),
        "conflicting structure starts"
    );
    let mut known = HashMap::new();
    for (i, child) in dst.iter().enumerate() {
        known.insert(bounds(child)?, i);
    }
    let mut indices = Vec::with_capacity(src.len());
    for child in src {
        let bb = bounds(&child)?;
        if let Some(&index) = known.get(&bb) {
            ensure!(
                dst[index] == child,
                "conflicting structure pieces at {bb:?}"
            );
            indices.push(None);
        } else {
            indices.push(Some(dst.len() as u32));
            known.insert(bb, dst.len());
            dst.push(child);
        }
    }
    new_order.appended(&indices);
    fit_bounds(old)
}

fn compound<'a>(t: &'a mut Tags, key: &str) -> Result<&'a mut Tags> {
    let Value::Compound(body) = t
        .entry(key.into())
        .or_insert_with(|| Value::Compound(Tags::new()))
    else {
        bail!("expected compound at {key}")
    };
    Ok(body)
}

pub(crate) fn merge(src: &mut Tags, dst: &mut Tags, edits: &mut SectionEdits) -> Result<()> {
    for parent in ["structures", "Structures"] {
        let Some(Value::Compound(mut incoming)) = src.remove(parent) else {
            continue;
        };
        let to = compound(dst, parent)?;
        for key in ["starts", "Starts", "References", "references"] {
            let Some(Value::Compound(items)) = incoming.remove(key) else {
                continue;
            };
            let entries = compound(to, key)?;
            // Preserve the destination spelling when old and namespaced
            // vanilla keys refer to the same family. Mod namespaces stay exact.
            let mut spelling = HashMap::new();
            for name in entries.keys() {
                ensure!(
                    spelling.insert(canonical(name), name.clone()).is_none(),
                    "ambiguous structure keys for {name}"
                );
            }
            let mut seen = HashSet::new();
            for (name, entry) in items {
                let family = canonical(&name);
                ensure!(
                    seen.insert(family.clone()),
                    "ambiguous incoming structure keys for {name}"
                );
                let Some(old_name) = spelling.get(&family) else {
                    entries.insert(name, entry);
                    continue;
                };
                let old = entries
                    .get_mut(old_name)
                    .context("missing destination structure")?;
                if key.eq_ignore_ascii_case("starts") {
                    let new_order = edits.source.start(parent, key, &name);
                    if *old_name != name {
                        new_order.renamed = Some(cesu8::to_java_cesu8(old_name).into_owned());
                    }
                    merge_start(
                        old,
                        entry,
                        edits.destination.start(parent, key, old_name),
                        new_order,
                    )
                    .with_context(|| format!("structure {name}"))?;
                } else {
                    let (Value::LongArray(a), Value::LongArray(b)) = (old, entry) else {
                        bail!("invalid reference array");
                    };
                    let mut unique = HashSet::new();
                    *a = LongArray::new(
                        a.iter()
                            .chain(b.iter())
                            .copied()
                            .filter(|p| unique.insert(*p))
                            .collect(),
                    );
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use fastnbt::nbt;

    #[test]
    fn merge_preserves_unregistered_case_and_namespace_variants() -> Result<()> {
        let Value::Compound(mut src) = nbt!({"structures":{"References":{
            "Mine":[L;1i64], "minecraft:mine":[L;2i64], "mine":[L;4i64]
        }}}) else {
            unreachable!()
        };
        let Value::Compound(mut dst) = nbt!({"structures":{"References":{
            "mine":[L;3i64], "MINE":[L;5i64]
        }}}) else {
            unreachable!()
        };
        merge(&mut src, &mut dst, &mut SectionEdits::default())?;
        assert_eq!(
            Value::Compound(dst),
            nbt!({"structures":{"References":{
                "Mine":[L;1i64], "minecraft:mine":[L;2i64],
                "mine":[L;3i64,4i64], "MINE":[L;5i64]
            }}})
        );
        Ok(())
    }

    #[test]
    fn do_not_choose_between_conflicting_structure_spellings() {
        let duplicates = nbt!({"structures":{"References":{
            "Mineshaft":[L;1i64], "minecraft:mineshaft":[L;2i64]
        }}});
        let single = nbt!({"structures":{"References":{"mineshaft":[L;3i64]}}});
        for (source, destination) in [(duplicates.clone(), single.clone()), (single, duplicates)] {
            let (Value::Compound(mut src), Value::Compound(mut dst)) = (source, destination) else {
                unreachable!()
            };
            assert!(merge(&mut src, &mut dst, &mut SectionEdits::default()).is_err());
        }
    }
}
